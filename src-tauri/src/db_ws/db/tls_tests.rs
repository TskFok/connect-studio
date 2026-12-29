//! 共享数据库 TLS 策略的回归测试：在内存中执行真实 rustls 握手，不监听端口、不连接数据库。
use super::*;
use crate::shared::tls::{parse_pkcs12_identity, ring_provider};
use rustls::pki_types::{
    pem::PemObject, CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName,
};
use rustls::server::{ParsedCertificate, ResolvesServerCert, WebPkiClientVerifier};
use rustls::sign::CertifiedKey;
use rustls::{ServerConfig, SupportedProtocolVersion};
use std::fs;
use std::io::{Cursor, Write as _};
use std::sync::Arc;

const HOST: &str = "db-connect.test";
const PKCS12_PASSWORD: &str = "fixture-pass";
const VERSIONS: [&SupportedProtocolVersion; 2] = [&rustls::version::TLS12, &rustls::version::TLS13];

fn fixture(name: &str) -> String {
    format!(
        "{}/src/db_ws/db/fixtures/tls/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn connection(mode: &str, ca: Option<String>) -> ConnectionConfig {
    let mut config: ConnectionConfig = serde_json::from_value(serde_json::json!({
        "name": "tls", "host": "127.0.0.1", "port": 5432, "username": "u",
        "password": null, "database": null, "ssh": null,
    }))
    .unwrap();
    config.ssl_mode = Some(mode.to_string());
    config.ssl_ca_path = ca;
    config
}

fn client_config(mode: &str, ca: Option<&str>) -> ClientConfig {
    let config = connection(mode, ca.map(fixture));
    let mode = DbTlsMode::from_config(&config).unwrap().unwrap();
    build_client_config(mode, &config).unwrap()
}

fn server_identity() -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
    let cert = CertificateDer::from_pem_file(fixture("server-cert.pem")).unwrap();
    let key = PrivateKeyDer::from_pem_file(fixture("server-key.pem")).unwrap();
    (vec![cert], key)
}

fn legacy_identity() -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
    let cert = CertificateDer::from(fs::read(fixture("legacy-v1.der")).unwrap());
    let key = PrivatePkcs8KeyDer::from(fs::read(fixture("legacy-key.der")).unwrap());
    (vec![cert], key.into())
}

#[derive(Debug)]
struct FixedCert(Arc<CertifiedKey>);
impl ResolvesServerCert for FixedCert {
    fn resolve(&self, _: rustls::server::ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

/// `identity` 的证书与私钥不要求匹配，用于模拟握手签名无效的服务端。
fn server_config(
    version: &'static SupportedProtocolVersion,
    (chain, key): (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>),
    require_client_ca: Option<&str>,
) -> ServerConfig {
    let provider = ring_provider();
    let signing_key = provider.key_provider.load_private_key(key).unwrap();
    let builder = ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[version])
        .unwrap();
    let builder = match require_client_ca {
        Some(ca) => {
            let roots = custom_roots(&fixture(ca)).unwrap();
            builder.with_client_cert_verifier(
                WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
                    .build()
                    .unwrap(),
            )
        }
        None => builder.with_no_client_auth(),
    };
    builder.with_cert_resolver(Arc::new(FixedCert(Arc::new(CertifiedKey::new(
        chain,
        signing_key,
    )))))
}

/// 执行握手并让客户端发送一段应用数据，返回任一端的首个错误。
fn handshake(client: ClientConfig, server: ServerConfig, host: &str) -> Result<(), rustls::Error> {
    let mut client = rustls::ClientConnection::new(
        Arc::new(client),
        ServerName::try_from(host.to_string()).unwrap(),
    )?;
    let mut server = rustls::ServerConnection::new(Arc::new(server))?;
    client.writer().write_all(b"SELECT 1").unwrap();
    for _ in 0..16 {
        let mut to_server = Vec::new();
        client.write_tls(&mut to_server).unwrap();
        server.read_tls(&mut Cursor::new(to_server)).unwrap();
        server.process_new_packets()?;
        let mut to_client = Vec::new();
        server.write_tls(&mut to_client).unwrap();
        client.read_tls(&mut Cursor::new(to_client)).unwrap();
        client.process_new_packets()?;
        let mut received = [0u8; 16];
        if let Ok(size) = std::io::Read::read(&mut server.reader(), &mut received) {
            if size > 0 {
                assert_eq!(&received[..size], b"SELECT 1");
                return Ok(());
            }
        }
    }
    panic!("TLS 夹具握手未完成");
}

fn certificate_error(result: Result<(), rustls::Error>) -> rustls::CertificateError {
    match result {
        Err(rustls::Error::InvalidCertificate(error)) => error,
        other => panic!("期望证书错误，实际: {other:?}"),
    }
}

fn is_name_error(error: &rustls::CertificateError) -> bool {
    matches!(
        error,
        rustls::CertificateError::NotValidForName
            | rustls::CertificateError::NotValidForNameContext { .. }
    )
}

#[test]
fn mode_parsing_matches_existing_ssl_mode_contract() {
    for disabled in ["", "disabled", "NONE", " off "] {
        let config = connection(disabled, None);
        assert_eq!(DbTlsMode::from_config(&config).unwrap(), None);
    }
    let mut config = connection("x", None);
    config.ssl_mode = None;
    assert_eq!(DbTlsMode::from_config(&config).unwrap(), None);
    for (raw, mode) in [
        ("required", DbTlsMode::Required),
        ("VERIFY_CA", DbTlsMode::VerifyCa),
        ("verify_identity", DbTlsMode::VerifyIdentity),
        ("required_insecure", DbTlsMode::RequiredInsecure),
    ] {
        let config = connection(raw, None);
        assert_eq!(DbTlsMode::from_config(&config).unwrap(), Some(mode));
    }
    let error = DbTlsMode::from_config(&connection("prefer", None)).unwrap_err();
    assert!(error.contains("未知的 ssl_mode: prefer"), "{error}");
}

#[test]
fn verify_identity_checks_chain_and_hostname() {
    for version in VERSIONS {
        handshake(
            client_config("verify_identity", Some("ca.pem")),
            server_config(version, server_identity(), None),
            HOST,
        )
        .unwrap();

        let error = certificate_error(handshake(
            client_config("verify_identity", Some("ca.pem")),
            server_config(version, server_identity(), None),
            "other.test",
        ));
        assert!(is_name_error(&error), "{error:?}");

        let error = certificate_error(handshake(
            client_config("verify_identity", Some("other-ca.pem")),
            server_config(version, server_identity(), None),
            HOST,
        ));
        assert_eq!(error, rustls::CertificateError::UnknownIssuer);
    }
}

#[test]
fn verify_ca_checks_chain_but_not_hostname() {
    for version in VERSIONS {
        handshake(
            client_config("verify_ca", Some("ca.pem")),
            server_config(version, server_identity(), None),
            "other.test",
        )
        .unwrap();

        let error = certificate_error(handshake(
            client_config("verify_ca", Some("other-ca.pem")),
            server_config(version, server_identity(), None),
            HOST,
        ));
        assert_eq!(error, rustls::CertificateError::UnknownIssuer);
    }
}

#[test]
fn verifying_modes_reject_invalid_handshake_signature() {
    // 证书来自受信 CA，但服务端不持有对应私钥。
    let (chain, _) = server_identity();
    let (_, wrong_key) = legacy_identity();
    for version in VERSIONS {
        for mode in ["verify_ca", "verify_identity", "required_insecure"] {
            let result = handshake(
                client_config(mode, Some("ca.pem")),
                server_config(version, (chain.clone(), wrong_key.clone_key()), None),
                HOST,
            );
            assert!(result.is_err(), "{mode} {version:?}");
        }
    }
}

#[test]
fn required_semantics_use_given_roots_and_hostname() {
    // `required` 的信任根来自系统信任库；这里用测试 CA 替代系统根验证其余语义。
    let roots = custom_roots(&fixture("ca.pem")).unwrap();
    let config = || build_with_roots(Some(roots.clone()), true, None).unwrap();
    handshake(
        config(),
        server_config(&rustls::version::TLS13, server_identity(), None),
        HOST,
    )
    .unwrap();
    let error = certificate_error(handshake(
        config(),
        server_config(&rustls::version::TLS13, server_identity(), None),
        "other.test",
    ));
    assert!(is_name_error(&error), "{error:?}");
}

#[test]
fn required_does_not_trust_private_ca() {
    let config = connection("required", None);
    match build_client_config(DbTlsMode::Required, &config) {
        Ok(client) => {
            let error = certificate_error(handshake(
                client,
                server_config(&rustls::version::TLS13, server_identity(), None),
                HOST,
            ));
            assert_eq!(error, rustls::CertificateError::UnknownIssuer);
        }
        // 无系统根的构建环境应明确失败，而不是退化为不校验。
        Err(error) => assert!(error.contains("系统信任库"), "{error}"),
    }
}

#[test]
fn required_insecure_accepts_untrusted_and_legacy_certificates() {
    let (legacy_chain, _) = legacy_identity();
    assert!(ParsedCertificate::try_from(&legacy_chain[0]).is_err());
    for version in VERSIONS {
        handshake(
            client_config("required_insecure", None),
            server_config(version, server_identity(), None),
            "other.test",
        )
        .unwrap();
        // MySQL 5.7 等自动生成的 X.509 v1 证书无法被 webpki 解析。
        handshake(
            client_config("required_insecure", None),
            server_config(version, legacy_identity(), None),
            "legacy-db",
        )
        .unwrap();
    }
}

#[test]
fn verifying_modes_reject_legacy_v1_certificate() {
    let error = handshake(
        client_config("verify_ca", Some("ca.pem")),
        server_config(&rustls::version::TLS12, legacy_identity(), None),
        HOST,
    );
    assert!(error.is_err());
}

#[test]
fn custom_ca_requires_path_and_valid_certificates() {
    for mode in [DbTlsMode::VerifyCa, DbTlsMode::VerifyIdentity] {
        let error = build_client_config(mode, &connection("verify_ca", None)).unwrap_err();
        assert!(error.contains("需要填写 CA 证书路径"), "{error}");
        let config = connection("verify_ca", Some("  ".into()));
        assert!(build_client_config(mode, &config).is_err());
    }

    let missing = connection("verify_ca", Some(fixture("missing.pem")));
    let error = build_client_config(DbTlsMode::VerifyCa, &missing).unwrap_err();
    assert!(error.contains("读取 CA 证书失败"), "{error}");

    let dir = tempfile::tempdir().unwrap();
    let malformed = dir.path().join("bad.pem");
    fs::write(&malformed, "not a certificate").unwrap();
    let config = connection("verify_ca", Some(malformed.display().to_string()));
    let error = build_client_config(DbTlsMode::VerifyCa, &config).unwrap_err();
    assert!(error.contains("解析 CA 证书失败"), "{error}");
}

#[test]
fn custom_ca_accepts_pem_bundle_and_der() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("bundle.pem");
    let mut text = fs::read_to_string(fixture("other-ca.pem")).unwrap();
    text.push_str(&fs::read_to_string(fixture("ca.pem")).unwrap());
    fs::write(&bundle, text).unwrap();
    let der = dir.path().join("ca.der");
    fs::write(
        &der,
        CertificateDer::from_pem_file(fixture("ca.pem")).unwrap(),
    )
    .unwrap();

    for path in [bundle, der] {
        let config = connection("verify_identity", Some(path.display().to_string()));
        handshake(
            build_client_config(DbTlsMode::VerifyIdentity, &config).unwrap(),
            server_config(&rustls::version::TLS13, server_identity(), None),
            HOST,
        )
        .unwrap();
    }
}

#[test]
fn pkcs12_identity_supports_modern_and_legacy_encryption() {
    for name in ["client-pbes2.p12", "client-3des.p12"] {
        let bytes = fs::read(fixture(name)).unwrap();
        let (chain, _) = parse_pkcs12_identity(&bytes, PKCS12_PASSWORD).unwrap();
        assert_eq!(chain.len(), 1, "{name}");
        let error = parse_pkcs12_identity(&bytes, "wrong").unwrap_err();
        assert!(error.contains("解析 PKCS#12 证书失败"), "{error}");
    }
}

#[test]
fn pkcs12_identity_completes_mutual_tls() {
    for version in VERSIONS {
        for name in ["client-pbes2.p12", "client-3des.p12"] {
            let mut config = connection("verify_identity", Some(fixture("ca.pem")));
            config.ssl_pkcs12_path = Some(fixture(name));
            config.ssl_pkcs12_password = Some(PKCS12_PASSWORD.into());
            handshake(
                build_client_config(DbTlsMode::VerifyIdentity, &config).unwrap(),
                server_config(version, server_identity(), Some("ca.pem")),
                HOST,
            )
            .unwrap();
        }

        let result = handshake(
            client_config("verify_identity", Some("ca.pem")),
            server_config(version, server_identity(), Some("ca.pem")),
            HOST,
        );
        assert!(result.is_err(), "缺少客户端证书时服务端应拒绝");
    }
}

#[test]
fn pkcs12_path_errors_are_reported() {
    let mut config = connection("required_insecure", None);
    config.ssl_pkcs12_path = Some(fixture("missing.p12"));
    let error = build_client_config(DbTlsMode::RequiredInsecure, &config).unwrap_err();
    assert!(error.contains("读取 PKCS#12 证书失败"), "{error}");
}
