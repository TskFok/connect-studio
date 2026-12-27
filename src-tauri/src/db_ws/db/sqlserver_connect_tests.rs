//! 建立 SQL Server 连接失败时应立即给出真正原因；用本机模拟的 TDS 服务端完成预登录与 TLS 握手。
use super::sqlserver::{build_sqlserver_pool, test_pool};
use crate::db_ws::models::types::ConnectionConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ServerConfig, ServerConnection};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PRELOGIN: u8 = 0x12;
/// 版本（6 字节）与加密方式（0：仅加密登录过程）。
const PRELOGIN_REPLY: [u8; 18] = [0, 0, 11, 0, 6, 1, 0, 17, 0, 1, 0xff, 16, 0, 0, 0, 0, 0, 0];

fn fixture(name: &str) -> String {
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

fn read_packet(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut header = [0; 8];
    stream.read_exact(&mut header)?;
    let length = u16::from_be_bytes([header[2], header[3]]) as usize;
    let mut payload = vec![0; length - header.len()];
    stream.read_exact(&mut payload)?;
    Ok(payload)
}

fn write_packet(stream: &mut TcpStream, payload: &[u8]) -> io::Result<()> {
    let [high, low] = u16::try_from(payload.len() + 8).unwrap().to_be_bytes();
    let mut packet = vec![PRELOGIN, 1, high, low, 0, 0, 1, 0];
    packet.extend_from_slice(payload);
    stream.write_all(&packet)
}

fn serve(mut stream: TcpStream, tls: Arc<ServerConfig>) -> io::Result<()> {
    read_packet(&mut stream)?;
    write_packet(&mut stream, &PRELOGIN_REPLY)?;
    let mut tls = ServerConnection::new(tls).unwrap();
    loop {
        let payload = read_packet(&mut stream)?;
        tls.read_tls(&mut payload.as_slice())?;
        tls.process_new_packets().map_err(io::Error::other)?;
        let mut reply = Vec::new();
        while tls.wants_write() {
            tls.write_tls(&mut reply)?;
        }
        if !reply.is_empty() {
            write_packet(&mut stream, &reply)?;
        }
    }
}

/// 启动只会完成预登录与 TLS 握手的服务端，返回端口。
fn start_server(cert: CertificateDer<'static>, key: PrivateKeyDer<'static>) -> u16 {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key = provider.key_provider.load_private_key(key).unwrap();
    let tls = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(FixedCert(Arc::new(CertifiedKey::new(
            vec![cert],
            key,
        )))));
    let tls = Arc::new(tls);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            // 客户端拒绝证书后会断开，读写错误属于预期。
            let _ = serve(stream.unwrap(), tls.clone());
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
async fn auto_generated_certificate_is_reported_even_when_ssl_is_off() {
    let cert = std::fs::read(fixture("legacy-v1.der")).unwrap();
    let key = std::fs::read(fixture("legacy-key.der")).unwrap();
    let port = start_server(cert.into(), PrivatePkcs8KeyDer::from(key).into());

    let error = connect_error(port, None, None).await;

    assert!(
        error.starts_with("服务器证书未通过校验：证书是旧的 X.509 v1 格式"),
        "{error}"
    );
    // 驱动的内部错误代码只写日志，不展示给用户。
    assert!(!error.contains("UnsupportedCertVersion"), "{error}");
    assert!(error.contains("未勾选「使用 SSL / TLS」"), "{error}");
    assert!(error.contains("「加密但不校验证书」"), "{error}");
}

#[tokio::test]
async fn untrusted_issuer_and_wrong_hostname_are_distinguished() {
    let cert = CertificateDer::from_pem_file(fixture("server-cert.pem")).unwrap();
    let key = PrivateKeyDer::from_pem_file(fixture("server-key.pem")).unwrap();
    let port = start_server(cert, key);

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

    assert!(!error.contains("失败"), "应由调用方添加开头: {error}");
    assert!(!error.contains("证书"), "{error}");
}
