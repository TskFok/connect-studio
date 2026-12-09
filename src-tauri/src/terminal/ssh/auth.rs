use crate::terminal::models::AuthType;
#[cfg(not(target_os = "macos"))]
use russh::keys::key::PrivateKeyWithHashAlg;
#[cfg(not(target_os = "macos"))]
use russh::keys::{decode_secret_key, PrivateKey};
use std::path::Path;
#[cfg(not(target_os = "macos"))]
use std::sync::Arc;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum AuthError {
    #[error("authentication failed: {0}")]
    Failed(String),
    #[error("invalid key: {0}")]
    #[cfg(not(target_os = "macos"))]
    InvalidKey(String),
    #[error("failed to read key file: {0}")]
    FileReadError(String),
}

#[derive(Debug)]
pub enum AuthMethod {
    Password(String),
    /// macOS：使用系统 OpenSSH，仅传递密钥路径。
    #[cfg(target_os = "macos")]
    KeyFile(String),
    /// macOS：公钥认证后再使用账号密码（如堡垒机密钥+密码双因子）。
    #[cfg(target_os = "macos")]
    KeyAndPassword {
        key_path: String,
        password: String,
    },
    #[cfg(not(target_os = "macos"))]
    PublicKey(PrivateKeyWithHashAlg),
    /// 非 macOS：公钥认证后再尝试密码 / keyboard-interactive。
    #[cfg(not(target_os = "macos"))]
    KeyAndPassword {
        public_key: PrivateKeyWithHashAlg,
        password: String,
    },
}

impl AuthMethod {
    /// 供 keyboard-interactive 或 OpenSSH PTY 自动填入账号密码。
    pub fn password_for_ki(&self) -> Option<&str> {
        match self {
            AuthMethod::Password(p) => Some(p),
            AuthMethod::KeyAndPassword { password, .. } => Some(password),
            _ => None,
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn load_key_from_path(
    key_path: &str,
    passphrase: Option<&str>,
) -> Result<(String, PrivateKeyWithHashAlg), AuthError> {
    let expanded = expand_tilde(key_path);
    let path = Path::new(&expanded);

    if !path.exists() {
        return Err(AuthError::FileReadError(format!(
            "key file not found: {}",
            key_path
        )));
    }

    let key_content = std::fs::read_to_string(path)
        .map_err(|e| AuthError::FileReadError(format!("{}: {}", key_path, e)))?;

    let key_pair = if let Some(phrase) = passphrase {
        decode_secret_key(&key_content, Some(phrase))
            .map_err(|e| AuthError::InvalidKey(e.to_string()))?
    } else {
        decode_secret_key(&key_content, None).map_err(|e| AuthError::InvalidKey(e.to_string()))?
    };
    let key_pair = prefer_ssh_rsa_for_rsa_key(Arc::new(key_pair));
    Ok((expanded, key_pair))
}

pub fn prepare_auth(
    auth_type: &AuthType,
    password: Option<&str>,
    private_key_path: Option<&str>,
    passphrase: Option<&str>,
) -> Result<AuthMethod, AuthError> {
    match auth_type {
        AuthType::Password => {
            let pwd =
                password.ok_or_else(|| AuthError::Failed("password is required".to_string()))?;
            Ok(AuthMethod::Password(pwd.to_string()))
        }
        AuthType::Key => {
            let key_path = private_key_path
                .ok_or_else(|| AuthError::Failed("private key path is required".to_string()))?;

            #[cfg(target_os = "macos")]
            {
                let expanded = expand_tilde(key_path);
                let path = Path::new(&expanded);
                if !path.exists() {
                    return Err(AuthError::FileReadError(format!(
                        "key file not found: {}",
                        key_path
                    )));
                }
                let _ = passphrase;
                Ok(AuthMethod::KeyFile(expanded))
            }

            #[cfg(not(target_os = "macos"))]
            {
                let (expanded, key_pair) = load_key_from_path(key_path, passphrase)?;
                let _ = expanded;
                Ok(AuthMethod::PublicKey(key_pair))
            }
        }
        AuthType::KeyPassword => {
            let key_path = private_key_path
                .ok_or_else(|| AuthError::Failed("private key path is required".to_string()))?;
            let pwd =
                password.ok_or_else(|| AuthError::Failed("password is required".to_string()))?;

            #[cfg(target_os = "macos")]
            {
                let expanded = expand_tilde(key_path);
                let path = Path::new(&expanded);
                if !path.exists() {
                    return Err(AuthError::FileReadError(format!(
                        "key file not found: {}",
                        key_path
                    )));
                }
                Ok(AuthMethod::KeyAndPassword {
                    key_path: expanded,
                    password: pwd.to_string(),
                })
            }

            #[cfg(not(target_os = "macos"))]
            {
                let (_expanded, key_pair) = load_key_from_path(key_path, passphrase)?;
                Ok(AuthMethod::KeyAndPassword {
                    public_key: key_pair,
                    password: pwd.to_string(),
                })
            }
        }
    }
}

/// RSA 公钥认证时改用 `ssh-rsa`（SHA1）签名，以兼容仅启用旧版 RSA 签名的堡垒机/ssh 服务。
#[cfg(not(target_os = "macos"))]
fn prefer_ssh_rsa_for_rsa_key(key: Arc<PrivateKey>) -> PrivateKeyWithHashAlg {
    if key.algorithm().is_rsa() {
        // russh 0.60：`hash_alg: None` 表示 legacy `ssh-rsa`（SHA-1）
        PrivateKeyWithHashAlg::new(key, None)
    } else {
        PrivateKeyWithHashAlg::new(key, None)
    }
}

fn expand_tilde(path: &str) -> String {
    if path.starts_with("~/") || path == "~" {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            let home = home.to_string_lossy();
            return if path == "~" {
                home.to_string()
            } else {
                format!("{}{}", home, &path[1..])
            };
        }
    }
    path.to_string()
}

#[cfg(not(target_os = "macos"))]
pub struct ClientHandler {
    host: String,
    port: u16,
    host_key_prompt_app: Option<tauri::AppHandle>,
    host_key_cancellation: super::host_key_prompt::cancellation::HostKeyCancellation,
}

#[cfg(not(target_os = "macos"))]
impl ClientHandler {
    pub fn new(host: String, port: u16) -> Self {
        Self {
            host,
            port,
            host_key_prompt_app: None,
            host_key_cancellation: super::host_key_prompt::cancellation::HostKeyCancellation::new(),
        }
    }

    /// 在 connect future 所属命令中持有；成功完成连接后 disarm，取消/超时则直接 drop。
    pub fn host_key_cancellation_guard(
        &self,
    ) -> super::host_key_prompt::cancellation::HostKeyCancellationGuard {
        self.host_key_cancellation.guard()
    }

    pub fn with_host_key_prompt(mut self, app: tauri::AppHandle) -> Self {
        self.host_key_prompt_app = Some(app);
        self
    }
}

#[cfg(not(target_os = "macos"))]
impl russh::client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // 现有 known_hosts 验证只支持普通主机公钥，不能将证书降为裸公钥后信任。
        let russh::keys::PublicKeyOrCertificate::PublicKey {
            key: server_public_key,
            ..
        } = server_public_key
        else {
            return Ok(false);
        };
        if let Some(app) = &self.host_key_prompt_app {
            super::host_key::verify_or_confirm_server_key(
                app,
                &self.host,
                self.port,
                server_public_key,
                &self.host_key_cancellation,
            )
            .await
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "未配置 SSHX 主机密钥缓存，已拒绝连接。",
            )
            .into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    const RSA_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\n\
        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\n\
        -----END OPENSSH PRIVATE KEY-----";

    #[cfg(not(target_os = "macos"))]
    const ED25519_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\n\
        b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\n\
        QyNTUxOQAAACB2lQXaehRqHJKxEHYc1aAaOHAXEZpdH3M8249EM7wdNgAAAKg/waNvP8Gj\n\
        bwAAAAtzc2gtZWQyNTUxOQAAACB2lQXaehRqHJKxEHYc1aAaOHAXEZpdH3M8249EM7wdNg\n\
        AAAECGtGcOTFuji1MzIxujURdzGHWIkQgtXkBOndI8g1Po0naVBdp6FGockrEQdhzVoBo4\n\
        cBcRml0fczzbj0QzvB02AAAAInVzaG9wYWxAeWFuZ3lpLWRlTWFjQm9vay1Qcm8ubG9jYW\n\
        wBAgM=\n\
        -----END OPENSSH PRIVATE KEY-----";

    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn server_key_callback_rejects_certificates_without_trusting_the_embedded_key() {
        use russh::client::Handler;
        use russh::keys::ssh_key::certificate::{Builder, CertType};

        let key = decode_secret_key(ED25519_KEY, None).unwrap();
        let mut builder = Builder::new(
            vec![0; 32],
            key.public_key().key_data().clone(),
            0,
            u64::MAX,
        )
        .unwrap();
        builder.cert_type(CertType::Host).unwrap();
        builder.valid_principal("known.example").unwrap();
        let certificate = builder.sign(&key).unwrap();
        let mut handler = ClientHandler::new("known.example".into(), 22);

        assert!(!handler
            .check_server_key(&russh::keys::PublicKeyOrCertificate::Certificate(
                certificate
            ))
            .await
            .unwrap());
    }

    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn server_key_callback_rejects_plain_keys_without_app_trust_store() {
        use russh::client::Handler;

        let key = decode_secret_key(ED25519_KEY, None).unwrap();
        let mut handler = ClientHandler::new("known.example".into(), 22);
        let error = handler
            .check_server_key(&key.public_key().clone().into())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("未配置 SSHX 主机密钥缓存"));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn rsa_keypair_coerced_to_ssh_rsa_name() {
        let pk = decode_secret_key(RSA_KEY, None).expect("rsa key");
        assert!(pk.algorithm().is_rsa());
        let wrapped = prefer_ssh_rsa_for_rsa_key(Arc::new(pk));
        assert_eq!(wrapped.algorithm().as_str(), "ssh-rsa");
        assert_eq!(wrapped.hash_alg(), None);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn ed25519_unchanged_by_rsa_coercion() {
        let kp = decode_secret_key(ED25519_KEY, None).expect("ed25519 key");
        let expected = kp.algorithm();
        let wrapped = prefer_ssh_rsa_for_rsa_key(Arc::new(kp));
        assert_eq!(wrapped.algorithm(), expected);
    }

    #[test]
    fn test_prepare_auth_key_password_missing_password() {
        let result = prepare_auth(
            &AuthType::KeyPassword,
            None,
            Some("/nonexistent/path/to/key"),
            None,
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_prepare_auth_key_password_missing_key() {
        let result = prepare_auth(&AuthType::KeyPassword, Some("pwd"), None, None);
        assert!(result.is_err());
    }

    #[test]
    fn test_password_for_ki() {
        let pw = AuthMethod::Password("secret".into());
        assert_eq!(pw.password_for_ki(), Some("secret"));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn test_prepare_auth_key_password_with_rsa_key() {
        let dir = std::env::temp_dir().join(format!("sshx-kp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key_path = dir.join("id_rsa");
        std::fs::write(&key_path, RSA_KEY).unwrap();
        let r = prepare_auth(
            &AuthType::KeyPassword,
            Some("account-pwd"),
            Some(key_path.to_str().unwrap()),
            None,
        );
        assert!(matches!(r, Ok(AuthMethod::KeyAndPassword { .. })));
        if let Ok(AuthMethod::KeyAndPassword { password, .. }) = r {
            assert_eq!(password, "account-pwd");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_prepare_key_password_returns_path_and_password() {
        let p = std::env::temp_dir().join(format!("sshx-kp-key-{}", std::process::id()));
        std::fs::write(&p, "x").unwrap();
        let r = prepare_auth(
            &AuthType::KeyPassword,
            Some("account-pwd"),
            Some(p.to_str().unwrap()),
            None,
        );
        assert!(matches!(r, Ok(AuthMethod::KeyAndPassword { .. })));
        if let Ok(AuthMethod::KeyAndPassword { password, key_path }) = r {
            assert_eq!(password, "account-pwd");
            assert!(key_path.ends_with(p.file_name().unwrap().to_str().unwrap()));
        }
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn test_expand_tilde() {
        let expanded = expand_tilde("~/test/path");
        assert!(!expanded.starts_with("~/"));
        assert!(expanded.ends_with("/test/path"));
    }

    #[test]
    fn test_expand_tilde_no_tilde() {
        let path = "/absolute/path/to/key";
        assert_eq!(expand_tilde(path), path);
    }

    #[test]
    fn test_prepare_auth_password() {
        let result = prepare_auth(&AuthType::Password, Some("mypassword"), None, None);
        assert!(result.is_ok());
    }

    #[test]
    fn test_prepare_auth_password_missing() {
        let result = prepare_auth(&AuthType::Password, None, None, None);
        assert!(result.is_err());
    }

    #[test]
    fn test_prepare_auth_key_missing_path() {
        let result = prepare_auth(&AuthType::Key, None, None, None);
        assert!(result.is_err());
    }

    #[test]
    fn test_prepare_auth_key_nonexistent_file() {
        let result = prepare_auth(&AuthType::Key, None, Some("/nonexistent/path/to/key"), None);
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(err_msg.contains("not found"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_prepare_key_returns_path() {
        let p = std::env::temp_dir().join(format!("sshx-auth-key-{}", std::process::id()));
        std::fs::write(&p, "x").unwrap();
        let r = prepare_auth(&AuthType::Key, None, Some(p.to_str().unwrap()), None);
        assert!(matches!(r, Ok(AuthMethod::KeyFile(_))));
        let _ = std::fs::remove_file(&p);
    }
}
