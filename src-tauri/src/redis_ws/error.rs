use std::borrow::Cow;

use serde::ser::{Serialize, SerializeStruct, Serializer};
use thiserror::Error;

use crate::shared::ssh_transport::{known_hosts::KnownHostsError, SshHostError};
use crate::shared::terminal_hosts::TERMINAL_UNAVAILABLE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionFailureReason {
    Refused,
    Timeout,
    DnsResolution,
    NetworkUnreachable,
    Closed,
    TlsCertificate,
    TlsHandshake,
    TlsTimeout,
    Protocol,
    PermissionDenied,
    ServerUnavailable,
}

impl ConnectionFailureReason {
    fn diagnostics(self) -> &'static str {
        match self {
            Self::Refused => "TCP 连接被拒绝。请确认 Redis 已启动、主机和端口正确，并检查监听地址、防火墙及端口映射。",
            Self::Timeout => "连接或等待 Redis 响应超时。请检查网络、VPN、防火墙和服务器负载，并确认目标端口可达。",
            Self::DnsResolution => "DNS 无法解析服务器主机名。请检查主机名拼写、DNS 配置，以及是否需要连接内网或 VPN。",
            Self::NetworkUnreachable => "目标主机或网络不可达。请检查网络连接、路由、VPN 和防火墙，确认当前设备能够访问 Redis 所在网络。",
            Self::Closed => "连接已断开或被服务器重置。请确认目标端口提供 Redis 服务，并检查 TLS 设置、代理和服务器日志。",
            Self::TlsCertificate => "TLS 服务器证书验证失败。请检查证书是否过期、CA 是否受信任，以及连接主机名是否与证书一致。",
            Self::TlsHandshake => "TLS 握手失败。请确认目标端口已启用 TLS，并检查 TLS 协议、CA 证书和客户端证书配置。",
            Self::TlsTimeout => "TLS 握手超时。请确认目标端口提供 TLS 服务，并检查网络、代理及服务器 TLS 配置。",
            Self::Protocol => "服务器响应不符合预期的 Redis 协议。请确认主机和端口指向 Redis，并检查 TLS 设置与服务器协议版本。",
            Self::PermissionDenied => "Redis 账号没有执行连接检查命令的权限。请检查 ACL 配置，确认账号可以执行 PING 及所需的连接初始化命令。",
            Self::ServerUnavailable => "Redis 服务器或集群当前不可用，可能正在加载数据或缺少可用主节点。请检查服务器状态、集群节点连通性及日志。",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum AppError {
    #[error("连接配置无效")]
    InvalidConnection,
    #[error("无法连接到 Redis 服务器")]
    ConnectionFailed,
    #[error("无法连接到 Redis 服务器")]
    ConnectionDiagnostic(ConnectionFailureReason),
    #[error("SSH 隧道建立失败，请检查 SSH 网络连接及认证凭据")]
    SshTunnelFailed,
    #[error("{TERMINAL_UNAVAILABLE}")]
    TerminalWorkspaceUnavailable,
    #[error("{0}")]
    TerminalSshHostUnusable(SshHostError),
    #[error("首次连接此 SSH 主机，请确认主机指纹")]
    SshHostKeyUnknown(uuid::Uuid),
    #[error("SSH 主机密钥已变化，连接已拒绝，请联系服务器管理员核实")]
    SshHostKeyChanged,
    #[error("SSH 主机密钥已被撤销，连接已拒绝，请联系服务器管理员核实")]
    SshHostKeyRevoked,
    /// 终端共用的 known_hosts 中无法解析的行号。
    #[error("终端 known_hosts 第 {0} 行格式错误，连接已拒绝")]
    SshKnownHostsMalformed(usize),
    #[error("无法读取或保存 SSH 主机信任记录，请检查应用数据目录权限")]
    SshHostKeyStoreFailed,
    #[error("SSH 主机指纹确认已过期，请重新连接")]
    SshHostKeyChallengeExpired,
    #[error("Redis 集群拓扑发现失败")]
    ClusterTopologyFailed,
    #[error("Redis 集群节点不可用")]
    ClusterNodeUnavailable,
    #[error("部分节点操作失败")]
    PartialFailure,
    #[error("Redis 集群键槽不一致")]
    CrossSlot,
    #[error("Redis 身份验证失败")]
    AuthenticationFailed,
    #[error("不支持的 Redis 数据类型")]
    UnsupportedDataType,
    #[error("当前 Redis 功能不可用")]
    UnsupportedFeature,
    #[error("Redis key 不存在")]
    KeyNotFound,
    #[error("Redis 命令执行失败")]
    CommandFailed,
    #[error("本地数据保存失败")]
    PersistenceFailed,
    #[error("输入参数无效")]
    InvalidInput,
    #[error("操作已取消")]
    OperationCancelled,
}

macro_rules! error_codes {
    ($($variant:ident => $code:literal),+ $(,)?) => {
        /// 前端可用于判断的错误码。通过绑定导出，改名或删除后引用它的前端代码无法通过编译。
        #[derive(Clone, Copy, serde::Serialize, specta::Type)]
        enum AppErrorCode {
            $(#[serde(rename = $code)] $variant),+
        }

        impl AppErrorCode {
            fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $code),+
                }
            }
        }
    };
}

error_codes! {
    InvalidConnection => "INVALID_CONNECTION",
    ConnectionFailed => "CONNECTION_FAILED",
    SshTunnelFailed => "SSH_TUNNEL_FAILED",
    TerminalWorkspaceUnavailable => "TERMINAL_WORKSPACE_UNAVAILABLE",
    TerminalSshHostUnusable => "TERMINAL_SSH_HOST_UNUSABLE",
    SshHostKeyUnknown => "SSH_HOST_KEY_UNKNOWN",
    SshHostKeyChanged => "SSH_HOST_KEY_CHANGED",
    SshHostKeyRevoked => "SSH_HOST_KEY_REVOKED",
    SshKnownHostsMalformed => "SSH_KNOWN_HOSTS_MALFORMED",
    SshHostKeyStoreFailed => "SSH_HOST_KEY_STORE_FAILED",
    SshHostKeyChallengeExpired => "SSH_HOST_KEY_CHALLENGE_EXPIRED",
    ClusterTopologyFailed => "CLUSTER_TOPOLOGY_FAILED",
    ClusterNodeUnavailable => "CLUSTER_NODE_UNAVAILABLE",
    PartialFailure => "PARTIAL_FAILURE",
    CrossSlot => "CROSS_SLOT",
    AuthenticationFailed => "AUTHENTICATION_FAILED",
    UnsupportedDataType => "UNSUPPORTED_DATA_TYPE",
    UnsupportedFeature => "UNSUPPORTED_FEATURE",
    KeyNotFound => "KEY_NOT_FOUND",
    CommandFailed => "COMMAND_FAILED",
    PersistenceFailed => "PERSISTENCE_FAILED",
    InvalidInput => "INVALID_INPUT",
    OperationCancelled => "OPERATION_CANCELLED",
}

impl AppError {
    pub fn code(&self) -> &'static str {
        self.kind().as_str()
    }

    fn kind(&self) -> AppErrorCode {
        match self {
            Self::InvalidConnection => AppErrorCode::InvalidConnection,
            Self::ConnectionFailed | Self::ConnectionDiagnostic(_) => {
                AppErrorCode::ConnectionFailed
            }
            Self::SshTunnelFailed => AppErrorCode::SshTunnelFailed,
            Self::TerminalWorkspaceUnavailable => AppErrorCode::TerminalWorkspaceUnavailable,
            Self::TerminalSshHostUnusable(_) => AppErrorCode::TerminalSshHostUnusable,
            Self::SshHostKeyUnknown(_) => AppErrorCode::SshHostKeyUnknown,
            Self::SshHostKeyChanged => AppErrorCode::SshHostKeyChanged,
            Self::SshHostKeyRevoked => AppErrorCode::SshHostKeyRevoked,
            Self::SshKnownHostsMalformed(_) => AppErrorCode::SshKnownHostsMalformed,
            Self::SshHostKeyStoreFailed => AppErrorCode::SshHostKeyStoreFailed,
            Self::SshHostKeyChallengeExpired => AppErrorCode::SshHostKeyChallengeExpired,
            Self::ClusterTopologyFailed => AppErrorCode::ClusterTopologyFailed,
            Self::ClusterNodeUnavailable => AppErrorCode::ClusterNodeUnavailable,
            Self::PartialFailure => AppErrorCode::PartialFailure,
            Self::CrossSlot => AppErrorCode::CrossSlot,
            Self::AuthenticationFailed => AppErrorCode::AuthenticationFailed,
            Self::UnsupportedDataType => AppErrorCode::UnsupportedDataType,
            Self::UnsupportedFeature => AppErrorCode::UnsupportedFeature,
            Self::KeyNotFound => AppErrorCode::KeyNotFound,
            Self::CommandFailed => AppErrorCode::CommandFailed,
            Self::PersistenceFailed => AppErrorCode::PersistenceFailed,
            Self::InvalidInput => AppErrorCode::InvalidInput,
            Self::OperationCancelled => AppErrorCode::OperationCancelled,
        }
    }

    pub fn message(&self) -> &'static str {
        match self {
            Self::InvalidConnection => "连接配置无效",
            Self::ConnectionFailed | Self::ConnectionDiagnostic(_) => "无法连接到 Redis 服务器",
            Self::SshTunnelFailed => "SSH 隧道建立失败，请检查 SSH 网络连接及认证凭据",
            Self::TerminalWorkspaceUnavailable => TERMINAL_UNAVAILABLE,
            Self::TerminalSshHostUnusable(reason) => reason.message(),
            Self::SshHostKeyUnknown(_) => "首次连接此 SSH 主机，请确认主机指纹",
            Self::SshHostKeyChanged => "SSH 主机密钥已变化，连接已拒绝，请联系服务器管理员核实",
            Self::SshHostKeyRevoked => "SSH 主机密钥已被撤销，连接已拒绝，请联系服务器管理员核实",
            Self::SshKnownHostsMalformed(_) => "终端 known_hosts 存在格式错误的记录，连接已拒绝",
            Self::SshHostKeyStoreFailed => {
                "无法读取或保存 SSH 主机信任记录，请检查应用数据目录权限"
            }
            Self::SshHostKeyChallengeExpired => "SSH 主机指纹确认已过期，请重新连接",
            Self::ClusterTopologyFailed => "Redis 集群拓扑发现失败",
            Self::ClusterNodeUnavailable => "Redis 集群节点不可用",
            Self::PartialFailure => "部分节点操作失败",
            Self::CrossSlot => "Redis 集群键槽不一致",
            Self::AuthenticationFailed => "Redis 身份验证失败",
            Self::UnsupportedDataType => "不支持的 Redis 数据类型",
            Self::UnsupportedFeature => "当前 Redis 功能不可用",
            Self::KeyNotFound => "Redis key 不存在",
            Self::CommandFailed => "Redis 命令执行失败",
            Self::PersistenceFailed => "本地数据保存失败",
            Self::InvalidInput => "输入参数无效",
            Self::OperationCancelled => "操作已取消",
        }
    }

    pub fn diagnostics(&self) -> Option<Cow<'static, str>> {
        match self {
            Self::ConnectionDiagnostic(reason) => Some(reason.diagnostics().into()),
            Self::TerminalSshHostUnusable(reason) => Some(reason.message().into()),
            Self::SshKnownHostsMalformed(line) => Some(
                format!("应用数据目录中的 known_hosts 第 {line} 行格式错误。请用文本编辑器修正或删除该行后重试。").into(),
            ),
            Self::AuthenticationFailed => Some("Redis 身份验证未通过。请检查用户名和密码、账号是否启用，以及 Redis ACL 或 requirepass 配置；使用 Sentinel 时还需核对 Sentinel 的独立凭据。".into()),
            _ => None,
        }
    }
}

impl From<SshHostError> for AppError {
    fn from(error: SshHostError) -> Self {
        match error {
            SshHostError::Unavailable(_) => Self::TerminalWorkspaceUnavailable,
            error => Self::TerminalSshHostUnusable(error),
        }
    }
}

impl From<KnownHostsError> for AppError {
    fn from(error: KnownHostsError) -> Self {
        match error {
            KnownHostsError::Changed => Self::SshHostKeyChanged,
            KnownHostsError::Revoked => Self::SshHostKeyRevoked,
            KnownHostsError::Malformed { line, .. } => Self::SshKnownHostsMalformed(line),
            KnownHostsError::InvalidTarget => Self::SshTunnelFailed,
            KnownHostsError::SharedPattern(_) | KnownHostsError::Storage(_) => {
                Self::SshHostKeyStoreFailed
            }
        }
    }
}

/// `AppError` 的 IPC 线上格式，仅用于生成前端绑定，需与下方 `Serialize` 实现保持一致。
#[derive(serde::Serialize, specta::Type)]
#[serde(rename = "AppError")]
struct AppErrorWire {
    code: AppErrorCode,
    message: String,
    #[specta(optional)]
    diagnostics: Option<String>,
    #[specta(optional)]
    challenge_id: Option<String>,
}

impl specta::Type for AppError {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        AppErrorWire::definition(types)
    }
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let diagnostics = self.diagnostics();
        let challenge_id = match self {
            Self::SshHostKeyUnknown(id) => Some(id.to_string()),
            _ => None,
        };
        let mut state = serializer.serialize_struct(
            "AppError",
            2 + usize::from(diagnostics.is_some()) + usize::from(challenge_id.is_some()),
        )?;
        state.serialize_field("code", self.code())?;
        state.serialize_field("message", self.message())?;
        if let Some(diagnostics) = diagnostics {
            state.serialize_field("diagnostics", &diagnostics)?;
        }
        if let Some(challenge_id) = challenge_id {
            state.serialize_field("challenge_id", &challenge_id)?;
        }
        state.end()
    }
}
