use std::{fmt, pin::Pin, sync::Arc, time::Duration};

use futures_util::StreamExt;
use redis::aio::ConnectionLike;
use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::redis_ws::{
    domain::ConnectionEndpoint,
    error::{AppError, ConnectionFailureReason},
};

use super::{
    monitor_transport::{self, MonitorLineStream},
    ssh::{SshForward, SshTransport},
};

pub(crate) trait RedisStream: AsyncRead + AsyncWrite {}
impl<T> RedisStream for T where T: AsyncRead + AsyncWrite {}
pub(crate) type BoxedRedisStream = Pin<Box<dyn RedisStream + Send + Sync>>;

struct TunnelRoute {
    endpoint: ConnectionEndpoint,
    forward: Option<Arc<SshForward>>,
}

impl TunnelRoute {
    fn ssh(forward: Arc<SshForward>) -> Self {
        Self {
            endpoint: forward.local_endpoint(),
            forward: Some(forward),
        }
    }

    fn retain_forward(self, stream: BoxedRedisStream) -> BoxedRedisStream {
        Box::pin(ForwardedStream {
            stream,
            _forward: self.forward,
        })
    }
}

// Retain the exact forward used by a socket, so recovery does not tear down
// unrelated connections still using the previous tunnel (including TLS streams).
struct ForwardedStream {
    stream: BoxedRedisStream,
    _forward: Option<Arc<SshForward>>,
}

impl AsyncRead for ForwardedStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.stream.as_mut().poll_read(cx, buffer)
    }
}

impl AsyncWrite for ForwardedStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buffer: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.stream.as_mut().poll_write(cx, buffer)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.stream.as_mut().poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.stream.as_mut().poll_shutdown(cx)
    }
}

#[derive(Clone)]
pub struct ManagedMultiplexedConnection {
    connection: redis::aio::MultiplexedConnection,
    _driver: Option<Arc<DriverGuard>>,
}

struct DriverGuard(tokio::task::AbortHandle);

impl Drop for DriverGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl ManagedMultiplexedConnection {
    pub(crate) fn direct(connection: redis::aio::MultiplexedConnection) -> Self {
        Self {
            connection,
            _driver: None,
        }
    }

    fn custom(
        connection: redis::aio::MultiplexedConnection,
        driver: tokio::task::JoinHandle<()>,
    ) -> Self {
        Self {
            connection,
            _driver: Some(Arc::new(DriverGuard(driver.abort_handle()))),
        }
    }

    pub fn set_response_timeout(&mut self, timeout: Duration) {
        self.connection.set_response_timeout(timeout);
    }
}

impl ConnectionLike for ManagedMultiplexedConnection {
    fn req_packed_command<'a>(
        &'a mut self,
        command: &'a redis::Cmd,
    ) -> redis::RedisFuture<'a, redis::Value> {
        self.connection.req_packed_command(command)
    }

    fn req_packed_commands<'a>(
        &'a mut self,
        pipeline: &'a redis::Pipeline,
        offset: usize,
        count: usize,
    ) -> redis::RedisFuture<'a, Vec<redis::Value>> {
        self.connection.req_packed_commands(pipeline, offset, count)
    }

    fn get_db(&self) -> i64 {
        self.connection.get_db()
    }
}

#[derive(Clone)]
pub struct TlsClientMaterial {
    pub root_cert: Option<Vec<u8>>,
    pub client_cert: Option<Vec<u8>>,
    pub client_key: Option<Vec<u8>>,
    pub verify_server_cert: bool,
}

impl Default for TlsClientMaterial {
    fn default() -> Self {
        Self {
            root_cert: None,
            client_cert: None,
            client_key: None,
            verify_server_cert: true,
        }
    }
}

impl TlsClientMaterial {
    pub(crate) fn redis_certificates(&self) -> Result<redis::TlsCertificates, AppError> {
        let client_tls = match (&self.client_cert, &self.client_key) {
            (Some(client_cert), Some(client_key)) => Some(redis::ClientTlsConfig {
                client_cert: client_cert.clone(),
                client_key: client_key.clone(),
            }),
            (None, None) => None,
            _ => return Err(AppError::InvalidInput),
        };
        Ok(redis::TlsCertificates {
            client_tls,
            root_cert: self.root_cert.clone(),
        })
    }
}

#[derive(Clone)]
pub enum StandaloneClient {
    Direct(redis::Client),
    Tunneled(TunneledClient),
}

#[derive(Clone)]
pub struct TunneledClient {
    pub redis_info: redis::RedisConnectionInfo,
    pub original_endpoint: ConnectionEndpoint,
    pub local_endpoint: ConnectionEndpoint,
    pub tls: Option<TlsClientMaterial>,
    _forward: TunnelLifetime,
}

#[allow(dead_code)]
#[derive(Clone)]
enum TunnelLifetime {
    Ssh(Arc<SshForward>),
    Recoverable(Arc<RecoverableSshTunnel>),
    Guard(Arc<dyn Send + Sync>),
}

type ReconnectSsh = dyn Fn() -> futures_util::future::BoxFuture<'static, Result<Arc<SshForward>, AppError>>
    + Send
    + Sync;

struct RecoverableSshTunnel {
    state: tokio::sync::Mutex<SshTunnelState>,
    reconnect: Box<ReconnectSsh>,
}

struct SshTunnelState {
    forward: Arc<SshForward>,
    retry_after: Option<std::time::Instant>,
}

impl RecoverableSshTunnel {
    async fn recover(&self, failed: &Arc<SshForward>) -> Result<Arc<SshForward>, AppError> {
        // All client clones share this gate. A request that failed on an older
        // forward reuses the replacement published by the first recovery.
        let mut state = self.state.lock().await;
        if !Arc::ptr_eq(&state.forward, failed) {
            return Ok(state.forward.clone());
        }
        if state
            .retry_after
            .is_some_and(|retry| std::time::Instant::now() < retry)
        {
            return Err(AppError::SshTunnelFailed);
        }
        state.retry_after = Some(std::time::Instant::now() + Duration::from_secs(1));
        match (self.reconnect)().await {
            Ok(forward) => {
                state.forward = forward.clone();
                state.retry_after = None;
                Ok(forward)
            }
            Err(error) => {
                state.retry_after = Some(std::time::Instant::now() + Duration::from_secs(1));
                Err(error)
            }
        }
    }
}

fn can_recover_ssh(error: AppError) -> bool {
    matches!(
        error,
        AppError::ConnectionFailed
            | AppError::SshTunnelFailed
            | AppError::ConnectionDiagnostic(
                ConnectionFailureReason::Refused
                    | ConnectionFailureReason::Timeout
                    | ConnectionFailureReason::DnsResolution
                    | ConnectionFailureReason::NetworkUnreachable
                    | ConnectionFailureReason::Closed
                    | ConnectionFailureReason::TlsTimeout
            )
    )
}

fn check_connection_probe(result: redis::RedisResult<redis::Value>) -> Result<(), AppError> {
    // PubSub returns server errors as Value::ServerError; query_async extracts
    // them automatically. Normalize both paths before interpreting the probe.
    let result = result
        .and_then(redis::Value::extract_error)
        .and_then(|value| redis::from_redis_value::<String>(value).map_err(Into::into));
    match result {
        Ok(pong) if pong == "PONG" => Ok(()),
        // A valid NOPERM reply also proves the tunnel reached Redis. In particular,
        // Sentinel credentials may allow discovery commands without allowing PING.
        Err(error) if error.kind() == redis::ErrorKind::Server(redis::ServerErrorKind::NoPerm) => {
            Ok(())
        }
        Err(error) => Err(map_connection_error(error)),
        Ok(_) => Err(AppError::ConnectionDiagnostic(
            ConnectionFailureReason::Protocol,
        )),
    }
}

impl TunneledClient {
    pub fn new<G>(
        redis_info: redis::RedisConnectionInfo,
        original_endpoint: ConnectionEndpoint,
        local_endpoint: ConnectionEndpoint,
        tls: Option<TlsClientMaterial>,
        forward: Arc<G>,
    ) -> Self
    where
        G: Send + Sync + 'static,
    {
        Self {
            redis_info,
            original_endpoint,
            local_endpoint,
            tls,
            _forward: TunnelLifetime::Guard(forward),
        }
    }

    #[allow(dead_code)]
    pub(super) async fn from_ssh_transport(
        redis_info: redis::RedisConnectionInfo,
        original_endpoint: ConnectionEndpoint,
        tls: Option<TlsClientMaterial>,
        transport: &SshTransport,
    ) -> Result<Self, AppError> {
        let forward = transport.forward(&original_endpoint).await?;
        let mut client =
            Self::from_ssh_forward(redis_info, original_endpoint.clone(), tls, forward.clone());
        let transport = transport.clone();
        client._forward = TunnelLifetime::Recoverable(Arc::new(RecoverableSshTunnel {
            state: tokio::sync::Mutex::new(SshTunnelState {
                forward,
                retry_after: None,
            }),
            reconnect: Box::new(move || {
                let transport = transport.clone();
                let target = original_endpoint.clone();
                Box::pin(async move { transport.reconnect().await?.forward(&target).await })
            }),
        }));
        Ok(client)
    }

    #[allow(dead_code)]
    pub(super) fn from_ssh_forward(
        redis_info: redis::RedisConnectionInfo,
        original_endpoint: ConnectionEndpoint,
        tls: Option<TlsClientMaterial>,
        forward: Arc<SshForward>,
    ) -> Self {
        Self {
            redis_info,
            local_endpoint: forward.local_endpoint(),
            original_endpoint,
            tls,
            _forward: TunnelLifetime::Ssh(forward),
        }
    }

    async fn establish<T, F, Fut>(&self, connect: F) -> Result<T, AppError>
    where
        F: Fn(TunnelRoute) -> Fut,
        Fut: std::future::Future<Output = Result<T, AppError>>,
    {
        let TunnelLifetime::Recoverable(tunnel) = &self._forward else {
            let route = match &self._forward {
                TunnelLifetime::Ssh(forward) => TunnelRoute::ssh(forward.clone()),
                _ => TunnelRoute {
                    endpoint: self.local_endpoint.clone(),
                    forward: None,
                },
            };
            return connect(route).await;
        };
        let forward = tunnel.state.lock().await.forward.clone();
        let already_recovered = !forward.is_healthy();
        let forward = if already_recovered {
            tunnel.recover(&forward).await?
        } else {
            forward
        };
        match connect(TunnelRoute::ssh(forward.clone())).await {
            Err(error) if !already_recovered && can_recover_ssh(error) => {
                let replacement = tunnel.recover(&forward).await?;
                connect(TunnelRoute::ssh(replacement)).await
            }
            result => result,
        }
    }

    async fn open_stream(&self, route: TunnelRoute) -> Result<BoxedRedisStream, AppError> {
        let stream = tokio::time::timeout(
            Duration::from_secs(3),
            tokio::net::TcpStream::connect((route.endpoint.host.as_str(), route.endpoint.port)),
        )
        .await
        .map_err(|_| AppError::ConnectionDiagnostic(ConnectionFailureReason::Timeout))?
        .map_err(|error| map_connection_error(error.into()))?;
        let Some(tls) = &self.tls else {
            return Ok(route.retain_forward(Box::pin(stream)));
        };
        let server_name =
            rustls::pki_types::ServerName::try_from(self.original_endpoint.host.clone())
                .map_err(|_| AppError::InvalidConnection)?;
        let connector = tokio_rustls::TlsConnector::from(Arc::new(build_tls_config(tls)?));
        let stream = tokio::time::timeout(
            Duration::from_secs(3),
            connector.connect(server_name, stream),
        )
        .await
        .map_err(|_| AppError::ConnectionDiagnostic(ConnectionFailureReason::TlsTimeout))?
        .map_err(|error| {
            let mapped = map_connection_error(error.into());
            if mapped.diagnostics().is_some() {
                mapped
            } else {
                AppError::ConnectionDiagnostic(ConnectionFailureReason::TlsHandshake)
            }
        })?;
        Ok(route.retain_forward(Box::pin(stream)))
    }

    pub async fn connection(&self) -> Result<ManagedMultiplexedConnection, AppError> {
        // Only connection setup (TLS, AUTH, SELECT) may be retried. Returned
        // sockets keep their normal failure semantics; user commands are never replayed.
        self.establish(|endpoint| self.connection_at(endpoint))
            .await
    }

    async fn connection_at(
        &self,
        endpoint: TunnelRoute,
    ) -> Result<ManagedMultiplexedConnection, AppError> {
        let stream = self.open_stream(endpoint).await?;
        let (connection, driver) = tokio::time::timeout(
            Duration::from_secs(3),
            redis::aio::MultiplexedConnection::new_with_config(
                &self.redis_info,
                stream,
                redis::AsyncConnectionConfig::new()
                    .set_connection_timeout(Some(Duration::from_secs(3)))
                    .set_response_timeout(Some(Duration::from_secs(3))),
            ),
        )
        .await
        .map_err(|_| AppError::ConnectionDiagnostic(ConnectionFailureReason::Timeout))?
        .map_err(map_connection_error)?;
        let driver = tokio::spawn(driver);
        let mut connection = ManagedMultiplexedConnection::custom(connection, driver);
        if matches!(self._forward, TunnelLifetime::Recoverable(_)) {
            // Passwordless DB0 can have an empty redis-rs setup pipeline. Probe
            // before handing the socket to a caller, while retrying is still safe.
            check_connection_probe(redis::cmd("PING").query_async(&mut connection).await)?;
        }
        Ok(connection)
    }

    pub async fn pubsub(&self) -> Result<redis::aio::PubSub, AppError> {
        self.establish(|endpoint| async move {
            let stream = self.open_stream(endpoint).await?;
            tokio::time::timeout(Duration::from_secs(3), async {
                let mut connection = redis::aio::PubSub::new(&self.redis_info, stream)
                    .await
                    .map_err(map_connection_error)?;
                if matches!(self._forward, TunnelLifetime::Recoverable(_)) {
                    check_connection_probe(connection.ping().await)?;
                }
                Ok(connection)
            })
            .await
            .map_err(|_| AppError::ConnectionFailed)?
        })
        .await
    }

    pub async fn monitor_stream(&self) -> Result<MonitorLineStream, AppError> {
        self.establish(|endpoint| async move {
            tokio::time::timeout(
                Duration::from_secs(3),
                monitor_transport::monitor_stream(
                    self.open_stream(endpoint).await?,
                    &self.redis_info,
                ),
            )
            .await
            .map_err(|_| AppError::ConnectionFailed)?
        })
        .await
    }
}

fn build_tls_config(material: &TlsClientMaterial) -> Result<rustls::ClientConfig, AppError> {
    let mut roots = rustls::RootCertStore::empty();
    if material.verify_server_cert {
        if let Some(root_cert) = &material.root_cert {
            let certificates = CertificateDer::pem_slice_iter(root_cert)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| AppError::InvalidInput)?;
            if certificates.is_empty() {
                return Err(AppError::InvalidInput);
            }
            for certificate in certificates {
                roots.add(certificate).map_err(|_| AppError::InvalidInput)?;
            }
        } else {
            let native = rustls_native_certs::load_native_certs();
            for certificate in native.certs {
                roots.add(certificate).map_err(|_| AppError::InvalidInput)?;
            }
            if roots.is_empty() {
                return Err(AppError::ConnectionFailed);
            }
        }
    }

    // Cargo.toml 显式启用 rustls 的 ring provider，局部指定以避免依赖全局 provider。
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|_| AppError::ConnectionFailed)?
        .with_root_certificates(roots);
    let mut config = match (&material.client_cert, &material.client_key) {
        (Some(certificate), Some(key)) => {
            let certificate = CertificateDer::pem_slice_iter(certificate)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| AppError::InvalidInput)?;
            let key = PrivateKeyDer::from_pem_slice(key).map_err(|_| AppError::InvalidInput)?;
            builder
                .with_client_auth_cert(certificate, key)
                .map_err(|_| AppError::InvalidInput)?
        }
        (None, None) => builder.with_no_client_auth(),
        _ => return Err(AppError::InvalidInput),
    };
    if !material.verify_server_cert {
        // Insecure mode disables trust-chain and server-name verification only. The verifier
        // still checks CertificateVerify with the certificate public key below.
        config
            .dangerous()
            .set_certificate_verifier(Arc::new(InsecureServerCertVerifier {
                supported: provider.signature_verification_algorithms,
            }));
    }
    Ok(config)
}

struct InsecureServerCertVerifier {
    supported: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl fmt::Debug for InsecureServerCertVerifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InsecureServerCertVerifier")
            .finish()
    }
}

impl rustls::client::danger::ServerCertVerifier for InsecureServerCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &rustls::pki_types::CertificateDer<'_>,
        signed: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, certificate, signed, &self.supported)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &rustls::pki_types::CertificateDer<'_>,
        signed: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, certificate, signed, &self.supported)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.supported.supported_schemes()
    }
}

impl StandaloneClient {
    pub async fn connection(&self) -> Result<ManagedMultiplexedConnection, AppError> {
        match self {
            Self::Direct(client) => client
                .get_multiplexed_async_connection_with_config(
                    &redis::AsyncConnectionConfig::new()
                        .set_connection_timeout(Some(Duration::from_secs(3)))
                        .set_response_timeout(Some(Duration::from_secs(3))),
                )
                .await
                .map(ManagedMultiplexedConnection::direct)
                .map_err(map_connection_error),
            Self::Tunneled(client) => client.connection().await,
        }
    }

    pub async fn pubsub(&self) -> Result<redis::aio::PubSub, AppError> {
        match self {
            Self::Direct(client) => {
                tokio::time::timeout(Duration::from_secs(3), client.get_async_pubsub())
                    .await
                    .map_err(|_| AppError::ConnectionFailed)?
                    .map_err(map_connection_error)
            }
            Self::Tunneled(client) => client.pubsub().await,
        }
    }

    pub async fn monitor_stream(&self) -> Result<MonitorLineStream, AppError> {
        match self {
            Self::Direct(client) => {
                let monitor =
                    tokio::time::timeout(Duration::from_secs(3), client.get_async_monitor())
                        .await
                        .map_err(|_| AppError::ConnectionFailed)?
                        .map_err(map_connection_error)?;
                Ok(Box::pin(
                    monitor.into_on_message::<String>().map(Ok::<_, AppError>),
                ))
            }
            Self::Tunneled(client) => client.monitor_stream().await,
        }
    }
}

fn transport_failure_reason(
    error: &(dyn std::error::Error + 'static),
) -> Option<ConnectionFailureReason> {
    let mut source = Some(error);
    while let Some(cause) = source {
        // redis-rs wraps transport errors in Arc before exposing the source.
        if let Some(wrapped) = cause.downcast_ref::<Arc<dyn std::error::Error + Send + Sync>>() {
            source = Some(wrapped.as_ref());
            continue;
        }
        if let Some(tls) = cause.downcast_ref::<rustls::Error>() {
            return Some(match tls {
                rustls::Error::InvalidCertificate(_) => ConnectionFailureReason::TlsCertificate,
                _ => ConnectionFailureReason::TlsHandshake,
            });
        }
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            if matches!(
                io.kind(),
                std::io::ErrorKind::NetworkUnreachable
                    | std::io::ErrorKind::HostUnreachable
                    | std::io::ErrorKind::NetworkDown
            ) {
                return Some(ConnectionFailureReason::NetworkUnreachable);
            }
            if let Some(inner) = io.get_ref() {
                source = Some(inner);
                continue;
            }
        }
        source = cause.source();
    }
    None
}

pub(crate) fn map_connection_error(error: redis::RedisError) -> AppError {
    use redis::{ErrorKind, ServerErrorKind};

    if error.kind() == ErrorKind::AuthenticationFailed
        || matches!(error.code(), Some("NOAUTH" | "WRONGPASS"))
    {
        return AppError::AuthenticationFailed;
    }
    // redis-rs flattens the first cluster seed failure into this specific wrapper.
    // Recover only known categories; the wrapped text must never enter IPC output.
    if error.kind() == ErrorKind::Io
        && error
            .to_string()
            .starts_with("Failed to create initial connections - Io")
    {
        if let Some(detail) = error.detail().map(str::to_ascii_lowercase) {
            if detail.starts_with("password authentication failed - authenticationfailed")
                || detail.starts_with("\"wrongpass\"")
                || detail.starts_with("\"noauth\"")
            {
                return AppError::AuthenticationFailed;
            }
            // Windows WSAECONNREFUSED uses localized wording instead of "connection refused".
            let connection_refused =
                detail.contains("connection refused") || detail.ends_with("(os error 10061)");
            let reason = if connection_refused {
                Some(ConnectionFailureReason::Refused)
            } else if detail.contains("timed out") || detail.contains("deadline has elapsed") {
                Some(ConnectionFailureReason::Timeout)
            } else if detail.contains("network is unreachable")
                || detail.contains("host is unreachable")
                || detail.contains("no route to host")
            {
                Some(ConnectionFailureReason::NetworkUnreachable)
            } else if detail.contains("received corrupt message") {
                Some(ConnectionFailureReason::TlsHandshake)
            } else if [
                "connection reset",
                "connection aborted",
                "broken pipe",
                "unexpected eof",
            ]
            .iter()
            .any(|pattern| detail.contains(pattern))
            {
                Some(ConnectionFailureReason::Closed)
            } else {
                None
            };
            if let Some(reason) = reason {
                return AppError::ConnectionDiagnostic(reason);
            }
        }
    }
    let reason = if error.is_connection_refusal() {
        ConnectionFailureReason::Refused
    } else if error.is_timeout() {
        ConnectionFailureReason::Timeout
    } else if let Some(reason) = transport_failure_reason(&error) {
        reason
    } else if matches!(error.kind(), ErrorKind::Io | ErrorKind::Client) {
        // Only classify known transport messages. Never return this text: it can contain
        // hostnames, credentials or details supplied by a remote server.
        let description = error.to_string().to_ascii_lowercase();
        if description.contains("certificate") {
            ConnectionFailureReason::TlsCertificate
        } else if description.contains("tls") || description.contains("handshake") {
            ConnectionFailureReason::TlsHandshake
        } else if [
            "failed to lookup address",
            "name or service not known",
            "nodename nor servname",
            "no such host",
            "temporary failure in name resolution",
        ]
        .iter()
        .any(|pattern| description.contains(pattern))
        {
            ConnectionFailureReason::DnsResolution
        } else if error.is_connection_dropped() && std::error::Error::source(&error).is_some() {
            ConnectionFailureReason::Closed
        } else {
            return AppError::ConnectionFailed;
        }
    } else {
        match error.kind() {
            ErrorKind::Parse | ErrorKind::UnexpectedReturnType | ErrorKind::RESP3NotSupported => {
                ConnectionFailureReason::Protocol
            }
            ErrorKind::Server(ServerErrorKind::NoPerm) => ConnectionFailureReason::PermissionDenied,
            ErrorKind::Server(
                ServerErrorKind::BusyLoading
                | ServerErrorKind::ClusterDown
                | ServerErrorKind::MasterDown,
            ) => ConnectionFailureReason::ServerUnavailable,
            _ => return AppError::ConnectionFailed,
        }
    };
    AppError::ConnectionDiagnostic(reason)
}

#[cfg(test)]
#[path = "ssh_recovery_tests.rs"]
mod ssh_recovery_tests;

#[cfg(test)]
mod tests {
    use super::*;

    // These public test keys must never be used outside the test fixtures.
    const EC_CERT: &[u8] = include_bytes!("../fixtures/tls/ec-cert.pem");
    const EC_PKCS8_KEY: &[u8] = include_bytes!("../fixtures/tls/ec-pkcs8-key.pem");
    const EC_SEC1_KEY: &[u8] = include_bytes!("../fixtures/tls/ec-sec1-key.pem");
    const RSA_CERT: &[u8] = include_bytes!("../fixtures/tls/rsa-cert.pem");
    const RSA_PKCS1_KEY: &[u8] = include_bytes!("../fixtures/tls/rsa-pkcs1-key.pem");

    #[test]
    fn tls_config_accepts_pkcs8_pkcs1_and_sec1_keys_with_matching_certificate_chains() {
        let cases = [
            (
                EC_CERT,
                RSA_CERT,
                EC_PKCS8_KEY,
                rustls::SignatureScheme::ECDSA_NISTP256_SHA256,
            ),
            (
                EC_CERT,
                RSA_CERT,
                EC_SEC1_KEY,
                rustls::SignatureScheme::ECDSA_NISTP256_SHA256,
            ),
            (
                RSA_CERT,
                EC_CERT,
                RSA_PKCS1_KEY,
                rustls::SignatureScheme::RSA_PSS_SHA256,
            ),
        ];
        for (certificate, extra_certificate, key, scheme) in cases {
            let material = TlsClientMaterial {
                root_cert: Some(certificate.to_vec()),
                client_cert: Some([certificate, extra_certificate].concat()),
                client_key: Some(key.to_vec()),
                ..TlsClientMaterial::default()
            };
            let config = build_tls_config(&material).expect("valid mTLS material should load");
            let certified_key = config
                .client_auth_cert_resolver
                .resolve(&[], &[scheme])
                .expect("client certificate should be available for authentication");
            assert_eq!(certified_key.cert.len(), 2);
            assert!(certified_key.keys_match().is_ok());
        }
    }

    #[test]
    fn tls_config_rejects_missing_or_malformed_root_certificates() {
        for certificate in [
            "",
            "not a certificate",
            "-----BEGIN CERTIFICATE-----\n!invalid!\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----",
        ] {
            let material = TlsClientMaterial {
                root_cert: Some(certificate.as_bytes().to_vec()),
                ..TlsClientMaterial::default()
            };
            assert!(matches!(
                build_tls_config(&material),
                Err(AppError::InvalidInput)
            ));
        }
    }

    #[test]
    fn tls_config_rejects_missing_or_malformed_client_private_keys() {
        for key in [
            "",
            "not a private key",
            "-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----",
            "-----BEGIN PRIVATE KEY-----\n!invalid!\n-----END PRIVATE KEY-----",
            "-----BEGIN RSA PRIVATE KEY-----\nAQID\n-----END RSA PRIVATE KEY-----",
            "-----BEGIN EC PRIVATE KEY-----\nAQID\n-----END EC PRIVATE KEY-----",
        ] {
            let material = TlsClientMaterial {
                client_cert: Some(EC_CERT.to_vec()),
                client_key: Some(key.as_bytes().to_vec()),
                verify_server_cert: false,
                ..TlsClientMaterial::default()
            };
            assert!(matches!(
                build_tls_config(&material),
                Err(AppError::InvalidInput)
            ));
        }
    }

    #[test]
    fn connection_errors_include_safe_specific_diagnostics() {
        let cases = [
            (
                redis::RedisError::from(std::io::Error::new(
                    std::io::ErrorKind::ConnectionRefused,
                    "private redis://operator:redis-secret@host",
                )),
                "连接被拒绝",
            ),
            (
                redis::RedisError::from(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "private timeout detail",
                )),
                "超时",
            ),
            (
                redis::RedisError::from(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "private reset detail",
                )),
                "连接已断开",
            ),
            (
                redis::RedisError::from(std::io::Error::other(
                    "failed to lookup address information: private hostname",
                )),
                "DNS",
            ),
            (
                redis::RedisError::from((
                    redis::ErrorKind::AuthenticationFailed,
                    "private auth detail",
                    "redis-secret".into(),
                )),
                "用户名和密码",
            ),
            (
                redis::RedisError::from(rustls::Error::InvalidCertificate(
                    rustls::CertificateError::UnknownIssuer,
                )),
                "证书",
            ),
            (
                redis::RedisError::from((redis::ErrorKind::Parse, "private response detail")),
                "Redis 协议",
            ),
            (
                redis::RedisError::from((
                    redis::ErrorKind::Server(redis::ServerErrorKind::NoPerm),
                    "private ACL detail",
                )),
                "权限",
            ),
            (
                redis::RedisError::from(std::io::Error::new(
                    std::io::ErrorKind::NetworkUnreachable,
                    "private network detail",
                )),
                "网络不可达",
            ),
            (
                redis::RedisError::from(std::io::Error::new(
                    std::io::ErrorKind::HostUnreachable,
                    "private host detail",
                )),
                "网络不可达",
            ),
            (
                redis::RedisError::from(rustls::Error::InvalidMessage(
                    rustls::InvalidMessage::InvalidContentType,
                )),
                "TLS 握手",
            ),
        ];
        for (error, expected) in cases {
            let result = serde_json::to_value(map_connection_error(error)).unwrap();
            let diagnostics = result["diagnostics"]
                .as_str()
                .expect("connection error must include diagnostic text");
            assert!(diagnostics.contains(expected), "{result}");
            assert!(!result.to_string().contains("private"), "{result}");
            assert!(!result.to_string().contains("redis-secret"), "{result}");
            assert!(!result.to_string().contains("redis://"), "{result}");
        }
    }

    #[test]
    fn cluster_initial_connection_wrappers_preserve_failure_categories_without_raw_details() {
        let cases = [
            (
                "Connection refused (os error 61)",
                "CONNECTION_FAILED",
                "连接被拒绝",
            ),
            (
                "Connection refused (os error 111)",
                "CONNECTION_FAILED",
                "连接被拒绝",
            ),
            (
                "No connection could be made because the target machine actively refused it. (os error 10061)",
                "CONNECTION_FAILED",
                "连接被拒绝",
            ),
            (
                "由于目标计算机积极拒绝，无法连接。 (os error 10061)",
                "CONNECTION_FAILED",
                "连接被拒绝",
            ),
            (
                "private-secret redis://operator:private-secret@host (os error 10061)",
                "CONNECTION_FAILED",
                "连接被拒绝",
            ),
            ("timed out", "CONNECTION_FAILED", "超时"),
            (
                "Password authentication failed - AuthenticationFailed: private-secret",
                "AUTHENTICATION_FAILED",
                "用户名和密码",
            ),
            (
                "\"WRONGPASS\": invalid username-password pair: private-secret",
                "AUTHENTICATION_FAILED",
                "用户名和密码",
            ),
        ];
        for (detail, code, expected) in cases {
            let error = redis::RedisError::from((
                redis::ErrorKind::Io,
                "Failed to create initial connections",
                detail.to_owned(),
            ));
            let result = serde_json::to_value(map_connection_error(error)).unwrap();
            assert_eq!(result["code"], code, "{result}");
            assert!(
                result["diagnostics"].as_str().unwrap().contains(expected),
                "{result}"
            );
            assert!(!result.to_string().contains("private-secret"), "{result}");
            assert!(!result.to_string().contains("redis://"), "{result}");
        }
    }

    #[test]
    fn ssh_forward_constructor_keeps_the_exact_arc_lifetime_type_private_to_redis() {
        let _: fn(
            redis::RedisConnectionInfo,
            ConnectionEndpoint,
            Option<TlsClientMaterial>,
            Arc<SshForward>,
        ) -> TunneledClient = TunneledClient::from_ssh_forward;
    }
}
