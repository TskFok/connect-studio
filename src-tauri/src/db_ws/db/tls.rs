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
//! 可选的 PKCS#12 客户端证书用纯 Rust 解析。信任根加载与证书校验由 [`crate::shared::tls`] 实现。

use crate::db_ws::models::types::ConnectionConfig;
use crate::shared::tls::{build_with_roots, custom_roots, load_pkcs12_identity, native_roots};
use rustls::ClientConfig;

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

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}
