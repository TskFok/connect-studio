//! SSHX 独立主机密钥缓存，所有路径都由应用数据目录显式提供。
//!
//! 解析、校验与清除逻辑位于共享的 `ssh_transport::known_hosts`，DB 隧道复用同一实现。

use std::path::PathBuf;
use tauri::Manager;

pub(crate) use crate::ssh_transport::known_hosts::{
    clear_host_keys, ensure_known_hosts_file, host_key_target, matches_target,
};

// 保存与清除共享这把锁；必须在用户确认之后加锁，不能跨弹窗等待。
pub(crate) static KNOWN_HOSTS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) fn app_known_hosts_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|directory| directory.join("known_hosts"))
        .map_err(|error| format!("无法确定 SSHX 主机密钥缓存目录：{error}"))
}
