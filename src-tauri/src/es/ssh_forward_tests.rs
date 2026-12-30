//! 用进程内的 SSH 服务端充当跳板机，验证端口转发、证书校验与 curl 回退。

use super::*;
use crate::es::{
    base64_encode, perform_ssh_http_request, perform_ssh_http_request_registered,
    DiagnosticFailure, HttpResponsePayload, ManualSshRequest, SshTarget,
};
use crate::shared::ssh_transport::known_hosts::KnownHost;
use crate::shared::test_support::ephemeral_certificate;
use parking_lot::Mutex;
use russh::{
    keys::{ssh_key::private::Ed25519Keypair, HashAlg, PrivateKey},
    server::{self, Auth, ChannelOpenHandle, Msg, Session},
    Channel, ChannelId, ChannelOpenFailure,
};
use rustls::pki_types::PrivateKeyDer;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const SECRET: &str = "Bearer fixture-credential";

/// 跳板机收到的操作。
#[derive(Default)]
struct Log {
    forwards: Vec<(String, u32)>,
    connections: usize,
    scripts: Vec<String>,
}

#[derive(Clone)]
struct Bastion {
    upstream: SocketAddr,
    rejection: Option<ChannelOpenFailure>,
    log: Arc<Mutex<Log>>,
}

impl server::Handler for Bastion {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, _password: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _originator: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.log.lock().forwards.push((host.to_string(), port));
        if let Some(reason) = self.rejection.clone() {
            reply.reject(reason).await;
            return Ok(());
        }
        let upstream = self.upstream;
        reply.accept().await;
        tokio::spawn(async move {
            let mut socket = TcpStream::connect(upstream).await.unwrap();
            let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut socket).await;
        });
        Ok(())
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        _command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.log.lock().scripts.push(String::new());
        session.channel_success(channel)
    }

    async fn data(
        &mut self,
        _channel: ChannelId,
        data: &[u8],
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        // 转发通道的数据也会经过这里，只记录 exec 的输入。
        if let Some(script) = self.log.lock().scripts.last_mut() {
            script.push_str(&String::from_utf8_lossy(data));
        }
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if !self.log.lock().scripts.is_empty() {
            session.data(channel, &b"from-curl\n__ESX_STATUS__:200\n"[..])?;
            session.exit_status_request(channel, 0)?;
            session.close(channel)?;
        }
        Ok(())
    }
}

struct Upstream {
    address: SocketAddr,
    /// 每个连接收到的明文请求；TLS 握手失败时为空。
    requests: Arc<Mutex<Vec<String>>>,
}

/// `response` 为空时读完请求后不作回应。
async fn start_upstream(
    identity: Option<(CertificateDer<'static>, PrivateKeyDer<'static>)>,
    response: Option<&'static [u8]>,
) -> Upstream {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let acceptor = identity.map(|(certificate, key)| {
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .unwrap();
        tokio_rustls::TlsAcceptor::from(Arc::new(config))
    });
    let log = requests.clone();
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let (acceptor, log) = (acceptor.clone(), log.clone());
            tokio::spawn(async move {
                let mut stream: Box<dyn ProxyStream> = match acceptor {
                    None => Box::new(socket),
                    Some(acceptor) => match acceptor.accept(socket).await {
                        Ok(stream) => Box::new(stream),
                        Err(_) => return log.lock().push(String::new()),
                    },
                };
                let request = read_request(&mut stream).await;
                log.lock().push(request);
                match response {
                    Some(response) => {
                        let _ = stream.write_all(response).await;
                        let _ = stream.shutdown().await;
                    }
                    None => std::future::pending().await,
                }
            });
        }
    });
    Upstream { address, requests }
}

async fn read_request(stream: &mut Box<dyn ProxyStream>) -> String {
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .map_or(0, |value| value.parse::<usize>().unwrap());
            if body.len() >= length {
                return text;
            }
        }
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return text,
            Ok(size) => bytes.extend_from_slice(&buffer[..size]),
        }
    }
}

struct Fixture {
    upstream: Upstream,
    log: Arc<Mutex<Log>>,
    tunnel: Value,
    _pool: parking_lot::ReentrantMutexGuard<'static, ()>,
}

fn start(
    identity: Option<(CertificateDer<'static>, PrivateKeyDer<'static>)>,
    response: Option<&'static [u8]>,
    rejection: Option<ChannelOpenFailure>,
) -> Fixture {
    let pool = ssh_transport::POOL_TESTS.lock();
    ssh_transport::SSH_RUNTIME.block_on(async {
        let upstream = start_upstream(identity, response).await;
        let key = PrivateKey::from(Ed25519Keypair::from_seed(&[7; 32]));
        let pin = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let config = Arc::new(server::Config {
            keys: vec![key],
            ..Default::default()
        });
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Log::default()));
        let bastion = Bastion {
            upstream: upstream.address,
            rejection,
            log: log.clone(),
        };
        tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                bastion.log.lock().connections += 1;
                let session = server::run_stream(config.clone(), socket, bastion.clone())
                    .await
                    .unwrap();
                tokio::spawn(session);
            }
        });
        Fixture {
            upstream,
            log,
            tunnel: json!({
                "host": "127.0.0.1", "port": port, "username": "ops", "authMethod": "password",
                "privateKeyPath": "", "hostKeyPolicy": "strict", "trustedHostKeySha256": pin
            }),
            _pool: pool,
        }
    })
}

impl Fixture {
    fn payload(&self, method: &str, url: &str, tls: Value) -> ManualSshRequest {
        let mut base = Url::parse(url).unwrap();
        base.set_path("");
        base.set_query(None);
        serde_json::from_value(json!({
            "baseUrl": base.as_str(), "url": url, "method": method,
            "auth": { "type": "bearer" }, "authSecret": "fixture-credential",
            "username": "", "password": "", "bodyText": "", "insecureTls": false, "tls": tls,
            "sshTunnel": self.tunnel, "sshSecret": "ssh-password"
        }))
        .unwrap()
    }

    fn send(&self, url: &str, tls: Value) -> Result<HttpResponsePayload, DiagnosticFailure> {
        perform_ssh_http_request(self.payload("GET", url, tls))
    }
}

const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\nfrom-tunnel";

fn fingerprint(certificate: &CertificateDer<'_>) -> Value {
    let digest = base64_encode(&Sha256::digest(certificate.as_ref()));
    json!({ "mode": "certificateFingerprint", "fingerprint": format!("SHA256:{digest}") })
}

#[test]
fn forwards_the_original_request_and_reuses_the_ssh_session() {
    let fixture = start(None, Some(OK), None);
    // 域名只需在跳板机上可解析。
    let url = "http://es.internal.invalid:9200/orders/_search?q=a%20b&size=1";
    let mut payload = fixture.payload("POST", url, Value::Null);
    payload.request.body_text = "{\"query\":\"中文\"}".into();
    payload.request.content_type = Some("application/x-ndjson".into());
    let response = perform_ssh_http_request(payload).unwrap();
    assert_eq!((response.status, response.ok), (200, true));
    assert_eq!(response.body_text, "from-tunnel");

    fixture
        .send("http://es.internal.invalid/", Value::Null)
        .unwrap();

    let log = fixture.log.lock();
    let host = "es.internal.invalid".to_string();
    assert_eq!(log.forwards, [(host.clone(), 9200), (host, 80)]);
    assert_eq!(log.connections, 1);
    assert!(log.scripts.is_empty());
    let requests = fixture.upstream.requests.lock();
    let first = &requests[0];
    assert!(first.starts_with("POST /orders/_search?q=a%20b&size=1 HTTP/1.1\r\n"));
    assert!(first.contains("host: es.internal.invalid:9200\r\n"));
    assert!(first.contains("content-type: application/x-ndjson\r\n"));
    assert!(first.contains(&format!("authorization: {SECRET}\r\n")));
    assert!(first.ends_with("\r\n\r\n{\"query\":\"中文\"}"));
    assert!(requests[1].contains("host: es.internal.invalid\r\n"));
}

#[test]
fn pinned_certificate_is_enforced_before_credentials_are_sent() {
    let (certificate, key) = ephemeral_certificate();
    let pin = fingerprint(&certificate);
    let fixture = start(Some((certificate, key)), Some(OK), None);
    // IPv6 地址在通道请求与证书校验中都不带方括号。
    let url = "https://[fd00::5]:9200/";
    assert_eq!(fixture.send(url, pin).unwrap().body_text, "from-tunnel");
    assert_eq!(fixture.log.lock().forwards, [("fd00::5".to_string(), 9200)]);

    let (other, _) = ephemeral_certificate();
    let failure = fixture.send(url, fingerprint(&other)).unwrap_err();
    assert!(
        failure.message.contains("指纹不匹配"),
        "{}",
        failure.message
    );
    let requests = fixture.upstream.requests.lock();
    assert_eq!(
        requests.iter().filter(|text| text.contains(SECRET)).count(),
        1
    );
}

#[test]
fn custom_ca_is_checked_locally_including_the_host_name() {
    let (certificate, key) = ephemeral_certificate();
    let directory = tempfile::tempdir().unwrap();
    let der = directory.path().join("ca.der");
    let pem = directory.path().join("ca.pem");
    std::fs::write(&der, certificate.as_ref()).unwrap();
    std::fs::write(
        &pem,
        format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            base64_encode(certificate.as_ref())
        ),
    )
    .unwrap();
    let fixture = start(Some((certificate, key)), Some(OK), None);
    for path in [&der, &pem] {
        let tls = json!({ "mode": "caCertificate", "caPath": path });
        let response = fixture.send("https://localhost:9200/", tls).unwrap();
        assert_eq!(response.body_text, "from-tunnel");
    }

    let ca = json!({ "mode": "caCertificate", "caPath": pem });
    let wrong_host = fixture.send("https://es.internal.invalid:9200/", ca);
    let untrusted = fixture.send("https://localhost:9200/", Value::Null);
    for result in [wrong_host, untrusted] {
        let message = result.unwrap_err().message;
        assert!(message.contains("TLS 握手失败"), "{message}");
        assert!(message.contains("CA 证书"), "{message}");
    }
    let insecure = fixture.send(
        "https://es.internal.invalid:9200/",
        json!({ "mode": "insecure" }),
    );
    assert_eq!(insecure.unwrap().body_text, "from-tunnel");
    let requests = fixture.upstream.requests.lock();
    assert_eq!(
        requests.iter().filter(|text| text.contains(SECRET)).count(),
        3
    );
}

#[test]
fn refused_forwarding_falls_back_to_remote_curl_once() {
    for reason in [
        ChannelOpenFailure::AdministrativelyProhibited,
        ChannelOpenFailure::UnknownChannelType,
    ] {
        let fixture = start(None, Some(OK), Some(reason));
        let payload = fixture.payload("DELETE", "https://es.internal.invalid/orders", Value::Null);
        let response = perform_ssh_http_request(payload).unwrap();
        assert_eq!(response.body_text, "from-curl");
        assert!(response
            .diagnostics
            .iter()
            .any(|line| line.contains("curl")));
        let log = fixture.log.lock();
        assert_eq!((log.connections, log.scripts.len()), (1, 1));
        assert!(log.scripts[0].contains("request = \"DELETE\""));
        assert!(fixture.upstream.requests.lock().is_empty());
    }
}

#[test]
fn refused_forwarding_never_downgrades_local_certificate_checks() {
    let (certificate, _) = ephemeral_certificate();
    let directory = tempfile::tempdir().unwrap();
    let ca = directory.path().join("ca.der");
    std::fs::write(&ca, certificate.as_ref()).unwrap();
    let refusal = Some(ChannelOpenFailure::AdministrativelyProhibited);
    let fixture = start(None, Some(OK), refusal);
    for tls in [
        fingerprint(&certificate),
        json!({ "mode": "caCertificate", "caPath": ca }),
    ] {
        let failure = fixture.send("https://localhost:9200/", tls).unwrap_err();
        assert!(failure.message.contains("端口转发"), "{}", failure.message);
    }
    assert!(fixture.log.lock().scripts.is_empty());
}

#[test]
fn unreachable_target_and_interrupted_requests_are_not_retried_with_curl() {
    let unreachable = start(None, Some(OK), Some(ChannelOpenFailure::ConnectFailed));
    let failure = unreachable
        .send("http://es.internal.invalid:9200/", Value::Null)
        .unwrap_err();
    assert!(
        failure.message.contains("无法从 SSH 主机连接"),
        "{}",
        failure.message
    );
    assert!(unreachable.log.lock().scripts.is_empty());

    // 上游收到写请求后直接断开：请求可能已生效，不能换 curl 重放。
    let interrupted = start(None, Some(b""), None);
    let payload = interrupted.payload("POST", "http://es.internal.invalid/_bulk", Value::Null);
    assert!(perform_ssh_http_request(payload).is_err());
    assert_eq!(interrupted.upstream.requests.lock().len(), 1);
    assert!(interrupted.log.lock().scripts.is_empty());
}

#[test]
fn cancellation_stops_a_forwarded_request() {
    let fixture = start(None, None, None);
    let mut payload = fixture.payload("GET", "http://es.internal.invalid/", Value::Null);
    payload.request.request_id = Some("ssh-forward-cancel-test".into());
    let worker = std::thread::spawn(move || perform_ssh_http_request(payload));
    let started = Instant::now();
    while fixture.upstream.requests.lock().is_empty() {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    let cancelled = Instant::now();
    ssh_transport::cancel("ssh-forward-cancel-test");
    let failure = worker.join().unwrap().unwrap_err();
    assert!(failure.message.contains("取消"), "{}", failure.message);
    assert!(cancelled.elapsed() < Duration::from_secs(2));
}

#[test]
fn preview_limits_the_forwarded_body_and_honours_charset() {
    let response = b"HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain; charset=gbk\r\nContent-Length: 4\r\n\r\n\xd6\xd0\xce\xc4";
    let fixture = start(None, Some(response), None);
    let mut payload = fixture.payload("GET", "http://es.internal.invalid/", Value::Null);
    payload.request.read_mode = Some("preview".into());
    payload.request.preview_bytes = Some(3);
    let response = perform_ssh_http_request(payload).unwrap();
    assert_eq!((response.status, response.ok), (400, false));
    assert_eq!(response.body_text, "中");
    assert_eq!((response.total_bytes, response.truncated), (4, true));
}

fn terminal_request(url: &str) -> EsHttpRequest {
    let payload: ManualSshRequest = serde_json::from_value(json!({
        "baseUrl": url, "url": url, "method": "GET", "username": "", "password": "",
        "bodyText": "", "insecureTls": false,
        "sshTunnel": { "host": "", "port": 0, "username": "", "authMethod": "password",
            "privateKeyPath": "" }
    }))
    .unwrap();
    payload.request
}

/// 只信任 `key` 的信任记录。
fn known_host(
    directory: &tempfile::TempDir,
    host: &crate::shared::ssh_transport::SshHost,
    key: &russh::keys::PublicKey,
) -> KnownHost {
    let path = directory.path().join("known_hosts");
    let record = key.to_openssh().unwrap();
    std::fs::write(&path, format!("[{}]:{} {record}\n", host.host, host.port)).unwrap();
    KnownHost::load(&path, &host.host, host.port).unwrap()
}

#[test]
fn terminal_hosts_forward_with_every_auth_type_without_sending_the_passphrase() {
    use crate::terminal::tunnel_host::fixtures;
    let _pool = ssh_transport::POOL_TESTS.lock();
    for case in fixtures::cases() {
        let (upstream, server, host) = ssh_transport::SSH_RUNTIME.block_on(async {
            let (server, host) = fixtures::start(&case).await;
            (start_upstream(None, Some(OK)).await, server, host)
        });
        let directory = tempfile::tempdir().unwrap();
        let known_host = known_host(&directory, &host, &server.host_key);
        let url = format!("http://127.0.0.1:{}/", upstream.address.port());
        for _ in 0..2 {
            let target = SshTarget::Terminal {
                host: &host,
                known_host: &known_host,
            };
            let response = perform_ssh_http_request_registered(
                terminal_request(&url),
                target,
                ssh_transport::Registration::new(None).unwrap(),
                Instant::now() + ssh_transport::TOTAL_TIMEOUT,
            )
            .unwrap_or_else(|failure| panic!("{}：{}", case.name, failure.message));
            assert_eq!(response.body_text, "from-tunnel", "{}", case.name);
        }
        assert_eq!(
            server.take_passwords(),
            case.expected_passwords(),
            "{}",
            case.name
        );
    }
}

#[test]
fn terminal_sessions_are_reused_only_while_every_credential_is_unchanged() {
    use crate::shared::ssh_transport::SshCredential;
    use crate::terminal::tunnel_host::fixtures;
    let case = &fixtures::cases()[3];
    let (server, mut host) = ssh_transport::SSH_RUNTIME.block_on(fixtures::start(case));
    let directory = tempfile::tempdir().unwrap();
    let trusted = known_host(&directory, &host, &server.host_key);
    let pool = ssh_transport::SshSessionPool::default();
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let checkout = |host: &crate::shared::ssh_transport::SshHost, known_host: &KnownHost| {
        let target = SshTarget::Terminal { host, known_host };
        pool.checkout_until(target, &cancel, Instant::now() + Duration::from_secs(20))
            .map(|mut lease| lease.reuse())
    };
    checkout(&host, &trusted).unwrap();
    checkout(&host, &trusted).unwrap();
    assert_eq!(server.connections(), 1);

    // 账号密码变化后重新认证，并由服务端拒绝，而不是沿用旧会话。
    host.credentials[1] = SshCredential::Password("changed".into());
    assert!(checkout(&host, &trusted).is_err());
    assert_eq!(server.connections(), 2);
    assert_eq!(server.take_passwords(), [fixtures::PASSWORD, "changed"]);

    // 没有信任记录或密钥不符时，不发送任何凭据。
    let unknown = KnownHost::load(&directory.path().join("missing"), &host.host, host.port);
    assert!(checkout(&host, &unknown.unwrap())
        .unwrap_err()
        .contains("可信指纹"));
    let other = crate::shared::ssh_transport::test_server::random_key();
    let changed = known_host(&directory, &host, other.public_key());
    assert!(checkout(&host, &changed).unwrap_err().contains("不符"));
    assert!(server.take_passwords().is_empty());
}
