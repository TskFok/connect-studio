//! 终端主机到隧道凭据的唯一转换，数据库、Redis、ES 复用终端主机时都经
//! [`TerminalHosts`] 由此取得结果。
//!
//! 私钥口令只在此处用于解密私钥，不会进入凭据列表；账号密码只用于密码认证。

use super::db::{connection, require_database, Database};
use super::models::{AuthType, ConnectionInfo};
use super::ssh::{auth::expand_tilde, known_hosts::app_known_hosts_path};
use crate::shared::ssh_transport::{read_private_key_file, SshCredential, SshHost, SshHostError};
use crate::shared::terminal_hosts::TerminalHosts;
use futures_util::future::BoxFuture;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use tauri::{AppHandle, Runtime};

struct AppTerminalHosts<R: Runtime>(AppHandle<R>);

impl<R: Runtime> TerminalHosts for AppTerminalHosts<R> {
    fn resolve<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<SshHost, SshHostError>> {
        Box::pin(resolve(&self.0, id))
    }

    fn known_hosts_path(&self) -> Result<PathBuf, String> {
        app_known_hosts_path(&self.0)
    }
}

/// 供启动时注入其他工作台。终端库在每次读取时查找，因此可以早于终端工作台初始化。
pub(crate) fn provider<R: Runtime>(app: &AppHandle<R>) -> Arc<dyn TerminalHosts> {
    Arc::new(AppTerminalHosts(app.clone()))
}

/// 读取终端主机并转换。读库、读文件与解密私钥都会阻塞，因此在阻塞线程中执行。
async fn resolve<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<SshHost, SshHostError> {
    let app = app.clone();
    let id = id.trim().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let db = require_database(&app).map_err(SshHostError::Unavailable)?;
        resolve_from(&db, &id)
    })
    .await
    .map_err(|_| SshHostError::ReadFailed)?
}

fn resolve_from(db: &Database, id: &str) -> Result<SshHost, SshHostError> {
    // 先释放数据库锁再转换：解密私钥较慢，不能阻塞终端工作台。
    let info = {
        let conn = db.0.lock();
        connection::get_by_id(&conn, id).map_err(|_| SshHostError::ReadFailed)?
    };
    let Some(info) = info else {
        UNLOCKED_KEYS.lock().remove(id);
        return Err(SshHostError::NotFound);
    };
    to_ssh_host(&info)
}

/// 缺少必需凭据时与终端的 `prepare_auth` 一样拒绝，不会只用剩余的凭据尝试。
fn to_ssh_host(info: &ConnectionInfo) -> Result<SshHost, SshHostError> {
    let host = info.host.trim();
    let username = info.username.trim();
    if host.is_empty() || info.port == 0 || username.is_empty() {
        return Err(SshHostError::Incomplete);
    }
    let password = info.password.as_deref();
    let credentials = match info.auth_type {
        AuthType::Password => {
            let password = password
                .filter(|value| !value.is_empty())
                .ok_or(SshHostError::MissingPassword)?;
            vec![SshCredential::Password(password.to_owned())]
        }
        AuthType::Key => vec![private_key(info)?],
        AuthType::KeyPassword => {
            let mut credentials = vec![private_key(info)?];
            // 终端表单把留空的账号密码存为空串，`prepare_auth` 也接受它：
            // 主机可能只需要私钥，因此不拒绝，但也没有密码可发送。
            let password = password.ok_or(SshHostError::MissingPassword)?;
            if !password.is_empty() {
                credentials.push(SshCredential::Password(password.to_owned()));
            }
            credentials
        }
    };
    Ok(SshHost {
        host: host.to_owned(),
        port: info.port,
        username: username.to_owned(),
        credentials,
    })
}

/// 私钥字段可以是文件路径，也可以是 PEM 内容。
fn private_key(info: &ConnectionInfo) -> Result<SshCredential, SshHostError> {
    let raw = info
        .private_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(SshHostError::MissingPrivateKey)?;
    let passphrase = info
        .private_key_passphrase
        .as_deref()
        .filter(|value| !value.is_empty());
    if raw.contains("-----BEGIN ") {
        return unlock(&info.id, raw, passphrase);
    }
    let path = expand_tilde(raw);
    let path = Path::new(&path);
    if !path.is_absolute() {
        return Err(SshHostError::RelativeKeyPath);
    }
    let text = read_private_key_file(path).map_err(|_| SshHostError::KeyFileUnreadable)?;
    unlock(&info.id, &text, passphrase)
}

type UnlockedKey = ([u8; 32], SshCredential);

/// 每台主机最近一次用口令解密的私钥，按主机 ID 保存。
///
/// 口令派生每次约需 0.2 秒，而 ES 每个请求都会重新解析主机。
/// 私钥内容或口令变化后摘要不同，不会用到旧结果。
static UNLOCKED_KEYS: LazyLock<Mutex<HashMap<String, UnlockedKey>>> =
    LazyLock::new(Default::default);

fn unlock(id: &str, text: &str, passphrase: Option<&str>) -> Result<SshCredential, SshHostError> {
    let decode = || {
        SshCredential::private_key_from_text(text, passphrase)
            .map_err(|_| SshHostError::KeyUnusable)
    };
    let Some(passphrase) = passphrase else {
        UNLOCKED_KEYS.lock().remove(id);
        return decode();
    };
    let digest: [u8; 32] = Sha256::new()
        .chain_update((passphrase.len() as u64).to_be_bytes())
        .chain_update(passphrase)
        .chain_update(text)
        .finalize()
        .into();
    if let Some((cached, credential)) = UNLOCKED_KEYS.lock().get(id) {
        if *cached == digest {
            return Ok(credential.clone());
        }
    }
    let credential = decode()?;
    UNLOCKED_KEYS
        .lock()
        .insert(id.to_owned(), (digest, credential.clone()));
    Ok(credential)
}

/// 各工作台隧道测试共用：把终端主机写入终端库，再经真实转换取回。
#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    use crate::shared::ssh_transport::test_server::{random_key, Require, TestServer};
    use crate::terminal::db::create_test_db;
    use crate::terminal::models::CreateConnectionRequest;
    use russh::keys::ssh_key::{Cipher, Kdf, LineEnding};
    use russh::keys::PrivateKey;

    pub(crate) const PASSWORD: &str = "account-password";
    pub(crate) const PASSPHRASE: &str = "key-passphrase";

    pub(crate) struct Case {
        pub name: &'static str,
        pub auth_type: AuthType,
        pub encrypted: bool,
    }

    impl Case {
        /// 服务端应当收到的全部密码；私钥口令不在其中。
        pub fn expected_passwords(&self) -> Vec<String> {
            match self.auth_type {
                AuthType::Key => Vec::new(),
                AuthType::Password | AuthType::KeyPassword => vec![PASSWORD.to_owned()],
            }
        }
    }

    pub(crate) fn cases() -> [Case; 5] {
        let case = |name, auth_type, encrypted| Case {
            name,
            auth_type,
            encrypted,
        };
        [
            case("密码", AuthType::Password, false),
            case("密钥无口令", AuthType::Key, false),
            case("密钥有口令", AuthType::Key, true),
            case("密钥 + 密码", AuthType::KeyPassword, false),
            case("密钥有口令 + 密码", AuthType::KeyPassword, true),
        ]
    }

    pub(crate) fn pem(key: &PrivateKey, passphrase: Option<&str>) -> String {
        let key = match passphrase {
            // 一轮派生即可覆盖解密路径，避免未优化的测试构建耗时过长。
            Some(passphrase) => {
                let kdf = Kdf::Bcrypt {
                    salt: vec![7; 16],
                    rounds: 1,
                };
                key.encrypt_with(Cipher::Aes256Ctr, kdf, 1, passphrase)
                    .unwrap()
            }
            None => key.clone(),
        };
        key.to_openssh(LineEnding::LF).unwrap().to_string()
    }

    pub(crate) fn save(db: &Database, edit: impl FnOnce(&mut CreateConnectionRequest)) -> String {
        let mut request = CreateConnectionRequest {
            name: "bastion".into(),
            host: "127.0.0.1".into(),
            port: 22,
            username: "ops".into(),
            auth_type: AuthType::Password,
            password: Some(PASSWORD.into()),
            private_key: None,
            private_key_passphrase: None,
            group_id: None,
            keepalive_interval_secs: 30,
            keepalive_max: 3,
            is_important: false,
        };
        edit(&mut request);
        connection::create(&db.0.lock(), &request).unwrap().id
    }

    pub(crate) fn test_database() -> Database {
        Database(Mutex::new(create_test_db()))
    }

    /// 启动只接受该认证方式的 SSH 服务端，并返回转换后的终端主机。
    ///
    /// 主机同时存有用不到的密码和口令，用于证明它们不会被发送。
    pub(crate) async fn start(case: &Case) -> (TestServer, SshHost) {
        let key = random_key();
        let public_key = key.public_key().clone();
        let server = TestServer::start(match case.auth_type {
            AuthType::Password => Require::Password(PASSWORD.into()),
            AuthType::Key => Require::Key(public_key),
            AuthType::KeyPassword => Require::KeyThenPassword(public_key, PASSWORD.into()),
        })
        .await;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("id_ed25519");
        std::fs::write(&path, pem(&key, case.encrypted.then_some(PASSPHRASE))).unwrap();
        let db = test_database();
        let id = save(&db, |request| {
            request.port = server.port;
            request.auth_type = case.auth_type.clone();
            request.private_key = Some(path.to_str().unwrap().into());
            request.private_key_passphrase = case.encrypted.then(|| PASSPHRASE.into());
        });
        (server, resolve_from(&db, &id).unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;
    use crate::shared::ssh_transport::test_server::random_key;

    fn identities(host: &SshHost) -> Vec<Vec<u8>> {
        host.credentials
            .iter()
            .map(SshCredential::identity)
            .collect()
    }

    #[test]
    fn inline_private_keys_are_supported_with_and_without_passphrase() {
        let key = random_key();
        let expected = [SshCredential::PrivateKey(std::sync::Arc::new(key.clone())).identity()];
        let db = test_database();
        for passphrase in [None, Some(PASSPHRASE)] {
            let id = save(&db, |request| {
                request.auth_type = AuthType::Key;
                request.private_key = Some(pem(&key, passphrase));
                request.private_key_passphrase = passphrase.map(str::to_owned);
            });
            assert_eq!(identities(&resolve_from(&db, &id).unwrap()), expected);
        }
    }

    #[test]
    fn unusable_hosts_report_why() {
        let key = random_key();
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing").display().to_string();
        let encrypted = pem(&key, Some(PASSPHRASE));
        type Edit<'a> = Box<dyn FnOnce(&mut crate::terminal::models::CreateConnectionRequest) + 'a>;
        let cases: Vec<(Edit, SshHostError)> = vec![
            (
                Box::new(|r| r.username = " ".into()),
                SshHostError::Incomplete,
            ),
            (
                Box::new(|r| r.password = None),
                SshHostError::MissingPassword,
            ),
            (
                Box::new(|r| r.password = Some(String::new())),
                SshHostError::MissingPassword,
            ),
            (
                Box::new(|r| r.auth_type = AuthType::Key),
                SshHostError::MissingPrivateKey,
            ),
            (
                Box::new(|r| {
                    r.auth_type = AuthType::KeyPassword;
                    r.private_key = Some(pem(&key, None));
                    r.password = None;
                }),
                SshHostError::MissingPassword,
            ),
            (
                Box::new(|r| {
                    r.auth_type = AuthType::Key;
                    r.private_key = Some("keys/id_ed25519".into());
                }),
                SshHostError::RelativeKeyPath,
            ),
            (
                Box::new(|r| {
                    r.auth_type = AuthType::Key;
                    r.private_key = Some(missing.clone());
                }),
                SshHostError::KeyFileUnreadable,
            ),
            (
                Box::new(|r| {
                    r.auth_type = AuthType::Key;
                    r.private_key = Some(encrypted.clone());
                }),
                SshHostError::KeyUnusable,
            ),
            (
                Box::new(|r| {
                    r.auth_type = AuthType::Key;
                    r.private_key = Some(encrypted.clone());
                    r.private_key_passphrase = Some("wrong".into());
                }),
                SshHostError::KeyUnusable,
            ),
        ];
        let db = test_database();
        for (edit, expected) in cases {
            let id = save(&db, edit);
            assert_eq!(resolve_from(&db, &id).unwrap_err(), expected);
        }
        let id = save(&db, |_| {});
        connection::delete(&db.0.lock(), &id).unwrap();
        assert_eq!(resolve_from(&db, &id).unwrap_err(), SshHostError::NotFound);
    }

    #[test]
    fn blank_account_password_leaves_only_the_private_key() {
        let db = test_database();
        let id = save(&db, |request| {
            request.auth_type = AuthType::KeyPassword;
            request.private_key = Some(pem(&random_key(), None));
            request.password = Some(String::new());
        });
        let host = resolve_from(&db, &id).unwrap();
        assert!(matches!(
            host.credentials.as_slice(),
            [SshCredential::PrivateKey(_)]
        ));
    }

    #[test]
    fn edited_keys_and_passphrases_never_use_the_previously_unlocked_key() {
        let (first, second) = (random_key(), random_key());
        let id = uuid::Uuid::new_v4().to_string();
        let first_pem = pem(&first, Some("one"));
        let unlocked = unlock(&id, &first_pem, Some("one")).unwrap();
        assert_eq!(
            unlock(&id, &first_pem, Some("one")).unwrap().identity(),
            unlocked.identity()
        );
        assert!(unlock(&id, &first_pem, Some("two")).is_err());
        assert!(unlock(&id, &first_pem, None).is_err());
        assert_ne!(
            unlock(&id, &pem(&second, Some("one")), Some("one"))
                .unwrap()
                .identity(),
            unlocked.identity()
        );
    }

    #[test]
    fn debug_output_and_errors_do_not_contain_credentials() {
        let db = test_database();
        let key = pem(&random_key(), Some(PASSPHRASE));
        let id = save(&db, |request| {
            request.auth_type = AuthType::KeyPassword;
            request.private_key = Some(key.clone());
            request.private_key_passphrase = Some(PASSPHRASE.into());
        });
        let output = format!("{:?}", resolve_from(&db, &id).unwrap());
        assert!(output.contains("Password(***)"), "{output}");
        for secret in [PASSWORD, PASSPHRASE, key.lines().nth(1).unwrap()] {
            assert!(!output.contains(secret), "{output}");
        }
    }

    #[tokio::test]
    async fn resolve_reads_the_registered_database() {
        use tauri::Manager;
        let app = tauri::test::mock_app();
        let hosts = provider(app.handle());
        // 终端库未登记，即终端工作台未能启动。
        let error = hosts.resolve("any").await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "终端工作台未能启动，无法读取 SSH 主机。请解决启动问题并重新启动后再试。"
        );
        assert_eq!(
            hosts.known_hosts_path().unwrap(),
            app.path().app_data_dir().unwrap().join("known_hosts")
        );
        let db = test_database();
        let id = save(&db, |request| request.host = " bastion.internal ".into());
        app.manage(db);
        let host = hosts.resolve(&format!(" {id} ")).await.unwrap();
        assert_eq!(
            (host.host.as_str(), host.port, host.username.as_str()),
            ("bastion.internal", 22, "ops")
        );
        assert_eq!(
            hosts.resolve("deleted").await.unwrap_err(),
            SshHostError::NotFound
        );
    }
}
