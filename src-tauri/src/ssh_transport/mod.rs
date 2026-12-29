//! 共享 SSH 传输层：DB / Redis / ES 三个工作台的隧道统一基于 russh。
//!
//! 本模块只负责 TCP 建连、握手、认证与通道（direct-tcpip / exec），
//! 不决定是否信任主机密钥：握手完成后由调用方按各自的信任存储校验
//! [`Handshake::server_key`]，确认可信后才调用 [`Handshake::authenticate`]
//! 发送凭据。这样各工作台的信任语义（自动信任首见主机、弹窗确认、指纹固定）
//! 保持不变，而算法协商、认证方式与 keepalive 行为只有一份实现。

mod auth;
mod client;
mod forward;
mod host;
pub(crate) mod known_hosts;
#[cfg(test)]
pub(crate) mod test_server;

pub(crate) use auth::{read_private_key_file, SshCredential};
pub(crate) use client::{ConnectOptions, Handshake, SshClient, SshError};
pub(crate) use forward::{ChannelOpener, LocalForward, ProxyStream};
pub(crate) use host::{SshHost, SshHostError};
