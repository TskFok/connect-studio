//! SQL 导出命令：任务登记与取消、路径授权、临时文件与落盘、进度事件。

use crate::db_ws::db::sql_export::{SqlExportOptions, EXPORT_CANCELLED};
use crate::db_ws::models::types::ExportSqlFileResult;
use crate::db_ws::AppState;
use crate::shared::local_paths::LocalPathGrants;
use std::io::BufWriter;
use tauri::AppHandle;
use tauri::Emitter;
use tauri::State;

use super::*;

#[tauri::command]
pub async fn cancel_sql_export(
    state: State<'_, AppState>,
    export_id: String,
) -> Result<bool, String> {
    Ok(!export_id.trim().is_empty() && state.running_sql_files.cancel("export", export_id.trim()))
}

/// 将当前库或指定表导出为 .sql，可选导出表数据，每表最多 `max_rows_per_table` 行。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_database_to_file<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    grants: State<'_, LocalPathGrants>,
    conn_id: String,
    database: String,
    file_path: String,
    include_data: bool,
    max_rows_per_table: u32,
    export_id: Option<String>,
    table_name: Option<String>,
) -> Result<ExportSqlFileResult, String> {
    let guard = state.running_sql_files.register_with_message(
        "export",
        export_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty()),
        EXPORT_CANCELLED,
    )?;
    guard.cancellation.check()?;
    if database.trim().is_empty() {
        return Err("请选择要导出的数据库".to_string());
    }
    if table_name.as_deref().is_some_and(str::is_empty) {
        return Err("请选择要导出的表".to_string());
    }
    let progress = |current, total| {
        let _ = app.emit("sql-export-progress", SqlExportProgress { current, total });
    };
    let options = SqlExportOptions {
        token: &guard.cancellation,
        database: &database,
        table: table_name.as_deref(),
        include_data,
        max_rows: u64::from(max_rows_per_table.clamp(1, 1_000_000)),
        progress: &progress,
    };
    let path = grants.take_save_file(&file_path)?;
    let file_path = path.to_string_lossy().into_owned();
    let temp_file = crate::shared::private_files::stage_file_replacement(&path)
        .map_err(|e| format_fs_err("创建导出文件失败", e))?;
    let file = temp_file
        .reopen()
        .map_err(|e| format_fs_err("打开导出文件失败", e))?;
    let adapter = options
        .token
        .run(async {
            state
                .connection_manager
                .lock()
                .await
                .get_adapter_and_touch(&conn_id)
        })
        .await?;
    let summary = adapter.export_sql(options, BufWriter::new(file)).await?;
    guard.finish()?;
    temp_file
        .persist(&path)
        .map_err(|e| format_fs_err("保存导出文件失败", e.error))?;
    Ok(ExportSqlFileResult {
        tables_exported: summary.tables_exported,
        views_exported: summary.views_exported,
        routines_exported: summary.routines_exported,
        triggers_exported: summary.triggers_exported,
        events_exported: summary.events_exported,
        insert_rows: summary.insert_rows,
        file_path,
        elapsed_ms: summary.elapsed_ms,
    })
}
