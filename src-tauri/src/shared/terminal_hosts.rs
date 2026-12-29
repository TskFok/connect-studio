//! 复用终端工作台已保存的 SSH 主机。
//!
//! 这是唯一的跨工作台业务能力：数据库、Redis 与 ES 只依赖此处的接口，
//! 由终端工作台实现（`terminal::tunnel_host`），启动时注入。

use super::ssh_transport::{SshHost, SshHostError};
use futures_util::future::BoxFuture;
use std::path::PathBuf;

/// 终端工作台启动失败时，其他工作台读取 SSH 主机统一给出的原因，可直接展示给用户。
pub(crate) const TERMINAL_UNAVAILABLE: &str =
    "终端工作台未能启动，无法读取 SSH 主机。请解决启动问题并重新启动后再试。";

pub(crate) trait TerminalHosts: Send + Sync {
    /// 读取主机并转换为隧道可用的凭据。
    /// 终端工作台不可用时返回 [`SshHostError::Unavailable`]，原因为 [`TERMINAL_UNAVAILABLE`]。
    fn resolve<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<SshHost, SshHostError>>;

    /// 终端主机共用的 `known_hosts` 路径，与终端工作台能否启动无关。
    fn known_hosts_path(&self) -> Result<PathBuf, String>;
}
