//! 终端工作台 SSH 主机桥接：数据库隧道复用终端主机时，凭据与信任记录都来自 [`TerminalHosts`]。

use std::sync::{Arc, OnceLock};

use crate::db_ws::models::types::SshConfig;
use crate::shared::{ssh_transport::SshHost, terminal_hosts::TerminalHosts};

static TERMINAL_HOSTS: OnceLock<Arc<dyn TerminalHosts>> = OnceLock::new();

pub(crate) fn init_terminal_hosts(hosts: Arc<dyn TerminalHosts>) {
    let _ = TERMINAL_HOSTS.set(hosts);
}

/// SSH 配置绑定的终端主机 ID；手动填写的配置返回 `None`。
pub(crate) fn bound_host_id(ssh: &SshConfig) -> Option<&str> {
    ssh.terminal_ssh_connection_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

pub(crate) async fn resolve_host(id: &str) -> Result<SshHost, String> {
    let hosts = TERMINAL_HOSTS
        .get()
        .ok_or_else(|| "数据库工作台尚未初始化，无法读取终端 SSH 主机".to_string())?;
    hosts.resolve(id).await.map_err(|error| error.to_string())
}

/// 终端工作台共用的 known_hosts 路径。
pub(crate) fn terminal_known_hosts_path() -> Result<std::path::PathBuf, String> {
    let hosts = TERMINAL_HOSTS
        .get()
        .ok_or_else(|| "数据库工作台尚未初始化，无法读取终端主机信任记录".to_string())?;
    hosts.known_hosts_path()
}
