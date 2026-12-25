//! SQL 导出命令入口与 SQLite 导出。

use crate::db_ws::db::connection::{get_conn_with_retry, DatabasePoolHandle};
use crate::db_ws::db::postgres;
use crate::db_ws::db::sqlite;
use crate::db_ws::db::sqlserver;
use crate::db_ws::models::types::ExportSqlFileResult;
use crate::db_ws::AppState;
use crate::local_paths::LocalPathGrants;
use std::io::BufWriter;
use std::time::Instant;
use tauri::AppHandle;
use tauri::Emitter;
use tauri::State;

use super::*;

pub(super) async fn export_sqlite_database_to_file_impl(
    app: &AppHandle<impl tauri::Runtime>,
    pool: &deadpool_sqlite::Pool,
    options: SqlExportOptions<'_>,
    file_path: String,
    file: BufWriter<std::fs::File>,
) -> Result<ExportSqlFileResult, String> {
    let start = Instant::now();
    let SqlExportOptions {
        token,
        database: schema,
        table,
        include_data,
        max_rows,
    } = options;
    let metadata = sqlite::load_export_metadata(pool, schema, table, token).await?;
    ensure_export_table_exists(table, !metadata.tables.is_empty())?;
    let metadata_steps = metadata.objects.len();
    let data_steps = if include_data {
        metadata.tables.len()
    } else {
        0
    };
    let total_steps_u32 = (metadata_steps + data_steps).max(1) as u32;
    let _ = app.emit(
        "sql-export-progress",
        SqlExportProgress {
            current: 0,
            total: total_steps_u32,
        },
    );

    let (inserts, insert_rows) = if include_data {
        sqlite::load_export_insert_batches(pool, schema, &metadata.tables, max_rows, token).await?
    } else {
        (Vec::new(), 0)
    };
    let script = sqlite::build_export_script(&metadata, &inserts, token)?;
    write_export_script(file, &script, token)?;

    let _ = app.emit(
        "sql-export-progress",
        SqlExportProgress {
            current: total_steps_u32,
            total: total_steps_u32,
        },
    );

    Ok(ExportSqlFileResult {
        tables_exported: metadata
            .objects
            .iter()
            .filter(|object| object.object_type == "table")
            .count() as u32,
        views_exported: metadata
            .objects
            .iter()
            .filter(|object| object.object_type == "view")
            .count() as u32,
        triggers_exported: metadata
            .objects
            .iter()
            .filter(|object| object.object_type == "trigger")
            .count() as u32,
        events_exported: 0,
        insert_rows,
        file_path,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

#[tauri::command]
pub async fn cancel_sql_export(
    state: State<'_, AppState>,
    export_id: String,
) -> Result<bool, String> {
    Ok(!export_id.trim().is_empty() && state.running_sql_files.cancel("export", export_id.trim()))
}

pub(super) fn ensure_export_table_exists(table: Option<&str>, found: bool) -> Result<(), String> {
    if let Some(table) = table.filter(|_| !found) {
        return Err(format!("找不到可导出的表「{}」", table));
    }
    Ok(())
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
        "导出已取消",
    )?;
    guard.cancellation.check()?;
    if database.trim().is_empty() {
        return Err("请选择要导出的数据库".to_string());
    }
    if table_name.as_deref().is_some_and(str::is_empty) {
        return Err("请选择要导出的表".to_string());
    }
    let options = SqlExportOptions {
        token: &guard.cancellation,
        database: &database,
        table: table_name.as_deref(),
        include_data,
        max_rows: u64::from(max_rows_per_table.clamp(1, 1_000_000)),
    };
    let path = grants.take_save_file(&file_path)?;
    let file_path = path.to_string_lossy().into_owned();
    let temp_file = crate::db_ws::util::secure_fs::stage_file_replacement(&path)
        .map_err(|e| format_fs_err("创建导出文件失败", e))?;
    let file = temp_file
        .reopen()
        .map_err(|e| format_fs_err("打开导出文件失败", e))?;
    let pool = options
        .token
        .run(async {
            state
                .connection_manager
                .lock()
                .await
                .get_database_pool_and_touch(&conn_id)
        })
        .await?;
    let result =
        run_sql_export(&app, pool, file_path.clone(), options, BufWriter::new(file)).await?;
    guard.finish()?;
    temp_file
        .persist(&path)
        .map_err(|e| format_fs_err("保存导出文件失败", e.error))?;
    Ok(result)
}

pub(super) async fn run_sql_export(
    app: &AppHandle<impl tauri::Runtime>,
    pool: DatabasePoolHandle,
    file_path: String,
    options: SqlExportOptions<'_>,
    file: BufWriter<std::fs::File>,
) -> Result<ExportSqlFileResult, String> {
    let token = options.token;
    // select! 只丢弃借用连接的查询，连接本身必须活到取消清理结束。
    match pool {
        DatabasePoolHandle::MySql(pool) => {
            let mut conn = token.run(get_conn_with_retry(&pool)).await?;
            let result = token
                .run(export_mysql_database_to_file_impl(
                    app, &mut conn, options, file_path, file,
                ))
                .await;
            crate::db_ws::db::mysql_table_data::finish_mysql_table_query(conn, result, token).await
        }
        DatabasePoolHandle::Postgres(handle) => {
            let client = token
                .run(postgres::get_client_with_retry(&handle.pool))
                .await?;
            let result = token
                .run(export_postgres_database_to_file_impl(
                    app, &client, options, file_path, file,
                ))
                .await;
            postgres::finish_table_query(client, result, &handle).await
        }
        DatabasePoolHandle::Sqlite(handle) => {
            // interact_cancellable 必须等待阻塞线程退出，不能在这里直接丢弃 future。
            export_sqlite_database_to_file_impl(app, &handle.pool, options, file_path, file).await
        }
        DatabasePoolHandle::SqlServer(handle) => {
            let mut client = token
                .run(sqlserver::get_client_with_retry(&handle.pool))
                .await?;
            let result = token
                .run(export_sqlserver_database_to_file_impl(
                    app,
                    &mut client,
                    options,
                    file_path,
                    file,
                ))
                .await;
            client.discard_on_error(result)
        }
        DatabasePoolHandle::ClickHouse(handle) => {
            export_clickhouse_database_to_file_impl(app, &handle.client, options, file_path, file)
                .await
        }
    }
}
