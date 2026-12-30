//! 连接与 SSH 通道的查询、保存和删除。凭据只写入金库，前端只能得知是否已保存。

use super::{
    connection_store::{
        timestamp, Document, EsConnection, EsConnectionAuth, EsConnectionStore, EsConnectionTls,
        EsEnvironment, EsSshProfile, EsSshTunnel, StoreGuard,
    },
    password_vault_key, secret_vault_key, validate_http_url, validate_ssh_tunnel_config,
    ConnectionAuthType, ConnectionPasswordHint, ConnectionTlsMode, EsSecretsVault,
    SecretsMigrationHint, SecretsVault, SshAuthMethod, SshHostKeyPolicy, SshTunnelConfig,
    TunnelValidation, SSH_AUTH_SECRET_KEY,
};
use crate::shared::secrets::{SecretInput, SecretStatus};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[derive(Debug, Serialize, specta::Type)]
pub(crate) struct EsConnectionView {
    #[serde(flatten)]
    connection: EsConnection,
    secret: SecretStatus,
}

#[derive(Debug, Serialize, specta::Type)]
pub(crate) struct EsSshProfileView {
    #[serde(flatten)]
    profile: EsSshProfile,
    secret: SecretStatus,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EsConnections {
    connections: Vec<EsConnectionView>,
    ssh_profiles: Vec<EsSshProfileView>,
    /// 金库能否读取。不能读取时无从得知是否已保存，各项凭据都按已保存返回，
    /// 使编辑时默认保留，不会误删。
    secrets_available: bool,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EsConnectionInput {
    /// 编辑已保存的连接时提供。
    pub(super) id: Option<String>,
    pub(super) name: String,
    pub(super) base_url: String,
    pub(super) username: String,
    pub(super) auth_type: ConnectionAuthType,
    pub(super) tls: EsConnectionTls,
    pub(super) environment: EsEnvironment,
    pub(super) readonly: bool,
    pub(super) ssh_profile_id: Option<String>,
    /// 密码、API Key 或令牌，由认证方式决定。
    pub(super) secret: SecretInput,
    /// 用户已确认在生产环境跳过证书校验。
    pub(super) allow_insecure_production_tls: bool,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EsSshProfileInput {
    /// 编辑已保存的通道时提供。
    id: Option<String>,
    name: String,
    host: String,
    port: u16,
    username: String,
    auth_method: SshAuthMethod,
    private_key_path: String,
    /// SSH 密码或私钥口令，由认证方式决定。
    secret: SecretInput,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveEsSshProfileResponse {
    /// 验证未通过时不保存，此项为空。
    profile: Option<EsSshProfileView>,
    error_message: Option<String>,
    diagnostics: Vec<String>,
}

fn auth_secret_account(auth_type: ConnectionAuthType, username: &str) -> String {
    match auth_type {
        ConnectionAuthType::Basic => format!("auth-basic:{}", username.trim()),
        ConnectionAuthType::ApiKey => "auth-api-key".into(),
        ConnectionAuthType::Bearer => "auth-bearer-token".into(),
    }
}

/// 连接已保存的密码、API Key 或令牌。
pub(super) fn auth_secret(vault: &SecretsVault, connection: &EsConnection) -> Option<String> {
    let value = |key: String| vault.values.get(&key).filter(|value| !value.is_empty());
    let auth_type = connection.auth.r#type;
    let saved = value(secret_vault_key(
        &connection.id,
        &auth_secret_account(auth_type, &connection.username),
    ));
    if auth_type != ConnectionAuthType::Basic {
        return saved.cloned();
    }
    // 按 `用户名:密码` 保存；更早的版本只单独保存密码。
    let password = saved.map(|pair| {
        pair.strip_prefix(connection.username.trim())
            .and_then(|rest| rest.strip_prefix(':'))
            .unwrap_or(pair)
    });
    password
        .filter(|password| !password.is_empty())
        .or_else(|| {
            value(password_vault_key(&connection.id, &connection.username)).map(String::as_str)
        })
        .map(str::to_owned)
}

pub(super) fn ssh_secret(vault: &SecretsVault, profile_id: &str) -> Option<String> {
    vault
        .values
        .get(&secret_vault_key(profile_id, SSH_AUTH_SECRET_KEY))
        .filter(|value| !value.is_empty())
        .cloned()
}

fn auth_secret_entries(connection: &EsConnection, secret: &str) -> Vec<(String, String)> {
    let auth_type = connection.auth.r#type;
    let account = auth_secret_account(auth_type, &connection.username);
    let key = secret_vault_key(&connection.id, &account);
    if auth_type != ConnectionAuthType::Basic {
        return vec![(key, secret.to_owned())];
    }
    // 旧版本两处都会读取，降级后仍可使用。
    vec![
        (key, format!("{}:{secret}", connection.username)),
        (
            password_vault_key(&connection.id, &connection.username),
            secret.to_owned(),
        ),
    ]
}

/// 金库中属于该连接的认证凭据，不含同一 ID 下的 SSH 凭据。
fn auth_secret_keys(vault: &SecretsVault, connection_id: &str) -> Vec<String> {
    let prefixes = [
        password_vault_key(connection_id, ""),
        secret_vault_key(connection_id, "auth-"),
    ];
    vault
        .values
        .keys()
        .filter(|key| prefixes.iter().any(|prefix| key.starts_with(prefix)))
        .cloned()
        .collect()
}

/// 同时修改连接数据与金库。任何一步失败都恢复原样，不会留下没有连接的凭据，
/// 也不会让连接配上不属于它的凭据。
fn commit(
    store: &mut StoreGuard<'_>,
    vault: &EsSecretsVault,
    document: Document,
    upserts: Vec<(String, String)>,
    removals: Vec<String>,
) -> Result<(), String> {
    let previous_document = (**store).clone();
    let previous: Vec<_> = vault.with_read(|vault| {
        upserts
            .iter()
            .map(|(key, _)| (key.clone(), vault.values.get(key).cloned()))
            .collect()
    })?;
    let removals: Vec<_> = vault.with_read(|vault| {
        removals
            .into_iter()
            .filter(|key| vault.values.contains_key(key))
            .collect()
    })?;
    let restore_secrets = || {
        if previous.is_empty() {
            return Ok(());
        }
        vault.with_mut(|vault| {
            for (key, value) in &previous {
                match value {
                    Some(value) => vault.values.insert(key.clone(), value.clone()),
                    None => vault.values.remove(key),
                };
            }
            Ok(())
        })
    };
    let with_rollback = |error: String, results: Vec<Result<(), String>>| {
        let failures: Vec<_> = results.into_iter().filter_map(Result::err).collect();
        if failures.is_empty() {
            error
        } else {
            format!("{error}。恢复原数据时出错：{}", failures.join("；"))
        }
    };

    if !upserts.is_empty() {
        vault.with_mut(|vault| {
            vault.values.extend(upserts);
            Ok(())
        })?;
    }
    if let Err(error) = store.replace(document) {
        return Err(with_rollback(error, vec![restore_secrets()]));
    }
    // 不再使用的凭据最后删除：在此之前中断，旧定义仍有对应的凭据。
    if !removals.is_empty() {
        let removed = vault.with_mut(|vault| {
            for key in &removals {
                vault.values.remove(key);
            }
            Ok(())
        });
        if let Err(error) = removed {
            let restored = vec![store.replace(previous_document), restore_secrets()];
            return Err(with_rollback(error, restored));
        }
    }
    Ok(())
}

fn migration_hint(document: &Document, ai_base_url: Option<String>) -> SecretsMigrationHint {
    SecretsMigrationHint {
        connections: document
            .connections()
            .into_iter()
            .map(|connection| ConnectionPasswordHint {
                connection_id: connection.id,
                username: connection.username,
            })
            .collect(),
        ssh_profile_ids: document
            .ssh_profiles()
            .into_iter()
            .map(|profile| profile.id)
            .collect(),
        ai_base_url,
    }
}

fn load(
    store: &EsConnectionStore,
    vault: Option<&EsSecretsVault>,
) -> Result<EsConnections, String> {
    let document = store.lock()?;
    let secrets = vault.and_then(|vault| {
        let values = vault
            .load_vault(&migration_hint(&document, None))
            .and_then(|status| {
                if status.migrated_legacy_entries > 0 {
                    log::info!(
                        "已从旧版钥匙串迁移 {} 项 ES 凭据",
                        status.migrated_legacy_entries
                    );
                }
                vault.with_read(SecretsVault::clone)
            });
        values
            .inspect_err(|error| log::warn!("读取 ES 凭据金库失败：{error}"))
            .ok()
    });
    let status = |read: &dyn Fn(&SecretsVault) -> Option<String>| match &secrets {
        Some(vault) => SecretStatus::of(&read(vault)),
        None => SecretStatus::Saved,
    };
    Ok(EsConnections {
        connections: document
            .connections()
            .into_iter()
            .map(|connection| EsConnectionView {
                secret: status(&|vault| auth_secret(vault, &connection)),
                connection,
            })
            .collect(),
        ssh_profiles: document
            .ssh_profiles()
            .into_iter()
            .map(|profile| EsSshProfileView {
                secret: status(&|vault| ssh_secret(vault, &profile.id)),
                profile,
            })
            .collect(),
        secrets_available: secrets.is_some(),
    })
}

/// AI 的 API Key 是否已为该服务地址保存；旧密钥没有绑定地址时，绑定到此地址。
fn ai_api_key_status(
    store: &EsConnectionStore,
    vault: &EsSecretsVault,
    base_url: String,
) -> Result<SecretStatus, String> {
    let document = store.lock()?;
    // 首次读取旧版钥匙串时会一并迁移全部凭据，因此同样要提供各连接的线索。
    let status = vault.load_vault(&migration_hint(&document, Some(base_url)))?;
    Ok(if status.ai_api_key_configured {
        SecretStatus::Saved
    } else {
        SecretStatus::None
    })
}

fn normalize_base_url(input: &str) -> Result<String, String> {
    let invalid = "连接地址必须是有效的 HTTP 或 HTTPS 地址，且不能包含账号、密码、查询参数或片段。";
    let trimmed = input.trim();
    let malformed_escape = trimmed.split('%').skip(1).any(|rest| {
        !rest
            .as_bytes()
            .get(..2)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
    });
    if malformed_escape
        || trimmed.contains(|c: char| c.is_whitespace() || c.is_control() || "\\?#".contains(c))
        || validate_http_url(trimmed).is_err()
        || !trimmed.contains("://")
    {
        return Err(invalid.into());
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

fn trimmed(value: Option<&String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// 按输入得到连接定义，并检查安全设置。`previous` 为正在编辑的连接。
fn build_connection(
    input: &EsConnectionInput,
    previous: Option<&EsConnection>,
) -> Result<EsConnection, String> {
    let base_url = normalize_base_url(&input.base_url)?;
    let tls = EsConnectionTls {
        mode: input.tls.mode,
        ca_path: trimmed(input.tls.ca_path.as_ref()),
        fingerprint: trimmed(input.tls.fingerprint.as_ref()),
    };
    match tls.mode {
        ConnectionTlsMode::Insecure
            if input.environment == EsEnvironment::Prod && !input.allow_insecure_production_tls =>
        {
            return Err("生产连接不允许使用跳过 TLS 校验。".into())
        }
        ConnectionTlsMode::CaCertificate if tls.ca_path.is_none() => {
            return Err("CA 证书模式需要填写 CA 证书路径。".into())
        }
        ConnectionTlsMode::CertificateFingerprint if tls.fingerprint.is_none() => {
            return Err("证书指纹模式需要填写 SHA256 指纹。".into())
        }
        _ => {}
    }
    let now = timestamp();
    let name = input.name.trim();
    Ok(EsConnection {
        id: previous.map_or_else(
            || uuid::Uuid::new_v4().to_string(),
            |entry| entry.id.clone(),
        ),
        name: if name.is_empty() { &base_url } else { name }.to_owned(),
        username: input.username.trim().to_owned(),
        auth: EsConnectionAuth {
            r#type: input.auth_type,
        },
        insecure_tls: tls.mode == ConnectionTlsMode::Insecure,
        tls,
        environment: input.environment,
        readonly: input.readonly,
        ssh_profile_id: trimmed(input.ssh_profile_id.as_ref()),
        created_at: previous.map_or_else(|| now.clone(), |entry| entry.created_at.clone()),
        updated_at: now.clone(),
        last_used_at: now,
        base_url,
    })
}

fn find_previous<T>(
    id: Option<&String>,
    find: impl FnOnce(&str) -> Option<T>,
    label: &str,
) -> Result<Option<T>, String> {
    id.map(|id| find(id).ok_or_else(|| format!("{label}不存在或已被删除，请刷新后重试。")))
        .transpose()
}

/// 得到输入对应的连接定义与凭据，供保存或测试使用。
pub(super) fn resolve_connection(
    document: &Document,
    vault: &EsSecretsVault,
    input: EsConnectionInput,
) -> Result<(EsConnection, Option<String>), String> {
    let previous = find_previous(input.id.as_ref(), |id| document.connection(id), "连接")?;
    let connection = build_connection(&input, previous.as_ref())?;
    let saved = match (&input.secret, &previous) {
        // 密码、API Key 与令牌不能互相替代，更换认证方式后必须重新输入。
        (SecretInput::Keep, Some(previous)) if previous.auth == connection.auth => {
            Some(vault.with_read(|vault| auth_secret(vault, previous))?)
        }
        _ => None,
    };
    let secret = input.secret.resolve(saved.as_ref())?;
    let secret = match connection.auth.r#type {
        ConnectionAuthType::Basic => secret,
        _ => trimmed(secret.as_ref()),
    };
    if secret.is_some()
        && connection.auth.r#type == ConnectionAuthType::Basic
        && connection.username.is_empty()
    {
        return Err("请填写用户名。".into());
    }
    Ok((connection, secret))
}

fn save_connection(
    store: &EsConnectionStore,
    vault: &EsSecretsVault,
    input: EsConnectionInput,
) -> Result<EsConnectionView, String> {
    let mut store = store.lock()?;
    let (connection, secret) = resolve_connection(&store, vault, input)?;
    let upserts = secret
        .as_deref()
        .map(|secret| auth_secret_entries(&connection, secret))
        .unwrap_or_default();
    let mut removals = vault.with_read(|vault| auth_secret_keys(vault, &connection.id))?;
    removals.retain(|key| !upserts.iter().any(|(kept, _)| kept == key));
    let mut document = (*store).clone();
    document.put_connection(&connection);
    commit(&mut store, vault, document, upserts, removals)?;
    Ok(EsConnectionView {
        connection,
        secret: SecretStatus::of(&secret),
    })
}

fn delete_connection(
    store: &EsConnectionStore,
    vault: &EsSecretsVault,
    id: &str,
) -> Result<(), String> {
    let mut store = store.lock()?;
    let mut document = (*store).clone();
    document.remove_connection(id);
    let removals = vault.with_read(|vault| {
        let mut keys = auth_secret_keys(vault, id);
        // 旧式通道与连接共用 ID，此时通道仍然保留。
        if document.ssh_profile(id).is_none() {
            keys.push(secret_vault_key(id, SSH_AUTH_SECRET_KEY));
        }
        keys
    })?;
    commit(&mut store, vault, document, Vec::new(), removals)
}

fn mark_connection_used(store: &EsConnectionStore, id: &str) -> Result<(), String> {
    let mut store = store.lock()?;
    let Some(mut connection) = store.connection(id) else {
        return Ok(());
    };
    connection.last_used_at = timestamp();
    let mut document = (*store).clone();
    document.put_connection(&connection);
    store.replace(document)
}

impl EsSshProfile {
    pub(super) fn tunnel_config(&self) -> SshTunnelConfig {
        SshTunnelConfig {
            host: self.tunnel.host.clone(),
            port: self.tunnel.port,
            username: self.tunnel.username.clone(),
            auth_method: self.tunnel.auth_method,
            private_key_path: self.tunnel.private_key_path.clone(),
            host_key_policy: Some(self.host_key_policy),
            trusted_host_key_sha256: self.trusted_host_key_sha256.clone(),
            trusted_host_key_algorithm: self.trusted_host_key_algorithm.clone(),
        }
    }

    /// 记录验证时确认的主机密钥。已有指纹不变；旧记录缺少的算法在此补上。
    fn trust(&mut self, validation: &TunnelValidation) {
        if self.trusted_host_key_sha256.is_none() {
            self.trusted_host_key_sha256 = validation.host_key_sha256.clone();
        }
        self.trusted_host_key_algorithm = validation.host_key_algorithm.clone();
    }
}

/// 得到输入对应的通道定义与凭据；指纹沿用已保存的记录。
fn resolve_ssh_profile(
    document: &Document,
    vault: &EsSecretsVault,
    input: EsSshProfileInput,
) -> Result<(EsSshProfile, Option<String>), String> {
    let previous = find_previous(input.id.as_ref(), |id| document.ssh_profile(id), "SSH 通道")?;
    let tunnel = EsSshTunnel {
        host: input.host.trim().to_owned(),
        port: input.port,
        username: input.username.trim().to_owned(),
        auth_method: input.auth_method,
        private_key_path: input.private_key_path.trim().to_owned(),
        terminal_ssh_connection_id: None,
    };
    if tunnel.host.is_empty() {
        return Err("请填写 SSH 主机地址。".into());
    }
    if tunnel.username.is_empty() {
        return Err("请填写 SSH 用户名。".into());
    }
    if tunnel.port == 0 {
        return Err("SSH 端口必须是 1 到 65535 之间的整数。".into());
    }
    if tunnel.auth_method == SshAuthMethod::PrivateKey && tunnel.private_key_path.is_empty() {
        return Err("请填写 SSH 私钥路径。".into());
    }
    let saved = match (&input.secret, &previous) {
        // 密码与私钥口令不能互相替代。
        (SecretInput::Keep, Some(previous))
            if previous.tunnel.auth_method == tunnel.auth_method =>
        {
            Some(vault.with_read(|vault| ssh_secret(vault, &previous.id))?)
        }
        _ => None,
    };
    let secret = input.secret.resolve(saved.as_ref())?;
    if tunnel.auth_method == SshAuthMethod::Password && secret.is_none() {
        return Err("请填写 SSH 密码。".into());
    }
    let now = timestamp();
    let name = input.name.trim();
    let profile = EsSshProfile {
        id: previous.as_ref().map_or_else(
            || uuid::Uuid::new_v4().to_string(),
            |entry| entry.id.clone(),
        ),
        name: if name.is_empty() {
            format!("{}@{}", tunnel.username, tunnel.host)
        } else {
            name.to_owned()
        },
        tunnel,
        created_at: previous
            .as_ref()
            .map_or_else(|| now.clone(), |entry| entry.created_at.clone()),
        updated_at: now.clone(),
        last_verified_at: now,
        host_key_policy: previous
            .as_ref()
            .map_or(SshHostKeyPolicy::TrustOnFirstUse, |entry| {
                entry.host_key_policy
            }),
        trusted_host_key_sha256: previous
            .as_ref()
            .and_then(|entry| entry.trusted_host_key_sha256.clone()),
        trusted_host_key_algorithm: previous.and_then(|entry| entry.trusted_host_key_algorithm),
    };
    Ok((profile, secret))
}

fn save_ssh_profile(
    store: &EsConnectionStore,
    vault: &EsSecretsVault,
    profile: EsSshProfile,
    secret: Option<String>,
) -> Result<EsSshProfileView, String> {
    let mut store = store.lock()?;
    let key = secret_vault_key(&profile.id, SSH_AUTH_SECRET_KEY);
    let status = SecretStatus::of(&secret);
    let (upserts, removals) = match secret {
        Some(secret) => (vec![(key, secret)], vec![]),
        None => (vec![], vec![key]),
    };
    let mut document = (*store).clone();
    document.put_ssh_profile(&profile);
    commit(&mut store, vault, document, upserts, removals)?;
    Ok(EsSshProfileView {
        profile,
        secret: status,
    })
}

fn delete_ssh_profile(
    store: &EsConnectionStore,
    vault: &EsSecretsVault,
    id: &str,
) -> Result<(), String> {
    let mut store = store.lock()?;
    let mut document = (*store).clone();
    document.remove_ssh_profile(id);
    let removals = vec![secret_vault_key(id, SSH_AUTH_SECRET_KEY)];
    commit(&mut store, vault, document, Vec::new(), removals)
}

/// 为只有指纹的旧记录补上算法；记录在此期间改变时不处理。
fn remember_host_key_algorithm(
    store: &EsConnectionStore,
    tested: &EsSshProfile,
    validation: &TunnelValidation,
) -> Result<(), String> {
    let mut store = store.lock()?;
    let Some(mut profile) = store
        .ssh_profile(&tested.id)
        .filter(|entry| entry == tested)
    else {
        return Ok(());
    };
    if profile.trusted_host_key_sha256.is_none() || profile.trusted_host_key_algorithm.is_some() {
        return Ok(());
    }
    profile.trust(validation);
    let mut document = (*store).clone();
    document.put_ssh_profile(&profile);
    store.replace(document)
}

/// 在阻塞线程池中访问连接数据与金库：两者都读写文件，金库还可能访问系统钥匙串。
pub(super) async fn with_stores<T: Send + 'static>(
    app: &AppHandle,
    op: impl FnOnce(&EsConnectionStore, &EsSecretsVault) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let vault = app
            .try_state::<EsSecretsVault>()
            .ok_or("ES 凭据金库未能初始化，请解决启动问题并重新启动后再试。")?;
        op(&app.state::<EsConnectionStore>(), &vault)
    })
    .await
    .map_err(|_| "ES 本地数据操作被中断".to_owned())?
}

/// 列出连接与 SSH 通道。首次启动时先从旧版数据迁移。
#[tauri::command]
pub(crate) async fn load_es_connections(app: AppHandle) -> Result<EsConnections, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let vault = app.try_state::<EsSecretsVault>();
        load(&app.state::<EsConnectionStore>(), vault.as_deref())
    })
    .await
    .map_err(|_| "ES 本地数据操作被中断".to_owned())?
}

#[tauri::command]
pub(crate) async fn get_ai_api_key_status(
    app: AppHandle,
    base_url: String,
) -> Result<SecretStatus, String> {
    with_stores(&app, |store, vault| {
        ai_api_key_status(store, vault, base_url)
    })
    .await
}

#[tauri::command]
pub(crate) async fn save_es_connection(
    app: AppHandle,
    input: EsConnectionInput,
) -> Result<EsConnectionView, String> {
    with_stores(&app, |store, vault| save_connection(store, vault, input)).await
}

#[tauri::command]
pub(crate) async fn delete_es_connection(
    app: AppHandle,
    connection_id: String,
) -> Result<(), String> {
    with_stores(&app, move |store, vault| {
        delete_connection(store, vault, &connection_id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn mark_es_connection_used(
    app: AppHandle,
    connection_id: String,
) -> Result<(), String> {
    with_stores(&app, move |store, _| {
        mark_connection_used(store, &connection_id)
    })
    .await
}

/// 验证通道，通过后连同确认的主机密钥一起保存。
#[tauri::command]
pub(crate) async fn save_es_ssh_profile(
    app: AppHandle,
    input: EsSshProfileInput,
) -> Result<SaveEsSshProfileResponse, String> {
    let (mut profile, secret) = with_stores(&app, |store, vault| {
        resolve_ssh_profile(&*store.lock()?, vault, input)
    })
    .await?;
    let validation = validate_ssh_tunnel_config(profile.tunnel_config(), secret.clone()).await?;
    if let Some(error) = validation.error_message {
        return Ok(SaveEsSshProfileResponse {
            profile: None,
            error_message: Some(error),
            diagnostics: validation.diagnostics,
        });
    }
    profile.trust(&validation);
    let saved = with_stores(&app, |store, vault| {
        save_ssh_profile(store, vault, profile, secret)
    })
    .await?;
    Ok(SaveEsSshProfileResponse {
        profile: Some(saved),
        error_message: None,
        diagnostics: validation.diagnostics,
    })
}

#[tauri::command]
pub(crate) async fn test_es_ssh_profile(
    app: AppHandle,
    profile_id: String,
) -> Result<TunnelValidation, String> {
    let (profile, secret) = with_stores(&app, move |store, vault| {
        let profile = store
            .lock()?
            .ssh_profile(&profile_id)
            .ok_or("SSH 通道不存在或已被删除，请刷新后重试。")?;
        let secret = vault.with_read(|vault| ssh_secret(vault, &profile.id))?;
        Ok((profile, secret))
    })
    .await?;
    let validation = validate_ssh_tunnel_config(profile.tunnel_config(), secret).await?;
    if validation.error_message.is_none() {
        let tested = validation.clone();
        with_stores(&app, move |store, _| {
            remember_host_key_algorithm(store, &profile, &tested)
        })
        .await?;
    }
    Ok(validation)
}

#[tauri::command]
pub(crate) async fn delete_es_ssh_profile(
    app: AppHandle,
    profile_id: String,
) -> Result<(), String> {
    with_stores(&app, move |store, vault| {
        delete_ssh_profile(store, vault, &profile_id)
    })
    .await
}

#[cfg(test)]
#[path = "connections_tests.rs"]
mod tests;
