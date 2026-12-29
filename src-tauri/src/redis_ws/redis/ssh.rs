//! Redis SSH 隧道：基于共享 `ssh_transport`。一个认证后的 SSH 会话为哨兵、
//! 种子与主节点等多个目标各开一个本地转发，所有转发释放后会话随之断开。

use futures_util::future::BoxFuture;
use std::{
    future::Future,
    io,
    net::SocketAddr,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::redis_ws::{
    domain::{ConnectionEndpoint, SshAuthMethod, SshConfig},
    error::AppError,
    persistence::{ConnectionSecrets, HostKeySource, SshHostKeyStore},
};
use crate::shared::ssh_transport::{
    ChannelOpener, ConnectOptions, Handshake, LocalForward, ProxyStream, SshClient, SshCredential,
    SshError, SshHost,
};

const SSH_CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const SSH_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const SSH_KEEPALIVE_MAX: usize = 3;
const MAX_PROXY_CONNECTIONS: usize = 32;
const MAX_ADDRESSES: usize = 8;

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

fn credentials_for(
    config: &SshConfig,
    secrets: &ConnectionSecrets,
) -> Result<Vec<SshCredential>, AppError> {
    let credential = match select_auth(config, secrets)? {
        AuthSelection::Agent => SshCredential::Agent,
        AuthSelection::Password(password) => SshCredential::Password(password.to_owned()),
        AuthSelection::PrivateKeyMemory {
            private_key,
            passphrase,
        } => SshCredential::private_key_from_text(private_key, passphrase)
            .map_err(|_| AppError::SshTunnelFailed)?,
        AuthSelection::PrivateKeyFile {
            identity_file,
            passphrase,
        } => SshCredential::private_key_from_file(identity_file, passphrase)
            .map_err(|_| AppError::SshTunnelFailed)?,
    };
    Ok(vec![credential])
}

/// 转发所依赖的会话：真实 SSH 会话，或测试中的直连后端。
trait SessionHandle: ChannelOpener {
    fn is_healthy(&self) -> bool;
}

impl SessionHandle for SshClient {
    fn is_healthy(&self) -> bool {
        // keepalive 连续无应答时 russh 会结束会话。
        !self.is_closed()
    }
}

/// 把会话借给本地转发打开通道；转发持有它即保持会话存活。
struct SessionOpener(Arc<dyn SessionHandle>);

impl ChannelOpener for SessionOpener {
    fn open<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Box<dyn ProxyStream>, SshError>> {
        self.0.open(host, port)
    }
}

/// 隧道的目标主机与凭据来源；重连沿用建立隧道时的全部凭据。
#[derive(Clone)]
pub(super) enum SshTarget {
    /// 手动填写的配置：每次建连时读取私钥文件。
    Manual {
        config: SshConfig,
        secrets: ConnectionSecrets,
    },
    /// 终端工作台的主机：凭据已解析。
    Terminal(SshHost),
}

impl SshTarget {
    pub fn manual(config: &SshConfig, secrets: &ConnectionSecrets) -> Result<Self, AppError> {
        // 绑定终端主机的配置只含展示信息，不能当作手动配置连接。
        if config.terminal_ssh_connection_id.is_some() || config.validate().is_err() {
            return Err(AppError::SshTunnelFailed);
        }
        Ok(Self::Manual {
            config: config.clone(),
            secrets: ssh_connection_secrets(secrets),
        })
    }

    fn host_key_source(&self) -> HostKeySource {
        match self {
            Self::Manual { .. } => HostKeySource::Manual,
            Self::Terminal(_) => HostKeySource::Terminal,
        }
    }

    fn address(&self) -> (&str, u16) {
        match self {
            Self::Manual { config, .. } => (&config.host, config.port),
            Self::Terminal(host) => (&host.host, host.port),
        }
    }

    fn username(&self) -> &str {
        match self {
            Self::Manual { config, .. } => &config.username,
            Self::Terminal(host) => &host.username,
        }
    }

    fn credentials(&self) -> Result<Vec<SshCredential>, AppError> {
        match self {
            Self::Manual { config, secrets } => credentials_for(config, secrets),
            Self::Terminal(host) => Ok(host.credentials.clone()),
        }
    }
}

struct SshReconnectMaterial {
    target: SshTarget,
    host_keys: Arc<SshHostKeyStore>,
}

#[derive(Clone)]
pub(super) struct SshTransport {
    session: Arc<dyn SessionHandle>,
    reconnect: Option<Arc<SshReconnectMaterial>>,
}

impl SshTransport {
    pub async fn connect(
        target: SshTarget,
        host_keys: Arc<SshHostKeyStore>,
    ) -> Result<Self, AppError> {
        connect_with_resolver(
            target,
            host_keys,
            SSH_CONNECT_TIMEOUT,
            |host, port| async move {
                tokio::net::lookup_host((host.as_str(), port))
                    .await
                    .map(|addresses| addresses.take(MAX_ADDRESSES).collect())
            },
        )
        .await
    }

    pub(super) async fn reconnect(&self) -> Result<Self, AppError> {
        let material = self.reconnect.as_ref().ok_or(AppError::SshTunnelFailed)?;
        Self::connect(material.target.clone(), material.host_keys.clone()).await
    }

    pub async fn forward(&self, target: &ConnectionEndpoint) -> Result<Arc<SshForward>, AppError> {
        if !valid_forward_target(target) {
            return Err(AppError::SshTunnelFailed);
        }
        let forward = LocalForward::bind(
            Arc::new(SessionOpener(self.session.clone())),
            target.host.clone(),
            target.port,
            MAX_PROXY_CONNECTIONS,
        )
        .await
        .map_err(|_| AppError::SshTunnelFailed)?;
        Ok(Arc::new(SshForward {
            endpoint: ConnectionEndpoint {
                host: "127.0.0.1".into(),
                port: forward.local_port(),
            },
            _forward: forward,
            session: self.session.clone(),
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

fn remaining_before(deadline: Instant) -> Result<Duration, AppError> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
        .ok_or(AppError::SshTunnelFailed)
}

async fn connect_with_resolver<R, F>(
    target: SshTarget,
    host_keys: Arc<SshHostKeyStore>,
    timeout: Duration,
    resolver: R,
) -> Result<SshTransport, AppError>
where
    R: FnOnce(String, u16) -> F,
    F: Future<Output = io::Result<Vec<SocketAddr>>>,
{
    let deadline = Instant::now() + timeout;
    let reconnect = Arc::new(SshReconnectMaterial {
        target: target.clone(),
        host_keys: host_keys.clone(),
    });
    let (host, port) = target.address();
    let (host, port) = (host.to_owned(), port);
    let addresses = tokio::time::timeout(timeout, resolver(host.clone(), port))
        .await
        .map_err(|_| AppError::SshTunnelFailed)?
        .map_err(|_| AppError::SshTunnelFailed)?
        .into_iter()
        .take(MAX_ADDRESSES)
        .collect::<Vec<_>>();
    if addresses.is_empty() {
        return Err(AppError::SshTunnelFailed);
    }

    let source = target.host_key_source();
    let store = host_keys.clone();
    let key_host = host.clone();
    let trusted_host_key_algorithms =
        run_host_key_store(move || store.trusted_algorithms(source, &key_host, port)).await?;
    let options = ConnectOptions {
        timeout: remaining_before(deadline)?,
        keepalive_interval: Some(SSH_KEEPALIVE_INTERVAL),
        keepalive_max: SSH_KEEPALIVE_MAX,
        trusted_host_key_algorithms,
    };
    let handshake = Handshake::connect_addresses(addresses, &options)
        .await
        .map_err(|_| AppError::SshTunnelFailed)?;

    // 未信任的主机在发送任何凭据前断开；未知主机返回确认挑战。
    let store = host_keys.clone();
    let key = handshake.server_key().clone();
    let verified = run_host_key_store(move || store.verify(source, &host, port, &key)).await;
    if let Err(error) = verified {
        handshake.close().await;
        return Err(error);
    }

    let username = target.username().to_owned();
    let credentials = match tokio::task::spawn_blocking(move || target.credentials()).await {
        Ok(Ok(credentials)) => credentials,
        Ok(Err(error)) => {
            handshake.close().await;
            return Err(error);
        }
        Err(_) => {
            handshake.close().await;
            return Err(AppError::SshTunnelFailed);
        }
    };
    let client = handshake
        .authenticate(&username, &credentials, remaining_before(deadline)?)
        .await
        .map_err(|_| AppError::SshTunnelFailed)?;
    Ok(SshTransport {
        session: Arc::new(client),
        reconnect: Some(reconnect),
    })
}

/// 主机密钥存储会读写文件，必须离开异步线程执行。
async fn run_host_key_store<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| AppError::SshHostKeyStoreFailed)?
}

pub(super) struct SshForward {
    endpoint: ConnectionEndpoint,
    _forward: LocalForward,
    session: Arc<dyn SessionHandle>,
}

impl SshForward {
    pub fn local_endpoint(&self) -> ConnectionEndpoint {
        self.endpoint.clone()
    }

    pub(super) fn is_healthy(&self) -> bool {
        self.session.is_healthy()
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

/// 测试后端：按路由表直连本地 TCP 服务代替 SSH 通道。
#[cfg(test)]
pub(super) struct TestForwardingBackend {
    routes: Vec<(ConnectionEndpoint, SocketAddr)>,
    forwarded: parking_lot::Mutex<Vec<ConnectionEndpoint>>,
    healthy: std::sync::atomic::AtomicBool,
    disconnected: std::sync::atomic::AtomicBool,
}

#[cfg(test)]
impl TestForwardingBackend {
    pub(super) fn forwarded_targets(&self) -> Vec<ConnectionEndpoint> {
        self.forwarded.lock().clone()
    }
}

/// 测试会话的生命周期等同真实会话：最后一个持有者释放时“断开”。
#[cfg(test)]
struct TestSession(Arc<TestForwardingBackend>);

#[cfg(test)]
impl Drop for TestSession {
    fn drop(&mut self) {
        self.0
            .disconnected
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
impl ChannelOpener for TestSession {
    fn open<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Box<dyn ProxyStream>, SshError>> {
        Box::pin(async move {
            let target = ConnectionEndpoint {
                host: host.to_owned(),
                port,
            };
            let address = self
                .0
                .routes
                .iter()
                .find_map(|(candidate, address)| (candidate == &target).then_some(*address))
                .ok_or_else(|| SshError::Channel("no route".into()))?;
            let stream = tokio::net::TcpStream::connect(address)
                .await
                .map_err(|error| SshError::Channel(error.to_string()))?;
            self.0.forwarded.lock().push(target);
            Ok(Box::new(stream) as Box<dyn ProxyStream>)
        })
    }
}

#[cfg(test)]
impl SessionHandle for TestSession {
    fn is_healthy(&self) -> bool {
        self.0.healthy.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(test)]
pub(super) fn test_forwarding_transport(
    routes: Vec<(ConnectionEndpoint, SocketAddr)>,
) -> (SshTransport, Arc<TestForwardingBackend>) {
    let backend = Arc::new(TestForwardingBackend {
        routes,
        forwarded: parking_lot::Mutex::new(Vec::new()),
        healthy: std::sync::atomic::AtomicBool::new(true),
        disconnected: std::sync::atomic::AtomicBool::new(false),
    });
    (
        SshTransport {
            session: Arc::new(TestSession(backend.clone())),
            reconnect: None,
        },
        backend,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::ssh_transport::known_hosts::{clear_host_keys, fixtures, fixtures::Verdict};
    use crate::shared::ssh_transport::test_server::{
        random_ecdsa_key, random_key, Require, TestServer,
    };
    use std::{future::pending, path::PathBuf, sync::atomic::Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn ssh_config(auth_method: SshAuthMethod) -> SshConfig {
        serde_json::from_value(serde_json::json!({
            "host": "jump.example",
            "port": 22,
            "username": "operator",
            "auth_method": auth_method,
        }))
        .unwrap()
    }

    fn manual_agent_target() -> SshTarget {
        SshTarget::manual(
            &ssh_config(SshAuthMethod::Agent),
            &ConnectionSecrets::default(),
        )
        .unwrap()
    }

    fn absolute_test_path(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(name);
        assert!(path.is_absolute());
        path
    }

    fn unused_host_key_store() -> Arc<SshHostKeyStore> {
        let name = format!("redix-unused-host-keys-{}", uuid::Uuid::new_v4());
        let path = std::env::temp_dir().join(name);
        Arc::new(SshHostKeyStore::new(
            path.with_extension("manual"),
            path.with_extension("terminal"),
        ))
    }

    fn endpoint(host: &str, port: u16) -> ConnectionEndpoint {
        ConnectionEndpoint {
            host: host.into(),
            port,
        }
    }

    async fn echo_server() -> (SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (mut reader, mut writer) = socket.split();
                    let _ = tokio::io::copy(&mut reader, &mut writer).await;
                });
            }
        });
        (address, task)
    }

    #[tokio::test]
    async fn dns_timeout_fails_closed() {
        let result = connect_with_resolver(
            manual_agent_target(),
            unused_host_key_store(),
            Duration::from_millis(50),
            |_, _| async { pending::<io::Result<Vec<SocketAddr>>>().await },
        )
        .await;
        assert!(matches!(result, Err(AppError::SshTunnelFailed)));
    }

    #[tokio::test]
    async fn silent_ssh_banner_is_bounded_by_the_connect_budget() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.unwrap();
            pending::<()>().await;
        });
        let started = Instant::now();
        let result = connect_with_resolver(
            manual_agent_target(),
            unused_host_key_store(),
            Duration::from_millis(100),
            move |_, _| async move { Ok(vec![address]) },
        )
        .await;
        assert!(matches!(result, Err(AppError::SshTunnelFailed)));
        assert!(started.elapsed() < Duration::from_secs(2));
        server.abort();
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

    /// 返回存储与终端 known_hosts 的路径。
    fn host_key_store(directory: &tempfile::TempDir) -> (Arc<SshHostKeyStore>, PathBuf) {
        let terminal = directory.path().join("known_hosts");
        let private = directory.path().join("redis_known_hosts");
        (
            Arc::new(SshHostKeyStore::new(private, terminal.clone())),
            terminal,
        )
    }

    async fn trust(store: &Arc<SshHostKeyStore>, id: uuid::Uuid) {
        let store = store.clone();
        run_host_key_store(move || store.trust(id)).await.unwrap();
    }

    async fn password_server(
        keys: Vec<russh::keys::PrivateKey>,
    ) -> (TestServer, SshTarget, SshTarget) {
        let server = TestServer::start_with_keys(Require::Password("secret".into()), keys).await;
        let terminal = SshTarget::Terminal(SshHost {
            host: "127.0.0.1".into(),
            port: server.port,
            username: "ops".into(),
            credentials: vec![SshCredential::Password("secret".into())],
        });
        let mut config = ssh_config(SshAuthMethod::Password);
        config.host = "127.0.0.1".into();
        config.port = server.port;
        let secrets = ConnectionSecrets {
            ssh_password: Some("secret".into()),
            ..Default::default()
        };
        let manual = SshTarget::manual(&config, &secrets).unwrap();
        (server, terminal, manual)
    }

    #[tokio::test]
    async fn shared_trust_cases_are_decided_before_credentials_are_sent() {
        let (server, target, _) = password_server(vec![random_key()]).await;
        let directory = tempfile::tempdir().unwrap();
        let (store, terminal) = host_key_store(&directory);
        for case in fixtures::cases(server.port, &server.host_key) {
            std::fs::write(&terminal, &case.contents).unwrap();
            let error = SshTransport::connect(target.clone(), store.clone())
                .await
                .err();
            let verdict = match error {
                None => Verdict::Trusted,
                Some(AppError::SshHostKeyUnknown(_)) => Verdict::Unknown,
                Some(AppError::SshHostKeyChanged) => Verdict::Changed,
                Some(AppError::SshHostKeyRevoked) => Verdict::Revoked,
                Some(AppError::SshKnownHostsMalformed(_)) => Verdict::Malformed,
                Some(error) => panic!("{}：{error}", case.name),
            };
            assert_eq!(verdict, case.expected, "{}", case.name);
            let sent = usize::from(verdict == Verdict::Trusted);
            assert_eq!(server.take_passwords().len(), sent, "{}", case.name);
        }
    }

    #[tokio::test]
    async fn clearing_the_terminal_record_blocks_the_next_connection() {
        let (server, target, _) = password_server(vec![random_key()]).await;
        let directory = tempfile::tempdir().unwrap();
        let (store, terminal) = host_key_store(&directory);
        let record = format!(
            "[127.0.0.1]:{} {}\n",
            server.port,
            server.host_key.to_openssh().unwrap()
        );
        std::fs::write(&terminal, &record).unwrap();
        let transport = SshTransport::connect(target, store).await.unwrap();
        assert_eq!(server.take_passwords().len(), 1);

        let (path, port) = (terminal.clone(), server.port);
        tokio::task::spawn_blocking(move || clear_host_keys(&path, "127.0.0.1", port))
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            transport.reconnect().await,
            Err(AppError::SshHostKeyUnknown(_))
        ));
        std::fs::write(&terminal, format!("{record}@revoked {record}")).unwrap();
        assert_eq!(
            transport.reconnect().await.err(),
            Some(AppError::SshHostKeyRevoked)
        );
        assert!(server.take_passwords().is_empty());
    }

    #[tokio::test]
    async fn hosts_with_several_keys_negotiate_the_recorded_one() {
        let ecdsa = random_ecdsa_key();
        let recorded = ecdsa.public_key().to_openssh().unwrap();
        let (server, terminal_target, manual_target) =
            password_server(vec![random_key(), ecdsa]).await;
        let directory = tempfile::tempdir().unwrap();
        let (store, terminal) = host_key_store(&directory);
        let record = format!("[127.0.0.1]:{} {recorded}\n", server.port);
        std::fs::write(&terminal, &record).unwrap();
        std::fs::write(directory.path().join("redis_known_hosts"), &record).unwrap();
        for target in [terminal_target, manual_target] {
            SshTransport::connect(target, store.clone()).await.unwrap();
        }
    }

    #[tokio::test]
    async fn confirming_a_manual_host_leaves_the_terminal_file_alone() {
        let (server, _, target) = password_server(vec![random_key()]).await;
        let directory = tempfile::tempdir().unwrap();
        let (store, terminal) = host_key_store(&directory);
        let Err(AppError::SshHostKeyUnknown(id)) =
            SshTransport::connect(target.clone(), store.clone()).await
        else {
            panic!("an unknown host must require confirmation");
        };
        assert!(server.take_passwords().is_empty());
        trust(&store, id).await;
        SshTransport::connect(target, store).await.unwrap();
        assert!(!terminal.exists());
    }

    #[tokio::test]
    async fn reconnect_repeats_two_step_authentication_with_all_terminal_credentials() {
        use crate::terminal::tunnel_host::fixtures;
        let case = &fixtures::cases()[4];
        let (server, host) = fixtures::start(case).await;
        let directory = tempfile::tempdir().unwrap();
        let (store, _) = host_key_store(&directory);
        let target = SshTarget::Terminal(host);
        let Err(AppError::SshHostKeyUnknown(id)) =
            SshTransport::connect(target.clone(), store.clone()).await
        else {
            panic!("an unknown host must require confirmation");
        };
        trust(&store, id).await;
        let transport = SshTransport::connect(target, store).await.unwrap();
        assert_eq!(server.take_passwords(), case.expected_passwords());
        transport.reconnect().await.unwrap();
        assert_eq!(server.take_passwords(), case.expected_passwords());
    }

    #[test]
    fn terminal_bound_config_is_never_used_as_a_manual_target() {
        let mut config = ssh_config(SshAuthMethod::Agent);
        config.terminal_ssh_connection_id = Some("term-1".into());
        assert!(matches!(
            SshTarget::manual(&config, &ConnectionSecrets::default()),
            Err(AppError::SshTunnelFailed)
        ));
    }

    #[test]
    fn inline_private_key_is_decoded_and_invalid_material_fails_closed() {
        let key = russh::keys::PrivateKey::random(
            &mut russh::keys::key::safe_rng(),
            russh::keys::Algorithm::Ed25519,
        )
        .unwrap()
        .to_openssh(russh::keys::ssh_key::LineEnding::LF)
        .unwrap();
        let secrets = ConnectionSecrets {
            ssh_private_key: Some(key.to_string()),
            ..Default::default()
        };
        assert!(matches!(
            credentials_for(&ssh_config(SshAuthMethod::PrivateKey), &secrets)
                .unwrap()
                .as_slice(),
            [SshCredential::PrivateKey(_)]
        ));
        let secrets = ConnectionSecrets {
            ssh_private_key: Some("not a key".into()),
            ..Default::default()
        };
        assert_eq!(
            credentials_for(&ssh_config(SshAuthMethod::PrivateKey), &secrets).err(),
            Some(AppError::SshTunnelFailed)
        );
    }

    #[tokio::test]
    async fn invalid_or_overlong_forward_targets_are_rejected_before_registration() {
        let (transport, backend) = test_forwarding_transport(Vec::new());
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
    async fn one_session_forwards_sentinel_seed_and_primary() {
        let (sentinel, sentinel_server) = echo_server().await;
        let (primary, primary_server) = echo_server().await;
        let (transport, backend) = test_forwarding_transport(vec![
            (endpoint("sentinel.internal", 26379), sentinel),
            (endpoint("redis.internal", 6379), primary),
        ]);
        let seed = transport
            .forward(&endpoint("sentinel.internal", 26379))
            .await
            .unwrap();
        let primary_forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();
        assert_ne!(seed.local_endpoint(), primary_forward.local_endpoint());
        for forward in [&seed, &primary_forward] {
            let local = forward.local_endpoint();
            let mut socket = tokio::net::TcpStream::connect((local.host.as_str(), local.port))
                .await
                .unwrap();
            socket.write_all(b"ping").await.unwrap();
            let mut reply = [0_u8; 4];
            socket.read_exact(&mut reply).await.unwrap();
            assert_eq!(&reply, b"ping");
        }
        let forwarded_targets = backend.forwarded_targets();
        assert_eq!(forwarded_targets.len(), 2);
        assert!(forwarded_targets.contains(&endpoint("sentinel.internal", 26379)));
        assert!(forwarded_targets.contains(&endpoint("redis.internal", 6379)));
        sentinel_server.abort();
        primary_server.abort();
    }

    #[tokio::test]
    async fn dropping_forward_closes_the_app_owned_listener() {
        let (transport, _) = test_forwarding_transport(Vec::new());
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
        let (target, server) = echo_server().await;
        let (transport, backend) =
            test_forwarding_transport(vec![(endpoint("redis.internal", 6379), target)]);
        let forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();
        let local = forward.local_endpoint();
        let mut socket = tokio::net::TcpStream::connect((local.host.as_str(), local.port))
            .await
            .unwrap();
        socket.write_all(b"x").await.unwrap();
        let mut byte = [0_u8; 1];
        socket.read_exact(&mut byte).await.unwrap();

        drop(forward);
        assert!(!backend.disconnected.load(Ordering::SeqCst));
        let result = tokio::time::timeout(Duration::from_secs(1), socket.read(&mut byte))
            .await
            .expect("dropping a forward must promptly close active local sockets");
        assert!(result.map(|size| size == 0).unwrap_or(true));
        server.abort();
    }

    #[tokio::test]
    async fn session_disconnects_only_after_transport_and_forwards_are_released() {
        let (transport, backend) = test_forwarding_transport(Vec::new());
        let forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();
        drop(transport);
        assert!(!backend.disconnected.load(Ordering::SeqCst));
        drop(forward);
        tokio::time::timeout(Duration::from_secs(1), async {
            while !backend.disconnected.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("releasing the final forward must close the session");
    }

    #[tokio::test]
    async fn closed_session_marks_forward_unhealthy() {
        let (transport, backend) = test_forwarding_transport(Vec::new());
        let forward = transport
            .forward(&endpoint("redis.internal", 6379))
            .await
            .unwrap();
        assert!(forward.is_healthy());
        backend.healthy.store(false, Ordering::SeqCst);
        assert!(!forward.is_healthy());
    }

    #[tokio::test]
    async fn backend_transport_without_connection_material_cannot_reconnect() {
        let (transport, _) = test_forwarding_transport(Vec::new());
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
        let target = SshTarget::manual(&config, &secrets).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("known_hosts");
        let unused = directory.path().join("terminal_known_hosts");
        let store = Arc::new(SshHostKeyStore::new(path.clone(), unused.clone()));
        let result = SshTransport::connect(target.clone(), store.clone()).await;
        let Err(AppError::SshHostKeyUnknown(id)) = result else {
            panic!("an empty application store must require confirmation");
        };
        store.trust(id).unwrap();
        let transport = SshTransport::connect(target, store).await.unwrap();
        transport.reconnect().await.unwrap();

        let wrong_path = directory.path().join("replacement_known_hosts");
        let wrong_store = SshHostKeyStore::new(wrong_path.clone(), unused);
        let key = random_key().public_key().clone();
        let Err(AppError::SshHostKeyUnknown(id)) =
            wrong_store.verify(HostKeySource::Manual, &config.host, config.port, &key)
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
}
