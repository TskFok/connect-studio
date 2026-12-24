//! 通过 SSH 端口转发访问 Elasticsearch。
//!
//! TLS 与 HTTP 都由本机在 direct-tcpip 通道上完成：证书校验与直连一致，跳板机只转发字节，
//! 看不到认证信息，也不需要安装 curl。这里不监听本地端口，因为请求 URL 必须保留原主机名
//! 才能校验证书，而且本机其他进程不应能借用该隧道。

use super::{
    build_authorization_header, build_fingerprint_tls_config,
    http_response_reader::ReadMode,
    read_es_response, resolve_tls_mode,
    ssh_transport::{self, guard, stage_deadline, CancellationToken, Connection, Response},
    ConnectionTlsConfig, ConnectionTlsMode, ExecuteSshHttpRequestPayload,
};
use crate::ssh_transport::{ProxyStream, SshClient, SshError};
use hyper::{client::conn::http1, Request};
use hyper_util::rt::TokioIo;
use reqwest::{Body, Url};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{pem::PemObject, CertificateDer, ServerName, UnixTime},
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use std::{
    error::Error,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};
use tokio::task::JoinSet;

/// 打开通道与 TLS 握手的合计时限，与直连的建连时限一致。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 建连之后发送请求并读完响应的时限。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub(super) enum ForwardError {
    /// SSH 服务器不允许端口转发。此时没有向 Elasticsearch 发送任何数据，可以安全改用其他方式。
    Refused,
    /// 其他失败。请求可能已经送达，调用方不得重发。
    Failed(String),
}

/// 直连客户端默认信任的根证书：Mozilla 根与系统信任库。读取系统信任库较慢，只加载一次。
static DEFAULT_ROOTS: LazyLock<RootCertStore> = LazyLock::new(|| {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let native = rustls_native_certs::load_native_certs();
    for error in &native.errors {
        log::debug!("读取系统根证书失败: {error}");
    }
    roots.add_parsable_certificates(native.certs);
    roots
});

/// 各 TLS 模式的信任范围与直连客户端（`es_http_client_builder_with_ca`）相同。
pub(super) fn build_tls_config(
    tls: Option<&ConnectionTlsConfig>,
    insecure_tls: bool,
) -> Result<ClientConfig, String> {
    let roots = match resolve_tls_mode(tls, insecure_tls) {
        ConnectionTlsMode::CertificateFingerprint => {
            return build_fingerprint_tls_config(
                tls.and_then(|tls| tls.fingerprint.as_deref()).unwrap_or(""),
            );
        }
        ConnectionTlsMode::Insecure => None,
        ConnectionTlsMode::Default => Some(DEFAULT_ROOTS.clone()),
        ConnectionTlsMode::CaCertificate => {
            let path = tls
                .and_then(|tls| tls.ca_path.as_deref())
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .ok_or("CA 证书模式需要提供证书路径。")?;
            let mut roots = DEFAULT_ROOTS.clone();
            for certificate in read_ca_certificates(path)? {
                roots
                    .add(certificate)
                    .map_err(|error| format!("无法加载 CA 证书 {path}：{error}"))?;
            }
            Some(roots)
        }
    };
    // Cargo.toml 显式启用 rustls 的 ring provider，局部指定以避免依赖全局 provider。
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let schemes = provider
        .signature_verification_algorithms
        .supported_schemes();
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| format!("无法创建 TLS 配置：{error}"))?;
    Ok(match roots {
        Some(roots) => builder.with_root_certificates(roots),
        None => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(InsecureVerifier { schemes })),
    }
    .with_no_client_auth())
}

/// 支持 PEM（可含多张证书）或单张 DER。
fn read_ca_certificates(path: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("无法读取 CA 证书 {path}：{error}"))?;
    let certificates = CertificateDer::pem_slice_iter(&bytes)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("无法加载 CA 证书 {path}：{error}"))?;
    Ok(if certificates.is_empty() {
        vec![CertificateDer::from(bytes)]
    } else {
        certificates
    })
}

/// 用户选择“跳过校验”时使用，不认证服务端身份。
#[derive(Debug)]
struct InsecureVerifier {
    schemes: Vec<SignatureScheme>,
}

impl ServerCertVerifier for InsecureVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes.clone()
    }
}

pub(super) fn build_request(
    url: &Url,
    payload: &ExecuteSshHttpRequestPayload,
) -> Result<Request<Body>, String> {
    let mut target = url.path().to_string();
    if let Some(query) = url.query() {
        target.push('?');
        target.push_str(query);
    }
    let mut host = url.host_str().unwrap_or_default().to_string();
    if let Some(port) = url.port() {
        host.push_str(&format!(":{port}"));
    }
    let mut request = Request::builder()
        .method(payload.method.as_str())
        .uri(target)
        .header("Host", host)
        .header("Accept", "application/json, text/plain, */*")
        .header("Connection", "close")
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
        request = request.header(
            "Content-Type",
            payload
                .content_type
                .as_deref()
                .unwrap_or("application/json"),
        );
    }
    request
        .body(Body::from(payload.body_text.clone()))
        .map_err(|error| format!("HTTP 请求无效：{error}"))
}

/// 每个请求使用一条新通道，只发送一次；`tls` 为空表示明文 HTTP。
pub(super) fn execute(
    session: &Connection,
    host: &str,
    port: u16,
    tls: Option<ClientConfig>,
    request: Request<Body>,
    mode: ReadMode,
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<Response, ForwardError> {
    let client = session.client().map_err(ForwardError::Failed)?.clone();
    ssh_transport::SSH_RUNTIME.block_on(async {
        let connect = tokio::time::timeout(CONNECT_TIMEOUT, connect(&client, host, port, tls));
        let stream = guard(cancel, deadline, connect)
            .await
            .map_err(ForwardError::Failed)?
            .map_err(|_| {
                ForwardError::Failed(format!("通过 SSH 端口转发连接 {host}:{port} 超时。"))
            })??;
        let request_deadline = stage_deadline(Instant::now(), deadline, REQUEST_TIMEOUT);
        guard(cancel, request_deadline, exchange(stream, request, mode))
            .await
            .and_then(|result| result)
            .map_err(ForwardError::Failed)
    })
}

async fn connect(
    client: &SshClient,
    host: &str,
    port: u16,
    tls: Option<ClientConfig>,
) -> Result<Box<dyn ProxyStream>, ForwardError> {
    // URL 中的 IPv6 地址带方括号，SSH 通道与证书校验都使用不带方括号的地址。
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let channel = client
        .open_direct_tcpip(host, port)
        .await
        .map_err(|error| match error {
            SshError::ForwardingRefused => ForwardError::Refused,
            error => ForwardError::Failed(format!("无法从 SSH 主机连接 {host}:{port}：{error}")),
        })?;
    let Some(tls) = tls else {
        return Ok(Box::new(channel));
    };
    let name = ServerName::try_from(host.to_string())
        .map_err(|error| ForwardError::Failed(format!("无法校验主机名 {host}：{error}")))?;
    let stream = tokio_rustls::TlsConnector::from(Arc::new(tls))
        .connect(name, channel)
        .await
        .map_err(|error| ForwardError::Failed(describe_tls_error(&error)))?;
    Ok(Box::new(stream))
}

fn describe_tls_error(error: &std::io::Error) -> String {
    let untrusted = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        .is_some_and(|inner| matches!(inner, rustls::Error::InvalidCertificate(_)));
    let hint = if untrusted {
        "。证书由本机校验，不使用 SSH 主机的信任库；若使用私有 CA，请在 TLS 校验策略中配置 CA 证书或证书指纹。"
    } else {
        ""
    };
    format!("Elasticsearch TLS 握手失败：{error}{hint}")
}

async fn exchange(
    stream: Box<dyn ProxyStream>,
    request: Request<Body>,
    mode: ReadMode,
) -> Result<Response, String> {
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|error| describe_http_error(&error))?;
    // 取消或超时会释放 JoinSet，连接任务随之中止并关闭通道。
    let mut driver = JoinSet::new();
    driver.spawn(async move {
        if let Err(error) = connection.await {
            log::debug!("SSH 转发的 Elasticsearch 连接结束: {error}");
        }
    });
    let response = sender
        .send_request(request)
        .await
        .map_err(|error| describe_http_error(&error))?;
    let (status, result) = read_es_response(response.map(Body::wrap).into(), mode).await?;
    Ok(Response {
        status: status.as_u16(),
        body: result.body_text,
        total_bytes: result.total_bytes,
        truncated: result.truncated,
        stderr: String::new(),
    })
}

fn describe_http_error(error: &hyper::Error) -> String {
    match error.source() {
        Some(source) => format!("通过 SSH 端口转发请求 Elasticsearch 失败：{error}：{source}"),
        None => format!("通过 SSH 端口转发请求 Elasticsearch 失败：{error}"),
    }
}

#[cfg(test)]
#[path = "ssh_forward_tests.rs"]
mod tests;
