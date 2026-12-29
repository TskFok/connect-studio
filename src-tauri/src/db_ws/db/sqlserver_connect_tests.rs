//! 建立 SQL Server 连接失败时应立即给出真正原因；用本机模拟的 TDS 服务端完成预登录与 TLS 握手。
use super::sqlserver::{build_sqlserver_pool, test_pool};
use crate::db_ws::models::types::ConnectionConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ServerConfig, ServerConnection, SupportedProtocolVersion};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PRELOGIN: u8 = 0x12;
const TABULAR_RESULT: u8 = 0x04;
/// 版本（6 字节）与加密方式（0：仅加密登录过程）。
const PRELOGIN_REPLY: [u8; 18] = [0, 0, 11, 0, 6, 1, 0, 17, 0, 1, 0xff, 16, 0, 0, 0, 0, 0, 0];

pub(super) fn fixture(name: &str) -> String {
    format!(
        "{}/src/db_ws/db/fixtures/tls/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

#[derive(Debug)]
struct FixedCert(Arc<CertifiedKey>);
impl ResolvesServerCert for FixedCert {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

fn read_packet(stream: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut header = [0; 8];
    stream.read_exact(&mut header)?;
    let length = u16::from_be_bytes([header[2], header[3]]) as usize;
    let mut payload = vec![0; length - header.len()];
    stream.read_exact(&mut payload)?;
    Ok(payload)
}

fn write_packet(stream: &mut impl Write, kind: u8, payload: &[u8]) -> io::Result<()> {
    let [high, low] = u16::try_from(payload.len() + 8).unwrap().to_be_bytes();
    let mut packet = vec![kind, 1, high, low, 0, 0, 1, 0];
    packet.extend_from_slice(payload);
    stream.write_all(&packet)
}

/// 服务器拒绝登录时返回的 ERROR 与 DONE 令牌。
fn login_error(code: u32, message: &str) -> Vec<u8> {
    let utf16 =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let mut body = code.to_le_bytes().to_vec();
    body.extend([1, 14]);
    body.extend((message.encode_utf16().count() as u16).to_le_bytes());
    body.extend(utf16(message));
    body.push("internal-host".len() as u8);
    body.extend(utf16("internal-host"));
    body.push(0);
    body.extend(1u32.to_le_bytes());

    let mut reply = vec![0xaa];
    reply.extend((body.len() as u16).to_le_bytes());
    reply.extend(body);
    reply.extend([0xfd, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    reply
}

fn serve(
    mut stream: TcpStream,
    tls: Arc<ServerConfig>,
    login_reply: Option<&[u8]>,
) -> io::Result<()> {
    read_packet(&mut stream)?;
    write_packet(&mut stream, PRELOGIN, &PRELOGIN_REPLY)?;
    let mut tls = ServerConnection::new(tls).unwrap();
    while tls.is_handshaking() {
        let payload = read_packet(&mut stream)?;
        tls.read_tls(&mut payload.as_slice())?;
        tls.process_new_packets().map_err(io::Error::other)?;
        let mut reply = Vec::new();
        while tls.wants_write() {
            tls.write_tls(&mut reply)?;
        }
        if !reply.is_empty() {
            write_packet(&mut stream, PRELOGIN, &reply)?;
        }
    }
    // 握手之后不再套 TDS 包头，直接传输 TLS 记录。
    let mut stream = rustls::Stream::new(&mut tls, &mut stream);
    read_packet(&mut stream)?;
    if let Some(reply) = login_reply {
        write_packet(&mut stream, TABULAR_RESULT, reply)?;
        // 等客户端读完回复并断开。
        let _ = stream.read(&mut [0]);
    }
    Ok(())
}

/// 始终出示指定证书的服务端配置。
pub(super) fn server_tls_config(
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
    versions: &[&'static SupportedProtocolVersion],
) -> Arc<ServerConfig> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key = provider.key_provider.load_private_key(key).unwrap();
    let mut tls = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(FixedCert(Arc::new(CertifiedKey::new(
            vec![cert],
            key,
        )))));
    // 会话票据在握手之后发送，这个服务端只在握手期间写 PRELOGIN 包。
    tls.send_tls13_tickets = 0;
    Arc::new(tls)
}

/// 启动完成预登录与 TLS 握手的服务端，返回端口；收到登录请求后发送 `login_reply` 或直接断开。
fn start_server(
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
    login_reply: Option<Vec<u8>>,
) -> u16 {
    // SQL Server 在预登录包内握手时最高只用 TLS 1.2。
    let tls = server_tls_config(cert, key, &[&rustls::version::TLS12]);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            // 客户端拒绝证书后会断开，读写错误属于预期。
            let _ = serve(stream.unwrap(), tls.clone(), login_reply.as_deref());
        }
    });
    port
}

async fn connect_error(port: u16, ssl_mode: Option<&str>, ca: Option<&str>) -> String {
    let config: ConnectionConfig = serde_json::from_value(serde_json::json!({
        "database_type": "sqlserver", "name": "t", "host": "127.0.0.1", "port": port,
        "username": "u", "password": "secret-pass", "database": null,
        "ssl_mode": ssl_mode, "ssl_ca_path": ca.map(fixture),
    }))
    .unwrap();
    let pool = build_sqlserver_pool("127.0.0.1", port, &config)
        .unwrap()
        .pool;
    let started = Instant::now();
    let error = test_pool(&pool).await.unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "应立即报错，而不是重试到超时: {error}"
    );
    assert!(!error.contains("Timed out"), "{error}");
    assert!(!error.contains("secret-pass"), "{error}");
    error
}

#[tokio::test]
async fn auto_generated_certificate_is_only_checked_when_ssl_is_on() {
    let cert = std::fs::read(fixture("legacy-v1.der")).unwrap();
    let key = std::fs::read(fixture("legacy-key.der")).unwrap();
    let port = start_server(cert.into(), PrivatePkcs8KeyDer::from(key).into(), None);

    // 未启用时接受证书并发出登录请求，服务端收到后才断开。
    for ssl_mode in [None, Some("disabled")] {
        let error = connect_error(port, ssl_mode, None).await;
        assert_eq!(
            error, "服务器中断了连接，请确认主机和端口指向 SQL Server",
            "{ssl_mode:?}"
        );
    }

    let error = connect_error(port, Some("required"), None).await;

    assert!(
        error.starts_with("服务器证书未通过校验：证书是旧的 X.509 v1 格式"),
        "{error}"
    );
    // 驱动的内部错误代码只写日志，不展示给用户。
    assert!(!error.contains("UnsupportedCertVersion"), "{error}");
    assert!(error.contains("「加密但不校验证书」"), "{error}");
}

#[tokio::test]
async fn untrusted_issuer_and_wrong_hostname_are_distinguished() {
    let cert = CertificateDer::from_pem_file(fixture("server-cert.pem")).unwrap();
    let key = PrivateKeyDer::from_pem_file(fixture("server-key.pem")).unwrap();
    let port = start_server(cert, key, None);

    let error = connect_error(port, Some("verify_ca"), Some("other-ca.pem")).await;
    assert!(error.contains("签发者不受信任。"), "{error}");
    assert!(!error.contains("UnknownIssuer"), "{error}");

    let error = connect_error(port, Some("verify_identity"), Some("ca.pem")).await;
    assert!(error.contains("证书与主机名不匹配。"), "{error}");
}

#[tokio::test]
async fn refused_connection_is_reported_without_certificate_advice() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let error = connect_error(port, None, None).await;

    assert_eq!(
        error,
        "服务器拒绝连接，请检查主机、端口，以及 SQL Server 是否已启动"
    );
}

async fn login_failure(login_reply: Option<Vec<u8>>) -> String {
    let cert = CertificateDer::from_pem_file(fixture("server-cert.pem")).unwrap();
    let key = PrivateKeyDer::from_pem_file(fixture("server-key.pem")).unwrap();
    let port = start_server(cert, key, login_reply);
    connect_error(port, Some("required_insecure"), None).await
}

#[tokio::test]
async fn rejected_logins_are_explained_without_server_internals() {
    for (code, message, expected) in [
        (
            18456,
            "Login failed for user 'u'.",
            "用户名或密码不正确，或该账号不允许登录",
        ),
        (18470, "The account is disabled.", "该账号已被禁用"),
        (
            4060,
            "Cannot open database \"missing\" requested by the login.",
            "无法打开指定的数据库：数据库不存在，或该账号没有访问权限",
        ),
        // 未归类的错误保留服务器的说明和错误号，但不带服务器名和行号。
        (
            18461,
            "Server is in single user mode.",
            "Server is in single user mode.（错误 18461）",
        ),
    ] {
        let error = login_failure(Some(login_error(code, message))).await;
        assert_eq!(error, expected);
    }
}

#[tokio::test]
async fn connection_closed_during_login_is_explained() {
    let error = login_failure(None).await;

    assert_eq!(error, "服务器中断了连接，请确认主机和端口指向 SQL Server");
}
