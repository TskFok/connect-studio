use super::host_key_prompt::cancellation::HostKeyCancellation;
use crate::shared::ssh_transport::known_hosts::{
    classify_server_key, ensure_known_hosts_file, save_confirmed_key, HostKeyStatus,
    KnownHostsError,
};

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
    let status = {
        let (host, key, path) = (host.to_owned(), key.clone(), path.clone());
        run_blocking(move || {
            ensure_known_hosts_file(&path)?;
            classify_server_key(&host, port, &key, &path)
        })
        .await?
    };
    if status == HostKeyStatus::Trusted {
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
    let (host, key, cancellation) = (host.to_owned(), key.clone(), cancellation.clone());
    run_blocking(move || {
        cancellation
            .with_active(|| save_confirmed_key(&host, port, &key, &path))
            .map_err(KnownHostsError::Storage)?
    })
    .await?;
    Ok(true)
}

async fn run_blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, KnownHostsError> + Send + 'static,
) -> Result<T, russh::Error> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| host_key_error(&format!("校验 SSH 主机密钥失败：{error}")))?
        .map_err(|error| host_key_error(&error.to_string()))
}

fn host_key_error(message: &str) -> russh::Error {
    std::io::Error::new(std::io::ErrorKind::PermissionDenied, message).into()
}
