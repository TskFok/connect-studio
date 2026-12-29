use crate::terminal::ssh::host_key_prompt::{HostKeyPromptManager, HostKeyPromptPayload};
use tauri::State;

#[tauri::command]
pub async fn ssh_host_key_clear(
    app: tauri::AppHandle,
    host: String,
    port: u16,
) -> Result<usize, String> {
    let path = crate::terminal::ssh::known_hosts::app_known_hosts_path(&app)?;
    tokio::task::spawn_blocking(move || {
        crate::shared::ssh_transport::known_hosts::clear_host_keys(&path, &host, port)
    })
    .await
    .map_err(|error| format!("清除 SSH 主机密钥缓存失败：{error}"))?
    .map_err(String::from)
}

#[tauri::command]
pub fn ssh_host_key_pending(manager: State<'_, HostKeyPromptManager>) -> Vec<HostKeyPromptPayload> {
    manager.pending()
}

#[tauri::command]
pub fn ssh_host_key_respond(
    manager: State<'_, HostKeyPromptManager>,
    request_id: String,
    accept: bool,
) -> Result<(), String> {
    manager.respond(&request_id, accept)
}
