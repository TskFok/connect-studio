//! 终端工作台 SSH 主机桥接：经 [`TerminalHosts`] 复用终端已保存的 SSH 凭据与 `known_hosts`。

use super::{
    base64_encode, build_request_failed_payload, fingerprint_matches,
    perform_ssh_http_request_registered, ssh_transport, ConnectionAuthConfig, ConnectionTlsConfig,
    HttpResponsePayload, SshHttpRequest, SshTarget,
};
use crate::shared::ssh_transport::known_hosts::{
    save_confirmed_key, HostKeyStatus, KnownHost, KnownHostsError,
};
use crate::shared::ssh_transport::{ConnectOptions, Handshake, SshHost};
use crate::shared::terminal_hosts::TerminalHosts;
use russh::keys::{HashAlg, PublicKey};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::State;

#[derive(Debug, Clone, Deserialize, specta::Type)]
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

#[derive(Debug, Serialize, specta::Type)]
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

/// 验证或信任终端主机失败的原因。
#[derive(Debug, thiserror::Error)]
enum HostCheckError {
    #[error("{}", rejection_message(.0))]
    KnownHosts(#[from] KnownHostsError),
    #[error("该终端 SSH 主机尚未信任主机指纹，请核验后确认信任。")]
    Untrusted,
    #[error("SSH 主机指纹在确认期间发生变化，已中止信任与认证。")]
    ChangedDuringConfirmation,
    #[error("{0}")]
    Ssh(String),
}

impl HostCheckError {
    /// 服务器出示的不是用户信任的密钥。
    fn is_host_key_mismatch(&self) -> bool {
        matches!(
            self,
            Self::ChangedDuringConfirmation
                | Self::KnownHosts(KnownHostsError::Changed | KnownHostsError::Revoked)
        )
    }
}

pub(super) fn rejection_message(error: &KnownHostsError) -> String {
    match error {
        KnownHostsError::Changed => {
            format!("{error}确认服务器身份后，请前往终端工作台清除该主机的密钥缓存，再重新核验。")
        }
        error => error.to_string(),
    }
}

/// 决定能否向出示该密钥的服务器发送凭据；`confirmed` 为用户刚确认的指纹。
fn accept_host_key(
    known_host: &KnownHost,
    key: &PublicKey,
    confirmed: Option<&str>,
) -> Result<(), HostCheckError> {
    if let Some(expected) = confirmed {
        if !fingerprint_matches(expected, key.fingerprint(HashAlg::Sha256).as_bytes()) {
            return Err(HostCheckError::ChangedDuringConfirmation);
        }
    }
    match known_host.classify(key)? {
        HostKeyStatus::Trusted => Ok(()),
        HostKeyStatus::Unknown if confirmed.is_some() => Ok(()),
        HostKeyStatus::Unknown => Err(HostCheckError::Untrusted),
    }
}

/// 握手并认证一次，用于验证连通性与凭据。传入 `confirmed` 时，认证成功后记录该密钥。
fn check_terminal_host(
    host: &SshHost,
    known_hosts_path: &Path,
    confirmed: Option<&str>,
    cancel: &AtomicBool,
    deadline: Instant,
) -> TerminalSshValidationResponse {
    let mut diagnostics = vec![format!(
        "{} {}@{}:{}",
        match confirmed {
            Some(_) => "正在核验并信任终端 SSH 主机",
            None => "开始验证终端 SSH 主机",
        },
        host.username,
        host.host,
        host.port
    )];
    let mut server_key = None;
    let result = (|| -> Result<(), HostCheckError> {
        let known_host = KnownHost::load(known_hosts_path, &host.host, host.port)?;
        let remaining = |limit| {
            deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_secs(limit))
        };
        let options = ConnectOptions {
            timeout: remaining(10),
            trusted_host_key_algorithms: known_host.trusted_algorithms(),
            ..ConnectOptions::default()
        };
        let runtime = &ssh_transport::SSH_RUNTIME;
        let handshake = runtime
            .block_on(Handshake::connect(&host.host, host.port, &options))
            .map_err(|error| {
                HostCheckError::Ssh(format!(
                    "无法连接 SSH 主机 {}:{}：{error}",
                    host.host, host.port
                ))
            })?;
        let key = server_key.insert(handshake.server_key().clone());
        diagnostics.push(format!(
            "SSH 主机指纹：{} ({})",
            display_fingerprint(key),
            key.algorithm()
        ));
        if let Err(error) = accept_host_key(&known_host, key, confirmed) {
            // 主机密钥未通过：断开握手，不发送任何凭据。
            runtime.block_on(handshake.close());
            return Err(error);
        }
        runtime
            .block_on(async {
                let client = handshake
                    .authenticate(&host.username, &host.credentials, remaining(15))
                    .await?;
                client.disconnect().await;
                Ok(())
            })
            .map_err(|error: crate::shared::ssh_transport::SshError| {
                HostCheckError::Ssh(error.to_string())
            })?;
        diagnostics.push("终端 SSH 主机认证成功。".into());
        if confirmed.is_some() {
            // 调用方已按超时返回失败时，不再写入。
            if cancel.load(Ordering::Acquire) {
                return Err(HostCheckError::Ssh("SSH 请求已取消。".into()));
            }
            save_confirmed_key(&host.host, host.port, key, known_hosts_path)?;
            diagnostics.push("主机指纹已写入应用共享 known_hosts（终端与数据工作台共用）。".into());
        }
        Ok(())
    })();
    let error = result.err();
    let error_message = error.as_ref().map(ToString::to_string);
    diagnostics.extend(error_message.clone());
    TerminalSshValidationResponse {
        ok: error.is_none(),
        host: host.host.clone(),
        port: host.port,
        host_key_sha256: server_key.as_ref().map(display_fingerprint),
        host_key_algorithm: server_key.map(|key| key.algorithm().to_string()),
        needs_host_key_trust: matches!(error, Some(HostCheckError::Untrusted)),
        host_key_mismatch: error
            .as_ref()
            .is_some_and(HostCheckError::is_host_key_mismatch),
        error_message,
        diagnostics,
    }
}

fn display_fingerprint(key: &PublicKey) -> String {
    format!(
        "SHA256:{}",
        base64_encode(key.fingerprint(HashAlg::Sha256).as_bytes())
    )
}

async fn run_host_check(
    hosts: &dyn TerminalHosts,
    terminal_ssh_connection_id: &str,
    confirmed: Option<String>,
) -> Result<TerminalSshValidationResponse, String> {
    let host = hosts
        .resolve(terminal_ssh_connection_id)
        .await
        .map_err(|error| error.to_string())?;
    let known_hosts_path = hosts.known_hosts_path()?;
    let deadline = Instant::now() + ssh_transport::TOTAL_TIMEOUT;
    let cancel = Arc::new(AtomicBool::new(false));
    let permit = ssh_transport::admit(&cancel, deadline).await?;
    let wait_cancel = cancel.clone();
    let work = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        check_terminal_host(
            &host,
            &known_hosts_path,
            confirmed.as_deref(),
            &cancel,
            deadline,
        )
    });
    ssh_transport::await_work(&wait_cancel, deadline, work).await
}

#[tauri::command]
pub(crate) async fn validate_terminal_ssh_tunnel(
    hosts: State<'_, Arc<dyn TerminalHosts>>,
    terminal_ssh_connection_id: String,
) -> Result<TerminalSshValidationResponse, String> {
    run_host_check(hosts.as_ref(), &terminal_ssh_connection_id, None).await
}

#[tauri::command]
pub(crate) async fn trust_terminal_ssh_host_key(
    hosts: State<'_, Arc<dyn TerminalHosts>>,
    terminal_ssh_connection_id: String,
    expected_host_key_sha256: String,
) -> Result<TerminalSshValidationResponse, String> {
    run_host_check(
        hosts.as_ref(),
        &terminal_ssh_connection_id,
        Some(expected_host_key_sha256),
    )
    .await
}

/// 每次请求都重新读取信任记录：终端清除或撤销密钥后，会话池中的旧会话不再匹配。
fn perform_terminal_request(
    request: SshHttpRequest,
    host: &SshHost,
    known_hosts_path: &Path,
    registration: ssh_transport::Registration,
    deadline: Instant,
) -> HttpResponsePayload {
    let known_host = match KnownHost::load(known_hosts_path, &host.host, host.port) {
        Ok(known_host) => known_host,
        Err(error) => return build_request_failed_payload(rejection_message(&error), vec![]),
    };
    if known_host.trusted_algorithms().is_empty() {
        return build_request_failed_payload(
            format!(
                "终端 SSH 主机 {}@{}:{} 尚未信任主机指纹，请先在连接管理中点击「测试 SSH 通道」核验并信任指纹，或在终端工作台连接一次。",
                host.username, host.host, host.port
            ),
            vec![],
        );
    }
    let target = SshTarget::Terminal {
        host,
        known_host: &known_host,
    };
    perform_ssh_http_request_registered(request, target, registration, deadline)
        .unwrap_or_else(|error| build_request_failed_payload(error.message, error.diagnostics))
}

#[tauri::command]
pub(crate) async fn execute_es_terminal_ssh_http_request(
    hosts: State<'_, Arc<dyn TerminalHosts>>,
    payload: ExecuteTerminalSshHttpRequestPayload,
) -> Result<HttpResponsePayload, String> {
    let host = match hosts.resolve(&payload.terminal_ssh_connection_id).await {
        Ok(host) => host,
        Err(error) => return Ok(build_request_failed_payload(error.to_string(), vec![])),
    };
    let known_hosts_path = match hosts.known_hosts_path() {
        Ok(path) => path,
        Err(error) => return Ok(build_request_failed_payload(error, vec![])),
    };
    let request = SshHttpRequest {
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
        read_mode: payload.read_mode,
        preview_bytes: payload.preview_bytes,
    };

    let deadline = Instant::now() + ssh_transport::TOTAL_TIMEOUT;
    let registration = ssh_transport::Registration::new(request.request_id.clone())?;
    let permit = ssh_transport::admit(&registration.cancel, deadline).await?;
    let wait_cancel = registration.cancel.clone();
    let work = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        perform_terminal_request(request, &host, &known_hosts_path, registration, deadline)
    });
    ssh_transport::await_work(&wait_cancel, deadline, work).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::ssh_transport::known_hosts::{clear_host_keys, fixtures, fixtures::Verdict};
    use crate::shared::ssh_transport::test_server::{
        random_ecdsa_key, random_key, Require, TestServer,
    };
    use crate::shared::ssh_transport::SshCredential;
    use russh::keys::PrivateKey;
    use std::path::PathBuf;

    struct Fixture {
        server: TestServer,
        host: SshHost,
        directory: tempfile::TempDir,
    }

    impl Fixture {
        fn start(keys: Vec<PrivateKey>) -> Self {
            let require = Require::Password("secret".into());
            let server =
                ssh_transport::SSH_RUNTIME.block_on(TestServer::start_with_keys(require, keys));
            let host = SshHost {
                host: "127.0.0.1".into(),
                port: server.port,
                username: "ops".into(),
                credentials: vec![SshCredential::Password("secret".into())],
            };
            Self {
                server,
                host,
                directory: tempfile::tempdir().unwrap(),
            }
        }

        fn path(&self) -> PathBuf {
            self.directory.path().join("known_hosts")
        }

        fn record(&self, key: &PublicKey) -> String {
            format!(
                "[127.0.0.1]:{} {}\n",
                self.host.port,
                key.to_openssh().unwrap()
            )
        }

        fn check(&self, confirmed: Option<&str>) -> TerminalSshValidationResponse {
            check_terminal_host(
                &self.host,
                &self.path(),
                confirmed,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(20),
            )
        }

        /// 经 SSH 主机请求本地的 HTTP 服务。
        fn request(&self) -> HttpResponsePayload {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let _ = std::io::Read::read(&mut socket, &mut [0; 4096]);
                let _ = std::io::Write::write_all(
                    &mut socket,
                    b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}",
                );
            });
            let request = SshHttpRequest {
                request_id: None,
                base_url: url.clone(),
                url,
                method: "GET".into(),
                auth: None,
                username: String::new(),
                password: String::new(),
                auth_secret: None,
                body_text: String::new(),
                content_type: None,
                insecure_tls: false,
                tls: None,
                read_mode: None,
                preview_bytes: None,
            };
            perform_terminal_request(
                request,
                &self.host,
                &self.path(),
                ssh_transport::Registration::new(None).unwrap(),
                Instant::now() + Duration::from_secs(20),
            )
        }
    }

    #[test]
    fn shared_trust_cases_are_decided_before_credentials_are_sent() {
        let fixture = Fixture::start(vec![random_key()]);
        let server = &fixture.server;
        for case in fixtures::cases(server.port, &server.host_key) {
            std::fs::write(fixture.path(), &case.contents).unwrap();
            let response = fixture.check(None);
            let trusted = case.expected == Verdict::Trusted;
            assert_eq!(response.ok, trusted, "{}：{response:?}", case.name);
            assert_eq!(
                response.needs_host_key_trust,
                case.expected == Verdict::Unknown,
                "{}",
                case.name
            );
            assert_eq!(
                response.host_key_mismatch,
                matches!(case.expected, Verdict::Changed | Verdict::Revoked),
                "{}",
                case.name
            );
            if case.expected == Verdict::Malformed {
                assert!(response.error_message.unwrap().contains("修正或删除该行"));
            }
            assert_eq!(server.take_passwords().len(), usize::from(trusted));

            // 请求路径与测试按钮的判断一致；未通过时同样不发送凭据。
            let request = fixture.request();
            assert_eq!(request.ok, trusted, "{}：{request:?}", case.name);
            // 信任时可能复用会话池中的会话，不一定重新认证。
            assert!(
                trusted || server.take_passwords().is_empty(),
                "{}",
                case.name
            );
            server.take_passwords();
            assert_eq!(
                std::fs::read_to_string(fixture.path()).unwrap(),
                case.contents
            );
        }
    }

    #[test]
    fn confirming_sends_credentials_and_saves_only_an_acceptable_key() {
        let fixture = Fixture::start(vec![random_key()]);
        let server = &fixture.server;
        let fingerprint = display_fingerprint(&server.host_key);
        for case in fixtures::cases(server.port, &server.host_key) {
            std::fs::write(fixture.path(), &case.contents).unwrap();
            let response = fixture.check(Some(&fingerprint));
            let accepted = matches!(case.expected, Verdict::Trusted | Verdict::Unknown);
            assert_eq!(response.ok, accepted, "{}：{response:?}", case.name);
            assert_eq!(
                server.take_passwords().len(),
                usize::from(accepted),
                "{}",
                case.name
            );
            let saved = std::fs::read_to_string(fixture.path()).unwrap();
            assert_eq!(
                saved != case.contents,
                case.expected == Verdict::Unknown,
                "{}",
                case.name
            );
        }

        // 确认的指纹与服务器不符，或取消后，都不会写入。
        std::fs::write(fixture.path(), "").unwrap();
        let other = display_fingerprint(random_key().public_key());
        let response = fixture.check(Some(&other));
        assert!(response.host_key_mismatch && !response.needs_host_key_trust);
        assert!(server.take_passwords().is_empty());
        let cancelled = check_terminal_host(
            &fixture.host,
            &fixture.path(),
            Some(&fingerprint),
            &AtomicBool::new(true),
            Instant::now() + Duration::from_secs(20),
        );
        assert!(!cancelled.ok);
        assert_eq!(std::fs::read_to_string(fixture.path()).unwrap(), "");
    }

    #[test]
    fn failing_to_save_a_confirmed_key_is_reported() {
        let fixture = Fixture::start(vec![random_key()]);
        let blocked = fixture.directory.path().join("file");
        std::fs::write(&blocked, "").unwrap();
        let fingerprint = display_fingerprint(&fixture.server.host_key);
        let response = check_terminal_host(
            &fixture.host,
            &blocked.join("known_hosts"),
            Some(&fingerprint),
            &AtomicBool::new(false),
            Instant::now() + Duration::from_secs(20),
        );
        assert!(!response.ok);
        assert!(response.error_message.is_some());
    }

    #[test]
    fn hosts_with_several_keys_negotiate_the_recorded_one_on_every_path() {
        let ecdsa = random_ecdsa_key();
        let recorded = ecdsa.public_key().clone();
        let fixture = Fixture::start(vec![random_key(), ecdsa]);
        std::fs::write(fixture.path(), fixture.record(&recorded)).unwrap();
        let fingerprint = display_fingerprint(&recorded);
        for confirmed in [None, Some(fingerprint.as_str())] {
            let response = fixture.check(confirmed);
            assert!(response.ok, "{response:?}");
            assert_eq!(
                response.host_key_algorithm.as_deref(),
                Some("ecdsa-sha2-nistp256")
            );
        }
        fixture.server.take_passwords();
        assert!(fixture.request().ok);
        assert_eq!(fixture.server.take_passwords().len(), 1);
    }

    #[test]
    fn pooled_sessions_are_not_reused_after_the_key_is_cleared_or_revoked() {
        let fixture = Fixture::start(vec![random_key()]);
        let server = &fixture.server;
        let record = fixture.record(&server.host_key);
        let pool = ssh_transport::SshSessionPool::default();
        let cancel = Arc::new(AtomicBool::new(false));
        let checkout = || {
            let known_host =
                KnownHost::load(&fixture.path(), &fixture.host.host, fixture.host.port).unwrap();
            let target = SshTarget::Terminal {
                host: &fixture.host,
                known_host: &known_host,
            };
            let deadline = Instant::now() + Duration::from_secs(20);
            pool.checkout_until(target, &cancel, deadline)
                .map(|mut lease| lease.reuse())
        };
        std::fs::write(fixture.path(), &record).unwrap();
        checkout().unwrap();
        checkout().unwrap();
        assert_eq!(server.connections(), 1);

        std::fs::write(
            fixture.path(),
            format!(
                "{record}@revoked * {}\n",
                server.host_key.to_openssh().unwrap()
            ),
        )
        .unwrap();
        assert!(checkout().is_err());
        // 同时信任另一把密钥，也不能凭它复用以已撤销密钥建立的会话。
        let other = fixture.record(random_ecdsa_key().public_key());
        std::fs::write(
            fixture.path(),
            format!(
                "{record}{other}@revoked * {}\n",
                server.host_key.to_openssh().unwrap()
            ),
        )
        .unwrap();
        assert!(checkout().unwrap_err().contains("撤销"));

        std::fs::write(fixture.path(), &record).unwrap();
        clear_host_keys(&fixture.path(), &fixture.host.host, fixture.host.port).unwrap();
        assert!(checkout().unwrap_err().contains("可信指纹"));
        assert_eq!(server.take_passwords().len(), 1);
    }
}
