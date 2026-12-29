use russh::client::{Handle, KeyboardInteractiveAuthResponse, Prompt};
use russh::keys::agent::client::AgentClient;
use russh::keys::agent::AgentIdentity;
use russh::keys::{decode_secret_key, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey};
use russh::{client::AuthResult, MethodKind};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use super::client::{SshError, TransportHandler};

const MAX_PRIVATE_KEY_BYTES: u64 = 1024 * 1024;
const MAX_AGENT_IDENTITIES: usize = 32;
const MAX_KEYBOARD_INTERACTIVE_ROUNDS: usize = 8;

/// 一种认证凭据；调用方按偏好顺序传入多个。
#[derive(Clone)]
pub(crate) enum SshCredential {
    /// 密码；服务端只开放 keyboard-interactive 时自动应答单个不回显提示。
    Password(String),
    PrivateKey(Arc<PrivateKey>),
    /// 系统 SSH agent（Unix: `SSH_AUTH_SOCK`；Windows: OpenSSH agent 命名管道或 Pageant）。
    Agent,
}

impl std::fmt::Debug for SshCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Password(_) => f.write_str("Password(***)"),
            Self::PrivateKey(key) => write!(f, "PrivateKey({})", key.algorithm()),
            Self::Agent => f.write_str("Agent"),
        }
    }
}

impl SshCredential {
    /// 解析 OpenSSH / PEM / PKCS#8 / PuTTY 私钥文本；未加密的私钥忽略口令。
    pub fn private_key_from_text(text: &str, passphrase: Option<&str>) -> Result<Self, SshError> {
        let passphrase = passphrase.filter(|value| !value.is_empty());
        let key = match decode_secret_key(text, None) {
            Ok(key) => key,
            Err(first_error) => match passphrase {
                Some(passphrase) => decode_secret_key(text, Some(passphrase))
                    .map_err(|error| SshError::Auth(format!("无法解析 SSH 私钥：{error}")))?,
                None => {
                    return Err(SshError::Auth(format!("无法解析 SSH 私钥：{first_error}")));
                }
            },
        };
        Ok(Self::PrivateKey(Arc::new(key)))
    }

    /// 读取私钥文件（必须为普通文件且不超过 1 MiB）后解析。
    pub fn private_key_from_file(path: &Path, passphrase: Option<&str>) -> Result<Self, SshError> {
        let text = read_private_key_file(path)?;
        Self::private_key_from_text(&text, passphrase)
    }

    /// 区分凭据的字节串，供会话复用判断。含密码原文，只能作为带密钥摘要的输入。
    ///
    /// 私钥以公钥指纹代表：同一把私钥更换口令后仍是同一凭据。
    pub fn identity(&self) -> Vec<u8> {
        match self {
            Self::Password(password) => [b"password:", password.as_bytes()].concat(),
            Self::PrivateKey(key) => {
                let fingerprint = key.public_key().fingerprint(HashAlg::Sha256);
                [b"private-key:", fingerprint.as_bytes()].concat()
            }
            Self::Agent => b"agent".to_vec(),
        }
    }
}

/// 读取私钥文件；必须为普通文件且不超过 1 MiB。
pub(crate) fn read_private_key_file(path: &Path) -> Result<String, SshError> {
    let fail = |message: String| SshError::Auth(message);
    let metadata = std::fs::metadata(path)
        .map_err(|error| fail(format!("读取 SSH 私钥 {} 失败：{error}", path.display())))?;
    if !metadata.is_file() {
        return Err(fail("SSH 私钥必须为普通文件。".into()));
    }
    if metadata.len() > MAX_PRIVATE_KEY_BYTES {
        return Err(fail("SSH 私钥文件超过 1 MiB 限制。".into()));
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .map_err(|error| fail(format!("读取 SSH 私钥 {} 失败：{error}", path.display())))?
        .take(MAX_PRIVATE_KEY_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|error| fail(format!("读取 SSH 私钥 {} 失败：{error}", path.display())))?;
    if text.len() as u64 > MAX_PRIVATE_KEY_BYTES {
        return Err(fail("SSH 私钥文件超过 1 MiB 限制。".into()));
    }
    Ok(text)
}

enum Outcome {
    Success,
    Rejected { keyboard_interactive: bool },
}

impl From<AuthResult> for Outcome {
    fn from(result: AuthResult) -> Self {
        match result {
            AuthResult::Success => Self::Success,
            AuthResult::Failure {
                remaining_methods, ..
            } => Self::Rejected {
                keyboard_interactive: remaining_methods.contains(&MethodKind::KeyboardInteractive),
            },
        }
    }
}

pub(super) async fn authenticate(
    handle: &mut Handle<TransportHandler>,
    username: &str,
    credentials: &[SshCredential],
) -> Result<(), SshError> {
    if credentials.is_empty() {
        return Err(SshError::Auth(
            "未提供 SSH 认证方式（密码、私钥或 agent）".into(),
        ));
    }
    let mut failures = Vec::new();
    for credential in credentials {
        let result = match credential {
            SshCredential::Password(password) => {
                authenticate_password(handle, username, password).await
            }
            SshCredential::PrivateKey(key) => {
                authenticate_private_key(handle, username, key.clone()).await
            }
            SshCredential::Agent => authenticate_agent(handle, username).await,
        };
        match result {
            Ok(true) => return Ok(()),
            Ok(false) => failures.push(format!("{} 被服务端拒绝", credential_label(credential))),
            Err(error) => failures.push(format!("{}：{error}", credential_label(credential))),
        }
        if handle.is_closed() {
            return Err(SshError::Closed);
        }
    }
    Err(SshError::Auth(failures.join("；")))
}

fn credential_label(credential: &SshCredential) -> &'static str {
    match credential {
        SshCredential::Password(_) => "密码认证",
        SshCredential::PrivateKey(_) => "私钥认证",
        SshCredential::Agent => "SSH agent 认证",
    }
}

async fn authenticate_password(
    handle: &mut Handle<TransportHandler>,
    username: &str,
    password: &str,
) -> Result<bool, String> {
    let outcome: Outcome = handle
        .authenticate_password(username, password)
        .await
        .map_err(|error| error.to_string())?
        .into();
    match outcome {
        Outcome::Success => Ok(true),
        Outcome::Rejected {
            keyboard_interactive: true,
        } => authenticate_keyboard_interactive(handle, username, password).await,
        Outcome::Rejected { .. } => Ok(false),
    }
}

/// 只自动应答“空轮次”与首轮单个不回显提示（通常是密码框）；其他提示（如 OTP）无法无人值守完成。
async fn authenticate_keyboard_interactive(
    handle: &mut Handle<TransportHandler>,
    username: &str,
    password: &str,
) -> Result<bool, String> {
    let mut response = handle
        .authenticate_keyboard_interactive_start(username, None)
        .await
        .map_err(|error| error.to_string())?;
    let mut password_sent = false;
    for _ in 0..MAX_KEYBOARD_INTERACTIVE_ROUNDS {
        match response {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let Some(answers) = keyboard_interactive_answers(&prompts, password, password_sent)
                else {
                    return Err("服务端要求额外的交互式验证（如动态口令），隧道无法自动完成".into());
                };
                password_sent |= !answers.is_empty();
                response = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(|error| error.to_string())?;
            }
        }
    }
    Ok(false)
}

fn keyboard_interactive_answers(
    prompts: &[Prompt],
    password: &str,
    password_sent: bool,
) -> Option<Vec<String>> {
    if prompts.is_empty() {
        return Some(Vec::new());
    }
    if !password_sent && prompts.len() == 1 && !prompts[0].echo {
        return Some(vec![password.to_string()]);
    }
    None
}

async fn rsa_hash(handle: &Handle<TransportHandler>, key: &PublicKey) -> Option<HashAlg> {
    if !key.algorithm().is_rsa() {
        return None;
    }
    handle
        .best_supported_rsa_hash()
        .await
        .ok()
        .flatten()
        .flatten()
}

async fn authenticate_private_key(
    handle: &mut Handle<TransportHandler>,
    username: &str,
    key: Arc<PrivateKey>,
) -> Result<bool, String> {
    let hash = rsa_hash(handle, key.public_key()).await;
    let outcome: Outcome = handle
        .authenticate_publickey(username, PrivateKeyWithHashAlg::new(key, hash))
        .await
        .map_err(|error| error.to_string())?
        .into();
    Ok(matches!(outcome, Outcome::Success))
}

type DynAgent = AgentClient<Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin>>;

async fn connect_agent() -> Result<DynAgent, String> {
    #[cfg(unix)]
    {
        AgentClient::connect_env()
            .await
            .map(AgentClient::dynamic)
            .map_err(|error| format!("无法连接 SSH agent（SSH_AUTH_SOCK）：{error}"))
    }
    #[cfg(windows)]
    {
        match AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
            Ok(agent) => Ok(agent.dynamic()),
            Err(_) => AgentClient::connect_pageant()
                .await
                .map(AgentClient::dynamic)
                .map_err(|error| format!("无法连接 SSH agent 或 Pageant：{error}")),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err("当前平台不支持 SSH agent".into())
    }
}

async fn authenticate_agent(
    handle: &mut Handle<TransportHandler>,
    username: &str,
) -> Result<bool, String> {
    let mut agent = connect_agent().await?;
    let identities = agent
        .request_identities()
        .await
        .map_err(|error| format!("读取 SSH agent 身份失败：{error}"))?;
    for identity in identities.into_iter().take(MAX_AGENT_IDENTITIES) {
        let AgentIdentity::PublicKey { key, .. } = identity else {
            continue;
        };
        let hash = rsa_hash(handle, &key).await;
        match handle
            .authenticate_publickey_with(username, key, hash, &mut agent)
            .await
        {
            Ok(AuthResult::Success) => return Ok(true),
            Ok(AuthResult::Failure { .. }) | Err(_) => {}
        }
        if handle.is_closed() {
            break;
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(echo: bool) -> Prompt {
        Prompt {
            prompt: "Password:".into(),
            echo,
        }
    }

    #[test]
    fn keyboard_interactive_answers_only_the_first_hidden_prompt() {
        assert_eq!(
            keyboard_interactive_answers(&[prompt(false)], "secret", false),
            Some(vec!["secret".to_string()])
        );
        assert_eq!(
            keyboard_interactive_answers(&[prompt(false)], "secret", true),
            None
        );
        assert_eq!(
            keyboard_interactive_answers(&[prompt(true)], "secret", false),
            None
        );
        assert_eq!(
            keyboard_interactive_answers(&[prompt(false), prompt(false)], "secret", false),
            None
        );
        assert_eq!(
            keyboard_interactive_answers(&[], "secret", true),
            Some(vec![])
        );
    }

    #[test]
    fn unencrypted_and_encrypted_private_keys_are_decoded() {
        let key = PrivateKey::random(
            &mut russh::keys::key::safe_rng(),
            russh::keys::Algorithm::Ed25519,
        )
        .unwrap();
        let plain = key
            .to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .unwrap();
        assert!(matches!(
            SshCredential::private_key_from_text(&plain, Some("ignored")),
            Ok(SshCredential::PrivateKey(_))
        ));
        let encrypted = key
            .encrypt(&mut russh::keys::key::safe_rng(), "pass")
            .unwrap()
            .to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .unwrap();
        assert!(SshCredential::private_key_from_text(&encrypted, None).is_err());
        assert!(SshCredential::private_key_from_text(&encrypted, Some("pass")).is_ok());
        assert!(SshCredential::private_key_from_text(&encrypted, Some("wrong")).is_err());
    }

    #[test]
    fn rsa_private_key_authentication_remains_supported() {
        // russh 将 RSA 支持拆为独立 feature；升级时不可静默丢失密钥认证能力。
        let key = PrivateKey::random(
            &mut russh::keys::key::safe_rng(),
            russh::keys::Algorithm::Rsa { hash: None },
        )
        .expect("SSH 隧道必须继续支持 RSA 私钥");
        let signature = russh::keys::signature::Signer::try_sign(&key, b"tunnel regression")
            .expect("RSA 私钥必须能够签名认证请求");
        russh::keys::signature::Verifier::verify(
            key.public_key(),
            b"tunnel regression",
            &signature,
        )
        .expect("RSA 认证签名必须可以校验");
    }

    #[cfg(unix)]
    #[test]
    fn special_or_oversized_private_key_files_are_rejected() {
        let error = SshCredential::private_key_from_file(Path::new("/dev/zero"), None)
            .err()
            .unwrap();
        assert!(error.to_string().contains("普通文件"), "{error}");

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("large");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX_PRIVATE_KEY_BYTES + 1)
            .unwrap();
        let error = SshCredential::private_key_from_file(&path, None)
            .err()
            .unwrap();
        assert!(error.to_string().contains("1 MiB"), "{error}");
    }
}
