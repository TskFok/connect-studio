//! 终端工作台 SSH 主机桥接：为数据库工作台 SSH 隧道动态解析 `terminal.db` 中的加密凭据。

use std::borrow::Cow;
use std::sync::OnceLock;
use tauri::{AppHandle, Manager};

use crate::db_ws::models::types::SshConfig;
use crate::terminal::db::{self, Database};
use crate::terminal::models::{AuthType, ConnectionInfo};

static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

pub(crate) fn init_app_handle(app_handle: AppHandle) {
    let _ = APP_HANDLE.set(app_handle);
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

pub(crate) fn terminal_connection_to_db_ssh(info: &ConnectionInfo) -> Result<SshConfig, String> {
    let host = info.host.trim().to_owned();
    let username = info.username.trim().to_owned();
    if host.is_empty() || info.port == 0 || username.is_empty() {
        return Err("所选终端 SSH 主机配置不完整".to_string());
    }

    let (password, private_key_path) = match info.auth_type {
        AuthType::Password => {
            let password = info
                .password
                .as_deref()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| "所选终端 SSH 主机缺少密码凭据".to_string())?;
            (Some(password.to_owned()), None)
        }
        AuthType::Key => {
            let raw_key = info
                .private_key
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| "所选终端 SSH 主机缺少私钥配置".to_string())?;
            if raw_key.contains("-----BEGIN ") {
                return Err(
                    "所选终端 SSH 主机使用内联私钥内容，请改为配置私钥文件路径或手动配置 SSH"
                        .to_string(),
                );
            }
            let expanded = expand_home_path(raw_key);
            if !std::path::Path::new(&expanded).is_absolute() {
                return Err("所选终端 SSH 主机的私钥路径必须是绝对路径".to_string());
            }
            (None, Some(expanded))
        }
        AuthType::KeyPassword => {
            let raw_key = info
                .private_key
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| "所选终端 SSH 主机缺少私钥配置".to_string())?;
            if raw_key.contains("-----BEGIN ") {
                return Err(
                    "所选终端 SSH 主机使用内联私钥内容，请改为配置私钥文件路径或手动配置 SSH"
                        .to_string(),
                );
            }
            let expanded = expand_home_path(raw_key);
            if !std::path::Path::new(&expanded).is_absolute() {
                return Err("所选终端 SSH 主机的私钥路径必须是绝对路径".to_string());
            }
            let passphrase = info
                .private_key_passphrase
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(str::to_owned);
            (passphrase, Some(expanded))
        }
    };

    Ok(SshConfig {
        host,
        port: info.port,
        username,
        password,
        private_key_path,
        terminal_ssh_connection_id: Some(info.id.clone()),
    })
}

/// 若 SSH 配置绑定了终端 SSH 主机 ID，则从 `terminal.db` 动态解密并填充真实 SSH 凭据。
pub(crate) fn resolve_ssh_config(ssh: &SshConfig) -> Result<Cow<'_, SshConfig>, String> {
    let Some(ref terminal_id) = ssh.terminal_ssh_connection_id else {
        return Ok(Cow::Borrowed(ssh));
    };
    let trimmed = terminal_id.trim();
    if trimmed.is_empty() {
        return Ok(Cow::Borrowed(ssh));
    }

    let app = APP_HANDLE
        .get()
        .ok_or_else(|| "数据库工作台尚未初始化，无法读取终端 SSH 主机".to_string())?;
    let db = app
        .try_state::<Database>()
        .ok_or_else(|| "终端工作台主机库尚未初始化".to_string())?;
    let conn = db.0.lock();
    let info = db::connection::get_by_id(&conn, trimmed)
        .map_err(|e| format!("读取终端 SSH 主机失败: {e}"))?
        .ok_or_else(|| "绑定的终端 SSH 主机不存在或已被删除，请在连接配置中重新选择".to_string())?;

    Ok(Cow::Owned(terminal_connection_to_db_ssh(&info)?))
}

/// 若连接配置绑定了终端 SSH 主机，返回终端工作台共享的 `app_data_dir/known_hosts` 路径。
pub(crate) fn terminal_known_hosts_path() -> Option<std::path::PathBuf> {
    let app = APP_HANDLE.get()?;
    let data_dir = app.path().app_data_dir().ok()?;
    Some(data_dir.join("known_hosts"))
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
    fn maps_terminal_password_connection_to_db_ssh() {
        let info = sample_info(AuthType::Password);
        let ssh = terminal_connection_to_db_ssh(&info).unwrap();
        assert_eq!(
            ssh.terminal_ssh_connection_id.as_deref(),
            Some("term-ssh-1")
        );
        assert_eq!(ssh.host, "10.0.0.5");
        assert_eq!(ssh.port, 2222);
        assert_eq!(ssh.username, "ops");
        assert_eq!(ssh.password.as_deref(), Some("secret-pw"));
        assert!(ssh.private_key_path.is_none());
    }

    #[test]
    fn maps_terminal_key_and_passphrase_connection_to_db_ssh() {
        let info = sample_info(AuthType::KeyPassword);
        let ssh = terminal_connection_to_db_ssh(&info).unwrap();
        assert_eq!(
            ssh.private_key_path.as_deref(),
            Some(test_key_path().as_str())
        );
        assert_eq!(ssh.password.as_deref(), Some("key-pass"));
    }

    #[test]
    fn passthrough_manual_ssh_config_without_terminal_id() {
        let manual = SshConfig {
            host: "10.0.0.9".into(),
            port: 22,
            username: "root".into(),
            password: Some("pw".into()),
            private_key_path: None,
            terminal_ssh_connection_id: None,
        };
        let resolved = resolve_ssh_config(&manual).unwrap();
        assert_eq!(resolved.host, "10.0.0.9");
        assert_eq!(resolved.password.as_deref(), Some("pw"));
    }
}
