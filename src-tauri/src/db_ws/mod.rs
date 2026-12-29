pub(crate) mod backup;
pub mod commands;
pub mod crypto;
pub mod db;
pub mod lifecycle;
pub mod models;
pub mod terminal_ssh;
pub mod util;

use crate::shared::{
    master_key::MasterKeyProvider, private_files::set_secure_dir_permissions,
    terminal_hosts::TerminalHosts,
};
use db::connection::ConnectionManager;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use tokio::sync::Mutex;

static DB_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub struct DbAppState {
    pub data_tasks: Arc<commands::data_tasks::DataTaskRuntime>,
    pub connection_manager: Arc<Mutex<ConnectionManager>>,
    /// 正在执行的查询：执行令牌（execution_id）-> 数据库特定取消句柄。
    pub running_queries: Arc<db::sql_execution::RunningQueries>,
    /// SQL 编辑器脚本的停止状态：停止后续语句，不中断执行中的语句。
    pub running_scripts: db::table_query::QueryRegistry,
    /// 表数据/行数查询的取消状态，按连接和执行标识隔离。
    pub table_queries: db::table_query::TableQueryRegistry,
    /// SQL 编辑器 MySQL 查询生命周期，按连接和执行标识隔离。
    pub mysql_queries: db::mysql_query::MysqlQueryRegistry,
    /// SQL 文件任务按操作类型与任务 ID 隔离。
    pub running_sql_files: db::table_query::QueryRegistry,
    /// 尚未领取的二进制文件导出，最多保留一个有效的一次性 ID。
    pub binary_exports: commands::file_io::BinaryExportRegistry,
}

/// 内部别名：兼容原 db-connect 命令模块中 `State<'_, AppState>` 的签名。
pub(crate) type AppState = DbAppState;

impl DbAppState {
    pub fn new() -> Self {
        Self {
            data_tasks: Arc::new(commands::data_tasks::DataTaskRuntime::default()),
            connection_manager: Arc::new(Mutex::new(ConnectionManager::new())),
            running_queries: Arc::new(Mutex::new(HashMap::new())),
            running_scripts: db::table_query::QueryRegistry::default(),
            table_queries: db::table_query::TableQueryRegistry::default(),
            mysql_queries: db::mysql_query::MysqlQueryRegistry::default(),
            running_sql_files: db::table_query::QueryRegistry::default(),
            binary_exports: commands::file_io::BinaryExportRegistry::default(),
        }
    }
}

impl Default for DbAppState {
    fn default() -> Self {
        Self::new()
    }
}

/// 获取数据库工作台专属数据目录（`app_data_dir/db`），确保与其他工作台物理隔离。
pub(crate) fn db_data_dir<R: tauri::Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("获取应用数据目录失败: {}", e))?
        .join("db");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建数据库数据目录失败: {}", e))?;
    set_secure_dir_permissions(&dir)?;
    Ok(dir)
}

/// 获取已初始化的数据库工作台数据目录（供无 AppHandle 上下文如 SSH known_hosts 使用）。
pub(crate) fn configured_db_data_dir() -> Result<PathBuf, String> {
    if let Some(dir) = DB_DATA_DIR.get() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建数据库数据目录失败: {}", e))?;
        set_secure_dir_permissions(dir)?;
        return Ok(dir.clone());
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map_err(|_| "无法获取用户主目录".to_string())?;
    let dir = PathBuf::from(home).join(".connect-studio").join("db");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建数据库数据目录失败: {}", e))?;
    set_secure_dir_permissions(&dir)?;
    Ok(dir)
}

pub(crate) fn init_db_state(
    app_handle: &AppHandle,
    master_key: &Arc<MasterKeyProvider>,
    terminal_hosts: &Arc<dyn TerminalHosts>,
) -> Result<(), Box<dyn std::error::Error>> {
    crypto::init_master_key(Arc::clone(master_key));
    terminal_ssh::init_terminal_hosts(Arc::clone(terminal_hosts));

    let data_dir = db_data_dir(app_handle).map_err(Box::<dyn std::error::Error>::from)?;
    let _ = DB_DATA_DIR.set(data_dir);

    let state = app_handle.state::<DbAppState>();
    let runtime = state.data_tasks.clone();
    if let Err(error) = runtime.initialize(app_handle) {
        log::error!("数据任务历史初始化失败，数据任务入口将提示目录错误: {error}");
    }
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            runtime.maintenance();
        }
    });
    Ok(())
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// 若有正在执行的数据库同步/传输任务，在窗口关闭或应用退出前弹出原生确认对话框。
/// 返回是否允许立即关闭；无活跃任务时直接允许，不拦截其他工作台（如 ES 落盘）的正常关闭流程。
#[must_use]
pub fn confirm_data_task_exit(app: &AppHandle) -> bool {
    let Some(state) = app.try_state::<DbAppState>() else {
        return true;
    };
    let runtime = state.data_tasks.clone();
    let decision =
        lifecycle::request_exit(runtime.registry.has_active(), &runtime.exit_prompt_open);
    if decision == lifecycle::ExitDecision::Allow {
        return true;
    }
    show_main_window(app);
    if decision != lifecycle::ExitDecision::Confirm {
        return false;
    }
    let handle = app.clone();
    let dialog = app
        .dialog()
        .message(
            "仍有数据任务运行。继续等待可留在应用；取消任务后退出会等待回滚或提交结果得到确认。",
        )
        .title("数据任务尚未结束")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "取消任务后退出".into(),
            "继续等待".into(),
        ));
    #[cfg(desktop)]
    let dialog = if let Some(window) = app.get_webview_window("main") {
        dialog.parent(&window)
    } else {
        dialog
    };
    dialog.show(move |cancel| {
        if cancel {
            runtime.cancel_all(&handle);
            tauri::async_runtime::spawn(async move {
                loop {
                    if !runtime.registry.has_active() {
                        runtime.maintenance();
                        handle.exit(0);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            });
        } else {
            lifecycle::continue_waiting(&runtime.exit_prompt_open);
            show_main_window(&handle);
        }
    });
    false
}
