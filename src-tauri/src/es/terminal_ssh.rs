//! 终端工作台 SSH 主机桥接：复用 `terminal.db` 中的加密 SSH 凭据与共享 `app_data_dir/known_hosts`。

use super::{
    authenticate_ssh, base64_encode, build_request_failed_payload, fingerprint_matches,
    perform_ssh_http_request_registered, ssh_transport, ConnectionAuthConfig, ConnectionTlsConfig,
    ExecuteSshHttpRequestPayload, HttpResponsePayload, SshAuthMethod, SshHostKeyPolicy,
    SshTunnelConfig,
};
use crate::terminal::db::{self, Database};
use crate::terminal::models::{AuthType, ConnectionInfo};
use crate::terminal::ssh::known_hosts::{
    app_known_hosts_path, ensure_known_hosts_file, host_key_target, matches_target,
    KNOWN_HOSTS_LOCK,
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ssh2::{HostKeyType, Session};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, Instant};
use tauri::{AppHandle, State};

#[derive(Debug, Clone, Default)]
pub(crate) struct KnownHostPins {
    pub(crate) trusted_sha256: Vec<String>,
    pub(crate) trusted_algorithms: Vec<String>,
    pub(crate) revoked_sha256: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExecuteTerminalSshHttpRequestPayload {
    pub(crate) request_id: Option<String>,
    pub(crate) terminal_ssh_connection_id: String,
    pub(crate) base_url: String,
    pub(crate) url: String,
    pub(crate) method: String,
    pub(crate) auth: Option<ConnectionAuthConfig>,
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) auth_secret: Option<String>,
    pub(crate) body_text: String,
    pub(crate) content_type: Option<String>,
    pub(crate) insecure_tls: bool,
    pub(crate) tls: Option<ConnectionTlsConfig>,
    pub(crate) read_mode: Option<String>,
    pub(crate) preview_bytes: Option<usize>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TerminalSshValidationResponse {
    pub(crate) ok: bool,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) host_key_sha256: Option<String>,
    pub(crate) host_key_algorithm: Option<String>,
    pub(crate) needs_host_key_trust: bool,
    pub(crate) host_key_mismatch: bool,
    pub(crate) error_message: Option<String>,
    pub(crate) diagnostics: Vec<String>,
}

fn expand_home_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        let home = std::env::var("HOME")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| {
                std::env::var("USERPROFILE")
                    .ok()
                    .filter(|value| !value.is_empty())
            });
        if let Some(home) = home {
            if trimmed == "~" {
                return home;
            }
            return format!("{home}/{}", &trimmed[2..]);
        }
    }
    trimmed.to_string()
}

pub(crate) fn parse_ssh_wire_key_type(blob: &[u8], fallback: HostKeyType) -> String {
    if blob.len() >= 4 {
        let len = u32::from_be_bytes([blob[0], blob[1], blob[2], blob[3]]) as usize;
        if len > 0 && blob.len() >= 4 + len {
            if let Ok(kind) = std::str::from_utf8(&blob[4..4 + len]) {
                if kind
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || "-_.@".contains(ch))
                {
                    return kind.to_string();
                }
            }
        }
    }
    match fallback {
        HostKeyType::Rsa => "ssh-rsa".into(),
        HostKeyType::Dss => "ssh-dss".into(),
        HostKeyType::Ecdsa256 => "ecdsa-sha2-nistp256".into(),
        HostKeyType::Ecdsa384 => "ecdsa-sha2-nistp384".into(),
        HostKeyType::Ecdsa521 => "ecdsa-sha2-nistp521".into(),
        HostKeyType::Ed25519 => "ssh-ed25519".into(),
        HostKeyType::Unknown => "ssh-unknown".into(),
    }
}

pub(crate) fn read_known_host_pins(
    path: &Path,
    host: &str,
    port: u16,
) -> Result<KnownHostPins, String> {
    let target = host_key_target(host, port)?;
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(KnownHostPins::default());
        }
        Err(error) => return Err(format!("无法读取应用主机密钥缓存：{error}")),
    };

    let mut pins = KnownHostPins::default();
    let mut trusted_entries: Vec<(String, String)> = Vec::new();
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let first = match parts.next() {
            Some(value) => value,
            None => continue,
        };
        let (is_revoked, host_field) = if first.starts_with('@') {
            let revoked = first.eq_ignore_ascii_case("@revoked");
            match parts.next() {
                Some(field) => (revoked, field),
                None => continue,
            }
        } else {
            (false, first)
        };
        let key_type = match parts.next() {
            Some(value) => value,
            None => continue,
        };
        let key_base64 = match parts.next() {
            Some(value) => value,
            None => continue,
        };
        let host_matches = host_field
            .split(',')
            .any(|pattern| matches_target(pattern, &target));
        if !host_matches {
            continue;
        }
        let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(key_base64) else {
            continue;
        };
        let digest = Sha256::digest(&decoded);
        let pin = format!("SHA256:{}", base64_encode(&digest));
        if is_revoked {
            if !pins.revoked_sha256.contains(&pin) {
                pins.revoked_sha256.push(pin);
            }
        } else {
            trusted_entries.push((pin, key_type.to_string()));
        }
    }
    for (pin, key_type) in trusted_entries {
        if pins.revoked_sha256.contains(&pin) {
            continue;
        }
        if !pins.trusted_sha256.contains(&pin) {
            pins.trusted_sha256.push(pin);
        }
        if !pins.trusted_algorithms.contains(&key_type) {
            pins.trusted_algorithms.push(key_type);
        }
    }
    Ok(pins)
}

pub(crate) fn build_host_key_method_pref(trusted_algorithms: &[String]) -> Option<String> {
    if trusted_algorithms.is_empty() {
        return None;
    }
    let mut ordered: Vec<&'static str> = Vec::new();
    let push_unique = |list: &mut Vec<&'static str>, method: &'static str| {
        if !list.contains(&method) {
            list.push(method);
        }
    };
    for algorithm in trusted_algorithms {
        match algorithm.as_str() {
            "ssh-ed25519" => push_unique(&mut ordered, "ssh-ed25519"),
            "ecdsa-sha2-nistp256" => push_unique(&mut ordered, "ecdsa-sha2-nistp256"),
            "ecdsa-sha2-nistp384" => push_unique(&mut ordered, "ecdsa-sha2-nistp384"),
            "ecdsa-sha2-nistp521" => push_unique(&mut ordered, "ecdsa-sha2-nistp521"),
            "ssh-rsa" => {
                push_unique(&mut ordered, "rsa-sha2-512");
                push_unique(&mut ordered, "rsa-sha2-256");
                push_unique(&mut ordered, "ssh-rsa");
            }
            "ssh-dss" => push_unique(&mut ordered, "ssh-dss"),
            _ => {}
        }
    }
    if ordered.is_empty() {
        return None;
    }
    for fallback in [
        "ssh-ed25519",
        "ecdsa-sha2-nistp256",
        "ecdsa-sha2-nistp384",
        "ecdsa-sha2-nistp521",
        "rsa-sha2-512",
        "rsa-sha2-256",
        "ssh-rsa",
    ] {
        push_unique(&mut ordered, fallback);
    }
    Some(ordered.join(","))
}

pub(crate) fn append_trusted_host_key(
    path: &Path,
    host: &str,
    port: u16,
    key_type: &str,
    key_blob: &[u8],
) -> Result<(), String> {
    ensure_known_hosts_file(path)?;
    let target = host_key_target(host, port)?;
    let digest = Sha256::digest(key_blob);
    let pin = format!("SHA256:{}", base64_encode(&digest));
    let existing = read_known_host_pins(path, host, port)?;
    if existing
        .revoked_sha256
        .iter()
        .any(|revoked| fingerprint_matches(revoked, &digest))
    {
        return Err("该 SSH 主机密钥已被吊销，拒绝信任。".into());
    }
    if existing.trusted_sha256.contains(&pin) {
        return Ok(());
    }
    let encoded_key = base64::engine::general_purpose::STANDARD.encode(key_blob);
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .map_err(|error| format!("写入应用主机密钥缓存失败：{error}"))?;
    writeln!(file, "{target} {key_type} {encoded_key}")
        .map_err(|error| format!("写入应用主机密钥缓存失败：{error}"))?;
    file.sync_all()
        .map_err(|error| format!("同步应用主机密钥缓存失败：{error}"))?;
    Ok(())
}

fn load_terminal_connection(db: &Database, connection_id: &str) -> Result<ConnectionInfo, String> {
    let conn =
        db.0.lock()
            .map_err(|_| "无法锁定终端连接数据库。".to_string())?;
    db::connection::get_by_id(&conn, connection_id)
        .map_err(|error| format!("读取终端 SSH 主机失败：{error}"))?
        .ok_or_else(|| "未找到对应的终端 SSH 主机，可能已在终端工作台删除。".to_string())
}

pub(crate) fn terminal_connection_to_ssh_config(
    info: &ConnectionInfo,
    trusted_pin: Option<String>,
) -> Result<(SshTunnelConfig, Option<String>), String> {
    let (auth_method, private_key_path, ssh_secret) = match info.auth_type {
        AuthType::Password => (
            SshAuthMethod::Password,
            String::new(),
            info.password.clone(),
        ),
        AuthType::Key => (
            SshAuthMethod::PrivateKey,
            expand_home_path(info.private_key.as_deref().unwrap_or("")),
            None,
        ),
        AuthType::KeyPassword => (
            SshAuthMethod::PrivateKey,
            expand_home_path(info.private_key.as_deref().unwrap_or("")),
            info.private_key_passphrase.clone(),
        ),
    };

    Ok((
        SshTunnelConfig {
            host: info.host.trim().to_string(),
            port: info.port,
            username: info.username.trim().to_string(),
            auth_method,
            private_key_path,
            host_key_policy: Some(SshHostKeyPolicy::Strict),
            trusted_host_key_sha256: trusted_pin,
        },
        ssh_secret,
    ))
}

fn connect_handshake_only(
    host: &str,
    port: u16,
    deadline: Instant,
    preferred_host_key_algorithms: Option<&str>,
) -> Result<(Session, Vec<u8>, String, String), String> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(|| "SSH 连接已超时。".to_string())?;
    let connect_timeout = remaining.min(Duration::from_secs(10));
    let addr = format!("{host}:{port}")
        .to_socket_addrs()
        .map_err(|error| format!("无法解析 SSH 主机 {host}:{port}：{error}"))?
        .next()
        .ok_or_else(|| format!("无法解析 SSH 主机 {host}:{port}。"))?;

    let stream = TcpStream::connect_timeout(&addr, connect_timeout)
        .map_err(|error| format!("无法连接 SSH 主机 {host}:{port}：{error}"))?;
    let _ = stream.set_read_timeout(Some(connect_timeout));
    let _ = stream.set_write_timeout(Some(connect_timeout));

    let mut session = Session::new().map_err(|error| format!("无法初始化 SSH 会话：{error}"))?;
    session.set_tcp_stream(stream);
    session.set_timeout(connect_timeout.as_millis().min(u32::MAX as u128) as u32);
    if let Some(prefs) = preferred_host_key_algorithms {
        let _ = session.method_pref(ssh2::MethodType::HostKey, prefs);
    }
    session
        .handshake()
        .map_err(|error| format!("SSH 握手失败：{error}"))?;

    let (key_blob, key_kind) = session
        .host_key()
        .ok_or_else(|| "SSH 服务端未返回主机公钥。".to_string())?;
    let key_blob = key_blob.to_vec();
    let key_type = parse_ssh_wire_key_type(&key_blob, key_kind);
    let digest = session
        .host_key_hash(ssh2::HashType::Sha256)
        .map(|slice| slice.to_vec())
        .unwrap_or_else(|| Sha256::digest(&key_blob).to_vec());
    let fingerprint = format!("SHA256:{}", base64_encode(&digest));
    Ok((session, key_blob, key_type, fingerprint))
}

fn read_private_key_bytes(config: &SshTunnelConfig) -> Result<Option<Vec<u8>>, String> {
    if !matches!(config.auth_method, SshAuthMethod::PrivateKey) {
        return Ok(None);
    }
    let path = config.private_key_path.trim();
    if path.is_empty() {
        return Err("终端 SSH 主机未配置私钥路径。".into());
    }
    std::fs::read(path)
        .map(Some)
        .map_err(|error| format!("无法读取 SSH 私钥文件 {path}：{error}"))
}

#[tauri::command]
pub(crate) async fn validate_terminal_ssh_tunnel(
    app: AppHandle,
    db: State<'_, Database>,
    terminal_ssh_connection_id: String,
) -> Result<TerminalSshValidationResponse, String> {
    let info = load_terminal_connection(&db, &terminal_ssh_connection_id)?;
    let known_hosts_path = app_known_hosts_path(&app)?;
    let deadline = Instant::now() + ssh_transport::TOTAL_TIMEOUT;
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let permit = ssh_transport::admit(&cancel, deadline).await?;
    let wait_cancel = cancel.clone();

    let work = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let mut diagnostics = vec![format!(
            "开始验证终端 SSH 主机 {} ({}@{}:{})",
            info.name, info.username, info.host, info.port
        )];
        let pins = match read_known_host_pins(&known_hosts_path, &info.host, info.port) {
            Ok(pins) => pins,
            Err(error) => {
                diagnostics.push(error.clone());
                return TerminalSshValidationResponse {
                    ok: false,
                    host: info.host,
                    port: info.port,
                    host_key_sha256: None,
                    host_key_algorithm: None,
                    needs_host_key_trust: false,
                    host_key_mismatch: false,
                    error_message: Some(error),
                    diagnostics,
                };
            }
        };

        let preferred_host_keys = build_host_key_method_pref(&pins.trusted_algorithms);
        let (session, key_blob, key_type, fingerprint) = match connect_handshake_only(
            &info.host,
            info.port,
            deadline,
            preferred_host_keys.as_deref(),
        ) {
            Ok(values) => values,
            Err(error) => {
                diagnostics.push(error.clone());
                return TerminalSshValidationResponse {
                    ok: false,
                    host: info.host,
                    port: info.port,
                    host_key_sha256: None,
                    host_key_algorithm: None,
                    needs_host_key_trust: false,
                    host_key_mismatch: false,
                    error_message: Some(error),
                    diagnostics,
                };
            }
        };
        let digest = Sha256::digest(&key_blob);
        diagnostics.push(format!("SSH 主机指纹：{fingerprint} ({key_type})"));

        if pins
            .revoked_sha256
            .iter()
            .any(|revoked| fingerprint_matches(revoked, &digest))
        {
            let _ = session.disconnect(None, "host key revoked", None);
            let error = "该 SSH 主机密钥已被吊销，已在发送认证凭据前终止连接。".to_string();
            diagnostics.push(error.clone());
            return TerminalSshValidationResponse {
                ok: false,
                host: info.host,
                port: info.port,
                host_key_sha256: Some(fingerprint),
                host_key_algorithm: Some(key_type),
                needs_host_key_trust: false,
                host_key_mismatch: true,
                error_message: Some(error),
                diagnostics,
            };
        }

        if pins.trusted_sha256.is_empty() {
            let _ = session.disconnect(None, "host key trust required", None);
            let error = "该终端 SSH 主机尚未信任主机指纹，请核验后确认信任。".to_string();
            diagnostics.push(error.clone());
            return TerminalSshValidationResponse {
                ok: false,
                host: info.host,
                port: info.port,
                host_key_sha256: Some(fingerprint),
                host_key_algorithm: Some(key_type),
                needs_host_key_trust: true,
                host_key_mismatch: false,
                error_message: Some(error),
                diagnostics,
            };
        }

        if !pins
            .trusted_sha256
            .iter()
            .any(|trusted| fingerprint_matches(trusted, &digest))
        {
            let _ = session.disconnect(None, "host key mismatch", None);
            let error = "SSH 主机指纹发生变化，已在发送认证凭据前终止连接。请前往终端工作台清除旧主机密钥缓存后重新核验。".to_string();
            diagnostics.push(error.clone());
            return TerminalSshValidationResponse {
                ok: false,
                host: info.host,
                port: info.port,
                host_key_sha256: Some(fingerprint),
                host_key_algorithm: Some(key_type),
                needs_host_key_trust: false,
                host_key_mismatch: true,
                error_message: Some(error),
                diagnostics,
            };
        }

        let (config, ssh_secret) =
            match terminal_connection_to_ssh_config(&info, Some(fingerprint.clone())) {
                Ok(pair) => pair,
                Err(error) => {
                    let _ = session.disconnect(None, "config error", None);
                    diagnostics.push(error.clone());
                    return TerminalSshValidationResponse {
                        ok: false,
                        host: info.host,
                        port: info.port,
                        host_key_sha256: Some(fingerprint),
                        host_key_algorithm: Some(key_type),
                        needs_host_key_trust: false,
                        host_key_mismatch: false,
                        error_message: Some(error),
                        diagnostics,
                    };
                }
            };

        let private_key_bytes = match read_private_key_bytes(&config) {
            Ok(bytes) => bytes,
            Err(error) => {
                let _ = session.disconnect(None, "key read error", None);
                diagnostics.push(error.clone());
                return TerminalSshValidationResponse {
                    ok: false,
                    host: info.host,
                    port: info.port,
                    host_key_sha256: Some(fingerprint),
                    host_key_algorithm: Some(key_type),
                    needs_host_key_trust: false,
                    host_key_mismatch: false,
                    error_message: Some(error),
                    diagnostics,
                };
            }
        };

        match authenticate_ssh(
            &session,
            &config,
            ssh_secret.as_deref(),
            private_key_bytes.as_deref(),
        ) {
            Ok(()) => {
                let _ = session.disconnect(None, "validation completed", None);
                diagnostics.push("终端 SSH 主机认证成功。".into());
                TerminalSshValidationResponse {
                    ok: true,
                    host: info.host,
                    port: info.port,
                    host_key_sha256: Some(fingerprint),
                    host_key_algorithm: Some(key_type),
                    needs_host_key_trust: false,
                    host_key_mismatch: false,
                    error_message: None,
                    diagnostics,
                }
            }
            Err(error) => {
                let _ = session.disconnect(None, "auth failed", None);
                diagnostics.push(error.clone());
                TerminalSshValidationResponse {
                    ok: false,
                    host: info.host,
                    port: info.port,
                    host_key_sha256: Some(fingerprint),
                    host_key_algorithm: Some(key_type),
                    needs_host_key_trust: false,
                    host_key_mismatch: false,
                    error_message: Some(error),
                    diagnostics,
                }
            }
        }
    });

    ssh_transport::await_work(&wait_cancel, deadline, work).await
}

#[tauri::command]
pub(crate) async fn trust_terminal_ssh_host_key(
    app: AppHandle,
    db: State<'_, Database>,
    terminal_ssh_connection_id: String,
    expected_host_key_sha256: String,
) -> Result<TerminalSshValidationResponse, String> {
    let info = load_terminal_connection(&db, &terminal_ssh_connection_id)?;
    let known_hosts_path = app_known_hosts_path(&app)?;
    let deadline = Instant::now() + ssh_transport::TOTAL_TIMEOUT;
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let permit = ssh_transport::admit(&cancel, deadline).await?;
    let wait_cancel = cancel.clone();

    // 在独立锁外先执行握手校验并比对用户确认的指纹，防止 TOCTOU。
    let host_for_lock = info.host.clone();
    let port_for_lock = info.port;
    let info_clone = info.clone();
    let work = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let mut diagnostics = vec![format!(
            "正在核验并写入终端 SSH 主机指纹：{} ({}@{}:{})",
            info_clone.name, info_clone.username, info_clone.host, info_clone.port
        )];
        let (session, key_blob, key_type, fingerprint) =
            match connect_handshake_only(&info_clone.host, info_clone.port, deadline, None) {
                Ok(values) => values,
                Err(error) => {
                    diagnostics.push(error.clone());
                    return Err((error, None, None, diagnostics));
                }
            };
        let digest = Sha256::digest(&key_blob);
        if !fingerprint_matches(&expected_host_key_sha256, &digest) {
            let _ = session.disconnect(None, "fingerprint changed during trust", None);
            let error = "SSH 主机指纹在确认期间发生变化，已中止信任与认证。".to_string();
            diagnostics.push(error.clone());
            return Err((error, Some(fingerprint), Some(key_type), diagnostics));
        }

        let (config, ssh_secret) =
            terminal_connection_to_ssh_config(&info_clone, Some(fingerprint.clone())).map_err(
                |error| {
                    (
                        error,
                        Some(fingerprint.clone()),
                        Some(key_type.clone()),
                        diagnostics.clone(),
                    )
                },
            )?;
        let private_key_bytes = read_private_key_bytes(&config).map_err(|error| {
            (
                error,
                Some(fingerprint.clone()),
                Some(key_type.clone()),
                diagnostics.clone(),
            )
        })?;

        match authenticate_ssh(
            &session,
            &config,
            ssh_secret.as_deref(),
            private_key_bytes.as_deref(),
        ) {
            Ok(()) => {
                let _ = session.disconnect(None, "trusted and authenticated", None);
                diagnostics.push("SSH 主机指纹已确认且认证成功。".into());
                Ok((key_blob, key_type, fingerprint, diagnostics))
            }
            Err(error) => {
                let _ = session.disconnect(None, "auth failed after trust", None);
                diagnostics.push(error.clone());
                Err((error, Some(fingerprint), Some(key_type), diagnostics))
            }
        }
    });

    match ssh_transport::await_work(&wait_cancel, deadline, work).await? {
        Ok((key_blob, key_type, fingerprint, mut diagnostics)) => {
            let _guard = KNOWN_HOSTS_LOCK.lock().await;
            if let Err(error) = append_trusted_host_key(
                &known_hosts_path,
                &host_for_lock,
                port_for_lock,
                &key_type,
                &key_blob,
            ) {
                diagnostics.push(error.clone());
                return Ok(TerminalSshValidationResponse {
                    ok: false,
                    host: host_for_lock,
                    port: port_for_lock,
                    host_key_sha256: Some(fingerprint),
                    host_key_algorithm: Some(key_type),
                    needs_host_key_trust: false,
                    host_key_mismatch: false,
                    error_message: Some(error),
                    diagnostics,
                });
            }
            diagnostics.push("主机指纹已写入应用共享 known_hosts（终端与数据工作台共用）。".into());
            Ok(TerminalSshValidationResponse {
                ok: true,
                host: host_for_lock,
                port: port_for_lock,
                host_key_sha256: Some(fingerprint),
                host_key_algorithm: Some(key_type),
                needs_host_key_trust: false,
                host_key_mismatch: false,
                error_message: None,
                diagnostics,
            })
        }
        Err((error, fingerprint, key_type, diagnostics)) => Ok(TerminalSshValidationResponse {
            ok: false,
            host: host_for_lock,
            port: port_for_lock,
            host_key_sha256: fingerprint,
            host_key_algorithm: key_type,
            needs_host_key_trust: false,
            host_key_mismatch: error.contains("发生变化"),
            error_message: Some(error),
            diagnostics,
        }),
    }
}

#[tauri::command]
pub(crate) async fn execute_es_terminal_ssh_http_request(
    app: AppHandle,
    db: State<'_, Database>,
    payload: ExecuteTerminalSshHttpRequestPayload,
) -> Result<HttpResponsePayload, String> {
    let info = match load_terminal_connection(&db, &payload.terminal_ssh_connection_id) {
        Ok(info) => info,
        Err(error) => return Ok(build_request_failed_payload(error, vec![])),
    };
    let known_hosts_path = match app_known_hosts_path(&app) {
        Ok(path) => path,
        Err(error) => return Ok(build_request_failed_payload(error, vec![])),
    };
    let pins = match read_known_host_pins(&known_hosts_path, &info.host, info.port) {
        Ok(pins) => pins,
        Err(error) => return Ok(build_request_failed_payload(error, vec![])),
    };
    if pins.trusted_sha256.is_empty() {
        return Ok(build_request_failed_payload(
            format!(
                "终端 SSH 主机「{}」({}:{}) 尚未信任主机指纹，请先在连接管理中点击「测试 SSH 通道」核验并信任指纹，或在终端工作台连接一次。",
                info.name, info.host, info.port
            ),
            vec![],
        ));
    }

    let joined_pins = pins.trusted_sha256.join(",");
    let (ssh_tunnel, ssh_secret) = match terminal_connection_to_ssh_config(&info, Some(joined_pins))
    {
        Ok(pair) => pair,
        Err(error) => return Ok(build_request_failed_payload(error, vec![])),
    };

    let ssh_payload = ExecuteSshHttpRequestPayload {
        request_id: payload.request_id,
        base_url: payload.base_url,
        url: payload.url,
        method: payload.method,
        auth: payload.auth,
        username: payload.username,
        password: payload.password,
        auth_secret: payload.auth_secret,
        body_text: payload.body_text,
        content_type: payload.content_type,
        insecure_tls: payload.insecure_tls,
        tls: payload.tls,
        ssh_tunnel,
        ssh_secret,
        read_mode: payload.read_mode,
        preview_bytes: payload.preview_bytes,
    };

    let deadline = Instant::now() + ssh_transport::TOTAL_TIMEOUT;
    let registration = ssh_transport::Registration::new(ssh_payload.request_id.clone())?;
    let permit = ssh_transport::admit(&registration.cancel, deadline).await?;
    let wait_cancel = registration.cancel.clone();
    let work = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        match perform_ssh_http_request_registered(ssh_payload, registration, deadline) {
            Ok(response) => response,
            Err(error) => build_request_failed_payload(error.message, error.diagnostics),
        }
    });
    ssh_transport::await_work(&wait_cancel, deadline, work).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wire_key_type_from_openssh_blob() {
        let mut blob = Vec::new();
        let kind = b"ssh-ed25519";
        blob.extend_from_slice(&(kind.len() as u32).to_be_bytes());
        blob.extend_from_slice(kind);
        blob.extend_from_slice(&[1, 2, 3, 4]);
        assert_eq!(
            parse_ssh_wire_key_type(&blob, HostKeyType::Unknown),
            "ssh-ed25519"
        );
    }

    #[test]
    fn reads_and_appends_shared_known_hosts_with_revocation_precedence() {
        let dir = std::env::temp_dir().join(format!("cs-es-kh-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("known_hosts");

        let key_a = b"\x00\x00\x00\x0bssh-ed25519\x00\x00\x00\x04aaaa";
        let key_b = b"\x00\x00\x00\x0bssh-ed25519\x00\x00\x00\x04bbbb";
        append_trusted_host_key(&path, "bastion.internal", 2222, "ssh-ed25519", key_a).unwrap();
        append_trusted_host_key(&path, "bastion.internal", 2222, "ssh-ed25519", key_b).unwrap();

        let pins = read_known_host_pins(&path, "bastion.internal", 2222).unwrap();
        assert_eq!(pins.trusted_sha256.len(), 2);

        // 吊销 key_a 后，不应再出现在 trusted 列表中。
        let encoded_a = base64::engine::general_purpose::STANDARD.encode(key_a);
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(
            file,
            "@revoked [bastion.internal]:2222 ssh-ed25519 {encoded_a}"
        )
        .unwrap();

        let pins_after = read_known_host_pins(&path, "bastion.internal", 2222).unwrap();
        assert_eq!(pins_after.trusted_sha256.len(), 1);
        assert_eq!(pins_after.revoked_sha256.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maps_terminal_connection_auth_types_to_ssh_config() {
        let base = ConnectionInfo {
            id: "term-1".into(),
            name: "bastion".into(),
            host: "10.0.0.5".into(),
            port: 2222,
            username: "ops".into(),
            auth_type: AuthType::KeyPassword,
            password: None,
            private_key: Some("/tmp/id_ed25519".into()),
            private_key_passphrase: Some("passphrase".into()),
            group_id: None,
            keepalive_interval_secs: 30,
            keepalive_max: 3,
            is_important: false,
            created_at: 0,
            updated_at: 0,
            sort_order: 0,
        };
        let (cfg, secret) =
            terminal_connection_to_ssh_config(&base, Some("SHA256:abc".into())).unwrap();
        assert!(matches!(cfg.auth_method, SshAuthMethod::PrivateKey));
        assert_eq!(cfg.private_key_path, "/tmp/id_ed25519");
        assert_eq!(secret.as_deref(), Some("passphrase"));
        assert_eq!(cfg.trusted_host_key_sha256.as_deref(), Some("SHA256:abc"));
    }
}
