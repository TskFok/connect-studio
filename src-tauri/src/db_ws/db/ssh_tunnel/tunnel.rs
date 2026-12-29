//! DB 隧道：基于共享 `ssh_transport` 的本地端口转发，所有平台同一实现。
//!
//! 一个隧道持有一个 SSH 会话，连接池中的每个数据库连接各占一条 direct-tcpip 通道；
//! 会话断开后，下一条新连接会透明地重新建立会话（重新校验主机密钥）。

use crate::db_ws::models::types::{ConnectionConfig, SshConfig};
use crate::db_ws::terminal_ssh;
use crate::shared::ssh_transport::known_hosts::{
    save_confirmed_key, HostKeyStatus, KnownHost, KnownHostsError,
};
use crate::shared::ssh_transport::{
    ChannelOpener, ConnectOptions, Handshake, LocalForward, ProxyStream, SshClient, SshCredential,
    SshError, SshHost,
};
use futures_util::future::BoxFuture;
use russh::keys::{Algorithm, PublicKey};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::{ensure_db_connect_data_dir, expand_ssh_private_key_path, known_hosts};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const AUTH_TIMEOUT: Duration = Duration::from_secs(30);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(60);
const MAX_FORWARDED_CONNECTIONS: usize = 64;
pub struct SshTunnel {
    forward: LocalForward,
}

impl SshTunnel {
    pub async fn start(
        ssh_config: &SshConfig,
        remote_host: &str,
        remote_port: u16,
    ) -> Result<Self, String> {
        let target = match terminal_ssh::bound_host_id(ssh_config) {
            Some(id) => terminal_ssh::resolve_host(id).await?,
            None => manual_host(ssh_config)?,
        };
        let connector = Connector {
            target,
            host_keys: HostKeyStore::for_config(ssh_config)?,
        };
        Self::open(connector, remote_host, remote_port).await
    }

    async fn open(
        connector: Connector,
        remote_host: &str,
        remote_port: u16,
    ) -> Result<Self, String> {
        let connector = Arc::new(connector);
        // 先同步建立首个会话，让主机密钥与认证错误在连接时直接返回给用户。
        let client = connector.connect().await?;
        let opener = Arc::new(ReconnectingOpener {
            connector,
            client: tokio::sync::Mutex::new(Some(client)),
        });
        let forward = LocalForward::bind(
            opener,
            remote_host.to_string(),
            remote_port,
            MAX_FORWARDED_CONNECTIONS,
        )
        .await
        .map_err(|e| format!("绑定本地端口失败: {}", e))?;
        Ok(Self { forward })
    }

    pub fn local_port(&self) -> u16 {
        self.forward.local_port()
    }

    pub fn close(&self) {
        self.forward.close();
    }

    /// 只有本地监听端口的隧道，不连接 SSH 主机，用于验证隧道何时关闭。
    #[cfg(test)]
    pub(crate) async fn listening_only() -> Self {
        struct Refuse;
        impl ChannelOpener for Refuse {
            fn open<'a>(
                &'a self,
                _host: &'a str,
                _port: u16,
            ) -> BoxFuture<'a, Result<Box<dyn ProxyStream>, SshError>> {
                Box::pin(async { Err(SshError::Closed) })
            }
        }
        let forward = LocalForward::bind(Arc::new(Refuse), "db.internal".into(), 1, 1)
            .await
            .unwrap();
        Self { forward }
    }
}

/// 数据库的实际连接地址：配置了 SSH 时先建立隧道，再指向隧道的本地端口。
///
/// 隧道随本结构释放而关闭，建连中途失败时无需逐处清理；连接需要继续使用时取走 `tunnel`。
pub struct DbEndpoint {
    pub host: String,
    pub port: u16,
    pub tunnel: Option<SshTunnel>,
}

impl DbEndpoint {
    pub async fn open(config: &ConnectionConfig) -> Result<Self, String> {
        let Some(ssh_config) = &config.ssh else {
            return Ok(Self {
                host: config.host.clone(),
                port: config.port,
                tunnel: None,
            });
        };
        let tunnel = SshTunnel::start(ssh_config, &config.host, config.port).await?;
        Ok(Self {
            host: "127.0.0.1".to_string(),
            port: tunnel.local_port(),
            tunnel: Some(tunnel),
        })
    }
}

/// 主机来源决定使用哪一份信任记录，两者互不影响。
///
/// 两种来源都在首次连接时自动记录主机密钥（等同 OpenSSH 的
/// `StrictHostKeyChecking=accept-new`），换钥、撤销或格式错误的记录一律拒绝。
#[derive(Clone)]
enum HostKeyStore {
    /// 终端主机：与终端、Redis、ES 共用 known_hosts。
    Terminal { path: PathBuf },
    /// 手动填写的主机：数据库工作台自己的记录。
    Manual {
        path: PathBuf,
        /// 旧版 Windows 隧道使用的 JSON 缓存，用于延续已建立的信任与换钥检测。
        legacy_json: PathBuf,
    },
}

impl HostKeyStore {
    fn for_config(config: &SshConfig) -> Result<Self, String> {
        if terminal_ssh::bound_host_id(config).is_some() {
            return Ok(Self::Terminal {
                path: terminal_ssh::terminal_known_hosts_path()?,
            });
        }
        let data_dir = ensure_db_connect_data_dir()?;
        Ok(Self::Manual {
            path: data_dir.join(known_hosts::OPENSSH_FILE),
            legacy_json: data_dir.join(known_hosts::LEGACY_JSON_FILE),
        })
    }

    fn path(&self) -> &std::path::Path {
        match self {
            Self::Terminal { path } | Self::Manual { path, .. } => path,
        }
    }

    fn rejection(&self, error: KnownHostsError) -> String {
        if error != KnownHostsError::Changed {
            return error.to_string();
        }
        let location = match self {
            Self::Terminal { .. } => "在终端工作台编辑该主机，点击“清除主机密钥缓存”",
            Self::Manual { .. } => "在 SSH 配置中点击“清除主机密钥缓存”",
        };
        format!("{error}\n确认服务器身份后，{location}，再重新连接。")
    }

    /// 已信任密钥的算法，握手时优先协商。
    fn trusted_algorithms(&self, host: &str, port: u16) -> Result<Vec<Algorithm>, String> {
        let mut algorithms = KnownHost::load(self.path(), host, port)
            .map_err(|error| self.rejection(error))?
            .trusted_algorithms();
        if let Self::Manual { legacy_json, .. } = self {
            algorithms.extend(
                known_hosts::legacy_json_key(legacy_json, host, port)
                    .and_then(|key| russh::keys::parse_public_key_base64(&key).ok())
                    .map(|key| key.algorithm()),
            );
        }
        Ok(algorithms)
    }

    fn accept_new_host_key(&self, host: &str, port: u16, key: &PublicKey) -> Result<(), String> {
        if let Self::Manual { legacy_json, .. } = self {
            if known_hosts::legacy_json_key_changed(legacy_json, host, port, key) {
                return Err(self.rejection(KnownHostsError::Changed));
            }
        }
        let accepted = KnownHost::load(self.path(), host, port).and_then(|known| {
            match known.classify(key)? {
                HostKeyStatus::Trusted => Ok(()),
                HostKeyStatus::Unknown => save_confirmed_key(host, port, key, self.path()),
            }
        });
        accepted.map_err(|error| self.rejection(error))
    }
}

struct Connector {
    target: SshHost,
    host_keys: HostKeyStore,
}

impl Connector {
    async fn connect(&self) -> Result<SshClient, String> {
        let (host, port) = (self.target.host.clone(), self.target.port);
        let trusted_host_key_algorithms = self
            .with_host_keys(move |store| store.trusted_algorithms(&host, port))
            .await?;
        let options = ConnectOptions {
            timeout: CONNECT_TIMEOUT,
            keepalive_interval: Some(KEEPALIVE_INTERVAL),
            trusted_host_key_algorithms,
            ..ConnectOptions::default()
        };
        let handshake = Handshake::connect(&self.target.host, port, &options)
            .await
            .map_err(|e| e.to_string())?;
        let (host, key) = (self.target.host.clone(), handshake.server_key().clone());
        let accepted = self
            .with_host_keys(move |store| store.accept_new_host_key(&host, port, &key))
            .await;
        if let Err(error) = accepted {
            handshake.close().await;
            return Err(error);
        }
        handshake
            .authenticate(
                &self.target.username,
                &self.target.credentials,
                AUTH_TIMEOUT,
            )
            .await
            .map_err(|e| e.to_string())
    }

    async fn with_host_keys<T: Send + 'static>(
        &self,
        operation: impl FnOnce(HostKeyStore) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let store = self.host_keys.clone();
        tokio::task::spawn_blocking(move || operation(store))
            .await
            .map_err(|e| format!("校验 SSH 主机密钥失败: {e}"))?
    }
}

fn manual_host(config: &SshConfig) -> Result<SshHost, String> {
    Ok(SshHost {
        host: config.host.clone(),
        port: config.port,
        username: config.username.clone(),
        credentials: credentials_for(config)?,
    })
}

/// 仅用于手动填写的配置。与此前 OpenSSH + askpass 的行为一致：配置了私钥时先用私钥（密码兼作私钥口令），
/// 被拒绝后再以同一密码尝试密码 / keyboard-interactive 认证。
fn credentials_for(config: &SshConfig) -> Result<Vec<SshCredential>, String> {
    let password = config.password.as_deref().filter(|p| !p.is_empty());
    let key_path = config
        .private_key_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let mut credentials = Vec::new();
    if let Some(key_path) = key_path {
        let path = expand_ssh_private_key_path(key_path);
        credentials.push(
            SshCredential::private_key_from_file(&path, password)
                .map_err(|e| format!("读取 SSH 私钥失败: {e}"))?,
        );
    }
    if let Some(password) = password {
        credentials.push(SshCredential::Password(password.to_string()));
    }
    if credentials.is_empty() {
        return Err("未提供 SSH 认证方式 (密码或私钥)".to_string());
    }
    Ok(credentials)
}

struct ReconnectingOpener {
    connector: Arc<Connector>,
    client: tokio::sync::Mutex<Option<SshClient>>,
}

impl ReconnectingOpener {
    async fn live_client(&self) -> Result<SshClient, SshError> {
        let mut slot = self.client.lock().await;
        if let Some(client) = slot.as_ref().filter(|client| !client.is_closed()) {
            return Ok(client.clone());
        }
        slot.take();
        let client = self.connector.connect().await.map_err(SshError::Connect)?;
        *slot = Some(client.clone());
        Ok(client)
    }
}

impl ChannelOpener for ReconnectingOpener {
    fn open<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Box<dyn ProxyStream>, SshError>> {
        Box::pin(async move {
            let client = self.live_client().await?;
            match client.open_direct_tcpip(host, port).await {
                Ok(stream) => Ok(Box::new(stream) as Box<dyn ProxyStream>),
                // 会话在检查后才断开：重建一次，避免把一次瞬断暴露为连接失败。
                Err(_) if client.is_closed() => {
                    let client = self.live_client().await?;
                    let stream = client.open_direct_tcpip(host, port).await?;
                    Ok(Box::new(stream) as Box<dyn ProxyStream>)
                }
                Err(error) => Err(error),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    const OTHER_KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAILIG2T/B0l0gaqj3puu510tu9N1OkQ4znY3LYuEm5zCF";

    fn key(encoded: &str) -> PublicKey {
        russh::keys::parse_public_key_base64(encoded).unwrap()
    }

    fn config(password: Option<&str>, key_path: Option<&str>) -> SshConfig {
        SshConfig {
            host: "db.example".into(),
            port: 22,
            username: "ops".into(),
            password: password.map(str::to_owned),
            private_key_path: key_path.map(str::to_owned),
            terminal_ssh_connection_id: None,
        }
    }

    fn manual_store(directory: &tempfile::TempDir) -> HostKeyStore {
        HostKeyStore::Manual {
            path: directory.path().join(known_hosts::OPENSSH_FILE),
            legacy_json: directory.path().join(known_hosts::LEGACY_JSON_FILE),
        }
    }

    fn terminal_store(directory: &tempfile::TempDir) -> HostKeyStore {
        HostKeyStore::Terminal {
            path: directory.path().join("known_hosts"),
        }
    }

    #[test]
    fn first_use_is_recorded_then_changed_keys_are_rejected_with_a_hint() {
        let directory = tempfile::tempdir().unwrap();
        for (store, hint) in [
            (manual_store(&directory), "SSH 配置中"),
            (terminal_store(&directory), "终端工作台"),
        ] {
            let accept = |encoded| store.accept_new_host_key("db.example", 2222, &key(encoded));
            let record = format!("[db.example]:2222 ssh-ed25519 {KEY}");
            accept(KEY).unwrap();
            accept(KEY).unwrap();
            let saved = || std::fs::read_to_string(store.path()).unwrap();
            assert_eq!(saved().trim(), record);

            let error = accept(OTHER_KEY).unwrap_err();
            assert!(error.contains("不符"), "{error}");
            assert!(error.contains(hint), "{error}");
            assert!(error.contains("清除主机密钥缓存"), "{error}");
            assert_eq!(saved().trim(), record);
        }
    }

    #[test]
    fn records_written_by_openssh_are_still_trusted() {
        let directory = tempfile::tempdir().unwrap();
        let store = manual_store(&directory);
        std::fs::write(store.path(), format!("db.example ssh-ed25519 {KEY}\n")).unwrap();
        store
            .accept_new_host_key("db.example", 22, &key(KEY))
            .unwrap();
        assert!(store
            .accept_new_host_key("db.example", 22, &key(OTHER_KEY))
            .is_err());
    }

    #[test]
    fn legacy_windows_cache_keeps_detecting_changed_keys() {
        use base64::Engine;
        let directory = tempfile::tempdir().unwrap();
        let store = manual_store(&directory);
        let encoded =
            base64::engine::general_purpose::STANDARD.encode(key(KEY).to_bytes().unwrap());
        std::fs::write(
            directory.path().join(known_hosts::LEGACY_JSON_FILE),
            format!(r#"{{"[db.example]:22":"{encoded}"}}"#),
        )
        .unwrap();

        assert_eq!(
            store.trusted_algorithms("db.example", 22).unwrap(),
            [Algorithm::Ed25519]
        );
        let error = store
            .accept_new_host_key("db.example", 22, &key(OTHER_KEY))
            .unwrap_err();
        assert!(error.contains("清除主机密钥缓存"), "{error}");
        store
            .accept_new_host_key("db.example", 22, &key(KEY))
            .unwrap();
        assert!(std::fs::read_to_string(store.path()).unwrap().contains(KEY));
    }

    #[test]
    fn credentials_follow_key_then_password_order() {
        assert!(credentials_for(&config(None, None)).is_err());
        assert!(matches!(
            credentials_for(&config(Some("secret"), None))
                .unwrap()
                .as_slice(),
            [SshCredential::Password(_)]
        ));

        let directory = tempfile::tempdir().unwrap();
        let key_path = directory.path().join("id_ed25519");
        let private_key = russh::keys::PrivateKey::random(
            &mut russh::keys::key::safe_rng(),
            russh::keys::Algorithm::Ed25519,
        )
        .unwrap();
        std::fs::write(
            &key_path,
            private_key
                .to_openssh(russh::keys::ssh_key::LineEnding::LF)
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let key_path = key_path.to_str().unwrap();
        assert!(matches!(
            credentials_for(&config(None, Some(key_path)))
                .unwrap()
                .as_slice(),
            [SshCredential::PrivateKey(_)]
        ));
        assert!(matches!(
            credentials_for(&config(Some("secret"), Some(key_path)))
                .unwrap()
                .as_slice(),
            [SshCredential::PrivateKey(_), SshCredential::Password(_)]
        ));
        assert!(credentials_for(&config(None, Some("/nonexistent/id_ed25519"))).is_err());
    }

    #[tokio::test]
    async fn terminal_hosts_forward_with_every_auth_type_without_sending_the_passphrase() {
        use crate::terminal::tunnel_host::fixtures;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let database = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = database.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = database.accept().await {
                tokio::spawn(async move {
                    let (mut reader, mut writer) = socket.split();
                    let _ = tokio::io::copy(&mut reader, &mut writer).await;
                });
            }
        });
        for case in fixtures::cases() {
            let (server, target) = fixtures::start(&case).await;
            let directory = tempfile::tempdir().unwrap();
            let connector = Connector {
                target,
                host_keys: terminal_store(&directory),
            };
            let tunnel = SshTunnel::open(connector, "127.0.0.1", port)
                .await
                .unwrap_or_else(|error| panic!("{}：{error}", case.name));
            let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", tunnel.local_port()))
                .await
                .unwrap();
            socket.write_all(b"ping").await.unwrap();
            let mut reply = [0; 4];
            socket.read_exact(&mut reply).await.unwrap();
            assert_eq!(&reply, b"ping", "{}", case.name);
            assert_eq!(
                server.take_passwords(),
                case.expected_passwords(),
                "{}",
                case.name
            );
        }
    }

    fn password_target(port: u16) -> SshHost {
        SshHost {
            host: "127.0.0.1".into(),
            port,
            username: "ops".into(),
            credentials: vec![SshCredential::Password("secret".into())],
        }
    }

    #[tokio::test]
    async fn shared_trust_cases_are_decided_before_credentials_are_sent() {
        use crate::shared::ssh_transport::known_hosts::{classify_server_key, fixtures};
        use crate::shared::ssh_transport::test_server::{Require, TestServer};
        use fixtures::Verdict;

        let server = TestServer::start(Require::Password("secret".into())).await;
        for case in fixtures::cases(server.port, &server.host_key) {
            let directory = tempfile::tempdir().unwrap();
            let host_keys = terminal_store(&directory);
            let path = host_keys.path().to_path_buf();
            std::fs::write(&path, &case.contents).unwrap();
            let connector = Connector {
                target: password_target(server.port),
                host_keys,
            };
            let result = connector.connect().await.map(|_| ());
            let saved = std::fs::read_to_string(&path).unwrap();
            // 未知主机自动记录并连接，是数据库与其他工作台唯一的差异。
            if matches!(case.expected, Verdict::Trusted | Verdict::Unknown) {
                assert_eq!(result, Ok(()), "{}", case.name);
                assert_eq!(server.take_passwords(), ["secret"], "{}", case.name);
                assert_eq!(
                    classify_server_key("127.0.0.1", server.port, &server.host_key, &path),
                    Ok(HostKeyStatus::Trusted),
                    "{}",
                    case.name
                );
                assert!(saved.starts_with(&case.contents), "{}", case.name);
            } else {
                let error = result.unwrap_err();
                let expected = match case.expected {
                    Verdict::Changed => "不符",
                    Verdict::Revoked => "撤销",
                    _ => "格式错误",
                };
                assert!(error.contains(expected), "{}：{error}", case.name);
                assert!(server.take_passwords().is_empty(), "{}", case.name);
                assert_eq!(saved, case.contents, "{}", case.name);
            }
        }
    }

    #[tokio::test]
    async fn hosts_with_several_keys_negotiate_the_recorded_one() {
        use crate::shared::ssh_transport::test_server::{
            random_ecdsa_key, random_key, Require, TestServer,
        };
        let ecdsa = random_ecdsa_key();
        let recorded = ecdsa.public_key().clone();
        let server = TestServer::start_with_keys(
            Require::Password("secret".into()),
            vec![random_key(), ecdsa],
        )
        .await;
        let directory = tempfile::tempdir().unwrap();
        for host_keys in [terminal_store(&directory), manual_store(&directory)] {
            let record = format!(
                "[127.0.0.1]:{} {}\n",
                server.port,
                recorded.to_openssh().unwrap()
            );
            std::fs::write(host_keys.path(), record).unwrap();
            let connector = Connector {
                target: password_target(server.port),
                host_keys,
            };
            connector.connect().await.unwrap();
        }
    }

    #[test]
    fn blank_terminal_host_id_is_a_manual_configuration() {
        let mut manual = config(Some("pw"), None);
        for id in [None, Some("  ")] {
            manual.terminal_ssh_connection_id = id.map(str::to_owned);
            assert_eq!(terminal_ssh::bound_host_id(&manual), None);
        }
        manual.terminal_ssh_connection_id = Some(" term-1 ".into());
        assert_eq!(terminal_ssh::bound_host_id(&manual), Some("term-1"));
    }
}
