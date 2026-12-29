//! 终端工作台的 known_hosts 位置，数据库、Redis 与 ES 复用终端主机时共用此文件。
//!
//! 解析、校验、写入与加锁都在 `shared::ssh_transport::known_hosts`。

use std::path::PathBuf;
use tauri::{AppHandle, Manager, Runtime};

pub(crate) fn app_known_hosts_path<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|directory| directory.join("known_hosts"))
        .map_err(|error| format!("无法确定 SSHX 主机密钥缓存目录：{error}"))
}

/// 连接前读取该主机的信任记录；文件中有格式错误的记录时返回错误。
pub(crate) async fn load_known_host(
    app: &AppHandle,
    host: &str,
    port: u16,
) -> Result<crate::shared::ssh_transport::known_hosts::KnownHost, String> {
    use crate::shared::ssh_transport::known_hosts::{ensure_known_hosts_file, KnownHost};
    let path = app_known_hosts_path(app)?;
    let host = host.to_owned();
    tokio::task::spawn_blocking(move || {
        ensure_known_hosts_file(&path)?;
        KnownHost::load(&path, &host, port)
    })
    .await
    .map_err(|error| format!("读取 SSH 主机密钥缓存失败：{error}"))?
    .map_err(String::from)
}
