use super::host_key_prompt::cancellation::HostKeyCancellation;
use crate::ssh_transport::known_hosts::{
    classify_server_key, save_confirmed_key, verify_trusted_key, HostKeyStatus,
};
use std::path::Path;

/// 严格接口供无应用 UI 的调用方使用，从不自动信任或写入新记录。
pub(crate) fn verify_server_key(
    host: &str,
    port: u16,
    key: &russh::keys::PublicKey,
    path: &Path,
) -> Result<bool, russh::Error> {
    verify_trusted_key(host, port, key, path).map_err(|message| host_key_error(&message))
}

/// 只允许完全未知的主机申请确认；握手中的同一公钥被保留直至确认后保存。
pub(crate) async fn verify_or_confirm_server_key(
    app: &tauri::AppHandle,
    host: &str,
    port: u16,
    key: &russh::keys::PublicKey,
    cancellation: &HostKeyCancellation,
) -> Result<bool, russh::Error> {
    let path = super::known_hosts::app_known_hosts_path(app)
        .map_err(|message| host_key_error(&message))?;
    super::known_hosts::ensure_known_hosts_file(&path)
        .map_err(|message| host_key_error(&message))?;
    if classify_server_key(host, port, key, &path, true)
        .map_err(|message| host_key_error(&message))?
        == HostKeyStatus::Trusted
    {
        return Ok(true);
    }
    let algorithm = key.algorithm().to_string();
    let fingerprint = key.fingerprint(russh::keys::HashAlg::Sha256).to_string();
    cancellation
        .run(super::host_key_prompt::confirm_host_key(
            app,
            host,
            port,
            &algorithm,
            &fingerprint,
        ))
        .await
        .map_err(|message| host_key_error(&message))?;
    let _cache_guard = super::known_hosts::KNOWN_HOSTS_LOCK.lock().await;
    cancellation
        .with_active(|| save_confirmed_key(host, port, key, &path))
        .map_err(|message| host_key_error(&message))?
        .map_err(|message| host_key_error(&message))
}

fn host_key_error(message: &str) -> russh::Error {
    std::io::Error::new(std::io::ErrorKind::PermissionDenied, message).into()
}
