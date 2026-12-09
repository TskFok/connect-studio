mod http_client;
mod terminal;

use serde::Serialize;
use tauri::Manager;
use terminal::commands::{
    connection, diagnostic as diagnostic_commands, file_transfer as file_transfer_commands,
    host_key as host_key_commands, settings, sftp as sftp_commands, ssh as ssh_commands,
    transfer_targets,
};
use terminal::db::Database;
use terminal::ssh::host_key_prompt::HostKeyPromptManager;
use terminal::ssh::manager::SessionManager;
use terminal::ssh::prompt::AuthPromptManager;

#[derive(Debug, Serialize)]
pub struct AppInfo {
    pub name: &'static str,
    pub version: &'static str,
}

/// Placeholder command verifying Rust <-> TypeScript IPC wiring.
#[tauri::command]
fn get_app_info() -> AppInfo {
    AppInfo {
        name: "Connect Studio",
        version: env!("CARGO_PKG_VERSION"),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();

    #[cfg(desktop)]
    let builder = builder.plugin(
        tauri_plugin_window_state::Builder::default()
            .with_state_flags(
                tauri_plugin_window_state::StateFlags::SIZE
                    | tauri_plugin_window_state::StateFlags::MAXIMIZED,
            )
            .build(),
    );

    builder
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_sql::Builder::default().build())
        .plugin(tauri_plugin_websocket::init())
        .plugin(tauri_plugin_upload::init())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_opener::init())
        .manage(SessionManager::new())
        .manage(AuthPromptManager::new())
        .manage(HostKeyPromptManager::new())
        .manage(file_transfer_commands::TransferCancellationManager::new())
        .invoke_handler(tauri::generate_handler![
            get_app_info,
            http_client::http_request,
            diagnostic_commands::diagnostic_logs_get,
            diagnostic_commands::diagnostic_logs_clear,
            connection::list_connection_summaries,
            connection::get_connection,
            connection::create_connection,
            connection::update_connection,
            connection::reorder_connections,
            connection::export_connections_file,
            connection::import_connections_file,
            connection::delete_connection,
            connection::list_groups,
            connection::create_group,
            connection::update_group,
            connection::reorder_groups,
            connection::delete_group,
            ssh_commands::ssh_connect,
            ssh_commands::ssh_disconnect,
            ssh_commands::ssh_write,
            ssh_commands::ssh_resize,
            ssh_commands::ssh_output_ready,
            ssh_commands::ssh_ack_output,
            ssh_commands::ssh_auth_respond,
            ssh_commands::ssh_auth_cancel,
            host_key_commands::ssh_host_key_pending,
            host_key_commands::ssh_host_key_respond,
            host_key_commands::ssh_host_key_clear,
            ssh_commands::test_connection,
            sftp_commands::sftp_get_remote_pwd,
            sftp_commands::sftp_list_remote_dir,
            sftp_commands::sftp_upload,
            sftp_commands::sftp_download,
            file_transfer_commands::file_transfer_list_local_dir,
            file_transfer_commands::file_transfer_list_remote_dir,
            file_transfer_commands::file_transfer_upload,
            file_transfer_commands::file_transfer_download,
            file_transfer_commands::file_transfer_cancel,
            file_transfer_commands::file_transfer_list_history,
            transfer_targets::file_transfer_resolve_local_targets,
            settings::get_settings,
            settings::update_settings,
        ])
        .setup(|app| -> Result<(), Box<dyn std::error::Error>> {
            let app_handle = app.handle().clone();
            terminal::db::init_database(&app_handle)?;
            let capture_on = {
                let db = app.try_state::<Database>().ok_or_else(|| {
                    Box::<dyn std::error::Error>::from("database not initialized")
                })?;
                let conn =
                    db.0.lock()
                        .map_err(|e| Box::<dyn std::error::Error>::from(e.to_string()))?;
                settings::read_diagnostic_logging_enabled(&conn)
            };
            terminal::diagnostic::init(&app_handle, 2500, capture_on);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Connect Studio");
}
