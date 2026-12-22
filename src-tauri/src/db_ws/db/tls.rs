//! MySQL / PostgreSQL / SQL Server 共享的 rustls 客户端配置。
//!
//! 各驱动原先分别使用 native-tls(OpenSSL / Security.framework / SChannel) 与 rustls，
//! 同一 SSL 模式在不同引擎、不同平台上的证书校验行为并不一致。这里统一为一份策略：
//!
//! - `required`：系统信任库 + 校验证书链与主机名；
//! - `verify_ca`：仅信任指定 CA，校验证书链，不校验主机名；
//! - `verify_identity`：仅信任指定 CA，校验证书链与主机名；
//! - `required_insecure`：不校验证书链与主机名，仅建议可信内网调试。
//!
//! 可选的 PKCS#12 客户端证书用纯 Rust 解析。所有配置都显式使用 ring provider，
//! 不依赖、也不修改进程级默认 provider。

use crate::db_ws::models::types::ConnectionConfig;
use p12_keystore::{KeyStore, Pkcs12ImportPolicy};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{verify_server_cert_signed_by_trust_anchor, verify_server_name};
use rustls::crypto::{
    verify_tls12_signature, verify_tls13_signature, CryptoProvider, WebPkiSupportedAlgorithms,
};
use rustls::pki_types::{
    pem::PemObject, CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime,
};
use rustls::server::ParsedCertificate;
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use std::fs;
use std::sync::Arc;

#[cfg(test)]
#[path = "tls_tests.rs"]
mod tests;

/// 已启用 TLS 时的证书校验模式；`disabled` 由 [`DbTlsMode::from_config`] 返回 `None` 表示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbTlsMode {
    Required,
    VerifyCa,
    VerifyIdentity,
    RequiredInsecure,
}

impl DbTlsMode {
    /// 解析连接配置中的 `ssl_mode`；未启用 TLS 时返回 `None`。
    pub fn from_config(config: &ConnectionConfig) -> Result<Option<Self>, String> {
        let mode = config
            .ssl_mode
            .as_deref()
            .unwrap_or("disabled")
            .trim()
            .to_lowercase();
        match mode.as_str() {
            "" | "disabled" | "none" | "off" => Ok(None),
            "required" => Ok(Some(Self::Required)),
            "verify_ca" => Ok(Some(Self::VerifyCa)),
            "verify_identity" => Ok(Some(Self::VerifyIdentity)),
            "required_insecure" => Ok(Some(Self::RequiredInsecure)),
            other => Err(format!(
                "未知的 ssl_mode: {}（支持: disabled, required, verify_ca, verify_identity, required_insecure）",
                other
            )),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Required => "REQUIRED",
            Self::VerifyCa => "VERIFY_CA",
            Self::VerifyIdentity => "VERIFY_IDENTITY",
            Self::RequiredInsecure => "REQUIRED_INSECURE",
        }
    }
}

/// 按统一策略构造数据库客户端的 rustls 配置。
pub fn build_client_config(
    mode: DbTlsMode,
    config: &ConnectionConfig,
) -> Result<ClientConfig, String> {
    let roots = match mode {
        DbTlsMode::Required => Some(native_roots()?),
        DbTlsMode::VerifyCa | DbTlsMode::VerifyIdentity => {
            let path = non_empty(config.ssl_ca_path.as_deref())
                .ok_or_else(|| format!("{} 模式需要填写 CA 证书路径（PEM）", mode.label()))?;
            Some(custom_roots(path)?)
        }
        DbTlsMode::RequiredInsecure => None,
    };
    let check_hostname = matches!(mode, DbTlsMode::Required | DbTlsMode::VerifyIdentity);
    let identity = non_empty(config.ssl_pkcs12_path.as_deref())
        .map(|path| load_pkcs12_identity(path, config.ssl_pkcs12_password.as_deref()))
        .transpose()?;
    build_with_roots(roots, check_hostname, identity)
}

/// 不校验证书链与主机名的客户端配置，供用户明确选择忽略证书错误的连接使用。
pub(crate) fn insecure_client_config() -> Result<ClientConfig, String> {
    build_with_roots(None, false, None)
}

/// 数据库 TLS 统一使用的 ring provider。
fn ring_provider() -> Arc<CryptoProvider> {
    // rustls 0.23.48 因缺少后量子算法将该入口标为 deprecated；项目统一选择 ring，
    // 不引入 aws-lc-rs。
    #[allow(deprecated)]
    Arc::new(rustls::crypto::ring::default_provider())
}

type ClientIdentity = (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>);

fn build_with_roots(
    roots: Option<RootCertStore>,
    check_hostname: bool,
    identity: Option<ClientIdentity>,
) -> Result<ClientConfig, String> {
    let provider = ring_provider();
    let verifier = Arc::new(DbServerCertVerifier {
        roots: roots.map(Arc::new),
        check_hostname,
        algorithms: provider.signature_verification_algorithms,
    });
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("构造 TLS 配置失败: {}", e))?
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    match identity {
        Some((chain, key)) => builder
            .with_client_auth_cert(chain, key)
            .map_err(|e| format!("加载客户端证书失败: {}", e)),
        None => Ok(builder.with_no_client_auth()),
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn native_roots() -> Result<RootCertStore, String> {
    let native = rustls_native_certs::load_native_certs();
    for error in &native.errors {
        log::debug!("读取系统根证书失败: {}", error);
    }
    let mut roots = RootCertStore::empty();
    let (_, invalid) = roots.add_parsable_certificates(native.certs);
    if invalid > 0 {
        log::debug!("忽略 {} 个无法解析的系统根证书", invalid);
    }
    if roots.is_empty() {
        return Err("系统信任库中没有可用的根证书".to_string());
    }
    Ok(roots)
}

/// 读取自定义 CA：支持 PEM（可含多张，如云厂商的 CA bundle）或单张 DER。
/// 指定 CA 时只信任这些证书，不追加系统信任库。
fn custom_roots(path: &str) -> Result<RootCertStore, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取 CA 证书失败: {}", e))?;
    let mut certs = CertificateDer::pem_slice_iter(&bytes)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("解析 CA 证书失败: {}", e))?;
    if certs.is_empty() && !bytes.is_empty() && bytes[0] == 0x30 {
        certs.push(CertificateDer::from(bytes));
    }
    if certs.is_empty() {
        return Err("解析 CA 证书失败: 文件中没有证书".to_string());
    }
    let mut roots = RootCertStore::empty();
    for cert in certs {
        roots
            .add(cert)
            .map_err(|e| format!("解析 CA 证书失败: {}", e))?;
    }
    Ok(roots)
}

fn load_pkcs12_identity(path: &str, password: Option<&str>) -> Result<ClientIdentity, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取 PKCS#12 证书失败: {}", e))?;
    parse_pkcs12_identity(&bytes, password.unwrap_or(""))
}

fn parse_pkcs12_identity(bytes: &[u8], password: &str) -> Result<ClientIdentity, String> {
    let store = KeyStore::from_pkcs12(bytes, password, Pkcs12ImportPolicy::Strict)
        .map_err(|e| format!("解析 PKCS#12 证书失败: {}", e))?;
    let (_, chain) = store
        .private_key_chain()
        .ok_or("解析 PKCS#12 证书失败: 未找到私钥及其匹配的证书")?;
    let certs: Vec<CertificateDer<'static>> = chain
        .certs()
        .iter()
        .map(|cert| CertificateDer::from(cert.as_der().to_vec()))
        .collect();
    if certs.is_empty() {
        return Err("解析 PKCS#12 证书失败: 未找到私钥对应的证书".to_string());
    }
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(chain.key().as_der().to_vec()));
    Ok((certs, key))
}

/// 单一的服务端证书校验器：`roots` 为空表示不安全模式。
#[derive(Debug)]
struct DbServerCertVerifier {
    roots: Option<Arc<RootCertStore>>,
    check_hostname: bool,
    algorithms: WebPkiSupportedAlgorithms,
}

impl DbServerCertVerifier {
    /// 不安全模式下，webpki 无法解析的证书（如 X.509 v1）无法检查握手签名。
    /// 该模式本就不认证服务端身份，这里与 OpenSSL 的 `accept_invalid_certs` 行为保持一致；
    /// 可解析的证书仍校验握手签名。
    fn skip_signature_check(&self, cert: &CertificateDer<'_>) -> bool {
        self.roots.is_none() && ParsedCertificate::try_from(cert).is_err()
    }
}

impl ServerCertVerifier for DbServerCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let Some(roots) = &self.roots else {
            return Ok(ServerCertVerified::assertion());
        };
        let cert = ParsedCertificate::try_from(end_entity)?;
        verify_server_cert_signed_by_trust_anchor(
            &cert,
            roots,
            intermediates,
            now,
            self.algorithms.all,
        )?;
        if self.check_hostname {
            verify_server_name(&cert, server_name)?;
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        if self.skip_signature_check(cert) {
            return Ok(HandshakeSignatureValid::assertion());
        }
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        if self.skip_signature_check(cert) {
            return Ok(HandshakeSignatureValid::assertion());
        }
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
