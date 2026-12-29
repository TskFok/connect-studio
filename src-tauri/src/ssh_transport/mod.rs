//! 共享 SSH 传输层：DB / Redis / ES 三个工作台的隧道统一基于 russh。
//!
//! 本模块只负责 TCP 建连、握手、认证与通道（direct-tcpip / exec），
//! 握手时不决定是否信任主机密钥：完成后由调用方校验 [`Handshake::server_key`]，
//! 确认可信后才调用 [`Handshake::authenticate`] 发送凭据。
//!
//! 复用终端主机时，各工作台都以 [`known_hosts`] 判断；手动填写的主机使用各自的
//! 信任记录。未知主机如何处理（自动记录或请用户确认）由工作台决定。

mod auth;
mod client;
mod forward;
mod host;
pub(crate) mod known_hosts;
#[cfg(test)]
pub(crate) mod test_server;

pub(crate) use auth::{read_private_key_file, SshCredential};
#[cfg(not(target_os = "macos"))]
pub(crate) use client::host_key_preference;
pub(crate) use client::{ConnectOptions, Handshake, SshClient, SshError};
pub(crate) use forward::{ChannelOpener, LocalForward, ProxyStream};
pub(crate) use host::{SshHost, SshHostError};
