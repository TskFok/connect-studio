mod ai_stream;
pub(crate) mod backup;
mod http_client_pool;
mod http_response_reader;
mod secrets_vault;
mod ssh_forward;
mod ssh_transport;
pub mod terminal_ssh;
use std::{collections::HashMap, fs, sync::Arc, time::Duration};

use reqwest::{Method, StatusCode, Url};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms},
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::Manager;

use crate::shared::ssh_transport::known_hosts::{HostKeyStatus, KnownHost};
use crate::shared::ssh_transport::{SshCredential, SshHost};
use russh::keys::{Algorithm, HashAlg, PublicKey};

pub use secrets_vault::EsSecretsVault;

const AI_CONFIG_SCOPE: &str = "__ai_analysis__";
const AI_API_KEY_ACCOUNT: &str = "api-key";
const SSH_AUTH_SECRET_KEY: &str = "ssh-auth-secret";
const VAULT_VERSION: u32 = 1;
const FINGERPRINT_REQUIRES_HTTPS: &str = "证书指纹 TLS 模式仅支持 HTTPS Elasticsearch 地址。";
#[derive(Clone, Default, Serialize, Deserialize, specta::Type)]
struct SecretsVault {
    version: u32,
    values: HashMap<String, String>,
}

pub fn init_es_vault(
    app_handle: &tauri::AppHandle,
    master_key: &Arc<crate::shared::master_key::MasterKeyProvider>,
) -> Result<(), Box<dyn std::error::Error>> {
    let app_data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法确定 Connect Studio 应用数据目录: {e}"))?;
    let es_data_dir = app_data_dir.join("es");
    let vault = EsSecretsVault::open_in_dir(&es_data_dir, Arc::clone(master_key))?;
    app_handle.manage(vault);
    Ok(())
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConnectionPasswordHint {
    connection_id: String,
    username: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SecretsMigrationHint {
    connections: Vec<ConnectionPasswordHint>,
    ssh_profile_ids: Vec<String>,
    ai_base_url: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SecretsVaultStatus {
    ai_api_key_configured: bool,
    migrated_legacy_entries: u32,
}

fn password_vault_key(connection_id: &str, username: &str) -> String {
    format!("pwd:{connection_id}:{username}")
}

fn secret_vault_key(connection_id: &str, secret_key: &str) -> String {
    format!("sec:{connection_id}:{secret_key}")
}

fn ai_api_key_vault_key() -> String {
    "ai:api-key".into()
}

fn ai_api_key_origin_vault_key() -> String {
    "ai:api-key-origin".into()
}

fn vault_get(vault: &EsSecretsVault, key: &str) -> Result<Option<String>, String> {
    vault.with_read(|store| store.values.get(key).cloned())
}

fn vault_set(vault: &EsSecretsVault, key: String, value: String) -> Result<(), String> {
    vault.with_mut(|store| {
        store.values.insert(key, value);
        Ok(())
    })
}

fn vault_delete(vault: &EsSecretsVault, key: &str) -> Result<(), String> {
    vault.with_mut(|store| {
        store.values.remove(key);
        Ok(())
    })
}

/// 在阻塞线程池中访问 ES 凭据金库。金库读写会加解密文件，首次加载还可能访问系统钥匙串，
/// 不能占用主线程或异步线程。
async fn with_vault<T: Send + 'static>(
    app: tauri::AppHandle,
    op: impl FnOnce(&EsSecretsVault) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let vault = app
            .try_state::<EsSecretsVault>()
            .ok_or("ES 凭据金库未能初始化，请解决启动问题并重新启动后再试。")?;
        op(&vault)
    })
    .await
    .map_err(|_| "ES 凭据金库操作被中断".to_owned())?
}

#[tauri::command]
pub(crate) async fn load_secrets_vault(
    app: tauri::AppHandle,
    hint: SecretsMigrationHint,
) -> Result<SecretsVaultStatus, String> {
    with_vault(app, move |vault| vault.load_vault(&hint)).await
}

fn save_secret(
    vault: &EsSecretsVault,
    connection_id: &str,
    account: &str,
    secret: &str,
) -> Result<(), String> {
    vault_set(
        vault,
        secret_vault_key(connection_id, account),
        secret.to_string(),
    )
}

fn get_secret(
    vault: &EsSecretsVault,
    connection_id: &str,
    account: &str,
) -> Result<Option<String>, String> {
    vault_get(vault, &secret_vault_key(connection_id, account))
}

fn delete_secret(vault: &EsSecretsVault, connection_id: &str, account: &str) -> Result<(), String> {
    vault_delete(vault, &secret_vault_key(connection_id, account))
}

#[tauri::command]
pub(crate) async fn save_connection_password(
    app: tauri::AppHandle,
    connection_id: String,
    username: String,
    password: String,
) -> Result<(), String> {
    with_vault(app, move |vault| {
        vault_set(
            vault,
            password_vault_key(&connection_id, &username),
            password,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_connection_password(
    app: tauri::AppHandle,
    connection_id: String,
    username: String,
) -> Result<Option<String>, String> {
    with_vault(app, move |vault| {
        vault_get(vault, &password_vault_key(&connection_id, &username))
    })
    .await
}

#[tauri::command]
pub(crate) async fn delete_connection_password(
    app: tauri::AppHandle,
    connection_id: String,
    username: String,
) -> Result<(), String> {
    with_vault(app, move |vault| {
        vault_delete(vault, &password_vault_key(&connection_id, &username))
    })
    .await
}

#[tauri::command]
pub(crate) async fn save_connection_secret(
    app: tauri::AppHandle,
    connection_id: String,
    secret_key: String,
    secret: String,
) -> Result<(), String> {
    with_vault(app, move |vault| {
        save_secret(vault, &connection_id, &secret_key, &secret)
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_connection_secret(
    app: tauri::AppHandle,
    connection_id: String,
    secret_key: String,
) -> Result<Option<String>, String> {
    with_vault(app, move |vault| {
        get_secret(vault, &connection_id, &secret_key)
    })
    .await
}

#[tauri::command]
pub(crate) async fn delete_connection_secret(
    app: tauri::AppHandle,
    connection_id: String,
    secret_key: String,
) -> Result<(), String> {
    with_vault(app, move |vault| {
        delete_secret(vault, &connection_id, &secret_key)
    })
    .await
}

#[tauri::command]
pub(crate) async fn save_ai_api_key(
    app: tauri::AppHandle,
    api_key: String,
    base_url: String,
) -> Result<(), String> {
    with_vault(app, move |vault| {
        vault.with_mut(|store| set_ai_api_key_in_vault(store, api_key, &base_url))
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_ai_api_key(
    app: tauri::AppHandle,
    base_url: String,
) -> Result<Option<String>, String> {
    with_vault(app, move |vault| {
        vault.with_read(|store| ai_api_key_for_url(store, &base_url))?
    })
    .await
}

fn set_ai_api_key_in_vault(
    vault: &mut SecretsVault,
    api_key: String,
    base_url: &str,
) -> Result<(), String> {
    let origin = validate_http_url(base_url)?.origin().ascii_serialization();
    vault.values.insert(ai_api_key_vault_key(), api_key);
    vault.values.insert(ai_api_key_origin_vault_key(), origin);
    Ok(())
}

fn ai_api_key_for_url(vault: &SecretsVault, base_url: &str) -> Result<Option<String>, String> {
    let origin = validate_http_url(base_url)?.origin().ascii_serialization();
    if vault.values.get(&ai_api_key_origin_vault_key()) != Some(&origin) {
        return Ok(None);
    }
    Ok(vault.values.get(&ai_api_key_vault_key()).cloned())
}

fn bind_legacy_ai_api_key_origin(vault: &mut SecretsVault, base_url: Option<&str>) -> bool {
    if !vault.values.contains_key(&ai_api_key_vault_key())
        || vault.values.contains_key(&ai_api_key_origin_vault_key())
    {
        return false;
    }
    let Some(origin) = base_url
        .and_then(|url| validate_http_url(url).ok())
        .map(|url| url.origin().ascii_serialization())
    else {
        return false;
    };
    vault.values.insert(ai_api_key_origin_vault_key(), origin);
    true
}

#[tauri::command]
pub(crate) async fn delete_ai_api_key(app: tauri::AppHandle) -> Result<(), String> {
    with_vault(app, move |vault| {
        vault.with_mut(|store| {
            store.values.remove(&ai_api_key_vault_key());
            store.values.remove(&ai_api_key_origin_vault_key());
            Ok(())
        })
    })
    .await
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename = "EsSshAuthMethod")]
#[serde(rename_all = "camelCase")]
pub(crate) enum SshAuthMethod {
    Password,
    PrivateKey,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SshHostKeyPolicy {
    TrustOnFirstUse,
    Strict,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SshTunnelConfig {
    host: String,
    port: u16,
    username: String,
    auth_method: SshAuthMethod,
    private_key_path: String,
    host_key_policy: Option<SshHostKeyPolicy>,
    trusted_host_key_sha256: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ConnectionAuthType {
    Basic,
    ApiKey,
    Bearer,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConnectionAuthConfig {
    auth_type: Option<ConnectionAuthType>,
    r#type: Option<ConnectionAuthType>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ConnectionTlsMode {
    Default,
    Insecure,
    CaCertificate,
    CertificateFingerprint,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConnectionTlsConfig {
    mode: Option<ConnectionTlsMode>,
    ca_path: Option<String>,
    fingerprint: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExecuteEsHttpRequestPayload {
    base_url: String,
    url: String,
    method: String,
    auth: Option<ConnectionAuthConfig>,
    username: String,
    password: String,
    auth_secret: Option<String>,
    body_text: String,
    content_type: Option<String>,
    insecure_tls: bool,
    tls: Option<ConnectionTlsConfig>,
    read_mode: Option<String>,
    preview_bytes: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ValidateEsConnectionPayload {
    base_url: String,
    auth: Option<ConnectionAuthConfig>,
    username: String,
    password: String,
    auth_secret: Option<String>,
    insecure_tls: bool,
    tls: Option<ConnectionTlsConfig>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExecuteAiHttpRequestPayload {
    url: String,
    method: String,
    api_key: Option<String>,
    body_text: Option<String>,
    content_type: Option<String>,
    accept: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExecuteSshHttpRequestPayload {
    request_id: Option<String>,
    base_url: String,
    url: String,
    method: String,
    auth: Option<ConnectionAuthConfig>,
    username: String,
    password: String,
    auth_secret: Option<String>,
    body_text: String,
    content_type: Option<String>,
    insecure_tls: bool,
    tls: Option<ConnectionTlsConfig>,
    ssh_tunnel: SshTunnelConfig,
    ssh_secret: Option<String>,
    read_mode: Option<String>,
    preview_bytes: Option<usize>,
}

/// 经 SSH 主机发送的 ES 请求，与 SSH 主机来自手动配置还是终端工作台无关。
struct SshHttpRequest {
    request_id: Option<String>,
    base_url: String,
    url: String,
    method: String,
    auth: Option<ConnectionAuthConfig>,
    username: String,
    password: String,
    auth_secret: Option<String>,
    body_text: String,
    content_type: Option<String>,
    insecure_tls: bool,
    tls: Option<ConnectionTlsConfig>,
    read_mode: Option<String>,
    preview_bytes: Option<usize>,
}

impl ExecuteSshHttpRequestPayload {
    fn into_parts(self) -> (SshHttpRequest, SshTunnelConfig, Option<String>) {
        let request = SshHttpRequest {
            request_id: self.request_id,
            base_url: self.base_url,
            url: self.url,
            method: self.method,
            auth: self.auth,
            username: self.username,
            password: self.password,
            auth_secret: self.auth_secret,
            body_text: self.body_text,
            content_type: self.content_type,
            insecure_tls: self.insecure_tls,
            tls: self.tls,
            read_mode: self.read_mode,
            preview_bytes: self.preview_bytes,
        };
        (request, self.ssh_tunnel, self.ssh_secret)
    }
}

/// SSH 会话的目标主机与凭据来源。
#[derive(Clone, Copy)]
enum SshTarget<'a> {
    /// 手动填写的配置：检出会话时读取私钥文件，主机密钥通过后才解析。
    Manual {
        config: &'a SshTunnelConfig,
        secret: Option<&'a str>,
    },
    /// 终端工作台的主机：凭据已解析，只接受共用 known_hosts 中已信任的主机密钥。
    Terminal {
        host: &'a SshHost,
        known_host: &'a KnownHost,
    },
}

impl SshTarget<'_> {
    fn address(&self) -> (&str, u16) {
        match self {
            Self::Manual { config, .. } => (&config.host, config.port),
            Self::Terminal { host, .. } => (&host.host, host.port),
        }
    }

    fn username(&self) -> &str {
        match self {
            Self::Manual { config, .. } => &config.username,
            Self::Terminal { host, .. } => &host.username,
        }
    }

    fn auth_label(&self) -> String {
        match self {
            Self::Manual { config, .. } => match config.auth_method {
                SshAuthMethod::Password => "密码".into(),
                SshAuthMethod::PrivateKey => "私钥".into(),
            },
            Self::Terminal { host, .. } => host
                .credentials
                .iter()
                .map(|credential| match credential {
                    SshCredential::Password(_) => "密码",
                    SshCredential::PrivateKey(_) => "私钥",
                    SshCredential::Agent => "SSH agent",
                })
                .collect::<Vec<_>>()
                .join(" + "),
        }
    }

    fn require_trusted_key(&self, allow_first_use: bool) -> Result<(), String> {
        match self {
            Self::Manual { config, .. } => require_ssh_trusted_key(config, allow_first_use),
            Self::Terminal { known_host, .. } if known_host.trusted_algorithms().is_empty() => {
                Err(MISSING_TRUSTED_KEY.into())
            }
            Self::Terminal { .. } => Ok(()),
        }
    }

    /// 握手时优先协商的算法。手动配置只保存了指纹，不知道对应的算法。
    fn trusted_algorithms(&self) -> Vec<Algorithm> {
        match self {
            Self::Manual { .. } => Vec::new(),
            Self::Terminal { known_host, .. } => known_host.trusted_algorithms(),
        }
    }

    fn verify_host_key(&self, key: &PublicKey, allow_first_use: bool) -> Result<(), String> {
        self.require_trusted_key(allow_first_use)?;
        match self {
            Self::Manual { config, .. } => {
                let digest = key.fingerprint(HashAlg::Sha256);
                verify_ssh_host_key(config, Some(digest.as_bytes()), allow_first_use).map(|_| ())
            }
            Self::Terminal { known_host, .. } => match known_host.classify(key) {
                Ok(HostKeyStatus::Trusted) => Ok(()),
                Ok(HostKeyStatus::Unknown) => Err(MISSING_TRUSTED_KEY.into()),
                Err(error) => Err(terminal_ssh::rejection_message(&error)),
            },
        }
    }

    /// `private_key` 为检出时读取的私钥文件内容，仅手动配置使用。
    fn credentials(&self, private_key: Option<&[u8]>) -> Result<Vec<SshCredential>, String> {
        match self {
            Self::Manual { config, secret } => ssh_credentials(config, *secret, private_key),
            Self::Terminal { host, .. } => Ok(host.credentials.clone()),
        }
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ValidateSshTunnelPayload {
    ssh_tunnel: SshTunnelConfig,
    ssh_secret: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename = "EsHttpResponsePayload")]
#[serde(rename_all = "camelCase")]
pub(crate) struct HttpResponsePayload {
    ok: bool,
    status: u16,
    status_text: String,
    body_text: String,
    error_message: Option<String>,
    diagnostics: Vec<String>,
    total_bytes: u64,
    truncated: bool,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TunnelValidationResponsePayload {
    ok: bool,
    host_key_sha256: Option<String>,
    error_message: Option<String>,
    diagnostics: Vec<String>,
}

#[derive(Debug)]
struct DiagnosticFailure {
    message: String,
    diagnostics: Vec<String>,
}

impl DiagnosticFailure {
    fn new(message: impl Into<String>, diagnostics: Vec<String>) -> Self {
        Self {
            message: message.into(),
            diagnostics,
        }
    }
}

fn build_request_failed_payload(message: String, diagnostics: Vec<String>) -> HttpResponsePayload {
    HttpResponsePayload {
        ok: false,
        status: 0,
        status_text: "REQUEST_FAILED".into(),
        total_bytes: message.len() as u64,
        truncated: false,
        body_text: message.clone(),
        error_message: Some(message),
        diagnostics,
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::new();
    let mut index = 0;
    while index < bytes.len() {
        let b0 = bytes[index];
        let b1 = *bytes.get(index + 1).unwrap_or(&0);
        let b2 = *bytes.get(index + 2).unwrap_or(&0);
        output.push(TABLE[(b0 >> 2) as usize] as char);
        output.push(TABLE[(((b0 & 0b0000_0011) << 4) | (b1 >> 4)) as usize] as char);
        if index + 1 < bytes.len() {
            output.push(TABLE[(((b1 & 0b0000_1111) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            output.push('=');
        }
        if index + 2 < bytes.len() {
            output.push(TABLE[(b2 & 0b0011_1111) as usize] as char);
        } else {
            output.push('=');
        }
        index += 3;
    }
    output
}

const MISSING_TRUSTED_KEY: &str = "SSH 连接缺少可信指纹，请先验证并保存 SSH 主机。";

fn match_host_key_pins(pins: &str, digest: &[u8]) -> Result<(), String> {
    let matched = pins
        .split(',')
        .map(str::trim)
        .filter(|candidate| !candidate.is_empty())
        .any(|candidate| fingerprint_matches(candidate, digest));
    if !matched {
        return Err("SSH 主机指纹发生变化，已在发送认证凭据前终止连接。".into());
    }
    Ok(())
}

fn require_ssh_trusted_key(config: &SshTunnelConfig, allow_first_use: bool) -> Result<(), String> {
    let has_pin = config
        .trusted_host_key_sha256
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    if !has_pin
        && (!allow_first_use || matches!(config.host_key_policy, Some(SshHostKeyPolicy::Strict)))
    {
        return Err(MISSING_TRUSTED_KEY.into());
    }
    Ok(())
}

fn verify_ssh_host_key(
    config: &SshTunnelConfig,
    digest: Option<&[u8]>,
    allow_first_use: bool,
) -> Result<String, String> {
    require_ssh_trusted_key(config, allow_first_use)?;
    let digest = digest.ok_or_else(|| "SSH 服务端未返回可校验的主机指纹。".to_string())?;
    if let Some(expected) = config
        .trusted_host_key_sha256
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        match_host_key_pins(expected, digest)?;
    }
    Ok(format!("SHA256:{}", base64_encode(digest)))
}

fn validate_http_url(input: &str) -> Result<Url, String> {
    let parsed = Url::parse(input).map_err(|_| "请求地址无效。".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("请求地址必须使用 HTTP 或 HTTPS。".into());
    }
    let authority = input
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""));
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || authority.is_some_and(|value| value.contains('@'))
    {
        return Err("请求地址不能包含用户名或密码。".into());
    }
    Ok(parsed)
}

fn validate_es_request_url(base_url: &str, request_url: &str) -> Result<Url, String> {
    let base = validate_http_url(base_url)?;
    let request = validate_http_url(request_url)?;
    if request.origin() != base.origin() {
        return Err("请求地址必须与当前 Elasticsearch 连接同源。".into());
    }
    Ok(request)
}

fn resolve_auth_type(auth: Option<&ConnectionAuthConfig>) -> ConnectionAuthType {
    auth.and_then(|auth| auth.r#type.clone().or_else(|| auth.auth_type.clone()))
        .unwrap_or(ConnectionAuthType::Basic)
}

fn build_authorization_header(
    auth: Option<&ConnectionAuthConfig>,
    username: &str,
    password: &str,
    auth_secret: Option<&str>,
) -> String {
    match resolve_auth_type(auth) {
        ConnectionAuthType::Basic => {
            let secret = auth_secret
                .filter(|value| !value.trim().is_empty())
                .map(|value| value.to_string())
                .unwrap_or_else(|| format!("{}:{}", username, password));
            format!("Basic {}", base64_encode(secret.as_bytes()))
        }
        ConnectionAuthType::ApiKey => format!("ApiKey {}", auth_secret.unwrap_or("").trim()),
        ConnectionAuthType::Bearer => format!("Bearer {}", auth_secret.unwrap_or("").trim()),
    }
}

fn resolve_tls_mode(
    tls: Option<&ConnectionTlsConfig>,
    legacy_insecure_tls: bool,
) -> ConnectionTlsMode {
    tls.and_then(|value| value.mode.clone())
        .unwrap_or(if legacy_insecure_tls {
            ConnectionTlsMode::Insecure
        } else {
            ConnectionTlsMode::Default
        })
}

fn compact_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join("")
}

fn fingerprint_matches(input: &str, digest: &[u8]) -> bool {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return false;
    }

    let expected_base64 = base64_encode(digest);
    if trimmed
        .get(.."SHA256:".len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("SHA256:"))
        && trimmed["SHA256:".len()..].trim_end_matches('=') == expected_base64.trim_end_matches('=')
    {
        return true;
    }

    trimmed
        .chars()
        .filter(|character| *character != ':' && !character.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
        == compact_hex(digest)
}

#[derive(Debug)]
struct FingerprintVerifier {
    expected_fingerprint: String,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for FingerprintVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if !fingerprint_matches(
            &self.expected_fingerprint,
            &Sha256::digest(end_entity.as_ref()),
        ) {
            return Err(rustls::Error::General("服务端证书指纹不匹配。".into()));
        }
        // 指纹明确指定受信叶证书；后续握手签名仍必须证明对端持有对应私钥。
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

fn build_fingerprint_tls_config(
    expected_fingerprint: &str,
) -> Result<rustls::ClientConfig, String> {
    if expected_fingerprint.trim().is_empty() {
        return Err("证书指纹模式需要提供 SHA256 指纹。".into());
    }
    // Cargo.toml 显式启用 rustls 的 ring provider，局部指定以避免依赖全局 provider。
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = FingerprintVerifier {
        expected_fingerprint: expected_fingerprint.trim().to_string(),
        algorithms: provider.signature_verification_algorithms,
    };
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| format!("无法创建证书指纹 TLS 配置：{error}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth())
}

#[cfg(test)]
fn es_http_client_builder(
    tls: Option<&ConnectionTlsConfig>,
    insecure_tls: bool,
) -> Result<reqwest::ClientBuilder, String> {
    es_http_client_builder_with_ca(tls, insecure_tls, None)
}

fn es_http_client_builder_with_ca(
    tls: Option<&ConnectionTlsConfig>,
    insecure_tls: bool,
    ca_bytes: Option<&[u8]>,
) -> Result<reqwest::ClientBuilder, String> {
    let mode = resolve_tls_mode(tls, insecure_tls);
    let mut builder = crate::shared::system_proxy::client_builder()
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none());

    match mode {
        ConnectionTlsMode::Default => {}
        ConnectionTlsMode::CertificateFingerprint => {
            let fingerprint = tls
                .and_then(|value| value.fingerprint.as_deref())
                .unwrap_or("");
            builder = builder.use_preconfigured_tls(build_fingerprint_tls_config(fingerprint)?);
        }
        ConnectionTlsMode::Insecure => {
            builder = builder
                .danger_accept_invalid_certs(true)
                .danger_accept_invalid_hostnames(true);
        }
        ConnectionTlsMode::CaCertificate => {
            let ca_path = tls
                .and_then(|value| value.ca_path.as_deref())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "CA 证书模式需要提供证书路径。".to_string())?;
            let owned_bytes;
            let certificate_bytes = match ca_bytes {
                Some(bytes) => bytes,
                None => {
                    owned_bytes = fs::read(ca_path)
                        .map_err(|error| format!("无法读取 CA 证书 {ca_path}：{error}"))?;
                    &owned_bytes
                }
            };
            let certificate = reqwest::Certificate::from_pem(certificate_bytes)
                .or_else(|_| reqwest::Certificate::from_der(certificate_bytes))
                .map_err(|error| format!("无法加载 CA 证书 {ca_path}：{error}"))?;
            builder = builder.add_root_certificate(certificate);
        }
    }

    Ok(builder)
}

/// 读取 CA 文件和加载系统信任库都是同步 IO，只把取客户端这一步放进阻塞线程池；
/// 网络请求本身不占用阻塞线程。
async fn build_es_http_client(
    tls: Option<ConnectionTlsConfig>,
    insecure_tls: bool,
) -> Result<reqwest::Client, String> {
    tauri::async_runtime::spawn_blocking(move || {
        http_client_pool::HTTP_CLIENT_POOL.es_client(tls.as_ref(), insecure_tls)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// 普通 AI 请求与流式 AI 请求共用同一客户端及连接池。
async fn build_ai_http_client() -> Result<reqwest::Client, String> {
    tauri::async_runtime::spawn_blocking(|| http_client_pool::HTTP_CLIENT_POOL.ai_client())
        .await
        .map_err(|error| error.to_string())?
}

fn map_reqwest_error(error: reqwest::Error) -> String {
    let error = error.without_url();
    if error.is_timeout() {
        return "请求超时，请检查 SSH 通道、网络或 Elasticsearch 响应时间。".into();
    }

    if error.is_connect() {
        return format!("无法通过 SSH 通道连接 Elasticsearch：{error}");
    }

    error.to_string()
}

/// 按配置组装 SSH 凭据。私钥始终从调用方读取的字节快照解析（各平台一致），
/// 这样会话池按凭据标签复用会话时不会跨越私钥文件的轮换。
fn ssh_credentials(
    config: &SshTunnelConfig,
    ssh_secret: Option<&str>,
    private_key: Option<&[u8]>,
) -> Result<Vec<SshCredential>, String> {
    match config.auth_method {
        SshAuthMethod::Password => {
            let password = ssh_secret
                .filter(|secret| !secret.is_empty())
                .ok_or_else(|| "SSH 已启用密码认证，但未找到已保存的 SSH 密码。".to_string())?;
            Ok(vec![SshCredential::Password(password.to_string())])
        }
        SshAuthMethod::PrivateKey => {
            if config.private_key_path.trim().is_empty() {
                return Err("SSH 私钥路径不能为空。".into());
            }
            let private_key = private_key.ok_or_else(|| "未读取 SSH 私钥。".to_string())?;
            let text = std::str::from_utf8(private_key)
                .map_err(|error| format!("SSH 私钥认证失败：{error}"))?;
            SshCredential::private_key_from_text(text, ssh_secret)
                .map(|credential| vec![credential])
                .map_err(|error| format!("SSH 私钥认证失败：{error}"))
        }
    }
}

#[cfg(test)]
fn perform_ssh_validation(payload: ValidateSshTunnelPayload) -> TunnelValidationResponsePayload {
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    perform_ssh_validation_until(
        payload,
        &cancel,
        std::time::Instant::now() + ssh_transport::TOTAL_TIMEOUT,
    )
}
fn perform_ssh_validation_until(
    payload: ValidateSshTunnelPayload,
    cancel: &ssh_transport::CancellationToken,
    deadline: std::time::Instant,
) -> TunnelValidationResponsePayload {
    let auth_label = match payload.ssh_tunnel.auth_method {
        SshAuthMethod::Password => "密码",
        SshAuthMethod::PrivateKey => "私钥",
    };
    let mut diagnostics = vec![format!(
        "开始验证 SSH 通道，目标 {}@{}:{}，认证方式：{}",
        payload.ssh_tunnel.username, payload.ssh_tunnel.host, payload.ssh_tunnel.port, auth_label
    )];

    let result = (|| -> Result<(), String> {
        require_ssh_trusted_key(&payload.ssh_tunnel, true)?;
        let lease = ssh_transport::POOL.validation_until(
            SshTarget::Manual {
                config: &payload.ssh_tunnel,
                secret: payload.ssh_secret.as_deref(),
            },
            cancel,
            deadline,
        )?;
        let session = lease.session();
        let digest = session.host_key().fingerprint(HashAlg::Sha256);
        let fingerprint = verify_ssh_host_key(&payload.ssh_tunnel, Some(digest.as_bytes()), true)?;
        diagnostics.push(format!("SSH 主机指纹：{fingerprint}"));
        diagnostics.push("SSH 认证成功。".into());
        session.disconnect();
        Ok(())
    })();

    match result {
        Ok(()) => TunnelValidationResponsePayload {
            ok: true,
            host_key_sha256: diagnostics.iter().find_map(|line| {
                line.strip_prefix("SSH 主机指纹：")
                    .map(|value| value.to_string())
            }),
            error_message: None,
            diagnostics,
        },
        Err(error) => {
            diagnostics.push(error.clone());
            TunnelValidationResponsePayload {
                ok: false,
                host_key_sha256: diagnostics.iter().find_map(|line| {
                    line.strip_prefix("SSH 主机指纹：")
                        .map(|value| value.to_string())
                }),
                error_message: Some(error),
                diagnostics,
            }
        }
    }
}

fn build_remote_curl_command(payload: &SshHttpRequest) -> String {
    let _ = payload;
    "sh -s".into()
}

fn curl_config_value(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    )
}

fn heredoc_delimiter(prefix: &str, content: &str) -> String {
    let mut delimiter = prefix.to_string();
    let mut index = 0_u32;
    while content.lines().any(|line| line == delimiter) {
        index += 1;
        delimiter = format!("{prefix}_{index}");
    }
    delimiter
}

fn build_remote_curl_script(payload: &SshHttpRequest) -> String {
    let authorization = format!(
        "Authorization: {}",
        build_authorization_header(
            payload.auth.as_ref(),
            &payload.username,
            &payload.password,
            payload.auth_secret.as_deref(),
        )
    );
    let mut config_lines = vec![
        "silent".to_string(),
        "show-error".to_string(),
        "http1.1".to_string(),
        "connect-timeout = 10".to_string(),
        "max-time = 60".to_string(),
        format!("request = {}", curl_config_value(&payload.method)),
        format!(
            "header = {}",
            curl_config_value("Accept: application/json, text/plain, */*")
        ),
        format!("header = {}", curl_config_value("Connection: close")),
        format!("header = {}", curl_config_value(&authorization)),
        format!("url = {}", curl_config_value(&payload.url)),
        format!(
            "write-out = {}",
            curl_config_value("\n__ESX_STATUS__:%{http_code}\n")
        ),
    ];

    if payload.insecure_tls {
        config_lines.push("insecure".to_string());
    }

    if !payload.body_text.is_empty() {
        config_lines.push(format!(
            "header = {}",
            curl_config_value(&format!(
                "Content-Type: {}",
                payload
                    .content_type
                    .as_deref()
                    .unwrap_or("application/json")
            ))
        ));
    }

    let config_text = config_lines.join("\n");
    let config_delimiter = heredoc_delimiter("__ESX_CURL_CONFIG__", &config_text);
    let mut script = format!(
        "set -eu\n\
         config_file=$(mktemp)\n\
         body_file=\n\
         body_b64_file=\n\
         cleanup() {{\n\
         \trm -f \"$config_file\"\n\
         \tif [ -n \"$body_file\" ]; then rm -f \"$body_file\"; fi\n\
         \tif [ -n \"$body_b64_file\" ]; then rm -f \"$body_b64_file\"; fi\n\
         }}\n\
         trap cleanup EXIT HUP INT TERM\n\
         cat > \"$config_file\" <<'{config_delimiter}'\n\
         {config_text}\n\
         {config_delimiter}\n"
    );

    if !payload.body_text.is_empty() {
        let encoded_body = base64_encode(payload.body_text.as_bytes());
        let body_delimiter = heredoc_delimiter("__ESX_BODY_B64__", &encoded_body);
        script.push_str(&format!(
            "body_file=$(mktemp)\n\
             body_b64_file=$(mktemp)\n\
             cat > \"$body_b64_file\" <<'{body_delimiter}'\n\
             {encoded_body}\n\
             {body_delimiter}\n\
             if base64 -d \"$body_b64_file\" > \"$body_file\" 2>/dev/null; then\n\
             \t:\n\
             elif base64 -D \"$body_b64_file\" > \"$body_file\" 2>/dev/null; then\n\
             \t:\n\
             elif command -v openssl >/dev/null 2>&1 && openssl base64 -d -A -in \"$body_b64_file\" -out \"$body_file\" 2>/dev/null; then\n\
             \t:\n\
             else\n\
             \techo '无法在 SSH 主机上解码请求体。' >&2\n\
             \texit 97\n\
             fi\n\
             printf '%s\\n' \"data-binary = \\\"@$body_file\\\"\" >> \"$config_file\"\n"
        ));
    }

    script.push_str("curl --config \"$config_file\"\n");
    script
}

async fn perform_es_http_request(
    payload: ExecuteEsHttpRequestPayload,
) -> Result<HttpResponsePayload, DiagnosticFailure> {
    perform_es_http_request_with_timeout(payload, Duration::from_secs(60)).await
}

async fn perform_es_http_request_with_timeout(
    payload: ExecuteEsHttpRequestPayload,
    timeout: Duration,
) -> Result<HttpResponsePayload, DiagnosticFailure> {
    let url = validate_es_request_url(&payload.base_url, &payload.url)
        .map_err(|error| DiagnosticFailure::new(error, vec![]))?;
    let mut diagnostics = vec![format!(
        "开始执行 Elasticsearch 请求：{} {}{}",
        payload.method,
        url.origin().ascii_serialization(),
        url.path()
    )];
    if matches!(
        resolve_tls_mode(payload.tls.as_ref(), payload.insecure_tls),
        ConnectionTlsMode::CertificateFingerprint
    ) && url.scheme() != "https"
    {
        return Err(DiagnosticFailure::new(
            FINGERPRINT_REQUIRES_HTTPS,
            diagnostics,
        ));
    }

    let mode = http_response_reader::read_mode(payload.read_mode.as_deref(), payload.preview_bytes)
        .map_err(|error| DiagnosticFailure::new(error, diagnostics.clone()))?;
    let client = build_es_http_client(payload.tls.clone(), payload.insecure_tls)
        .await
        .map_err(|error| {
            diagnostics.push(error.clone());
            DiagnosticFailure::new(error, diagnostics.clone())
        })?;
    let method = Method::from_bytes(payload.method.as_bytes()).map_err(|error| {
        diagnostics.push(error.to_string());
        DiagnosticFailure::new(format!("HTTP 方法无效：{error}"), diagnostics.clone())
    })?;
    // 请求级期限覆盖从连接到响应体读完的全过程，逐块读取不会重置总超时。
    let mut request = client
        .request(method, url)
        .timeout(timeout)
        .header("Accept", "application/json, text/plain, */*")
        .header(
            "Authorization",
            build_authorization_header(
                payload.auth.as_ref(),
                &payload.username,
                &payload.password,
                payload.auth_secret.as_deref(),
            ),
        );

    if !payload.body_text.is_empty() {
        request = request
            .header(
                "Content-Type",
                payload
                    .content_type
                    .as_deref()
                    .unwrap_or("application/json"),
            )
            .body(payload.body_text);
    }

    let response = request.send().await.map_err(|error| {
        let message = map_reqwest_error(error);
        diagnostics.push(message.clone());
        DiagnosticFailure::new(message, diagnostics.clone())
    })?;
    let (status, result) = read_es_response(response, mode).await.map_err(|message| {
        diagnostics.push(message.clone());
        DiagnosticFailure::new(message, diagnostics.clone())
    })?;
    let status_code = status.as_u16();
    let status_text = status
        .canonical_reason()
        .map(|value| value.to_string())
        .unwrap_or_else(|| status.as_str().to_string());

    diagnostics.push(format!("收到 Elasticsearch 响应，状态 {}。", status_code));
    Ok(HttpResponsePayload {
        ok: status.is_success(),
        status: status_code,
        status_text,
        body_text: result.body_text,
        total_bytes: result.total_bytes,
        truncated: result.truncated,
        error_message: None,
        diagnostics,
    })
}

/// 直连与 SSH 端口转发共用：按响应声明的字符集读取正文。
async fn read_es_response(
    response: reqwest::Response,
    mode: http_response_reader::ReadMode,
) -> Result<(StatusCode, http_response_reader::ReadResult), String> {
    let status = response.status();
    let charset = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            value.split(';').skip(1).find_map(|parameter| {
                let (name, value) = parameter.trim().split_once('=')?;
                name.trim()
                    .eq_ignore_ascii_case("charset")
                    .then(|| value.trim().trim_matches('"').to_owned())
            })
        });
    let result = http_response_reader::read_response(response, mode, charset.as_deref())
        .await
        .map_err(|error| format!("读取 Elasticsearch 响应失败：{error}"))?;
    Ok((status, result))
}

fn resolve_es_request_url(base_url: &str, path: &str) -> String {
    format!("{}{}", base_url.trim_end_matches('/'), path)
}

fn looks_like_elasticsearch_probe_response(path: &str, body_text: &str) -> bool {
    if path == "/" {
        return body_text.contains("\"version\"")
            && (body_text.contains("\"tagline\"")
                || body_text.contains("\"cluster_name\"")
                || body_text.contains("\"cluster_uuid\"")
                || body_text.contains("\"name\""));
    }
    if path == "/_cluster/health" {
        return body_text.contains("\"cluster_name\"") && body_text.contains("\"status\"");
    }
    path == "/_security/_authenticate" && body_text.contains("\"username\"")
}

async fn perform_es_connection_validation(
    payload: ValidateEsConnectionPayload,
) -> HttpResponsePayload {
    if let Err(error) = validate_http_url(&payload.base_url) {
        return build_request_failed_payload(error, vec![]);
    }
    let probes = ["/", "/_cluster/health", "/_security/_authenticate"];
    let mut diagnostics = vec![format!("开始验证 Elasticsearch 连接：{}", payload.base_url)];
    let mut last_response: Option<HttpResponsePayload> = None;

    for path in probes {
        let probe_payload = ExecuteEsHttpRequestPayload {
            base_url: payload.base_url.clone(),
            url: resolve_es_request_url(&payload.base_url, path),
            method: "GET".into(),
            auth: payload.auth.clone(),
            username: payload.username.clone(),
            password: payload.password.clone(),
            auth_secret: payload.auth_secret.clone(),
            body_text: String::new(),
            content_type: None,
            insecure_tls: payload.insecure_tls,
            tls: payload.tls.clone(),
            read_mode: Some("full".into()),
            preview_bytes: None,
        };
        match perform_es_http_request(probe_payload).await {
            Ok(response) => {
                diagnostics.push(format!(
                    "探测 {path} -> {} {}",
                    response.status, response.status_text
                ));
                diagnostics.extend(response.diagnostics.clone());
                if response.ok && looks_like_elasticsearch_probe_response(path, &response.body_text)
                {
                    return HttpResponsePayload {
                        diagnostics,
                        ..response
                    };
                }
                last_response = Some(response);
            }
            Err(error) => {
                diagnostics.push(format!("探测 {path} 失败：{}", error.message));
                diagnostics.extend(error.diagnostics);
                last_response = Some(build_request_failed_payload(
                    format!(
                        "连接验证失败：{}",
                        diagnostics.last().cloned().unwrap_or_default()
                    ),
                    diagnostics.clone(),
                ));
            }
        }
    }

    last_response
        .unwrap_or_else(|| build_request_failed_payload("连接验证失败。".into(), diagnostics))
}

async fn perform_ai_http_request(
    payload: ExecuteAiHttpRequestPayload,
) -> Result<HttpResponsePayload, DiagnosticFailure> {
    let parsed_url =
        validate_http_url(&payload.url).map_err(|error| DiagnosticFailure::new(error, vec![]))?;
    let mut diagnostics = vec![format!(
        "开始执行 AI HTTP 请求：{} {}{}",
        payload.method,
        parsed_url.origin().ascii_serialization(),
        parsed_url.path()
    )];

    let client = build_ai_http_client().await.map_err(|error| {
        diagnostics.push(error.clone());
        DiagnosticFailure::new(error, diagnostics.clone())
    })?;
    let method = Method::from_bytes(payload.method.as_bytes()).map_err(|error| {
        diagnostics.push(error.to_string());
        DiagnosticFailure::new(format!("AI HTTP 方法无效：{error}"), diagnostics.clone())
    })?;
    let mut request = client
        .request(method, parsed_url)
        .timeout(Duration::from_secs(120));
    request = request.header(
        "Accept",
        payload.accept.as_deref().unwrap_or("application/json"),
    );
    if let Some(api_key) = payload
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        request = request.header("Authorization", format!("Bearer {api_key}"));
    }
    if let Some(body_text) = payload.body_text.filter(|value| !value.is_empty()) {
        request = request
            .header(
                "Content-Type",
                payload
                    .content_type
                    .as_deref()
                    .unwrap_or("application/json"),
            )
            .body(body_text);
    }

    let response = request.send().await.map_err(|error| {
        let message = map_reqwest_error(error);
        diagnostics.push(message.clone());
        DiagnosticFailure::new(message, diagnostics.clone())
    })?;
    let status = response.status();
    let status_code = status.as_u16();
    let status_text = status
        .canonical_reason()
        .map(|value| value.to_string())
        .unwrap_or_else(|| status.as_str().to_string());
    let body_text = response.text().await.map_err(|error| {
        let message = format!("读取 AI 服务响应失败：{}", map_reqwest_error(error));
        diagnostics.push(message.clone());
        DiagnosticFailure::new(message, diagnostics.clone())
    })?;

    diagnostics.push(format!("收到 AI 服务响应，状态 {}。", status_code));
    Ok(HttpResponsePayload {
        ok: status.is_success(),
        status: status_code,
        status_text,
        total_bytes: body_text.len() as u64,
        truncated: false,
        body_text,
        error_message: None,
        diagnostics,
    })
}

#[cfg(test)]
fn perform_ssh_http_request(
    payload: ExecuteSshHttpRequestPayload,
) -> Result<HttpResponsePayload, DiagnosticFailure> {
    let registration = ssh_transport::Registration::new(payload.request_id.clone())
        .map_err(|error| DiagnosticFailure::new(error, vec![]))?;
    let (request, tunnel, secret) = payload.into_parts();
    perform_ssh_http_request_registered(
        request,
        SshTarget::Manual {
            config: &tunnel,
            secret: secret.as_deref(),
        },
        registration,
        std::time::Instant::now() + ssh_transport::TOTAL_TIMEOUT,
    )
}

fn perform_ssh_http_request_registered(
    payload: SshHttpRequest,
    target: SshTarget<'_>,
    registration: ssh_transport::Registration,
    deadline: std::time::Instant,
) -> Result<HttpResponsePayload, DiagnosticFailure> {
    let url = validate_es_request_url(&payload.base_url, &payload.url)
        .map_err(|error| DiagnosticFailure::new(error, vec![]))?;
    let tls_mode = resolve_tls_mode(payload.tls.as_ref(), payload.insecure_tls);
    if matches!(tls_mode, ConnectionTlsMode::CertificateFingerprint) && url.scheme() != "https" {
        return Err(DiagnosticFailure::new(FINGERPRINT_REQUIRES_HTTPS, vec![]));
    }
    target
        .require_trusted_key(false)
        .map_err(|error| DiagnosticFailure::new(error, vec![]))?;
    let (ssh_host, ssh_port) = target.address();
    let mut diagnostics = vec![format!(
        "准备通过 SSH 通道访问 {}，SSH 主机 {}@{}:{}，认证方式：{}",
        format!("{}{}", url.origin().ascii_serialization(), url.path()),
        target.username(),
        ssh_host,
        ssh_port,
        target.auth_label()
    )];

    let host = url
        .host_str()
        .ok_or_else(|| {
            diagnostics.push("请求地址中没有可用的主机名。".into());
            DiagnosticFailure::new(
                "请求地址缺少主机名，无法通过 SSH 主机发起请求。",
                diagnostics.clone(),
            )
        })?
        .to_string();
    let target_port = url.port_or_known_default().ok_or_else(|| {
        diagnostics.push("请求地址中没有可用端口。".into());
        DiagnosticFailure::new(
            "请求地址缺少端口，无法通过 SSH 主机发起请求。",
            diagnostics.clone(),
        )
    })?;
    diagnostics.push(format!("目标 Elasticsearch：{}:{}", host, target_port));

    let mode = http_response_reader::read_mode(payload.read_mode.as_deref(), payload.preview_bytes)
        .map_err(|error| DiagnosticFailure::new(error, diagnostics.clone()))?;
    let limit = match mode {
        http_response_reader::ReadMode::Full => None,
        http_response_reader::ReadMode::Preview { max_bytes } => Some(max_bytes),
    };
    // 证书配置与请求内容的错误在连接 SSH 之前返回。
    let tls_config = (url.scheme() == "https")
        .then(|| ssh_forward::build_tls_config(payload.tls.as_ref(), payload.insecure_tls))
        .transpose()
        .map_err(|error| DiagnosticFailure::new(error, diagnostics.clone()))?;
    let requires_local_tls = tls_config.is_some()
        && matches!(
            tls_mode,
            ConnectionTlsMode::CaCertificate | ConnectionTlsMode::CertificateFingerprint
        );
    let request = ssh_forward::build_request(&url, &payload)
        .map_err(|error| DiagnosticFailure::new(error, diagnostics.clone()))?;
    let mut lease = ssh_transport::POOL
        .checkout_until(target, &registration.cancel, deadline)
        .map_err(|error| DiagnosticFailure::new(error, diagnostics.clone()))?;
    let forwarded = ssh_forward::execute(
        lease.session(),
        &host,
        target_port,
        tls_config,
        request,
        mode,
        &registration.cancel,
        deadline,
    );
    let response = match forwarded {
        Ok(response) => {
            diagnostics.push("请求已通过 SSH 端口转发发送。".into());
            response
        }
        Err(ssh_forward::ForwardError::Failed(error)) => {
            return Err(DiagnosticFailure::new(error, diagnostics))
        }
        // 远程 curl 无法执行这两种校验；宁可失败，也不能降级为更弱的校验后发送认证信息。
        Err(ssh_forward::ForwardError::Refused) if requires_local_tls => {
            return Err(DiagnosticFailure::new(
                format!(
                    "SSH 服务器不允许端口转发，无法使用 CA 证书或证书指纹校验。请在 SSH 服务器上允许转发到 {host}:{target_port}（AllowTcpForwarding、PermitOpen），或改用默认校验。"
                ),
                diagnostics,
            ))
        }
        Err(ssh_forward::ForwardError::Refused) => {
            diagnostics.push("SSH 服务器不允许端口转发，改由 SSH 主机上的 curl 发送请求。".into());
            ssh_transport::execute(
                lease.session(),
                &build_remote_curl_command(&payload),
                &build_remote_curl_script(&payload),
                limit,
                &registration.cancel,
                deadline,
            )
            .map_err(|error| DiagnosticFailure::new(error, diagnostics.clone()))?
        }
    };
    lease.reuse();
    if !response.stderr.is_empty() {
        diagnostics.push(format!("远程 curl stderr：{}", response.stderr));
    }
    let status_code = response.status;
    let body_text = response.body;
    let status = StatusCode::from_u16(status_code).unwrap_or(StatusCode::BAD_GATEWAY);
    let status_text = status
        .canonical_reason()
        .map(|value| value.to_string())
        .unwrap_or_else(|| status.as_str().to_string());

    diagnostics.push(format!("收到 Elasticsearch 响应，状态 {}。", status_code));

    Ok(HttpResponsePayload {
        ok: status.is_success(),
        status: status_code,
        status_text,
        total_bytes: response.total_bytes,
        truncated: response.truncated,
        body_text,
        error_message: None,
        diagnostics: {
            diagnostics.push(format!("HTTP 请求完成，状态 {}", status_code));
            diagnostics
        },
    })
}

#[tauri::command]
pub(crate) async fn execute_es_http_request(
    payload: ExecuteEsHttpRequestPayload,
) -> Result<HttpResponsePayload, String> {
    Ok(match perform_es_http_request(payload).await {
        Ok(response) => response,
        Err(error) => build_request_failed_payload(error.message, error.diagnostics),
    })
}

#[tauri::command]
pub(crate) async fn validate_es_connection(
    payload: ValidateEsConnectionPayload,
) -> Result<HttpResponsePayload, String> {
    Ok(perform_es_connection_validation(payload).await)
}

#[tauri::command]
pub(crate) async fn execute_ai_http_request_stream(
    payload: ExecuteAiHttpRequestPayload,
    request_id: String,
    on_event: tauri::ipc::Channel<ai_stream::AiStreamEvent>,
) -> Result<(), String> {
    ai_stream::run(payload, request_id, move |event| {
        on_event.send(event).map_err(|error| error.to_string())
    })
    .await
}

#[tauri::command]
pub(crate) fn cancel_ai_http_request(request_id: String) -> Result<(), String> {
    ai_stream::cancel(&request_id)
}

#[tauri::command]
pub(crate) fn ack_ai_stream_chunk(request_id: String, sequence: u64) -> Result<(), String> {
    ai_stream::ack(&request_id, sequence)
}

#[tauri::command]
pub(crate) async fn execute_ai_http_request(
    payload: ExecuteAiHttpRequestPayload,
) -> Result<HttpResponsePayload, String> {
    Ok(match perform_ai_http_request(payload).await {
        Ok(response) => response,
        Err(error) => build_request_failed_payload(error.message, error.diagnostics),
    })
}

#[tauri::command]
pub(crate) async fn execute_ssh_http_request(
    payload: ExecuteSshHttpRequestPayload,
) -> Result<HttpResponsePayload, String> {
    let deadline = std::time::Instant::now() + ssh_transport::TOTAL_TIMEOUT;
    let registration = ssh_transport::Registration::new(payload.request_id.clone())?;
    let permit = ssh_transport::admit(&registration.cancel, deadline).await?;
    let wait_cancel = registration.cancel.clone();
    let work = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let (request, tunnel, secret) = payload.into_parts();
        let target = SshTarget::Manual {
            config: &tunnel,
            secret: secret.as_deref(),
        };
        match perform_ssh_http_request_registered(request, target, registration, deadline) {
            Ok(response) => response,
            Err(error) => build_request_failed_payload(error.message, error.diagnostics),
        }
    });
    ssh_transport::await_work(&wait_cancel, deadline, work).await
}

#[tauri::command]
pub(crate) fn cancel_ssh_http_request(request_id: String) -> Result<(), String> {
    ssh_transport::cancel(&request_id);
    Ok(())
}

#[tauri::command]
pub(crate) async fn validate_ssh_tunnel(
    payload: ValidateSshTunnelPayload,
) -> Result<TunnelValidationResponsePayload, String> {
    let deadline = std::time::Instant::now() + ssh_transport::TOTAL_TIMEOUT;
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let permit = ssh_transport::admit(&cancel, deadline).await?;
    let wait_cancel = cancel.clone();
    let work = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        perform_ssh_validation_until(payload, &cancel, deadline)
    });
    ssh_transport::await_work(&wait_cancel, deadline, work).await
}

#[cfg(test)]
mod security_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn request_payload(url: &str, base_url: &str) -> ExecuteEsHttpRequestPayload {
        serde_json::from_value(serde_json::json!({
            "url": url, "baseUrl": base_url, "method": "GET",
            "username": "fixture-user", "password": "fixture-password",
            "bodyText": "", "insecureTls": false
        }))
        .unwrap()
    }

    fn ssh_payload() -> ExecuteSshHttpRequestPayload {
        serde_json::from_value(serde_json::json!({
            "url": "https://es.example.invalid/", "baseUrl": "https://es.example.invalid",
            "method": "GET", "username": "fixture-user", "password": "fixture-password",
            "bodyText": "", "insecureTls": false,
            "sshTunnel": { "host": "127.0.0.1", "port": 0, "username": "fixture-user",
                "authMethod": "password", "privateKeyPath": "", "hostKeyPolicy": "strict" },
            "sshSecret": "fixture-password"
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn es_total_timeout_stops_dripping_preview_and_full_responses() {
        use std::io::{Read, Write};
        for mode in ["full", "preview"] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = [0; 4096];
                let _request_len = socket.read(&mut request).unwrap();
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 40\r\n\r\n")
                    .unwrap();
                for _ in 0..40 {
                    if socket.write_all(b"x").is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            let mut payload = request_payload(&url, &url);
            payload.read_mode = Some(mode.into());
            payload.preview_bytes = Some(2);
            let started = std::time::Instant::now();
            let result =
                perform_es_http_request_with_timeout(payload, Duration::from_millis(180)).await;
            assert!(result.is_err());
            assert!(started.elapsed() < Duration::from_millis(700));
            server.join().unwrap();
        }
    }

    #[tokio::test]
    async fn rejects_cross_origin_requests_before_sending_credentials() {
        let failure = perform_es_http_request(request_payload(
            "http://127.0.0.1:0/",
            "https://es.example.invalid",
        ))
        .await
        .unwrap_err();
        assert!(failure.message.contains("同源"), "{}", failure.message);
    }

    #[tokio::test]
    async fn rejects_url_credentials_without_echoing_them() {
        let failure = perform_es_http_request(request_payload(
            "http://fixture-user:fixture-password@127.0.0.1:0/",
            "http://127.0.0.1:0",
        ))
        .await
        .unwrap_err();
        assert!(
            failure.message.contains("用户名或密码"),
            "{}",
            failure.message
        );
        assert!(!format!("{failure:?}").contains("fixture-password"));
    }

    #[test]
    fn rejects_missing_ssh_pin_before_connecting() {
        let failure = perform_ssh_http_request(ssh_payload()).unwrap_err();
        assert!(failure.message.contains("可信指纹"), "{}", failure.message);
    }

    #[test]
    fn rejects_strict_ssh_validation_without_pin_before_connecting() {
        let payload = ssh_payload();
        let result = perform_ssh_validation(ValidateSshTunnelPayload {
            ssh_tunnel: payload.ssh_tunnel,
            ssh_secret: payload.ssh_secret,
        });
        assert!(result.error_message.unwrap().contains("可信指纹"));
    }

    #[tokio::test]
    async fn rejects_missing_tls_fingerprint_when_building_client() {
        let tls = ConnectionTlsConfig {
            mode: Some(ConnectionTlsMode::CertificateFingerprint),
            ca_path: None,
            fingerprint: None,
        };
        assert!(build_es_http_client(Some(tls), false).await.is_err());
    }

    #[test]
    fn builds_authorization_headers_for_supported_auth_types() {
        assert_eq!(
            build_authorization_header(
                Some(&ConnectionAuthConfig {
                    auth_type: None,
                    r#type: Some(ConnectionAuthType::Basic),
                }),
                "elastic",
                "fallback",
                Some("elastic:secret"),
            ),
            "Basic ZWxhc3RpYzpzZWNyZXQ="
        );
        assert_eq!(
            build_authorization_header(
                Some(&ConnectionAuthConfig {
                    auth_type: None,
                    r#type: Some(ConnectionAuthType::ApiKey),
                }),
                "elastic",
                "fallback",
                Some("encoded-key"),
            ),
            "ApiKey encoded-key"
        );
        assert_eq!(
            build_authorization_header(
                Some(&ConnectionAuthConfig {
                    auth_type: None,
                    r#type: Some(ConnectionAuthType::Bearer),
                }),
                "elastic",
                "fallback",
                Some("token"),
            ),
            "Bearer token"
        );
    }

    #[test]
    fn resolves_legacy_insecure_tls_mode() {
        assert!(matches!(
            resolve_tls_mode(None, true),
            ConnectionTlsMode::Insecure
        ));
        assert!(matches!(
            resolve_tls_mode(None, false),
            ConnectionTlsMode::Default
        ));
    }

    #[test]
    fn matches_sha256_fingerprint_formats() {
        let digest = [7_u8; 32];
        let hex = compact_hex(&digest);
        let colon_hex = hex
            .as_bytes()
            .chunks(2)
            .map(|chunk| std::str::from_utf8(chunk).unwrap())
            .collect::<Vec<_>>()
            .join(":");

        assert!(fingerprint_matches(
            &format!("SHA256:{}", base64_encode(&digest)),
            &digest
        ));
        assert!(fingerprint_matches(
            &format!("SHA256:{}", base64_encode(&digest).trim_end_matches('=')),
            &digest
        ));
        assert!(fingerprint_matches(&hex, &digest));
        assert!(fingerprint_matches(&colon_hex, &digest));
        assert!(!fingerprint_matches("SHA256:not-the-same", &digest));
    }

    #[test]
    fn remote_curl_command_does_not_expose_authorization_secret() {
        let payload = ExecuteSshHttpRequestPayload {
            request_id: None,
            base_url: "https://es.example.com:9200".into(),
            url: "https://es.example.com:9200/orders/_bulk".into(),
            method: "POST".into(),
            auth: Some(ConnectionAuthConfig {
                auth_type: None,
                r#type: Some(ConnectionAuthType::Basic),
            }),
            username: "elastic".into(),
            password: "fallback".into(),
            auth_secret: Some("elastic:secret".into()),
            body_text: "{\"index\":{}}\n{\"id\":1}".into(),
            content_type: Some("application/x-ndjson".into()),
            insecure_tls: false,
            tls: None,
            read_mode: None,
            preview_bytes: None,
            ssh_tunnel: SshTunnelConfig {
                host: "jump.example.com".into(),
                port: 22,
                username: "ops".into(),
                auth_method: SshAuthMethod::Password,
                private_key_path: String::new(),
                host_key_policy: None,
                trusted_host_key_sha256: None,
            },
            ssh_secret: Some("ssh-password".into()),
        };

        let command = build_remote_curl_command(&payload.into_parts().0);

        assert_eq!(command, "sh -s");
        assert!(!command.contains("Authorization"));
        assert!(!command.contains("secret"));
    }
}

#[cfg(test)]
mod ssh_timeout_tests {
    #[test]
    fn remote_curl_has_bounded_execution() {
        let payload: super::ExecuteSshHttpRequestPayload = serde_json::from_value(serde_json::json!({
            "baseUrl":"http://localhost:9200", "url":"http://localhost:9200", "method":"GET", "username":"", "password":"", "bodyText":"", "insecureTls":false,
            "sshTunnel": { "host":"localhost", "port":22, "username":"test", "authMethod":"password", "privateKeyPath":"" }
        })).unwrap();
        let script = super::build_remote_curl_script(&payload.into_parts().0);
        assert!(script.contains("connect-timeout = 10"));
        assert!(script.contains("max-time = 60"));
    }
}

#[cfg(test)]
mod transport_bench;
