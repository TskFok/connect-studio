//! 按连接 ID 执行请求。地址、凭据、TLS、SSH 与只读设置都由 Rust 读取，前端只提供方法、路径和正文。

use super::{
    build_request_failed_payload,
    connection_store::{EsConnection, EsConnectionStore, EsSshProfile},
    connections::{auth_secret, resolve_connection, ssh_secret, with_stores, EsConnectionInput},
    perform_es_http_request, perform_ssh_http_request_registered,
    request_policy::{self, RequestLevel, RequestTarget},
    ssh_transport,
    terminal_ssh::perform_terminal_request,
    ConnectionAuthConfig, ConnectionAuthType, ConnectionTlsConfig, EsHttpRequest, EsSecretsVault,
    HttpResponsePayload, SshTarget,
};
use crate::shared::{
    ssh_transport::{SshHost, SshHostError},
    terminal_hosts::TerminalHosts,
};
use serde::Deserialize;
use std::{path::PathBuf, sync::Arc, time::Instant};
use tauri::{AppHandle, State};

const READ_ONLY: &str = "该连接是只读连接，已阻止会修改数据的请求。";
const MISSING_SSH: &str = "此连接关联的 SSH 主机不可用，请在连接页检查配置。";

/// 发往已保存连接的请求。
#[derive(Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EsRequestInput {
    connection_id: String,
    /// 经 SSH 发送时可用于取消。
    request_id: Option<String>,
    method: String,
    /// 连接地址下的路径，可带查询串；也接受同一来源的完整地址。
    path: String,
    body_text: String,
    content_type: Option<String>,
    read_mode: Option<String>,
    preview_bytes: Option<usize>,
}

/// 测试连接时依次尝试的只读接口。
#[derive(Debug, Clone, Copy, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EsProbe {
    Root,
    Health,
    Authenticate,
}

impl EsProbe {
    fn path(self) -> &'static str {
        match self {
            Self::Root => "/",
            Self::Health => "/_cluster/health",
            Self::Authenticate => "/_security/_authenticate",
        }
    }
}

/// 请求经过的 SSH 主机。
enum SshRoute {
    Manual(Box<EsSshProfile>, Option<String>),
    Terminal(SshHost, PathBuf),
}

/// 已读取全部设置、可以发送的请求。
struct PreparedRequest {
    request: EsHttpRequest,
    ssh_profile_id: Option<String>,
    /// 手动配置的通道及其凭据；没有时只能是终端工作台的主机。
    profile: Option<(EsSshProfile, Option<String>)>,
}

fn build_request(
    connection: &EsConnection,
    secret: Option<String>,
    target: RequestTarget,
    input: EsRequestInput,
) -> EsHttpRequest {
    let auth_type = connection.auth.r#type;
    let (password, auth_secret) = match auth_type {
        ConnectionAuthType::Basic => (secret.unwrap_or_default(), None),
        _ => (String::new(), secret),
    };
    EsHttpRequest {
        request_id: input.request_id,
        base_url: connection.base_url.clone(),
        url: target.url.to_string(),
        method: target.method.to_string(),
        auth: Some(ConnectionAuthConfig {
            auth_type: None,
            r#type: Some(auth_type),
        }),
        username: connection.username.clone(),
        password,
        auth_secret,
        body_text: input.body_text,
        content_type: input.content_type,
        insecure_tls: connection.insecure_tls,
        tls: Some(ConnectionTlsConfig {
            mode: Some(connection.tls.mode),
            ca_path: connection.tls.ca_path.clone(),
            fingerprint: connection.tls.fingerprint.clone(),
        }),
        read_mode: input.read_mode,
        preview_bytes: input.preview_bytes,
    }
}

fn prepare(
    store: &EsConnectionStore,
    vault: &EsSecretsVault,
    input: EsRequestInput,
) -> Result<PreparedRequest, String> {
    let document = store.lock()?;
    let connection = document
        .connection(&input.connection_id)
        .ok_or("连接不存在或已被删除，请刷新后重试。")?;
    let target = request_policy::resolve(&connection.base_url, &input.method, &input.path)?;
    if connection.readonly && target.level != RequestLevel::Safe {
        return Err(READ_ONLY.into());
    }
    let profile = connection
        .ssh_profile_id
        .as_deref()
        .and_then(|id| document.ssh_profile(id));
    let (secret, profile) = vault.with_read(|vault| {
        let profile = profile.map(|profile| {
            let secret = ssh_secret(vault, &profile.id);
            (profile, secret)
        });
        (auth_secret(vault, &connection), profile)
    })?;
    Ok(PreparedRequest {
        request: build_request(&connection, secret, target, input),
        ssh_profile_id: connection.ssh_profile_id,
        profile,
    })
}

fn prepare_probe(
    store: &EsConnectionStore,
    vault: &EsSecretsVault,
    input: EsConnectionInput,
    probe: EsProbe,
) -> Result<PreparedRequest, String> {
    let document = store.lock()?;
    let (connection, secret) = resolve_connection(&document, vault, input)?;
    let target = request_policy::resolve(&connection.base_url, "GET", probe.path())?;
    let profile = connection
        .ssh_profile_id
        .as_deref()
        .and_then(|id| document.ssh_profile(id));
    let profile = profile
        .map(|profile| {
            vault
                .with_read(|vault| ssh_secret(vault, &profile.id))
                .map(|secret| (profile, secret))
        })
        .transpose()?;
    let request = EsRequestInput {
        connection_id: connection.id.clone(),
        request_id: None,
        method: String::new(),
        path: String::new(),
        body_text: String::new(),
        content_type: None,
        read_mode: Some("full".into()),
        preview_bytes: None,
    };
    Ok(PreparedRequest {
        request: build_request(&connection, secret, target, request),
        ssh_profile_id: connection.ssh_profile_id,
        profile,
    })
}

/// 连接指定了 SSH 主机时必须经过它；找不到主机时返回错误，不会改为直连。
async fn resolve_route(
    hosts: &dyn TerminalHosts,
    ssh_profile_id: Option<&str>,
    profile: Option<(EsSshProfile, Option<String>)>,
) -> Result<Option<SshRoute>, String> {
    let Some(profile_id) = ssh_profile_id else {
        return Ok(None);
    };
    let linked = profile
        .as_ref()
        .and_then(|(profile, _)| profile.tunnel.terminal_ssh_connection_id.clone());
    let only_terminal = linked.is_some() || profile.is_none();
    match hosts.resolve(linked.as_deref().unwrap_or(profile_id)).await {
        Ok(host) => Ok(Some(SshRoute::Terminal(host, hosts.known_hosts_path()?))),
        Err(SshHostError::NotFound | SshHostError::Unavailable(_)) if !only_terminal => {
            Ok(profile.map(|(profile, secret)| SshRoute::Manual(Box::new(profile), secret)))
        }
        Err(SshHostError::NotFound) => Err(MISSING_SSH.into()),
        Err(error) => Err(error.to_string()),
    }
}

async fn send(
    hosts: &dyn TerminalHosts,
    prepared: PreparedRequest,
) -> Result<HttpResponsePayload, String> {
    let PreparedRequest {
        request,
        ssh_profile_id,
        profile,
    } = prepared;
    let Some(route) = resolve_route(hosts, ssh_profile_id.as_deref(), profile).await? else {
        return Ok(perform_es_http_request(request)
            .await
            .unwrap_or_else(|error| {
                build_request_failed_payload(error.message, error.diagnostics)
            }));
    };
    let deadline = Instant::now() + ssh_transport::TOTAL_TIMEOUT;
    let registration = ssh_transport::Registration::new(request.request_id.clone())?;
    let permit = ssh_transport::admit(&registration.cancel, deadline).await?;
    let wait_cancel = registration.cancel.clone();
    let work = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        match route {
            SshRoute::Terminal(host, known_hosts) => {
                perform_terminal_request(request, &host, &known_hosts, registration, deadline)
            }
            SshRoute::Manual(profile, secret) => {
                let config = profile.tunnel_config();
                let target = SshTarget::Manual {
                    config: &config,
                    secret: secret.as_deref(),
                };
                perform_ssh_http_request_registered(request, target, registration, deadline)
                    .unwrap_or_else(|error| {
                        build_request_failed_payload(error.message, error.diagnostics)
                    })
            }
        }
    });
    ssh_transport::await_work(&wait_cancel, deadline, work).await
}

/// 向已保存的连接发送请求。只读连接在这里拒绝写请求，与界面上的提示无关。
#[tauri::command]
pub(crate) async fn send_es_request(
    app: AppHandle,
    hosts: State<'_, Arc<dyn TerminalHosts>>,
    input: EsRequestInput,
) -> Result<HttpResponsePayload, String> {
    let prepared = with_stores(&app, |store, vault| prepare(store, vault, input)).await?;
    send(hosts.as_ref(), prepared).await
}

/// 用尚未保存的设置请求一个固定的只读接口，供保存前测试连接。
#[tauri::command]
pub(crate) async fn probe_es_connection(
    app: AppHandle,
    hosts: State<'_, Arc<dyn TerminalHosts>>,
    input: EsConnectionInput,
    probe: EsProbe,
) -> Result<HttpResponsePayload, String> {
    let prepared = with_stores(&app, move |store, vault| {
        prepare_probe(store, vault, input, probe)
    })
    .await?;
    send(hosts.as_ref(), prepared).await
}

#[cfg(test)]
#[path = "requests_tests.rs"]
mod tests;
