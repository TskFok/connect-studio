use super::SshCredential;

/// 已保存的 SSH 主机，凭据已解析，隧道可直接使用。
///
/// 由保存主机的一方负责转换；各隧道不再区分认证方式，也不再处理私钥口令。
#[derive(Debug, Clone)]
pub(crate) struct SshHost {
    pub host: String,
    pub port: u16,
    pub username: String,
    /// 按顺序尝试；服务端要求多步认证时，前一步部分成功后继续下一个。
    pub credentials: Vec<SshCredential>,
}

/// 已保存的 SSH 主机无法用于隧道的原因。文案固定，不含路径、凭据或底层错误文本，可直接展示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshHostError {
    /// 保存主机的存储不可用，附带可展示的原因。
    Unavailable(&'static str),
    ReadFailed,
    NotFound,
    Incomplete,
    MissingPassword,
    MissingPrivateKey,
    RelativeKeyPath,
    KeyFileUnreadable,
    KeyUnusable,
}

impl SshHostError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Unavailable(reason) => reason,
            Self::ReadFailed => "读取终端 SSH 主机失败，请重试。",
            Self::NotFound => "绑定的终端 SSH 主机不存在或已被删除，请在连接配置中重新选择。",
            Self::Incomplete => "所选终端 SSH 主机的地址、端口或用户名不完整，请在终端工作台补全。",
            Self::MissingPassword => "所选终端 SSH 主机缺少账号密码，请在终端工作台补全。",
            Self::MissingPrivateKey => "所选终端 SSH 主机缺少私钥，请在终端工作台补全。",
            Self::RelativeKeyPath => {
                "所选终端 SSH 主机的私钥路径必须是绝对路径，请在终端工作台修改。"
            }
            Self::KeyFileUnreadable => {
                "无法读取所选终端 SSH 主机的私钥文件，请确认文件存在、可读且不超过 1 MiB。"
            }
            Self::KeyUnusable => {
                "无法解析所选终端 SSH 主机的私钥，请检查私钥格式，以及私钥口令是否已填写且正确。"
            }
        }
    }
}

impl std::fmt::Display for SshHostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}
