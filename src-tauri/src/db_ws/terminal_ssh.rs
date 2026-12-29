//! 终端工作台 SSH 主机桥接：数据库隧道复用终端主机时，凭据由 `terminal::tunnel_host` 解析。

use std::sync::OnceLock;
use tauri::{AppHandle, Manager};

use crate::db_ws::models::types::SshConfig;
use crate::ssh_transport::SshHost;

static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

pub(crate) fn init_app_handle(app_handle: AppHandle) {
    let _ = APP_HANDLE.set(app_handle);
}

/// SSH 配置绑定的终端主机 ID；手动填写的配置返回 `None`。
pub(crate) fn bound_host_id(ssh: &SshConfig) -> Option<&str> {
    ssh.terminal_ssh_connection_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

pub(crate) async fn resolve_host(id: &str) -> Result<SshHost, String> {
    let app = APP_HANDLE
        .get()
        .ok_or_else(|| "数据库工作台尚未初始化，无法读取终端 SSH 主机".to_string())?;
    crate::terminal::tunnel_host::resolve(app, id)
        .await
        .map_err(|error| error.to_string())
}

/// 若连接配置绑定了终端 SSH 主机，返回终端工作台共享的 `app_data_dir/known_hosts` 路径。
pub(crate) fn terminal_known_hosts_path() -> Option<std::path::PathBuf> {
    let app = APP_HANDLE.get()?;
    let data_dir = app.path().app_data_dir().ok()?;
    Some(data_dir.join("known_hosts"))
}
