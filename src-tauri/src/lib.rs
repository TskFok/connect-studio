mod api_ws;
mod backup;
pub mod db_ws;
mod es;
#[cfg(target_os = "macos")]
mod local_network;
#[cfg(target_os = "macos")]
mod macos_menu;
#[cfg(test)]
mod module_dependencies;
pub mod redis_ws;
pub(crate) mod shared;
mod startup;
mod terminal;

use serde::Serialize;
use tauri::Manager;
use terminal::commands::{
    connection, diagnostic as diagnostic_commands, file_transfer as file_transfer_commands,
    host_key as host_key_commands, settings, sftp as sftp_commands, ssh as ssh_commands,
    transfer_targets, wallpaper,
};
use terminal::ssh::host_key_prompt::HostKeyPromptManager;
use terminal::ssh::manager::SessionManager;
use terminal::ssh::prompt::AuthPromptManager;

#[derive(Debug, Serialize, specta::Type)]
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

/// 前端落盘完成后请求真正关闭窗口，返回窗口是否已关闭。
///
/// Tauri 会把关闭事件同时交给前端，前端无从得知 Rust 端是否已拦截，
/// 因此不能自行销毁窗口，须由此处重新判定数据任务后再决定。
/// 必须是异步命令：避免在 WebView 自身的 IPC 回调中同步销毁它。
#[tauri::command]
async fn finish_window_close(window: tauri::WebviewWindow) -> Result<bool, String> {
    if !db_ws::confirm_data_task_exit(window.app_handle()) {
        return Ok(false);
    }
    window
        .destroy()
        .map_err(|error| format!("关闭窗口失败: {error}"))?;
    Ok(true)
}

/// 前端可调用的全部 IPC 命令。
///
/// 命令元数据同时用于运行时分发和生成 `src/ipc/bindings.ts`，
/// 新增命令只需在此登记，再运行 `npm run bindings` 更新前端绑定。
pub(crate) fn ipc_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new()
        // 现有前端一直以 number 处理 64 位整数（时间戳、计数、字节数等），保持该约定。
        .dangerously_cast_bigints_to_number()
        // 用 `emit` 推送的事件不经过命令，需单独登记，前端才能从绑定取得类型。
        .typ::<redis_ws::domain::PubSubMessageEvent>()
        .typ::<redis_ws::domain::PubSubStatusEvent>()
        .typ::<redis_ws::domain::ProfilerEvent>()
        .typ::<redis_ws::domain::ProfilerStatusEvent>()
        .typ::<db_ws::models::types::DatabaseSyncProgress>()
        // 前端按这些文案区分错误，由绑定提供，避免两端各写一份。
        .constant(
            "SQL_IMPORT_CANCELLED",
            db_ws::db::sql_import::IMPORT_CANCELLED,
        )
        .constant(
            "SQL_EXPORT_CANCELLED",
            db_ws::db::sql_export::EXPORT_CANCELLED,
        )
        .constant(
            "TERMINAL_SESSION_UNAVAILABLE",
            terminal::ssh::manager::SESSION_UNAVAILABLE,
        )
        .commands(tauri_specta::collect_commands![
            get_app_info,
            finish_window_close,
            startup::get_startup_failures,
            shared::logging::open_log_directory,
            shared::clipboard::write_clipboard_text,
            api_ws::store::api_init,
            api_ws::store::api_add_history,
            api_ws::store::api_update_history,
            api_ws::store::api_get_history,
            api_ws::store::api_get_history_item,
            api_ws::store::api_delete_history,
            api_ws::store::api_add_favorite,
            api_ws::store::api_update_favorite,
            api_ws::store::api_get_favorites,
            api_ws::store::api_get_favorite,
            api_ws::store::api_delete_favorite,
            api_ws::store::api_list_projects,
            api_ws::store::api_get_project,
            api_ws::store::api_add_project,
            api_ws::store::api_update_project,
            api_ws::store::api_delete_project,
            api_ws::store::api_list_modules,
            api_ws::store::api_get_module,
            api_ws::store::api_add_module,
            api_ws::store::api_update_module,
            api_ws::store::api_delete_module,
            api_ws::store::api_list_endpoints,
            api_ws::store::api_count_endpoints,
            api_ws::store::api_get_endpoint,
            api_ws::store::api_add_endpoint,
            api_ws::store::api_update_endpoint,
            api_ws::store::api_delete_endpoint,
            api_ws::store::api_copy_endpoint,
            api_ws::store::api_move_endpoint,
            api_ws::store::api_reorder,
            api_ws::store::api_search_project_tree,
            api_ws::store::api_import_project,
            api_ws::files::api_save_file,
            api_ws::files::api_open_text_file,
            api_ws::files::api_pick_request_files,
            api_ws::files::api_read_request_file,
            shared::local_paths::local_pick_save_path,
            shared::local_paths::local_pick_open_file,
            shared::local_paths::local_pick_directory,
            backup::export_global_backup,
            backup::prepare_global_backup,
            backup::apply_global_backup,
            backup::discard_global_backup,
            api_ws::http_client::http_request,
            api_ws::http_client::cancel_http_request,
            api_ws::http_client::sse_request,
            api_ws::ws_client::ws_connect,
            api_ws::ws_client::ws_send,
            api_ws::ws_client::ws_disconnect,
            diagnostic_commands::diagnostic_logs_get,
            diagnostic_commands::diagnostic_logs_clear,
            connection::list_connection_summaries,
            connection::get_connection,
            connection::create_connection,
            connection::update_connection,
            connection::reorder_connections,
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
            file_transfer_commands::file_transfer_authorize_local,
            file_transfer_commands::file_transfer_cancel,
            file_transfer_commands::file_transfer_list_history,
            transfer_targets::file_transfer_resolve_local_targets,
            settings::get_settings,
            settings::update_settings,
            wallpaper::pick_terminal_wallpaper,
            es::connections::load_es_connections,
            es::connections::save_es_connection,
            es::connections::delete_es_connection,
            es::connections::mark_es_connection_used,
            es::connections::save_es_ssh_profile,
            es::connections::test_es_ssh_profile,
            es::connections::delete_es_ssh_profile,
            es::connections::get_ai_api_key_status,
            es::requests::send_es_request,
            es::requests::probe_es_connection,
            es::save_ai_api_key,
            es::delete_ai_api_key,
            es::execute_ai_http_request,
            es::execute_ai_http_request_stream,
            es::cancel_ai_http_request,
            es::ack_ai_stream_chunk,
            es::cancel_ssh_http_request,
            es::terminal_ssh::validate_terminal_ssh_tunnel,
            es::terminal_ssh::trust_terminal_ssh_host_key,
            redis_ws::commands::analysis_tasks::start_analysis_task,
            redis_ws::commands::analysis_tasks::list_analysis_tasks,
            redis_ws::commands::analysis_tasks::get_analysis_task,
            redis_ws::commands::analysis_tasks::cancel_analysis_task,
            redis_ws::commands::string_value::get_string_value,
            redis_ws::commands::string_value::set_string_value,
            redis_ws::commands::string_value::decode_string_value,
            redis_ws::commands::string_value::encode_string_value,
            redis_ws::commands::stream_advanced::update_stream_group_id,
            redis_ws::commands::stream_advanced::get_stream_pending_page,
            redis_ws::commands::stream_advanced::claim_stream_pending_advanced,
            redis_ws::commands::local_products::list_connection_tags,
            redis_ws::commands::local_products::save_connection_tags,
            redis_ws::commands::local_products::export_query_package,
            redis_ws::commands::local_products::import_query_package,
            redis_ws::commands::bulk_tasks::start_bulk_delete,
            redis_ws::commands::bulk_tasks::list_bulk_tasks,
            redis_ws::commands::bulk_tasks::cancel_bulk_task,
            redis_ws::commands::stream_entries::get_stream_entries,
            redis_ws::commands::stream_entries::add_stream_entry,
            redis_ws::commands::stream_entries::delete_stream_entries,
            redis_ws::commands::collection::get_collection_page,
            redis_ws::commands::collection::get_list_entry,
            redis_ws::commands::collection::mutate_collection,
            redis_ws::commands::search_aggregate::aggregate_search,
            redis_ws::commands::browser::get_browser_key,
            redis_ws::commands::browser::rename_browser_key,
            redis_ws::commands::analysis_history::list_analysis_history,
            redis_ws::commands::analysis_history::save_analysis_history,
            redis_ws::commands::analysis_history::get_analysis_history,
            redis_ws::commands::analysis_history::delete_analysis_history,
            redis_ws::commands::cli::open_cli_session,
            redis_ws::commands::cli::execute_cli_command,
            redis_ws::commands::cli::close_cli_session,
            redis_ws::commands::array::create_array,
            redis_ws::commands::array::get_array_summary,
            redis_ws::commands::array::get_array_range,
            redis_ws::commands::array::scan_array,
            redis_ws::commands::array::get_array_elements,
            redis_ws::commands::array::set_array_element,
            redis_ws::commands::array::append_array_elements,
            redis_ws::commands::array::delete_array_elements,
            redis_ws::commands::array::delete_array_range,
            redis_ws::commands::array::search_array,
            redis_ws::commands::array::aggregate_array,
            redis_ws::commands::vector_set::create_vector_set,
            redis_ws::commands::vector_set::add_vector_set_elements,
            redis_ws::commands::vector_set::get_vector_set_summary,
            redis_ws::commands::vector_set::list_vector_set_elements,
            redis_ws::commands::vector_set::get_vector_set_element,
            redis_ws::commands::vector_set::set_vector_set_attributes,
            redis_ws::commands::vector_set::delete_vector_set_attributes,
            redis_ws::commands::vector_set::delete_vector_set_elements,
            redis_ws::commands::vector_set::search_vector_set,
            redis_ws::commands::vector_set::download_vector_embedding,
            redis_ws::commands::connections::list_connections,
            redis_ws::commands::connections::save_connection,
            redis_ws::commands::connections::redis_delete_connection,
            redis_ws::commands::connections::redis_test_connection,
            redis_ws::commands::connections::get_ssh_host_key_challenge,
            redis_ws::commands::connections::trust_ssh_host_key,
            redis_ws::commands::connections::discard_ssh_host_key,
            redis_ws::commands::connections::clear_ssh_known_hosts,
            redis_ws::commands::connections::open_connection,
            redis_ws::commands::connections::close_connection,
            redis_ws::commands::connections::close_connection_if_current,
            redis_ws::commands::browser::scan_keys,
            redis_ws::commands::browser::scan_all_keys,
            redis_ws::commands::browser::get_key,
            redis_ws::commands::browser::set_key,
            redis_ws::commands::browser::create_key,
            redis_ws::commands::browser::rename_key,
            redis_ws::commands::browser::delete_key,
            redis_ws::commands::browser::delete_keys,
            redis_ws::commands::browser::set_key_ttl,
            redis_ws::commands::browser::get_key_info,
            redis_ws::commands::browser::get_stream_consumer_groups,
            redis_ws::commands::browser::create_stream_consumer_group,
            redis_ws::commands::browser::delete_stream_consumer_group,
            redis_ws::commands::browser::claim_stream_pending_entries,
            redis_ws::commands::browser::get_stream_consumers,
            redis_ws::commands::browser::get_stream_pending_entries,
            redis_ws::commands::browser::acknowledge_stream_pending_entries,
            redis_ws::commands::browser::delete_stream_consumer,
            redis_ws::commands::browser::export_keys,
            redis_ws::commands::browser::import_keys,
            redis_ws::commands::database::get_instance_overview,
            redis_ws::commands::database::get_instance_details,
            redis_ws::commands::database::get_database_overview,
            redis_ws::commands::database::analyze_database,
            redis_ws::commands::database::select_database,
            redis_ws::commands::topology::get_cluster_topology,
            redis_ws::commands::topology::refresh_cluster_topology,
            redis_ws::commands::json::get_module_capabilities,
            redis_ws::commands::json::get_json_path,
            redis_ws::commands::json::set_json_path,
            redis_ws::commands::json::append_json_array,
            redis_ws::commands::json::delete_json_path,
            redis_ws::commands::search::list_search_indexes,
            redis_ws::commands::search::create_search_index,
            redis_ws::commands::search::get_search_index,
            redis_ws::commands::search::delete_search_index,
            redis_ws::commands::search::search_keys,
            redis_ws::commands::search::search_vector_index,
            redis_ws::commands::search::get_key_search_indexes,
            redis_ws::commands::observability::get_slow_logs,
            redis_ws::commands::observability::clear_slow_logs,
            redis_ws::commands::observability::get_slow_log_config,
            redis_ws::commands::observability::update_slow_log_config,
            redis_ws::commands::observability::start_pub_sub,
            redis_ws::commands::observability::stop_pub_sub,
            redis_ws::commands::observability::publish_pub_sub,
            redis_ws::commands::observability::start_profiler,
            redis_ws::commands::observability::stop_profiler,
            redis_ws::commands::query_library::list_query_library,
            redis_ws::commands::query_library::save_query_library_item,
            redis_ws::commands::query_library::delete_query_library_item,
            redis_ws::commands::settings::get_app_settings,
            redis_ws::commands::settings::save_app_settings,
            redis_ws::commands::workbench::execute_command,
            redis_ws::commands::workbench::execute_commands,
            redis_ws::commands::workbench::get_command_catalog,
            redis_ws::commands::workbench::list_command_history,
            redis_ws::commands::workbench::save_command_history,
            redis_ws::commands::workbench::delete_command_history,
            redis_ws::commands::workbench::clear_command_history,
            db_ws::commands::data_tasks::get_data_task_capabilities,
            db_ws::commands::data_tasks::start_data_task_preview,
            db_ws::commands::data_tasks::get_data_task,
            db_ws::commands::data_tasks::get_data_task_diff,
            db_ws::commands::data_tasks::execute_data_task,
            db_ws::commands::data_tasks::cancel_data_task,
            db_ws::commands::data_tasks::list_data_tasks,
            db_ws::commands::data_tasks::discard_data_task_preview,
            db_ws::commands::connection::db_test_connection::<tauri::Wry>,
            db_ws::commands::connection::clear_ssh_known_host,
            db_ws::commands::connection::connect::<tauri::Wry>,
            db_ws::commands::connection::reconnect::<tauri::Wry>,
            db_ws::commands::connection::disconnect,
            db_ws::commands::connection::ping_connection,
            db_ws::commands::connection::force_disconnect,
            db_ws::commands::connection::check_idle_disconnect,
            db_ws::commands::connection::db_save_connection::<tauri::Wry>,
            db_ws::commands::connection::list_saved_connections::<tauri::Wry>,
            db_ws::commands::connection::list_connection_groups,
            db_ws::commands::connection::create_connection_group,
            db_ws::commands::connection::rename_connection_group,
            db_ws::commands::connection::delete_connection_group,
            db_ws::commands::connection::set_connection_group_collapsed,
            db_ws::commands::connection::reorder_connection_groups,
            db_ws::commands::connection::move_connection_to_group,
            db_ws::commands::connection::delete_saved_connection,
            db_ws::commands::connection::db_reorder_connections,
            db_ws::commands::runtime::get_runtime_info,
            db_ws::commands::github_issue::create_github_issue,
            db_ws::commands::file_io::write_text_file,
            db_ws::commands::file_io::prepare_binary_export,
            db_ws::commands::file_io::write_binary_export,
            db_ws::commands::file_io::cancel_binary_export,
            db_ws::commands::preferences::get_table_column_settings,
            db_ws::commands::preferences::save_table_column_settings,
            db_ws::commands::preferences::delete_table_column_settings,
            db_ws::commands::database::list_databases,
            db_ws::commands::database::list_tables,
            db_ws::commands::database::list_tables_batch,
            db_ws::commands::database::invalidate_table_metadata_cache,
            db_ws::commands::database::get_table_structure,
            db_ws::commands::database::get_sql_completion_metadata,
            db_ws::commands::database::get_table_definition,
            db_ws::commands::database::get_database_info,
            db_ws::commands::database::alter_database_charset,
            db_ws::commands::database::create_database,
            db_ws::commands::database::drop_database,
            db_ws::commands::database::rename_database,
            db_ws::commands::database::rename_table,
            db_ws::commands::database::alter_table_engine,
            db_ws::commands::database_compare::list_compare_databases,
            db_ws::commands::database_compare::compare_databases,
            db_ws::commands::database_sync::preview_database_sync,
            db_ws::commands::database_sync::execute_database_sync,
            db_ws::commands::database::get_primary_keys,
            db_ws::commands::database::column_ops::alter_column,
            db_ws::commands::database::column_ops::add_column,
            db_ws::commands::database::structure_preview::preview_add_column,
            db_ws::commands::database::structure_preview::preview_alter_column,
            db_ws::commands::database::structure_preview::preview_table_properties,
            db_ws::commands::database::structure_preview::preview_create_table,
            db_ws::commands::database::column_ops::drop_column,
            db_ws::commands::database::create_table,
            db_ws::commands::database::drop_table,
            db_ws::commands::database::truncate_table,
            db_ws::commands::data::query_table_data,
            db_ws::commands::data::query_table_count,
            db_ws::commands::data::cancel_table_query,
            db_ws::commands::data::insert_row,
            db_ws::commands::data::update_row,
            db_ws::commands::data::batch_update_rows,
            db_ws::commands::data::delete_rows,
            db_ws::commands::data::query_full_rows,
            db_ws::commands::data::execute_sql,
            db_ws::commands::data::execute_sql_script,
            db_ws::commands::data::stop_sql_script,
            db_ws::commands::data::cancel_query,
            db_ws::commands::data::get_session_info,
            db_ws::commands::data::explain_sql,
            db_ws::commands::sql_file::preview_sql_file_import,
            db_ws::commands::sql_file::import_sql_file::<tauri::Wry>,
            db_ws::commands::sql_file::cancel_sql_import,
            db_ws::commands::sql_file::export_database_to_file::<tauri::Wry>,
            db_ws::commands::sql_file::cancel_sql_export,
            db_ws::commands::index_cmd::list_indexes,
            db_ws::commands::index_cmd::create_index,
            db_ws::commands::index_cmd::rebuild_index,
            db_ws::commands::index_cmd::preview_index,
            db_ws::commands::index_cmd::delete_index,
            db_ws::commands::trigger::list_triggers,
            db_ws::commands::trigger::get_trigger_definition,
            db_ws::commands::trigger::create_trigger,
            db_ws::commands::trigger::rebuild_trigger,
            db_ws::commands::trigger::preview_trigger,
            db_ws::commands::trigger::drop_trigger,
            db_ws::commands::foreign_key::list_foreign_keys,
            db_ws::commands::foreign_key::get_sql_completion_foreign_keys,
            db_ws::commands::foreign_key::add_foreign_key,
            db_ws::commands::foreign_key::drop_foreign_key,
            db_ws::commands::routine_event::list_routines,
            db_ws::commands::routine_event::get_routine_definition,
            db_ws::commands::routine_event::drop_routine,
            db_ws::commands::routine_event::list_events,
            db_ws::commands::routine_event::get_event_definition,
            db_ws::commands::routine_event::drop_event,
            db_ws::commands::routine_event::set_event_enabled,
        ])
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let context = tauri::generate_context!();
    shared::logging::init(shared::logging::app_log_dir(&context.config().identifier));

    #[cfg(target_os = "macos")]
    {
        // WebKit 的单词复制会携带 smart-paste 标记，使粘贴自动补空格。
        // SQL / 数据库输入需要保留原文；此偏好会被 WebKit 缓存，必须在创建 WebView 前关闭。
        use objc2_foundation::{NSString, NSUserDefaults};
        NSUserDefaults::standardUserDefaults()
            .setBool_forKey(false, &NSString::from_str("WebSmartInsertDeleteEnabled"));
    }

    let ipc_builder = ipc_builder();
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

    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(macos_menu::build)
        .on_menu_event(macos_menu::handle_event);

    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_store::Builder::default().build())
        .plugin(tauri_plugin_opener::init())
        .manage(api_ws::http_client::HttpRequests::default())
        .manage(api_ws::ws_client::WebSockets::default())
        .manage(SessionManager::new())
        .manage(AuthPromptManager::new())
        .manage(HostKeyPromptManager::new())
        .manage(file_transfer_commands::TransferCancellationManager::new())
        .manage(db_ws::DbAppState::new())
        .manage(backup::BackupState::default())
        .manage(shared::local_paths::LocalPathGrants::default())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if !db_ws::confirm_data_task_exit(window.app_handle()) {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(ipc_builder.invoke_handler())
        .setup(|app| -> Result<(), Box<dyn std::error::Error>> {
            startup::initialize(app.handle());
            Ok(())
        })
        .build(context)
        .expect("error while building Connect Studio")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Ready) {
                startup::show_failures(app);
            }
            #[cfg(target_os = "macos")]
            if matches!(event, tauri::RunEvent::Ready) {
                tauri::async_runtime::spawn_blocking(local_network::request_access);
            }
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                if !db_ws::confirm_data_task_exit(app) {
                    api.prevent_exit();
                }
            }
        });
}

#[cfg(test)]
mod ipc_bindings_tests {
    use std::path::Path;

    const BINDINGS_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/ipc/bindings.ts");
    const HEADER: &str = "// 此文件由 `npm run bindings` 根据 Rust 命令生成，请勿手动修改。\n";

    fn export_to(path: &Path) {
        super::ipc_builder()
            .export(
                specta_typescript::Typescript::default().header(HEADER),
                path,
            )
            .expect("导出 IPC 绑定失败");
    }

    /// 前端绑定必须与 Rust 命令签名同步；`UPDATE_IPC_BINDINGS=1` 时重新生成。
    #[test]
    fn ipc_bindings_are_up_to_date() {
        let committed = Path::new(BINDINGS_PATH);
        if std::env::var_os("UPDATE_IPC_BINDINGS").is_some() {
            export_to(committed);
            return;
        }
        let dir = tempfile::tempdir().expect("创建临时目录失败");
        let generated = dir.path().join("bindings.ts");
        export_to(&generated);
        let expected = std::fs::read_to_string(&generated).expect("读取生成的绑定失败");
        let actual = std::fs::read_to_string(committed).unwrap_or_default();
        assert!(
            actual == expected,
            "src/ipc/bindings.ts 与 Rust 命令签名不一致，请运行 `npm run bindings` 重新生成"
        );
    }
}
