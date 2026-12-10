use std::{
    collections::HashMap,
    future::Future,
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

use crate::redis_ws::{
    domain::{ConnectionEndpoint, SshAuthMethod, SshConfig},
    error::AppError,
    persistence::{ConnectionSecrets, SshHostKeyStore},
};

const SSH_CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const SSH_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const SSH_KEEPALIVE_RETRY_WAIT: Duration = Duration::from_millis(50);
const PROXY_IDLE_WAIT: Duration = Duration::from_millis(2);
const MAX_PROXY_WORKERS: usize = 32;
const MAX_BLOCKING_SSH_WORKERS: usize = 64;
const MAX_AGENT_IDENTITIES: usize = 32;

fn blocking_ssh_limit() -> Arc<tokio::sync::Semaphore> {
    static LIMIT: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    LIMIT
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(MAX_BLOCKING_SSH_WORKERS)))
        .clone()
}

#[derive(Default)]
struct PendingConnection {
    cancelled: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
}

impl PendingConnection {
    fn register(&self, socket: &TcpStream) -> Result<(), AppError> {
        let control = socket.try_clone().map_err(|_| AppError::SshTunnelFailed)?;
        let mut pending = self.socket.lock().map_err(|_| AppError::SshTunnelFailed)?;
        if self.cancelled.load(Ordering::SeqCst) {
            let _ = control.shutdown(Shutdown::Both);
            return Err(AppError::SshTunnelFailed);
        }
        *pending = Some(control);
        Ok(())
    }

    fn disarm(&self) {
        if let Ok(mut pending) = self.socket.lock() {
            pending.take();
        }
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut pending) = self.socket.lock() {
            if let Some(socket) = pending.take() {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }

    fn ensure_active(&self) -> Result<(), AppError> {
        if self.cancelled.load(Ordering::SeqCst) {
            Err(AppError::SshTunnelFailed)
        } else {
            Ok(())
        }
    }
}

struct CancelPendingConnection(Arc<PendingConnection>);

impl Drop for CancelPendingConnection {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AuthSelection<'a> {
    Agent,
    Password(&'a str),
    PrivateKeyMemory {
        private_key: &'a str,
        passphrase: Option<&'a str>,
    },
    PrivateKeyFile {
        identity_file: &'a Path,
        passphrase: Option<&'a str>,
    },
}

fn select_auth<'a>(
    config: &SshConfig,
    secrets: &'a ConnectionSecrets,
) -> Result<AuthSelection<'a>, AppError> {
    match config.auth_method {
        SshAuthMethod::Agent => Ok(AuthSelection::Agent),
        SshAuthMethod::Password => secrets
            .ssh_password
            .as_deref()
            .filter(|value| !value.is_empty())
            .map(AuthSelection::Password)
            .ok_or(AppError::SshTunnelFailed),
        SshAuthMethod::PrivateKey => {
            if let Some(private_key) = secrets
                .ssh_private_key
                .as_deref()
                .filter(|value| !value.is_empty())
            {
                return Ok(AuthSelection::PrivateKeyMemory {
                    private_key,
                    passphrase: secrets.ssh_passphrase.as_deref(),
                });
            }
            let identity_file = secrets
                .ssh_identity_file
                .as_deref()
                .filter(|value| valid_secret_path(Path::new(value)))
                .ok_or(AppError::SshTunnelFailed)?;
            Ok(AuthSelection::PrivateKeyFile {
                identity_file: Path::new(identity_file),
                passphrase: secrets.ssh_passphrase.as_deref(),
            })
        }
    }
}

fn valid_secret_path(path: &Path) -> bool {
    path.is_absolute()
        && path
            .to_str()
            .is_some_and(|value| !value.contains(['\n', '\r', '\0']))
}

trait ProxyChannel: Read + Write + Send {
    fn eof(&self) -> bool;
    fn send_eof(&mut self) -> io::Result<()>;
}

impl ProxyChannel for ssh2::Channel {
    fn eof(&self) -> bool {
        ssh2::Channel::eof(self)
    }

    fn send_eof(&mut self) -> io::Result<()> {
        ssh2::Channel::send_eof(self).map_err(io::Error::from)
    }
}

trait SessionBackend: Send + Sync {
    fn authenticate(
        &self,
        config: &SshConfig,
        secrets: &ConnectionSecrets,
        deadline: Instant,
    ) -> Result<(), AppError>;
    fn open_channel(
        &self,
        target: &ConnectionEndpoint,
        cancelled: &AtomicBool,
    ) -> Result<Box<dyn ProxyChannel>, AppError>;
    fn keepalive(&self) -> io::Result<()>;
    fn disconnect(&self);
}

struct Libssh2Backend {
    session: ssh2::Session,
    socket: TcpStream,
}

impl SessionBackend for Libssh2Backend {
    fn authenticate(
        &self,
        config: &SshConfig,
        secrets: &ConnectionSecrets,
        deadline: Instant,
    ) -> Result<(), AppError> {
        authenticate_session(&self.session, config, secrets, deadline)
    }

    fn open_channel(
        &self,
        target: &ConnectionEndpoint,
        cancelled: &AtomicBool,
    ) -> Result<Box<dyn ProxyChannel>, AppError> {
        let deadline = Instant::now() + SSH_CONNECT_TIMEOUT;
        loop {
            if cancelled.load(Ordering::SeqCst) {
                return Err(AppError::SshTunnelFailed);
            }
            match self
                .session
                .channel_direct_tcpip(&target.host, target.port, None)
            {
                Ok(channel) => return Ok(Box::new(channel)),
                Err(error) => {
                    if io::Error::from(error).kind() != io::ErrorKind::WouldBlock
                        || Instant::now() >= deadline
                    {
                        return Err(AppError::SshTunnelFailed);
                    }
                    std::thread::sleep(PROXY_IDLE_WAIT);
                }
            }
        }
    }

    fn disconnect(&self) {
        let _ = self.session.disconnect(None, "application shutdown", None);
        let _ = self.socket.shutdown(Shutdown::Both);
    }

    fn keepalive(&self) -> io::Result<()> {
        self.session
            .keepalive_send()
            .map(|_| ())
            .map_err(io::Error::from)
    }
}

struct SessionOwner {
    backend: Arc<dyn SessionBackend>,
    healthy: AtomicBool,
    keepalive_task: Mutex<Option<tokio::task::AbortHandle>>,
}

impl SessionOwner {
    fn new(backend: Arc<dyn SessionBackend>, keepalive_interval: Duration) -> Arc<Self> {
        let owner = Arc::new(Self {
            backend,
            healthy: AtomicBool::new(true),
            keepalive_task: Mutex::new(None),
        });
        let task = spawn_keepalive_task(Arc::downgrade(&owner), keepalive_interval);
        if let Ok(mut keepalive_task) = owner.keepalive_task.lock() {
            *keepalive_task = Some(task.abort_handle());
        }
        owner
    }

    fn is_healthy(&self) -> bool {
        self.healthy.load(Ordering::SeqCst)
    }
}

impl Drop for SessionOwner {
    fn drop(&mut self) {
        if let Ok(mut keepalive_task) = self.keepalive_task.lock() {
            if let Some(task) = keepalive_task.take() {
                task.abort();
            }
        }
        self.backend.disconnect();
    }
}

struct SshReconnectMaterial {
    config: SshConfig,
    secrets: ConnectionSecrets,
    host_keys: Arc<SshHostKeyStore>,
}

#[derive(Clone)]
pub(super) struct SshTransport {
    session: Arc<SessionOwner>,
    proxy_limit: Arc<tokio::sync::Semaphore>,
    reconnect: Option<Arc<SshReconnectMaterial>>,
}

impl SshTransport {
    pub async fn connect(
        config: &SshConfig,
        secrets: &ConnectionSecrets,
        host_keys: Arc<SshHostKeyStore>,
    ) -> Result<Self, AppError> {
        config.validate().map_err(|_| AppError::SshTunnelFailed)?;
        connect_with_resolver(
            config.clone(),
            secrets.clone(),
            host_keys,
            blocking_ssh_limit(),
            SSH_CONNECT_TIMEOUT,
            |host, port| async move {
                tokio::net::lookup_host((host.as_str(), port))
                    .await
                    .map(|addresses| addresses.take(8).collect())
            },
        )
        .await
    }

    #[cfg(test)]
    fn from_backend(backend: Arc<dyn SessionBackend>) -> Self {
        Self::from_backend_with_proxy_limit(backend, MAX_PROXY_WORKERS)
    }

    #[cfg(test)]
    fn from_backend_with_proxy_limit(backend: Arc<dyn SessionBackend>, proxy_limit: usize) -> Self {
        Self::from_backend_with_options(backend, proxy_limit, SSH_KEEPALIVE_INTERVAL, None)
    }

    fn from_backend_with_options(
        backend: Arc<dyn SessionBackend>,
        proxy_limit: usize,
        keepalive_interval: Duration,
        reconnect: Option<Arc<SshReconnectMaterial>>,
    ) -> Self {
        Self {
            session: SessionOwner::new(backend, keepalive_interval),
            proxy_limit: Arc::new(tokio::sync::Semaphore::new(proxy_limit)),
            reconnect,
        }
    }

    #[cfg(test)]
    fn from_backend_with_keepalive(
        backend: Arc<dyn SessionBackend>,
        proxy_limit: usize,
        keepalive_interval: Duration,
    ) -> Self {
        Self::from_backend_with_options(backend, proxy_limit, keepalive_interval, None)
    }

    pub(super) async fn reconnect(&self) -> Result<Self, AppError> {
        let material = self.reconnect.as_ref().ok_or(AppError::SshTunnelFailed)?;
        Self::connect(
            &material.config,
            &material.secrets,
            material.host_keys.clone(),
        )
        .await
    }

    pub async fn forward(&self, target: &ConnectionEndpoint) -> Result<Arc<SshForward>, AppError> {
        if !valid_forward_target(target) {
            return Err(AppError::SshTunnelFailed);
        }
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|_| AppError::SshTunnelFailed)?;
        let endpoint = ConnectionEndpoint {
            host: "127.0.0.1".into(),
            port: listener
                .local_addr()
                .map_err(|_| AppError::SshTunnelFailed)?
                .port(),
        };
        let state = Arc::new(ForwardState::default());
        let accept_task = spawn_accept_task(
            listener,
            Arc::downgrade(&self.session),
            self.proxy_limit.clone(),
            target.clone(),
            state.clone(),
        );
        Ok(Arc::new(SshForward {
            endpoint,
            state,
            accept_task,
            _session: self.session.clone(),
        }))
    }
}

fn valid_forward_target(target: &ConnectionEndpoint) -> bool {
    target.port != 0
        && target.host.len() <= 256
        && (target.host.parse::<std::net::Ipv6Addr>().is_ok()
            || (!target.host.is_empty()
                && !target.host.starts_with('-')
                && target.host.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_')
                })))
}

async fn connect_with_resolver<R, F>(
    config: SshConfig,
    secrets: ConnectionSecrets,
    host_keys: Arc<SshHostKeyStore>,
    blocking_limit: Arc<tokio::sync::Semaphore>,
    timeout: Duration,
    resolver: R,
) -> Result<SshTransport, AppError>
where
    R: FnOnce(String, u16) -> F,
    F: Future<Output = io::Result<Vec<SocketAddr>>>,
{
    let reconnect = Arc::new(SshReconnectMaterial {
        config: config.clone(),
        secrets: ssh_connection_secrets(&secrets),
        host_keys: host_keys.clone(),
    });
    let addresses = tokio::time::timeout(timeout, resolver(config.host.clone(), config.port))
        .await
        .map_err(|_| AppError::SshTunnelFailed)?
        .map_err(|_| AppError::SshTunnelFailed)?;
    let addresses = addresses.into_iter().take(8).collect::<Vec<_>>();
    if addresses.is_empty() {
        return Err(AppError::SshTunnelFailed);
    }
    let permit = tokio::time::timeout(timeout, blocking_limit.acquire_owned())
        .await
        .map_err(|_| AppError::SshTunnelFailed)?
        .map_err(|_| AppError::SshTunnelFailed)?;
    let deadline = Instant::now() + timeout;
    let pending = Arc::new(PendingConnection::default());
    let cancel_on_drop = CancelPendingConnection(Arc::clone(&pending));
    let worker_pending = Arc::clone(&pending);
    let mut worker = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        connect_blocking(
            &config,
            &secrets,
            &host_keys,
            addresses,
            deadline,
            &worker_pending,
        )
    });
    let backend = match tokio::time::timeout_at(
        tokio::time::Instant::from_std(deadline),
        &mut worker,
    )
    .await
    {
        Ok(result) => result.map_err(|_| AppError::SshTunnelFailed)??,
        Err(_) => {
            pending.cancel();
            worker.await.map_err(|_| AppError::SshTunnelFailed)??;
            return Err(AppError::SshTunnelFailed);
        }
    };
    drop(cancel_on_drop);
    Ok(SshTransport::from_backend_with_options(
        backend,
        MAX_PROXY_WORKERS,
        SSH_KEEPALIVE_INTERVAL,
        Some(reconnect),
    ))
}

fn connect_blocking(
    config: &SshConfig,
    secrets: &ConnectionSecrets,
    host_keys: &SshHostKeyStore,
    addresses: Vec<SocketAddr>,
    deadline: Instant,
    pending: &PendingConnection,
) -> Result<Arc<dyn SessionBackend>, AppError> {
    let socket = connect_socket(addresses, deadline)?;
    pending.register(&socket)?;
    configure_socket_deadline(&socket, deadline)?;
    let control_socket = socket.try_clone().map_err(|_| AppError::SshTunnelFailed)?;

    let mut session = ssh2::Session::new().map_err(|_| AppError::SshTunnelFailed)?;
    configure_session_deadline(&session, deadline)?;
    session.set_tcp_stream(socket);
    if let Some(prefs) = host_keys.preferred_host_key_algorithms(&config.host, config.port) {
        let _ = session.method_pref(ssh2::MethodType::HostKey, &prefs);
    }
    session.handshake().map_err(|_| AppError::SshTunnelFailed)?;
    ensure_deadline(deadline)?;
    verify_session_host_key(&session, config, host_keys)?;
    configure_session_deadline(&session, deadline)?;
    let backend = Arc::new(Libssh2Backend {
        session,
        socket: control_socket,
    });
    authenticate_backend(backend.as_ref(), config, secrets, deadline)?;
    if !backend.session.authenticated() {
        return Err(AppError::SshTunnelFailed);
    }
    ensure_deadline(deadline)?;
    pending.ensure_active()?;

    backend
        .socket
        .set_nonblocking(true)
        .map_err(|_| AppError::SshTunnelFailed)?;
    backend.session.set_blocking(false);
    backend.session.set_keepalive(
        true,
        SSH_KEEPALIVE_INTERVAL
            .as_secs()
            .try_into()
            .unwrap_or(u32::MAX),
    );
    pending.disarm();
    Ok(backend)
}

fn connect_socket(addresses: Vec<SocketAddr>, deadline: Instant) -> Result<TcpStream, AppError> {
    for address in addresses.into_iter().take(8) {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        match TcpStream::connect_timeout(&address, remaining) {
            Ok(socket) => return Ok(socket),
            Err(_) if Instant::now() < deadline => continue,
            Err(_) => break,
        }
    }
    Err(AppError::SshTunnelFailed)
}

fn remaining_before(deadline: Instant) -> Result<Duration, AppError> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
        .ok_or(AppError::SshTunnelFailed)
}

fn ensure_deadline(deadline: Instant) -> Result<(), AppError> {
    remaining_before(deadline).map(|_| ())
}

fn configure_socket_deadline(socket: &TcpStream, deadline: Instant) -> Result<(), AppError> {
    let remaining = remaining_before(deadline)?;
    socket
        .set_read_timeout(Some(remaining))
        .map_err(|_| AppError::SshTunnelFailed)?;
    socket
        .set_write_timeout(Some(remaining))
        .map_err(|_| AppError::SshTunnelFailed)
}

fn configure_session_deadline(session: &ssh2::Session, deadline: Instant) -> Result<(), AppError> {
    let remaining = remaining_before(deadline)?;
    session.set_timeout(protocol_timeout_millis(remaining));
    Ok(())
}

fn protocol_timeout_millis(remaining: Duration) -> u32 {
    let nanos = remaining.as_nanos();
    nanos
        .saturating_add(999_999)
        .checked_div(1_000_000)
        .unwrap_or(1)
        .clamp(1, u32::MAX as u128) as u32
}

fn verify_session_host_key(
    session: &ssh2::Session,
    config: &SshConfig,
    host_keys: &SshHostKeyStore,
) -> Result<(), AppError> {
    let (key, key_type) = session.host_key().ok_or(AppError::SshTunnelFailed)?;
    host_keys.verify(&config.host, config.port, key, key_type)
}

fn authenticate_backend(
    backend: &dyn SessionBackend,
    config: &SshConfig,
    secrets: &ConnectionSecrets,
    deadline: Instant,
) -> Result<(), AppError> {
    backend.authenticate(config, secrets, deadline)
}

fn authenticate_session(
    session: &ssh2::Session,
    config: &SshConfig,
    secrets: &ConnectionSecrets,
    deadline: Instant,
) -> Result<(), AppError> {
    configure_session_deadline(session, deadline)?;
    match select_auth(config, secrets)? {
        AuthSelection::Agent => {
            return authenticate_session_with_agent(session, &config.username, deadline);
        }
        AuthSelection::Password(password) => session.userauth_password(&config.username, password),
        AuthSelection::PrivateKeyMemory {
            private_key,
            passphrase,
        } => session.userauth_pubkey_memory(&config.username, None, private_key, passphrase),
        AuthSelection::PrivateKeyFile {
            identity_file,
            passphrase,
        } => session.userauth_pubkey_file(&config.username, None, identity_file, passphrase),
    }
    .map_err(|_| AppError::SshTunnelFailed)
}

fn authenticate_session_with_agent(
    session: &ssh2::Session,
    username: &str,
    deadline: Instant,
) -> Result<(), AppError> {
    ensure_deadline(deadline)?;
    let mut agent = session.agent().map_err(|_| AppError::SshTunnelFailed)?;
    agent.connect().map_err(|_| AppError::SshTunnelFailed)?;
    ensure_deadline(deadline)?;
    agent
        .list_identities()
        .map_err(|_| AppError::SshTunnelFailed)?;
    ensure_deadline(deadline)?;
    let identities = agent.identities().map_err(|_| AppError::SshTunnelFailed)?;
    ensure_deadline(deadline)?;
    let result = authenticate_agent_identities(
        &identities,
        deadline,
        |identity| {
            configure_session_deadline(session, deadline)?;
            agent
                .userauth(username, identity)
                .map_err(|_| AppError::SshTunnelFailed)
        },
        || session.authenticated(),
    );
    let _ = agent.disconnect();
    result
}

fn authenticate_agent_identities<T>(
    identities: &[T],
    deadline: Instant,
    mut userauth: impl FnMut(&T) -> Result<(), AppError>,
    mut authenticated: impl FnMut() -> bool,
) -> Result<(), AppError> {
    for identity in identities.iter().take(MAX_AGENT_IDENTITIES) {
        ensure_deadline(deadline)?;
        let accepted = userauth(identity).is_ok();
        if accepted && authenticated() {
            return Ok(());
        }
        ensure_deadline(deadline)?;
    }
    Err(AppError::SshTunnelFailed)
}

#[derive(Default)]
struct ForwardState {
    cancelled: AtomicBool,
    next_id: AtomicU64,
    active: Mutex<HashMap<u64, TcpStream>>,
}

impl ForwardState {
    fn register(&self, socket: &TcpStream) -> Result<u64, AppError> {
        let copy = socket.try_clone().map_err(|_| AppError::SshTunnelFailed)?;
        let mut active = self.active.lock().map_err(|_| AppError::SshTunnelFailed)?;
        if self.cancelled.load(Ordering::SeqCst) {
            let _ = copy.shutdown(Shutdown::Both);
            return Err(AppError::SshTunnelFailed);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        active.insert(id, copy);
        Ok(id)
    }

    fn remove(&self, id: u64) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&id);
        }
    }

    fn cancel_all(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut active) = self.active.lock() {
            for socket in active.values() {
                let _ = socket.shutdown(Shutdown::Both);
            }
            active.clear();
        }
    }
}

pub(super) struct SshForward {
    endpoint: ConnectionEndpoint,
    state: Arc<ForwardState>,
    accept_task: tokio::task::JoinHandle<()>,
    _session: Arc<SessionOwner>,
}

impl SshForward {
    pub fn local_endpoint(&self) -> ConnectionEndpoint {
        self.endpoint.clone()
    }

    pub(super) fn is_healthy(&self) -> bool {
        self._session.is_healthy()
    }
}

fn ssh_connection_secrets(secrets: &ConnectionSecrets) -> ConnectionSecrets {
    ConnectionSecrets {
        ssh_password: secrets.ssh_password.clone(),
        ssh_private_key: secrets.ssh_private_key.clone(),
        ssh_passphrase: secrets.ssh_passphrase.clone(),
        ssh_identity_file: secrets.ssh_identity_file.clone(),
        ..ConnectionSecrets::default()
    }
}

impl Drop for SshForward {
    fn drop(&mut self) {
        self.state.cancel_all();
        self.accept_task.abort();
    }
}

#[cfg(test)]
pub(super) struct TestForwardingBackend {
    routes: Vec<(ConnectionEndpoint, SocketAddr)>,
    forwarded: Mutex<Vec<ConnectionEndpoint>>,
}

#[cfg(test)]
impl TestForwardingBackend {
    pub(super) fn forwarded_targets(&self) -> Vec<ConnectionEndpoint> {
        self.forwarded.lock().unwrap().clone()
    }
}

#[cfg(test)]
struct TcpProxyChannel {
    stream: TcpStream,
    eof: bool,
}

#[cfg(test)]
impl Read for TcpProxyChannel {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let size = self.stream.read(buffer)?;
        if size == 0 {
            self.eof = true;
        }
        Ok(size)
    }
}

#[cfg(test)]
impl Write for TcpProxyChannel {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[cfg(test)]
impl ProxyChannel for TcpProxyChannel {
    fn eof(&self) -> bool {
        self.eof
    }

    fn send_eof(&mut self) -> io::Result<()> {
        self.stream.shutdown(Shutdown::Write)
    }
}

#[cfg(test)]
impl SessionBackend for TestForwardingBackend {
    fn authenticate(
        &self,
        _config: &SshConfig,
        _secrets: &ConnectionSecrets,
        _deadline: Instant,
    ) -> Result<(), AppError> {
        Ok(())
    }

    fn open_channel(
        &self,
        target: &ConnectionEndpoint,
        _cancelled: &AtomicBool,
    ) -> Result<Box<dyn ProxyChannel>, AppError> {
        let address = self
            .routes
            .iter()
            .find_map(|(candidate, address)| (candidate == target).then_some(*address))
            .ok_or(AppError::SshTunnelFailed)?;
        let stream = TcpStream::connect(address).map_err(|_| AppError::SshTunnelFailed)?;
        stream
            .set_nonblocking(true)
            .map_err(|_| AppError::SshTunnelFailed)?;
        self.forwarded
            .lock()
            .map_err(|_| AppError::SshTunnelFailed)?
            .push(target.clone());
        Ok(Box::new(TcpProxyChannel { stream, eof: false }))
    }

    fn disconnect(&self) {}

    fn keepalive(&self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn test_forwarding_transport(
    routes: Vec<(ConnectionEndpoint, SocketAddr)>,
) -> (SshTransport, Arc<TestForwardingBackend>) {
    let backend = Arc::new(TestForwardingBackend {
        routes,
        forwarded: Mutex::new(Vec::new()),
    });
    (SshTransport::from_backend(backend.clone()), backend)
}

fn spawn_keepalive_task(
    session: std::sync::Weak<SessionOwner>,
    keepalive_interval: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut wait = keepalive_interval;
        loop {
            tokio::time::sleep(wait).await;
            let permit = match blocking_ssh_limit().try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) => {
                    wait = SSH_KEEPALIVE_RETRY_WAIT;
                    continue;
                }
            };
            let worker_session = session.clone();
            let result = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let owner = worker_session.upgrade()?;
                let backend = owner.backend.clone();
                drop(owner);
                Some(backend.keepalive())
            })
            .await;

            match result {
                Ok(Some(Ok(()))) => wait = keepalive_interval,
                Ok(Some(Err(error))) if error.kind() == io::ErrorKind::WouldBlock => {
                    wait = SSH_KEEPALIVE_RETRY_WAIT;
                }
                Ok(Some(Err(_))) | Err(_) => {
                    if let Some(owner) = session.upgrade() {
                        owner.healthy.store(false, Ordering::SeqCst);
                        let backend = owner.backend.clone();
                        drop(owner);
                        // Shutdown can contend on libssh2's session lock too. Do
                        // not retain a public owner or block the async runtime.
                        let _ = tokio::task::spawn_blocking(move || backend.disconnect()).await;
                    }
                    break;
                }
                Ok(None) => break,
            }
        }
    })
}

fn spawn_accept_task(
    listener: tokio::net::TcpListener,
    session: std::sync::Weak<SessionOwner>,
    proxy_limit: Arc<tokio::sync::Semaphore>,
    target: ConnectionEndpoint,
    state: Arc<ForwardState>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let (socket, _) = match listener.accept().await {
                Ok(value) => value,
                Err(_) => break,
            };
            let socket = match socket.into_std() {
                Ok(socket) => socket,
                Err(_) => continue,
            };
            let permit = match proxy_limit.clone().try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) => {
                    let _ = socket.shutdown(Shutdown::Both);
                    continue;
                }
            };
            let blocking_permit = match blocking_ssh_limit().try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) => {
                    let _ = socket.shutdown(Shutdown::Both);
                    continue;
                }
            };
            let id = match state.register(&socket) {
                Ok(id) => id,
                Err(_) => break,
            };
            let Some(session_owner) = session.upgrade() else {
                state.remove(id);
                let _ = socket.shutdown(Shutdown::Both);
                break;
            };
            let worker_backend = session_owner.backend.clone();
            drop(session_owner);
            let worker_target = target.clone();
            let worker_state = state.clone();
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let _blocking_permit = blocking_permit;
                if let Ok(channel) =
                    worker_backend.open_channel(&worker_target, &worker_state.cancelled)
                {
                    proxy_connection(socket, channel, &worker_state.cancelled);
                }
                worker_state.remove(id);
            });
        }
    })
}

fn proxy_connection(
    mut local: TcpStream,
    mut remote: Box<dyn ProxyChannel>,
    cancelled: &AtomicBool,
) {
    if local.set_nonblocking(true).is_err() {
        return;
    }
    let mut to_remote = [0_u8; 16 * 1024];
    let mut to_remote_range = 0..0;
    let mut to_local = [0_u8; 16 * 1024];
    let mut to_local_range = 0..0;
    let mut local_eof = false;
    let mut local_eof_sent = false;
    let mut remote_eof = false;

    while !cancelled.load(Ordering::SeqCst) {
        let mut progress = false;

        if to_remote_range.is_empty() && !local_eof {
            match local.read(&mut to_remote) {
                Ok(0) => local_eof = true,
                Ok(size) => {
                    to_remote_range = 0..size;
                    progress = true;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => break,
            }
        }
        if !to_remote_range.is_empty() {
            match remote.write(&to_remote[to_remote_range.clone()]) {
                Ok(0) => {}
                Ok(size) => {
                    to_remote_range.start += size;
                    progress = true;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => break,
            }
        }
        if local_eof && to_remote_range.is_empty() && !local_eof_sent {
            match remote.send_eof() {
                Ok(()) => {
                    local_eof_sent = true;
                    progress = true;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => break,
            }
        }

        if to_local_range.is_empty() && !remote_eof {
            match remote.read(&mut to_local) {
                Ok(0) if remote.eof() => remote_eof = true,
                Ok(0) => {}
                Ok(size) => {
                    to_local_range = 0..size;
                    progress = true;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => break,
            }
        }
        if !to_local_range.is_empty() {
            match local.write(&to_local[to_local_range.clone()]) {
                Ok(0) => break,
                Ok(size) => {
                    to_local_range.start += size;
                    progress = true;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => break,
            }
        }

        if remote_eof && to_local_range.is_empty() {
            let _ = local.shutdown(Shutdown::Write);
            if local_eof {
                break;
            }
        }
        if !progress {
            std::thread::sleep(PROXY_IDLE_WAIT);
        }
    }

    let _ = local.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::pending,
        net::SocketAddr,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::AsyncReadExt;

    fn ssh_config(auth_method: SshAuthMethod) -> SshConfig {
        serde_json::from_value(serde_json::json!({
            "host": "jump.example",
            "port": 22,
            "username": "operator",
            "auth_method": auth_method,
        }))
        .unwrap()
    }

    fn absolute_test_path(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(name);
        assert!(path.is_absolute());
        path
    }

    fn unused_host_key_store() -> Arc<SshHostKeyStore> {
        Arc::new(SshHostKeyStore::new(std::env::temp_dir().join(format!(
            "redix-unused-host-keys-{}",
            uuid::Uuid::new_v4()
        ))))
    }

    fn endpoint(host: &str, port: u16) -> ConnectionEndpoint {
        ConnectionEndpoint {
            host: host.into(),
            port,
        }
    }

    #[tokio::test]
    async fn dns_timeout_does_not_occupy_custom_blocking_permit() {
        let limit = Arc::new(tokio::sync::Semaphore::new(1));
        let (started, ready) = tokio::sync::oneshot::channel();
        let task_limit = limit.clone();
        let task = tokio::spawn(async move {
            connect_with_resolver(
                ssh_config(SshAuthMethod::Agent),
                ConnectionSecrets::default(),
                unused_host_key_store(),
                task_limit,
                Duration::from_millis(50),
                move |_, _| async move {
                    started.send(()).unwrap();
                    pending::<io::Result<Vec<SocketAddr>>>().await
                },
            )
            .await
        });

        ready.await.unwrap();
        let permit = limit
            .clone()
            .try_acquire_owned()
            .expect("DNS resolution must happen before acquiring a blocking permit");
        drop(permit);
        assert!(matches!(
            task.await.unwrap(),
            Err(AppError::SshTunnelFailed)
        ));
    }

    #[tokio::test]
    async fn blocking_permit_acquisition_is_timeout_bounded() {
        let limit = Arc::new(tokio::sync::Semaphore::new(1));
        let _held = limit.clone().acquire_owned().await.unwrap();
        let result = connect_with_resolver(
            ssh_config(SshAuthMethod::Agent),
            ConnectionSecrets::default(),
            unused_host_key_store(),
            limit,
            Duration::from_millis(20),
            |_, _| async { Ok(vec!["127.0.0.1:22".parse().unwrap()]) },
        )
        .await;
        assert!(matches!(result, Err(AppError::SshTunnelFailed)));
    }

    #[tokio::test]
    async fn silent_ssh_banner_is_bounded_by_the_blocking_connect_budget() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let _socket = socket;
            let _ = release_rx.await;
        });

        let started = Instant::now();
        let result = tokio::time::timeout(
            Duration::from_millis(500),
            connect_with_resolver(
                ssh_config(SshAuthMethod::Agent),
                ConnectionSecrets::default(),
                unused_host_key_store(),
                Arc::new(tokio::sync::Semaphore::new(1)),
                Duration::from_millis(75),
                move |_, _| async move { Ok(vec![address]) },
            ),
        )
        .await;
        let _ = release_tx.send(());
        server.await.unwrap();

        let result = result.expect("silent banner must not outlive the connect budget");
        assert!(matches!(result, Err(AppError::SshTunnelFailed)));
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[tokio::test]
    async fn cancelling_a_silent_handshake_closes_the_socket_and_releases_the_permit() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
        let (release_tx, mut release_rx) = tokio::sync::oneshot::channel();
        let mut server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            accepted_tx.send(()).unwrap();
            let mut byte = [0_u8; 1];
            loop {
                tokio::select! {
                    read = socket.read(&mut byte) => match read.unwrap() {
                        0 => break 0,
                        _ => continue,
                    },
                    _ = &mut release_rx => break 1,
                }
            }
        });
        let limit = Arc::new(tokio::sync::Semaphore::new(1));
        let task_limit = Arc::clone(&limit);
        let connect = tokio::spawn(async move {
            connect_with_resolver(
                ssh_config(SshAuthMethod::Agent),
                ConnectionSecrets::default(),
                unused_host_key_store(),
                task_limit,
                Duration::from_secs(2),
                move |_, _| async move { Ok(vec![address]) },
            )
            .await
        });
        accepted_rx.await.unwrap();
        connect.abort();
        let _ = connect.await;

        let server_read = match tokio::time::timeout(Duration::from_millis(500), &mut server).await
        {
            Ok(result) => result.unwrap(),
            Err(_) => {
                let _ = release_tx.send(());
                server.await.unwrap()
            }
        };
        let permit_released =
            tokio::time::timeout(Duration::from_millis(500), limit.clone().acquire_owned())
                .await
                .is_ok();

        assert_eq!(server_read, 0, "cancel must close the owned socket");
        assert!(permit_released, "cancel must release the blocking permit");
    }

    #[test]
    fn positive_submillisecond_protocol_budget_never_becomes_an_infinite_session_timeout() {
        assert_eq!(protocol_timeout_millis(Duration::from_nanos(1)), 1);
        assert_eq!(protocol_timeout_millis(Duration::from_millis(1)), 1);
        assert_eq!(
            protocol_timeout_millis(Duration::from_millis(1) + Duration::from_nanos(1)),
            2
        );
    }

    #[test]
    fn successful_pending_connection_is_disarmed_before_the_cancel_guard_drops() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        let pending = Arc::new(PendingConnection::default());
        let cancel_on_drop = CancelPendingConnection(Arc::clone(&pending));
        pending.register(&client).unwrap();

        pending.disarm();
        drop(cancel_on_drop);
        client.try_clone().unwrap().write_all(b"x").unwrap();

        let mut byte = [0_u8; 1];
        server.read_exact(&mut byte).unwrap();
        assert_eq!(byte, [b'x']);
    }

    #[test]
    fn authentication_uses_only_the_selected_secret_material() {
        let secrets = ConnectionSecrets {
            ssh_password: Some("password-secret".into()),
            ssh_private_key: Some("inline-private-key".into()),
            ssh_passphrase: Some("key-passphrase".into()),
            ssh_identity_file: Some(
                absolute_test_path("unused-identity")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..Default::default()
        };
        assert_eq!(
            select_auth(
                &ssh_config(SshAuthMethod::Agent),
                &ConnectionSecrets::default()
            ),
            Ok(AuthSelection::Agent)
        );
        assert_eq!(
            select_auth(&ssh_config(SshAuthMethod::Password), &secrets),
            Ok(AuthSelection::Password("password-secret"))
        );
        assert_eq!(
            select_auth(&ssh_config(SshAuthMethod::PrivateKey), &secrets),
            Ok(AuthSelection::PrivateKeyMemory {
                private_key: "inline-private-key",
                passphrase: Some("key-passphrase"),
            })
        );
    }

    #[test]
    fn agent_authentication_tries_the_second_identity_after_the_first_is_rejected() {
        let authenticated = std::cell::Cell::new(false);
        let attempts = Mutex::new(Vec::new());
        let identities = [0_u8, 1, 2];

        let result = authenticate_agent_identities(
            &identities,
            Instant::now() + Duration::from_secs(1),
            |identity| {
                attempts.lock().unwrap().push(*identity);
                if *identity == 1 {
                    authenticated.set(true);
                    Ok(())
                } else {
                    Err(AppError::SshTunnelFailed)
                }
            },
            || authenticated.get(),
        );

        assert_eq!(result, Ok(()));
        assert_eq!(*attempts.lock().unwrap(), vec![0, 1]);
    }

    #[test]
    fn agent_authentication_reports_a_fixed_error_when_all_identities_are_rejected() {
        let attempts = Mutex::new(Vec::new());
        let identities = [0_u8, 1, 2];

        let result = authenticate_agent_identities(
            &identities,
            Instant::now() + Duration::from_secs(1),
            |identity| {
                attempts.lock().unwrap().push(*identity);
                Err(AppError::SshTunnelFailed)
            },
            || false,
        );

        assert_eq!(result, Err(AppError::SshTunnelFailed));
        assert_eq!(*attempts.lock().unwrap(), identities);
    }

    #[test]
    fn agent_authentication_never_attempts_more_than_thirty_two_identities() {
        let attempts = Mutex::new(Vec::new());
        let identities = (0_u8..40).collect::<Vec<_>>();

        let result = authenticate_agent_identities(
            &identities,
            Instant::now() + Duration::from_secs(1),
            |identity| {
                attempts.lock().unwrap().push(*identity);
                Err(AppError::SshTunnelFailed)
            },
            || false,
        );

        assert_eq!(result, Err(AppError::SshTunnelFailed));
        assert_eq!(attempts.lock().unwrap().len(), MAX_AGENT_IDENTITIES);
        assert_eq!(attempts.lock().unwrap().last(), Some(&31));
    }

    #[test]
    fn agent_identity_attempts_stop_when_the_shared_deadline_is_exhausted() {
        let attempts = Mutex::new(Vec::new());
        let identities = [0_u8, 1, 2];

        let result = authenticate_agent_identities(
            &identities,
            Instant::now() + Duration::from_millis(5),
            |identity| {
                attempts.lock().unwrap().push(*identity);
                std::thread::sleep(Duration::from_millis(20));
                Err(AppError::SshTunnelFailed)
            },
            || false,
        );

        assert_eq!(result, Err(AppError::SshTunnelFailed));
        assert_eq!(*attempts.lock().unwrap(), vec![0]);
    }

    #[test]
    fn private_key_file_is_used_only_when_inline_key_is_absent() {
        let identity = absolute_test_path("redix-identity");
        let secrets = ConnectionSecrets {
            ssh_identity_file: Some(identity.to_string_lossy().into_owned()),
            ssh_passphrase: Some("key-passphrase".into()),
            ..Default::default()
        };
        assert_eq!(
            select_auth(&ssh_config(SshAuthMethod::PrivateKey), &secrets),
            Ok(AuthSelection::PrivateKeyFile {
                identity_file: identity.as_path(),
                passphrase: Some("key-passphrase"),
            })
        );
    }

    #[test]
    fn explicit_agent_auth_ignores_leftover_identity_material() {
        let mut config = ssh_config(SshAuthMethod::Agent);
        config.has_identity_file = true;
        let secrets = ConnectionSecrets {
            ssh_identity_file: Some(
                absolute_test_path("migrated-identity")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ssh_passphrase: Some("key-passphrase".into()),
            ..Default::default()
        };
        assert_eq!(select_auth(&config, &secrets), Ok(AuthSelection::Agent));
    }

    #[test]
    fn missing_selected_auth_secret_fails_closed() {
        assert_eq!(
            select_auth(
                &ssh_config(SshAuthMethod::Password),
                &ConnectionSecrets::default()
            ),
            Err(AppError::SshTunnelFailed)
        );
        assert_eq!(
            select_auth(
                &ssh_config(SshAuthMethod::PrivateKey),
                &ConnectionSecrets::default()
            ),
            Err(AppError::SshTunnelFailed)
        );
    }

    #[test]
    fn private_key_secret_path_takes_precedence_over_legacy_profile_path() {
        let identity = absolute_test_path("secret-identity");
        let mut config = ssh_config(SshAuthMethod::PrivateKey);
        config.legacy_identity_file = Some(
            absolute_test_path("legacy-identity")
                .to_string_lossy()
                .into_owned(),
        );
        let secrets = ConnectionSecrets {
            ssh_identity_file: Some(identity.to_string_lossy().into_owned()),
            ..Default::default()
        };
        assert_eq!(
            select_auth(&config, &secrets),
            Ok(AuthSelection::PrivateKeyFile {
                identity_file: identity.as_path(),
                passphrase: None,
            })
        );
    }

    #[test]
    fn relative_or_control_character_identity_paths_fail_closed() {
        let invalid_absolute = format!("{}\nother", absolute_test_path("invalid-key").display());
        for path in ["relative/key".to_owned(), invalid_absolute] {
            let secrets = ConnectionSecrets {
                ssh_identity_file: Some(path),
                ..Default::default()
            };
            assert_eq!(
                select_auth(&ssh_config(SshAuthMethod::PrivateKey), &secrets),
                Err(AppError::SshTunnelFailed)
            );
        }
    }

    #[tokio::test]
    async fn invalid_or_overlong_forward_targets_are_rejected_before_registration() {
        let (transport, backend) = test_backend_transport();
        let overlong = "a".repeat(257);
        for host in [
            " bad",
            "bad host",
            "-leading",
            "bad\nline",
            overlong.as_str(),
        ] {
            assert!(matches!(
                transport.forward(&endpoint(host, 6379)).await,
                Err(AppError::SshTunnelFailed)
            ));
        }
        assert!(matches!(
            transport.forward(&endpoint("redis.internal", 0)).await,
            Err(AppError::SshTunnelFailed)
        ));
        assert!(backend.forwarded_targets().is_empty());
    }

    #[tokio::test]
    async fn one_authenticated_session_forwards_sentinel_seed_and_primary() {
        let (transport, backend) = test_backend_transport();
        let seed = transport
            .forward(&endpoint("sentinel.internal", 26379))
            .await
            .unwrap();
        let primary = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();
        let seed_endpoint = seed.local_endpoint();
        let primary_endpoint = primary.local_endpoint();
        let seed_socket =
            tokio::net::TcpStream::connect((seed_endpoint.host.as_str(), seed_endpoint.port))
                .await
                .unwrap();
        let primary_socket =
            tokio::net::TcpStream::connect((primary_endpoint.host.as_str(), primary_endpoint.port))
                .await
                .unwrap();
        backend.wait_for_active_proxy_count(2).await;
        assert_ne!(seed.local_endpoint(), primary.local_endpoint());
        assert_eq!(backend.authenticated_session_count(), 1);
        let forwarded_targets = backend.forwarded_targets();
        assert_eq!(forwarded_targets.len(), 2);
        assert!(forwarded_targets.contains(&endpoint("sentinel.internal", 26379)));
        assert!(forwarded_targets.contains(&endpoint("redis.internal", 6379)));
        drop(seed_socket);
        drop(primary_socket);
    }

    #[tokio::test]
    async fn idle_forwards_do_not_consume_proxy_worker_capacity() {
        let (transport, backend) = test_backend_transport();
        let mut forwards = Vec::new();
        for index in 0..=MAX_PROXY_WORKERS {
            forwards.push(
                transport
                    .forward(&endpoint(&format!("redis-{index}.internal"), 6379))
                    .await
                    .unwrap(),
            );
        }
        tokio::task::yield_now().await;
        let local_endpoint = forwards.last().unwrap().local_endpoint();
        let socket =
            tokio::net::TcpStream::connect((local_endpoint.host.as_str(), local_endpoint.port))
                .await
                .unwrap();
        backend.wait_for_active_proxy_count(1).await;
        assert_eq!(
            backend.forwarded_targets(),
            vec![endpoint("redis-32.internal", 6379)]
        );
        drop(socket);
    }

    #[tokio::test]
    async fn idle_session_sends_keepalive_without_any_forward() {
        let backend = Arc::new(TestBackend::new());
        authenticate_test_backend(&backend);
        let _transport = SshTransport::from_backend_with_keepalive(
            backend.clone(),
            MAX_PROXY_WORKERS,
            Duration::from_millis(5),
        );

        backend.wait_for_keepalive_count(1).await;
    }

    #[tokio::test]
    async fn would_block_keepalive_is_retried_without_marking_the_forward_unhealthy() {
        let backend = Arc::new(TestBackend::new());
        backend.keepalive_would_block.store(2, Ordering::SeqCst);
        authenticate_test_backend(&backend);
        let transport = SshTransport::from_backend_with_keepalive(
            backend.clone(),
            MAX_PROXY_WORKERS,
            Duration::from_millis(5),
        );
        let forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();

        backend.wait_for_keepalive_count(3).await;

        assert!(forward.is_healthy());
    }

    #[tokio::test]
    async fn failed_keepalive_marks_transport_and_forward_unhealthy() {
        let backend = Arc::new(TestBackend::new());
        backend.keepalive_fails.store(true, Ordering::SeqCst);
        authenticate_test_backend(&backend);
        let transport = SshTransport::from_backend_with_keepalive(
            backend.clone(),
            MAX_PROXY_WORKERS,
            Duration::from_millis(5),
        );
        let forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();

        backend.wait_for_keepalive_count(1).await;
        backend.wait_for_unhealthy(&forward).await;

        assert!(!forward.is_healthy());
        tokio::time::timeout(Duration::from_secs(1), async {
            while !backend.disconnected.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("failed keepalive must close the old SSH socket");
    }

    #[tokio::test]
    async fn dropping_the_final_session_owner_stops_keepalive() {
        let backend = Arc::new(TestBackend::new());
        authenticate_test_backend(&backend);
        let transport = SshTransport::from_backend_with_keepalive(
            backend.clone(),
            MAX_PROXY_WORKERS,
            Duration::from_millis(5),
        );
        backend.wait_for_keepalive_count(1).await;

        drop(transport);
        assert!(backend.disconnected.load(Ordering::SeqCst));
        tokio::time::sleep(Duration::from_millis(10)).await;
        let calls_after_drop = backend.keepalive_calls.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(25)).await;

        assert_eq!(
            backend.keepalive_calls.load(Ordering::SeqCst),
            calls_after_drop
        );
    }

    #[tokio::test]
    async fn final_public_owner_disconnects_while_keepalive_worker_is_blocked() {
        let backend = Arc::new(TestBackend::new());
        backend.block_keepalive.store(true, Ordering::SeqCst);
        authenticate_test_backend(&backend);
        let transport = SshTransport::from_backend_with_keepalive(
            backend.clone(),
            MAX_PROXY_WORKERS,
            Duration::from_millis(5),
        );
        backend.wait_for_keepalive_count(1).await;

        drop(transport);

        assert!(backend.disconnected.load(Ordering::SeqCst));
        backend.block_keepalive.store(false, Ordering::SeqCst);
    }

    #[tokio::test]
    async fn periodic_keepalive_does_not_consume_proxy_capacity() {
        let backend = Arc::new(TestBackend::new());
        authenticate_test_backend(&backend);
        let transport =
            SshTransport::from_backend_with_keepalive(backend.clone(), 1, Duration::from_millis(5));
        backend.wait_for_keepalive_count(1).await;
        let forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();
        let endpoint = forward.local_endpoint();

        let socket = tokio::net::TcpStream::connect((endpoint.host.as_str(), endpoint.port))
            .await
            .unwrap();

        backend.wait_for_active_proxy_count(1).await;
        drop(socket);
    }

    #[tokio::test]
    async fn saturated_proxy_capacity_closes_newly_accepted_socket() {
        let backend = Arc::new(TestBackend::new());
        authenticate_test_backend(&backend);
        let transport = SshTransport::from_backend_with_proxy_limit(backend.clone(), 1);
        let forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();
        let endpoint = forward.local_endpoint();
        let first = tokio::net::TcpStream::connect((endpoint.host.as_str(), endpoint.port))
            .await
            .unwrap();
        backend.wait_for_active_proxy_count(1).await;
        let mut rejected = tokio::net::TcpStream::connect((endpoint.host.as_str(), endpoint.port))
            .await
            .unwrap();
        use tokio::io::AsyncReadExt;
        let mut byte = [0_u8; 1];
        let read = tokio::time::timeout(Duration::from_secs(1), rejected.read(&mut byte))
            .await
            .expect("saturated accepted socket must be closed promptly")
            .unwrap();
        assert_eq!(read, 0);
        assert_eq!(backend.active_proxies.load(Ordering::SeqCst), 1);
        drop(first);
    }

    #[tokio::test]
    async fn dropping_forward_closes_the_app_owned_listener() {
        let (transport, _) = test_backend_transport();
        let forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();
        let endpoint = forward.local_endpoint();
        assert_eq!(
            tokio::net::TcpListener::bind((endpoint.host.as_str(), endpoint.port))
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::AddrInUse,
        );
        drop(forward);
        // Windows 连接已关闭的端口可能等待数秒；重绑直接验证监听器已释放。
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                match tokio::net::TcpListener::bind((endpoint.host.as_str(), endpoint.port)).await {
                    Ok(listener) => break listener,
                    Err(error) if error.kind() == io::ErrorKind::AddrInUse => {}
                    Err(error) => panic!("failed to rebind SSH forward listener: {error}"),
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("dropping a forward must close its listener");
    }

    #[tokio::test]
    async fn dropping_forward_closes_active_local_proxy_socket() {
        let (transport, backend) = test_backend_transport();
        let forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();
        let endpoint = forward.local_endpoint();
        let mut socket = tokio::net::TcpStream::connect((endpoint.host.as_str(), endpoint.port))
            .await
            .unwrap();
        backend.wait_for_active_proxy().await;
        drop(forward);
        backend.wait_for_channel_drop().await;
        assert!(!backend.disconnected.load(Ordering::SeqCst));

        use tokio::io::AsyncReadExt;
        let mut byte = [0_u8; 1];
        let result = tokio::time::timeout(Duration::from_secs(1), socket.read(&mut byte))
            .await
            .expect("dropping a forward must promptly close active local sockets")
            .unwrap();
        assert_eq!(result, 0);
    }

    #[tokio::test]
    async fn session_disconnects_only_after_transport_and_forwards_are_released() {
        let (transport, backend) = test_backend_transport();
        let forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();
        drop(transport);
        assert!(!backend.disconnected.load(Ordering::SeqCst));
        drop(forward);
        assert!(backend.disconnected.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn final_public_owner_disconnects_while_open_channel_worker_is_blocked() {
        let backend = Arc::new(TestBackend::new_blocked());
        authenticate_test_backend(&backend);
        let transport = SshTransport::from_backend(backend.clone());
        let forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();
        let endpoint = forward.local_endpoint();
        let mut socket = tokio::net::TcpStream::connect((endpoint.host.as_str(), endpoint.port))
            .await
            .unwrap();
        backend.wait_for_open_started().await;

        drop(transport);
        assert!(!backend.disconnected.load(Ordering::SeqCst));
        drop(forward);
        assert!(backend.disconnected.load(Ordering::SeqCst));
        backend.wait_for_open_cancelled().await;

        use tokio::io::AsyncReadExt;
        let mut byte = [0_u8; 1];
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), socket.read(&mut byte))
                .await
                .unwrap()
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn backend_transport_without_connection_material_cannot_reconnect() {
        let (transport, _) = test_backend_transport();

        assert!(matches!(
            transport.reconnect().await,
            Err(AppError::SshTunnelFailed)
        ));
    }

    #[tokio::test]
    #[ignore = "需要外部隔离真实 sshd 和私钥文件 fixture"]
    async fn real_sshd_reconnect_revalidates_the_app_host_key() {
        let required = |name: &str| std::env::var(name).expect(name);
        let mut config = ssh_config(SshAuthMethod::PrivateKey);
        config.host = required("REDIX_TEST_SSH_HOST");
        config.port = required("REDIX_TEST_SSH_PORT").parse().unwrap();
        config.username = required("REDIX_TEST_SSH_USERNAME");
        let secrets = ConnectionSecrets {
            ssh_identity_file: Some(required("REDIX_TEST_SSH_IDENTITY_FILE")),
            ..ConnectionSecrets::default()
        };
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("known_hosts");
        let store = Arc::new(SshHostKeyStore::new(path.clone()));
        let result = SshTransport::connect(&config, &secrets, store.clone()).await;
        let Err(AppError::SshHostKeyUnknown(id)) = result else {
            panic!("an empty application store must require confirmation");
        };
        store.trust(id).unwrap();
        let transport = SshTransport::connect(&config, &secrets, store)
            .await
            .unwrap();
        transport.reconnect().await.unwrap();

        let wrong_path = directory.path().join("replacement_known_hosts");
        let wrong_store = SshHostKeyStore::new(wrong_path.clone());
        let mut key = Vec::new();
        key.extend_from_slice(&11_u32.to_be_bytes());
        key.extend_from_slice(b"ssh-ed25519");
        key.extend_from_slice(&32_u32.to_be_bytes());
        key.extend_from_slice(&[7_u8; 32]);
        let Err(AppError::SshHostKeyUnknown(id)) =
            wrong_store.verify(&config.host, config.port, &key, ssh2::HostKeyType::Ed25519)
        else {
            panic!("expected a replacement test key challenge");
        };
        wrong_store.trust(id).unwrap();
        std::fs::copy(wrong_path, path).unwrap();
        assert!(matches!(
            transport.reconnect().await,
            Err(AppError::SshHostKeyChanged)
        ));
    }

    #[test]
    fn reconnect_material_retains_only_ssh_credentials() {
        let secrets = ConnectionSecrets {
            sentinel_password: Some("sentinel".into()),
            password: Some("redis".into()),
            ca_certificate: Some("ca".into()),
            client_certificate: Some("certificate".into()),
            client_key: Some("key".into()),
            ssh_password: Some("ssh-password".into()),
            ssh_private_key: Some("ssh-private-key".into()),
            ssh_passphrase: Some("ssh-passphrase".into()),
            ssh_identity_file: Some("/ssh/identity".into()),
            ssh_known_hosts_file: Some("/ssh/known-hosts".into()),
        };

        assert_eq!(
            ssh_connection_secrets(&secrets),
            ConnectionSecrets {
                ssh_password: Some("ssh-password".into()),
                ssh_private_key: Some("ssh-private-key".into()),
                ssh_passphrase: Some("ssh-passphrase".into()),
                ssh_identity_file: Some("/ssh/identity".into()),
                ..ConnectionSecrets::default()
            }
        );
    }

    struct TestBackend {
        authenticated: AtomicUsize,
        active_proxies: AtomicUsize,
        forwarded: Mutex<Vec<ConnectionEndpoint>>,
        disconnected: AtomicBool,
        block_open: AtomicBool,
        open_started: AtomicBool,
        open_cancelled: AtomicBool,
        channel_drops: Arc<AtomicUsize>,
        keepalive_calls: AtomicUsize,
        keepalive_would_block: AtomicUsize,
        keepalive_fails: AtomicBool,
        block_keepalive: AtomicBool,
    }

    impl TestBackend {
        fn authenticated_session_count(&self) -> usize {
            self.authenticated.load(Ordering::SeqCst)
        }

        fn forwarded_targets(&self) -> Vec<ConnectionEndpoint> {
            self.forwarded.lock().unwrap().clone()
        }

        fn new() -> Self {
            Self {
                authenticated: AtomicUsize::new(0),
                active_proxies: AtomicUsize::new(0),
                forwarded: Mutex::new(Vec::new()),
                disconnected: AtomicBool::new(false),
                block_open: AtomicBool::new(false),
                open_started: AtomicBool::new(false),
                open_cancelled: AtomicBool::new(false),
                channel_drops: Arc::new(AtomicUsize::new(0)),
                keepalive_calls: AtomicUsize::new(0),
                keepalive_would_block: AtomicUsize::new(0),
                keepalive_fails: AtomicBool::new(false),
                block_keepalive: AtomicBool::new(false),
            }
        }

        fn new_blocked() -> Self {
            let backend = Self::new();
            backend.block_open.store(true, Ordering::SeqCst);
            backend
        }

        async fn wait_for_active_proxy_count(&self, count: usize) {
            tokio::time::timeout(Duration::from_secs(1), async {
                while self.active_proxies.load(Ordering::SeqCst) < count {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("test backend proxy worker did not start");
        }

        async fn wait_for_active_proxy(&self) {
            self.wait_for_active_proxy_count(1).await;
        }

        async fn wait_for_open_started(&self) {
            tokio::time::timeout(Duration::from_secs(1), async {
                while !self.open_started.load(Ordering::SeqCst) {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("blocked open_channel did not start");
        }

        async fn wait_for_open_cancelled(&self) {
            tokio::time::timeout(Duration::from_secs(1), async {
                while !self.open_cancelled.load(Ordering::SeqCst) {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("blocked open_channel did not observe cancellation");
        }

        async fn wait_for_channel_drop(&self) {
            tokio::time::timeout(Duration::from_secs(1), async {
                while self.channel_drops.load(Ordering::SeqCst) == 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("active proxy channel was not dropped after cancellation");
        }

        async fn wait_for_keepalive_count(&self, count: usize) {
            tokio::time::timeout(Duration::from_secs(1), async {
                while self.keepalive_calls.load(Ordering::SeqCst) < count {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("SSH keepalive was not sent");
        }

        async fn wait_for_unhealthy(&self, forward: &SshForward) {
            tokio::time::timeout(Duration::from_secs(1), async {
                while forward.is_healthy() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("failed SSH keepalive did not mark the transport unhealthy");
        }
    }

    impl SessionBackend for TestBackend {
        fn authenticate(
            &self,
            _config: &SshConfig,
            _secrets: &ConnectionSecrets,
            _deadline: Instant,
        ) -> Result<(), AppError> {
            self.authenticated.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn open_channel(
            &self,
            target: &ConnectionEndpoint,
            cancelled: &AtomicBool,
        ) -> Result<Box<dyn ProxyChannel>, AppError> {
            self.open_started.store(true, Ordering::SeqCst);
            while self.block_open.load(Ordering::SeqCst) {
                if cancelled.load(Ordering::SeqCst) {
                    self.open_cancelled.store(true, Ordering::SeqCst);
                    return Err(AppError::SshTunnelFailed);
                }
                std::thread::sleep(PROXY_IDLE_WAIT);
            }
            self.forwarded.lock().unwrap().push(target.clone());
            self.active_proxies.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(TestChannel {
                drops: self.channel_drops.clone(),
            }))
        }

        fn disconnect(&self) {
            self.disconnected.store(true, Ordering::SeqCst);
        }

        fn keepalive(&self) -> io::Result<()> {
            self.keepalive_calls.fetch_add(1, Ordering::SeqCst);
            while self.block_keepalive.load(Ordering::SeqCst) {
                std::thread::sleep(PROXY_IDLE_WAIT);
            }
            let remaining = self.keepalive_would_block.load(Ordering::SeqCst);
            if remaining > 0 {
                self.keepalive_would_block.fetch_sub(1, Ordering::SeqCst);
                return Err(io::ErrorKind::WouldBlock.into());
            }
            if self.keepalive_fails.load(Ordering::SeqCst) {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            Ok(())
        }
    }

    struct TestChannel {
        drops: Arc<AtomicUsize>,
    }

    impl Drop for TestChannel {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl Read for TestChannel {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }

    impl Write for TestChannel {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl ProxyChannel for TestChannel {
        fn eof(&self) -> bool {
            false
        }

        fn send_eof(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn test_backend_transport() -> (SshTransport, Arc<TestBackend>) {
        let backend = Arc::new(TestBackend::new());
        authenticate_test_backend(&backend);
        let transport = SshTransport::from_backend(backend.clone());
        (transport, backend)
    }

    fn authenticate_test_backend(backend: &Arc<TestBackend>) {
        authenticate_backend(
            backend.as_ref(),
            &ssh_config(SshAuthMethod::Agent),
            &ConnectionSecrets::default(),
            Instant::now() + SSH_CONNECT_TIMEOUT,
        )
        .unwrap();
    }
}
