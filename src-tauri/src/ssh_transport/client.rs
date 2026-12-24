use parking_lot::Mutex;
use russh::client::{self, Handle};
use russh::keys::{Algorithm, HashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{ChannelOpenFailure, Disconnect};
use std::borrow::Cow;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::Instant;

use super::auth::{authenticate, SshCredential};

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const DEFAULT_KEEPALIVE_MAX: usize = 3;
const MAX_ADDRESSES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SshError {
    #[error("无法连接 SSH 主机：{0}")]
    Connect(String),
    #[error("SSH 握手失败：{0}")]
    Handshake(String),
    #[error("SSH 连接超时")]
    Timeout,
    #[error("SSH 认证失败：{0}")]
    Auth(String),
    #[error("打开 SSH 通道失败：{0}")]
    Channel(String),
    /// 服务端策略禁止或不支持 direct-tcpip；不同于目标地址本身连接失败。
    #[error("SSH 服务器不允许端口转发")]
    ForwardingRefused,
    #[error("SSH 连接已断开")]
    Closed,
}

/// 连接参数。`timeout` 覆盖 DNS、TCP 建连与握手，不含认证。
#[derive(Debug, Clone)]
pub(crate) struct ConnectOptions {
    pub timeout: Duration,
    pub keepalive_interval: Option<Duration>,
    /// 连续多少次 keepalive 无应答后断开；0 表示不因此断开。
    pub keepalive_max: usize,
    /// 已信任的主机密钥算法（OpenSSH 名称），排在协商列表最前，
    /// 避免服务端有多把主机密钥时协商出一把尚未信任的。
    pub preferred_host_key_algorithms: Vec<String>,
}

impl Default for ConnectOptions {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_CONNECT_TIMEOUT,
            keepalive_interval: Some(DEFAULT_KEEPALIVE_INTERVAL),
            keepalive_max: DEFAULT_KEEPALIVE_MAX,
            preferred_host_key_algorithms: Vec::new(),
        }
    }
}

impl ConnectOptions {
    fn client_config(&self) -> Arc<client::Config> {
        let mut preferred = russh::Preferred::default();
        preferred.key = host_key_preference(&self.preferred_host_key_algorithms, &preferred.key);
        Arc::new(client::Config {
            keepalive_interval: self.keepalive_interval,
            keepalive_max: self.keepalive_max,
            nodelay: true,
            preferred,
            ..Default::default()
        })
    }
}

fn host_key_preference(names: &[String], defaults: &[Algorithm]) -> Cow<'static, [Algorithm]> {
    let mut ordered: Vec<Algorithm> = Vec::with_capacity(defaults.len());
    for name in names {
        let Ok(algorithm) = Algorithm::from_str(name) else {
            continue;
        };
        if defaults.contains(&algorithm) && !ordered.contains(&algorithm) {
            ordered.push(algorithm);
        }
    }
    for algorithm in defaults {
        if !ordered.contains(algorithm) {
            ordered.push(algorithm.clone());
        }
    }
    Cow::Owned(ordered)
}

/// 记录首次握手的主机公钥；重新协商时必须沿用同一把，防止会话中途换钥。
pub(crate) struct TransportHandler {
    observed: Arc<Mutex<Option<PublicKey>>>,
}

impl client::Handler for TransportHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // 各工作台的信任存储只记录普通主机公钥，不能把证书降级为裸公钥信任。
        let PublicKeyOrCertificate::PublicKey { key, .. } = server_public_key else {
            return Ok(false);
        };
        let mut observed = self.observed.lock();
        match observed.as_ref() {
            None => {
                *observed = Some(key.clone());
                Ok(true)
            }
            Some(first) => Ok(first.key_data() == key.key_data()),
        }
    }
}

/// 已完成密钥交换、尚未发送任何凭据的连接。
pub(crate) struct Handshake {
    handle: Handle<TransportHandler>,
    server_key: PublicKey,
}

impl Handshake {
    /// 解析主机名并建立握手。
    pub async fn connect(
        host: &str,
        port: u16,
        options: &ConnectOptions,
    ) -> Result<Self, SshError> {
        let deadline = Instant::now() + options.timeout;
        let addresses = tokio::time::timeout_at(deadline, tokio::net::lookup_host((host, port)))
            .await
            .map_err(|_| SshError::Timeout)?
            .map_err(|error| SshError::Connect(format!("无法解析 {host}:{port}：{error}")))?
            .take(MAX_ADDRESSES)
            .collect::<Vec<_>>();
        Self::connect_addresses(addresses, options).await
    }

    /// 使用调用方已解析的地址建立握手。
    pub async fn connect_addresses(
        addresses: Vec<SocketAddr>,
        options: &ConnectOptions,
    ) -> Result<Self, SshError> {
        let deadline = Instant::now() + options.timeout;
        let stream = connect_tcp(addresses, deadline).await?;
        let observed = Arc::new(Mutex::new(None));
        let handler = TransportHandler {
            observed: observed.clone(),
        };
        let handle = tokio::time::timeout_at(
            deadline,
            client::connect_stream(options.client_config(), stream, handler),
        )
        .await
        .map_err(|_| SshError::Timeout)?
        .map_err(|error| SshError::Handshake(error.to_string()))?;
        let server_key = observed
            .lock()
            .clone()
            .ok_or_else(|| SshError::Handshake("服务端未提供主机公钥".into()))?;
        Ok(Self { handle, server_key })
    }

    pub fn server_key(&self) -> &PublicKey {
        &self.server_key
    }

    /// 主机公钥的 SSH 线格式编码（与 known_hosts 第三列 base64 解码后相同）。
    pub fn server_key_blob(&self) -> Vec<u8> {
        key_blob(&self.server_key)
    }

    /// SHA-256(主机公钥线格式)，与 OpenSSH `SHA256:` 指纹相同的摘要。
    pub fn server_key_sha256(&self) -> Vec<u8> {
        self.server_key
            .fingerprint(HashAlg::Sha256)
            .as_bytes()
            .to_vec()
    }

    /// 按顺序尝试凭据，任一成功即返回。部分成功（如密钥 + 密码双因子）会继续尝试后续凭据。
    pub async fn authenticate(
        mut self,
        username: &str,
        credentials: &[SshCredential],
        timeout: Duration,
    ) -> Result<SshClient, SshError> {
        let result = tokio::time::timeout(
            timeout,
            authenticate(&mut self.handle, username, credentials),
        )
        .await
        .map_err(|_| SshError::Timeout)
        .and_then(|result| result);
        if let Err(error) = result {
            self.close().await;
            return Err(error);
        }
        Ok(SshClient {
            inner: Arc::new(ClientInner {
                handle: self.handle,
            }),
        })
    }

    /// 主机密钥未通过校验时调用：不发送凭据直接断开。
    pub async fn close(self) {
        let _ = self
            .handle
            .disconnect(Disconnect::ByApplication, "host key rejected", "")
            .await;
    }
}

async fn connect_tcp(addresses: Vec<SocketAddr>, deadline: Instant) -> Result<TcpStream, SshError> {
    if addresses.is_empty() {
        return Err(SshError::Connect("没有可用的地址".into()));
    }
    let mut last_error = None;
    for address in addresses.into_iter().take(MAX_ADDRESSES) {
        match tokio::time::timeout_at(deadline, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Ok(Err(error)) => last_error = Some(format!("{address}: {error}")),
            Err(_) => return Err(SshError::Timeout),
        }
    }
    Err(SshError::Connect(last_error.unwrap_or_default()))
}

fn key_blob(key: &PublicKey) -> Vec<u8> {
    key.to_bytes().unwrap_or_default()
}

/// 已认证的 SSH 连接，可克隆共享；最后一个克隆释放时断开连接。
#[derive(Clone)]
pub(crate) struct SshClient {
    inner: Arc<ClientInner>,
}

struct ClientInner {
    handle: Handle<TransportHandler>,
}

impl SshClient {
    /// 底层会话已结束（服务端断开、keepalive 超时或本端关闭）。
    pub fn is_closed(&self) -> bool {
        self.inner.handle.is_closed()
    }

    pub async fn open_direct_tcpip(
        &self,
        host: &str,
        port: u16,
    ) -> Result<russh::ChannelStream<client::Msg>, SshError> {
        if self.is_closed() {
            return Err(SshError::Closed);
        }
        self.inner
            .handle
            .channel_open_direct_tcpip(host, u32::from(port), "127.0.0.1", 0)
            .await
            .map(|channel| channel.into_stream())
            .map_err(|error| match error {
                russh::Error::ChannelOpenFailure(
                    ChannelOpenFailure::AdministrativelyProhibited
                    | ChannelOpenFailure::UnknownChannelType,
                ) => SshError::ForwardingRefused,
                error => SshError::Channel(error.to_string()),
            })
    }

    pub async fn open_session(&self) -> Result<russh::Channel<client::Msg>, SshError> {
        if self.is_closed() {
            return Err(SshError::Closed);
        }
        self.inner
            .handle
            .channel_open_session()
            .await
            .map_err(|error| SshError::Channel(error.to_string()))
    }

    pub async fn disconnect(&self) {
        let _ = self
            .inner
            .handle
            .disconnect(Disconnect::ByApplication, "", "")
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_algorithms_are_negotiated_first_and_unknown_names_are_ignored() {
        let defaults = russh::Preferred::default().key;
        let ordered = host_key_preference(
            &[
                "rsa-sha2-512".to_string(),
                "not-an-algorithm".to_string(),
                "rsa-sha2-512".to_string(),
            ],
            &defaults,
        );
        assert_eq!(
            ordered.first(),
            Some(&Algorithm::Rsa {
                hash: Some(HashAlg::Sha512)
            })
        );
        assert_eq!(ordered.len(), defaults.len());
        for algorithm in defaults.iter() {
            assert!(ordered.contains(algorithm));
        }
    }

    #[test]
    fn empty_preference_keeps_library_defaults() {
        let defaults = russh::Preferred::default().key;
        assert_eq!(
            host_key_preference(&[], &defaults).as_ref(),
            defaults.as_ref()
        );
    }

    #[tokio::test]
    async fn silent_server_is_bounded_by_the_connect_timeout() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.unwrap();
            std::future::pending::<()>().await;
        });
        let options = ConnectOptions {
            timeout: Duration::from_millis(100),
            ..ConnectOptions::default()
        };
        let started = std::time::Instant::now();
        let result = Handshake::connect_addresses(vec![address], &options).await;
        assert!(matches!(result, Err(SshError::Timeout)));
        assert!(started.elapsed() < Duration::from_secs(2));
        server.abort();
    }

    #[tokio::test]
    async fn empty_address_list_fails_without_connecting() {
        let result = Handshake::connect_addresses(Vec::new(), &ConnectOptions::default()).await;
        assert!(matches!(result, Err(SshError::Connect(_))));
    }
}
