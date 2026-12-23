//! 终端工作台 SSH 主机桥接：为 Redis SSH 隧道动态解析 `terminal.db` 中的加密凭据。

use std::sync::Arc;

use tauri::{AppHandle, Manager};

use crate::redis_ws::{
    domain::{SshAuthMethod, SshConfig},
    error::AppError,
    persistence::ConnectionSecrets,
};
use crate::terminal::db::{self, Database};
use crate::terminal::models::{AuthType, ConnectionInfo};

pub trait TerminalSshResolver: Send + Sync {
    fn resolve(&self, connection_id: &str) -> Result<(SshConfig, ConnectionSecrets), AppError>;
}

pub struct AppHandleTerminalSshResolver {
    app_handle: AppHandle,
}

impl AppHandleTerminalSshResolver {
    pub fn new(app_handle: AppHandle) -> Self {
        Self { app_handle }
    }
}

fn expand_home_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        let home = std::env::var("HOME")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| {
                std::env::var("USERPROFILE")
                    .ok()
                    .filter(|value| !value.is_empty())
            });
        if let Some(home) = home {
            if trimmed == "~" {
                return home;
            }
            return format!("{home}/{}", &trimmed[2..]);
        }
    }
    trimmed.to_string()
}

pub(crate) fn terminal_connection_to_redis_ssh(
    info: &ConnectionInfo,
) -> Result<(SshConfig, ConnectionSecrets), AppError> {
    let host = info.host.trim().to_owned();
    let username = info.username.trim().to_owned();
    if host.is_empty() || info.port == 0 || username.is_empty() {
        return Err(AppError::SshTunnelFailed);
    }

    let mut secrets = ConnectionSecrets::default();
    let (auth_method, has_password, has_private_key, has_passphrase, has_identity_file) =
        match info.auth_type {
            AuthType::Password => {
                let password = info
                    .password
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .ok_or(AppError::SshTunnelFailed)?;
                secrets.ssh_password = Some(password.to_owned());
                (SshAuthMethod::Password, true, false, false, false)
            }
            AuthType::Key => {
                let raw_key = info
                    .private_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or(AppError::SshTunnelFailed)?;
                if raw_key.contains("-----BEGIN ") {
                    secrets.ssh_private_key = Some(raw_key.to_owned());
                    (SshAuthMethod::PrivateKey, false, true, false, false)
                } else {
                    let expanded = expand_home_path(raw_key);
                    if !std::path::Path::new(&expanded).is_absolute() {
                        return Err(AppError::SshTunnelFailed);
                    }
                    secrets.ssh_identity_file = Some(expanded);
                    (SshAuthMethod::PrivateKey, false, false, false, true)
                }
            }
            AuthType::KeyPassword => {
                let raw_key = info
                    .private_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or(AppError::SshTunnelFailed)?;
                let passphrase = info
                    .private_key_passphrase
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned);
                secrets.ssh_passphrase = passphrase.clone();
                if raw_key.contains("-----BEGIN ") {
                    secrets.ssh_private_key = Some(raw_key.to_owned());
                    (
                        SshAuthMethod::PrivateKey,
                        false,
                        true,
                        passphrase.is_some(),
                        false,
                    )
                } else {
                    let expanded = expand_home_path(raw_key);
                    if !std::path::Path::new(&expanded).is_absolute() {
                        return Err(AppError::SshTunnelFailed);
                    }
                    secrets.ssh_identity_file = Some(expanded);
                    (
                        SshAuthMethod::PrivateKey,
                        false,
                        false,
                        passphrase.is_some(),
                        true,
                    )
                }
            }
        };

    let config = SshConfig {
        terminal_ssh_connection_id: Some(info.id.clone()),
        host,
        port: info.port,
        username,
        auth_method,
        has_password,
        has_private_key,
        has_passphrase,
        has_identity_file,
        has_known_hosts_file: false,
        legacy_identity_file: None,
        legacy_known_hosts_file: None,
    };
    config.validate()?;
    Ok((config, secrets))
}

impl TerminalSshResolver for AppHandleTerminalSshResolver {
    fn resolve(&self, connection_id: &str) -> Result<(SshConfig, ConnectionSecrets), AppError> {
        let trimmed = connection_id.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidConnection);
        }
        let db = self
            .app_handle
            .try_state::<Database>()
            .ok_or(AppError::SshTunnelFailed)?;
        let conn = db.0.lock();
        let info = db::connection::get_by_id(&conn, trimmed)
            .map_err(|_| AppError::SshTunnelFailed)?
            .ok_or(AppError::SshTunnelFailed)?;
        terminal_connection_to_redis_ssh(&info)
    }
}

pub fn app_handle_resolver(app_handle: AppHandle) -> Arc<dyn TerminalSshResolver> {
    Arc::new(AppHandleTerminalSshResolver::new(app_handle))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 各平台上都是绝对路径的私钥路径，文件无需存在。
    fn test_key_path() -> String {
        std::env::temp_dir()
            .join("test_id_ed25519")
            .to_string_lossy()
            .into_owned()
    }

    fn sample_info(auth_type: AuthType) -> ConnectionInfo {
        ConnectionInfo {
            id: "term-ssh-1".into(),
            name: "bastion".into(),
            host: "10.0.0.5".into(),
            port: 2222,
            username: "ops".into(),
            auth_type,
            password: Some("secret-pw".into()),
            private_key: Some(test_key_path()),
            private_key_passphrase: Some("key-pass".into()),
            group_id: None,
            sort_order: 0,
            is_important: false,
            keepalive_interval_secs: 0,
            keepalive_max: 0,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn maps_terminal_password_connection_to_redis_ssh() {
        let info = sample_info(AuthType::Password);
        let (config, secrets) = terminal_connection_to_redis_ssh(&info).unwrap();
        assert_eq!(
            config.terminal_ssh_connection_id.as_deref(),
            Some("term-ssh-1")
        );
        assert_eq!(config.host, "10.0.0.5");
        assert_eq!(config.port, 2222);
        assert_eq!(config.username, "ops");
        assert_eq!(config.auth_method, SshAuthMethod::Password);
        assert!(config.has_password);
        assert_eq!(secrets.ssh_password.as_deref(), Some("secret-pw"));
        assert!(secrets.ssh_identity_file.is_none());
    }

    #[test]
    fn maps_terminal_key_and_passphrase_connection_to_redis_ssh() {
        let info = sample_info(AuthType::KeyPassword);
        let (config, secrets) = terminal_connection_to_redis_ssh(&info).unwrap();
        assert_eq!(config.auth_method, SshAuthMethod::PrivateKey);
        assert!(config.has_identity_file);
        assert!(config.has_passphrase);
        assert_eq!(
            secrets.ssh_identity_file.as_deref(),
            Some(test_key_path().as_str())
        );
        assert_eq!(secrets.ssh_passphrase.as_deref(), Some("key-pass"));
    }

    #[test]
    fn maps_inline_pem_private_key_to_memory_secret() {
        let mut info = sample_info(AuthType::Key);
        info.private_key = Some(
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----".into(),
        );
        let (config, secrets) = terminal_connection_to_redis_ssh(&info).unwrap();
        assert!(config.has_private_key);
        assert!(!config.has_identity_file);
        assert!(secrets.ssh_private_key.is_some());
    }
}
