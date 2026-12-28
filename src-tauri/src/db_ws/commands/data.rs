pub use crate::db_ws::db::batch_update::RowUpdate;
use crate::db_ws::db::sql_execution::{SqlExecution, SqlScript};
use crate::db_ws::db::sql_utils::validate_sql_input;
use crate::db_ws::db::table_pagination::invalidate_metadata_after_sql_result;
use crate::db_ws::db::table_request::{FullRowsRequest, TableDataRequest};
use crate::db_ws::models::types::{
    QueryResult, SessionInfo, SqlExecuteResult, SqlScriptSummary, TablePageNavigation,
    TablePageResult, TableSortField,
};
use crate::db_ws::AppState;
use serde_json::Value as JsonValue;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use tauri::ipc::Channel;
use tauri::State;

#[cfg(test)]
#[path = "data_mysql_budget_tests.rs"]
mod mysql_budget_tests;

#[cfg(test)]
#[path = "data_read_only_tests.rs"]
mod read_only_tests;

#[cfg(test)]
#[path = "data_query_tests.rs"]
mod query_tests;

fn validate_table_page_size(page_size: u32) -> Result<(), String> {
    if !(1..=10_000).contains(&page_size) {
        return Err("每页行数必须在 1–10,000 之间".to_string());
    }
    Ok(())
}

#[tauri::command]
pub async fn cancel_table_query(
    state: State<'_, AppState>,
    conn_id: String,
    execution_id: String,
) -> Result<bool, String> {
    Ok(state.table_queries.cancel(&conn_id, &execution_id))
}

/// 查询表总行数 (用于分页，可与 query_table_data skip_count 配合实现数据与数量分离请求)
#[tauri::command]
pub async fn query_table_count(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    where_clause: Option<String>,
    execution_id: Option<String>,
) -> Result<u64, String> {
    let guard = state
        .table_queries
        .register(&conn_id, execution_id.as_deref())?;
    let adapter = guard
        .cancellation
        .run(async {
            let mut manager = state.connection_manager.lock().await;
            manager.get_adapter_and_touch(&conn_id)
        })
        .await?;
    adapter
        .query_table_count(&database, &table, where_clause, &guard)
        .await
}

/// 查询表数据 (分页)
///
/// `select_columns`: 可选的列列表。传入时仅查询指定列（自动合并主键列以保证删除/修改功能正常）；
/// 为 None 或空时使用 SELECT *。
/// `skip_count`: 为 true 时跳过 COUNT 查询以加快首屏显示，total 返回 0，可配合 query_table_count 单独获取数量。
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn query_table_data(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    page: u32,
    page_size: u32,
    sort_fields: Option<Vec<TableSortField>>,
    where_clause: Option<String>,
    select_columns: Option<Vec<String>>,
    skip_count: Option<bool>,
    navigation: Option<TablePageNavigation>,
    execution_id: Option<String>,
) -> Result<TablePageResult, String> {
    validate_table_page_size(page_size)?;
    let guard = state
        .table_queries
        .register(&conn_id, execution_id.as_deref())?;
    let adapter = guard
        .cancellation
        .run(async {
            let mut manager = state.connection_manager.lock().await;
            manager.get_adapter_and_touch(&conn_id)
        })
        .await?;
    let request = TableDataRequest {
        connection: conn_id,
        database,
        table,
        page,
        page_size,
        sort_fields: sort_fields.unwrap_or_default(),
        where_clause,
        select_columns,
        skip_count,
        navigation,
    };
    adapter.query_table_data(&request, &guard).await
}

/// 插入一行数据
#[tauri::command]
pub async fn insert_row(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    values: HashMap<String, JsonValue>,
) -> Result<u64, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter.insert_row(&database, &table, values).await
}

/// 更新一行数据 (根据主键定位)
#[tauri::command]
pub async fn update_row(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    primary_keys: HashMap<String, JsonValue>,
    updates: HashMap<String, JsonValue>,
) -> Result<u64, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter
        .update_row(&database, &table, primary_keys, updates)
        .await
}

/// 在单个事务中批量更新多行：任一行失败立即回滚整批，全部成功才提交。
///
/// 取代前端逐行 `update_row` 的做法，消除「成功 N 行 / 失败 M 行」的部分提交不一致状态。
/// 返回受影响的总行数。
#[tauri::command]
pub async fn batch_update_rows(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    rows: Vec<RowUpdate>,
) -> Result<u64, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter.batch_update_rows(&database, &table, rows).await
}

/// 批量删除行 (根据主键)
#[tauri::command]
pub async fn delete_rows(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    primary_keys: Vec<HashMap<String, JsonValue>>,
) -> Result<u64, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter.delete_rows(&database, &table, primary_keys).await
}

/// 按完整主键批量读取完整值；指定列时自动补齐主键，不经过分页预览。
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn query_full_rows(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    primary_key_column: String,
    primary_key_values: Vec<JsonValue>,
    primary_keys: Option<Vec<HashMap<String, JsonValue>>>,
    select_columns: Option<Vec<String>>,
) -> Result<QueryResult, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter
        .query_full_rows(FullRowsRequest {
            database,
            table,
            primary_key_column,
            primary_key_values,
            primary_keys,
            select_columns,
        })
        .await
}

/// 登记表由应用状态持有，借给适配器完成登记和取消。
fn sql_execution<'a>(state: &'a AppState, conn_id: &'a str, id: &'a str) -> SqlExecution<'a> {
    SqlExecution {
        connection: conn_id,
        id,
        mysql_queries: &state.mysql_queries,
        running_queries: &state.running_queries,
    }
}

/// 在同一个会话中依次执行多条 SQL 语句，遇到错误即停止。每条语句成功后立即经 `on_result` 回传结果，
/// SQL Server 的一条语句是一个批次，可以有多个结果。
///
/// 执行结束时仍未提交的事务会被回滚，并在返回值的 `notice` 中说明。返回值可能先于 `on_result`
/// 的消息到达前端，前端按 `completed` 等待。
///
/// 传入 `execution_id` 时，会登记本次执行，使前端可通过
/// `cancel_query(conn_id, execution_id)` 取消运行中的语句和后续语句；执行结束（成功或失败）后自动注销。
#[tauri::command]
pub async fn execute_sql_script(
    state: State<'_, AppState>,
    conn_id: String,
    database: Option<String>,
    statements: Vec<String>,
    execution_id: Option<String>,
    on_result: Channel<SqlExecuteResult>,
) -> Result<SqlScriptSummary, String> {
    for sql in &statements {
        validate_sql_input(sql)?;
    }

    let (adapter, read_only) = state
        .connection_manager
        .lock()
        .await
        .get_adapter_touch_and_read_only(&conn_id)?;
    let guard = state.running_scripts.register_with_message(
        &conn_id,
        execution_id.as_deref(),
        "已停止执行后续语句",
    )?;
    let completed = Arc::new(AtomicU32::new(0));
    let script = SqlScript {
        database,
        statements,
        read_only,
        stop: guard.cancellation.clone(),
        on_result: {
            let stop = guard.cancellation.clone();
            let completed = completed.clone();
            let conn_id = conn_id.clone();
            let connections = state.connection_manager.clone();
            Arc::new(move |result| {
                invalidate_metadata_after_sql_result(&conn_id, &result);
                // 锁被占用时跳过，下一条语句会再次更新。连接已断开时不再执行后续语句。
                if let Ok(mut connections) = connections.try_lock() {
                    if !connections.touch(&conn_id) {
                        stop.cancel();
                    }
                }
                // 发送失败说明窗口已关闭，不会再有等待结果的一方。
                if on_result.send(result).is_ok() {
                    completed.fetch_add(1, Ordering::Relaxed);
                }
            })
        },
    };
    let execution = execution_id
        .as_deref()
        .map(|id| sql_execution(&state, &conn_id, id));
    let outcome = adapter.execute_script(&script, execution).await?;
    Ok(SqlScriptSummary {
        completed: completed.load(Ordering::Relaxed),
        error: outcome.error,
        notice: outcome.transaction.notice().map(str::to_string),
    })
}

/// 停止由 `execute_sql_script` 以相同 `execution_id` 登记的脚本：不再执行后续语句，
/// 遗留的事务回滚，执行中的语句不受影响。用于标签页关闭等不再需要结果的场景。
#[tauri::command]
pub async fn stop_sql_script(
    state: State<'_, AppState>,
    conn_id: String,
    execution_id: String,
) -> Result<bool, String> {
    Ok(state.running_scripts.cancel(&conn_id, &execution_id))
}

/// 执行单条 SQL 语句。
///
/// 传入 `execution_id` 时，会登记本次执行，使前端可通过
/// `cancel_query(conn_id, execution_id)` 取消运行中的查询；执行结束（成功或失败）后自动注销。
#[tauri::command]
pub async fn execute_sql(
    state: State<'_, AppState>,
    conn_id: String,
    database: Option<String>,
    sql: String,
    execution_id: Option<String>,
) -> Result<SqlExecuteResult, String> {
    validate_sql_input(&sql)?;

    let (adapter, read_only) = state
        .connection_manager
        .lock()
        .await
        .get_adapter_touch_and_read_only(&conn_id)?;
    let execution = execution_id
        .as_deref()
        .map(|id| sql_execution(&state, &conn_id, id));
    let result = adapter
        .execute_sql(database.as_deref(), &sql, read_only, execution)
        .await?;
    invalidate_metadata_after_sql_result(&conn_id, &result);
    Ok(result)
}

/// 取消由 `execute_sql_script` 或 `execute_sql` 以相同 `execution_id` 登记的运行中查询，取消方式由引擎决定。
///
/// MySQL 使用独立物理连接执行 KILL QUERY；早到取消短暂保留，已完成返回 `false`。
#[tauri::command]
pub async fn cancel_query(
    state: State<'_, AppState>,
    conn_id: String,
    execution_id: String,
) -> Result<bool, String> {
    // 不刷新活跃时间；执行期间连接已被移除时仍按登记项处理。
    let adapter = state
        .connection_manager
        .lock()
        .await
        .adapter_for_ping(&conn_id);
    let execution = sql_execution(&state, &conn_id, &execution_id);
    match adapter {
        Some(adapter) => adapter.cancel_query(execution).await,
        None => execution.cancel_running().await,
    }
}

/// 当前连接的会话与服务器元信息（排障用）
#[tauri::command]
pub async fn get_session_info(
    state: State<'_, AppState>,
    conn_id: String,
    database: Option<String>,
) -> Result<SessionInfo, String> {
    let (adapter, read_only) = state
        .connection_manager
        .lock()
        .await
        .get_adapter_touch_and_read_only(&conn_id)?;
    adapter.session_info(database.as_deref(), read_only).await
}

/// 对当前 SQL 执行 `EXPLAIN` 或 `EXPLAIN ANALYZE`（已由 `analyze` 参数控制），结果集适用与 `execute_sql` 相同的行数上限。
#[tauri::command]
pub async fn explain_sql(
    state: State<'_, AppState>,
    conn_id: String,
    database: Option<String>,
    sql: String,
    analyze: bool,
) -> Result<SqlExecuteResult, String> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err("SQL 语句不能为空".to_string());
    }

    let (adapter, read_only) = state
        .connection_manager
        .lock()
        .await
        .get_adapter_touch_and_read_only(&conn_id)?;
    adapter
        .explain_sql(database.as_deref(), trimmed, analyze, read_only)
        .await
}

// ─── 单元测试 ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_budget_page_size_rejects_invalid_boundaries() {
        for value in [0, 10_001, u32::MAX] {
            assert!(validate_table_page_size(value)
                .unwrap_err()
                .contains("1–10,000"));
        }
        assert!(validate_table_page_size(1).is_ok());
        assert!(validate_table_page_size(10_000).is_ok());
    }

    #[tokio::test]
    async fn result_budget_page_size_command_rejects_before_connection_access() {
        use std::task::Poll;
        use tauri::Manager;

        let app = tauri::test::mock_builder()
            .manage(AppState::new())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let state = app.state::<AppState>();
        let _manager = state.connection_manager.lock().await;

        // 连接管理器保持锁定；越界请求必须在首次轮询就完成，而不是等待锁或连接。
        for page_size in [0, 10_001, u32::MAX] {
            let mut query = std::pin::pin!(query_table_data(
                state.clone(),
                "missing-connection".into(),
                "fixture".into(),
                "items".into(),
                1,
                page_size,
                None,
                None,
                None,
                Some(true),
                None,
                None,
            ));
            assert_eq!(
                futures_util::poll!(query.as_mut()).map(|result| result.map(|_| ())),
                Poll::Ready(Err("每页行数必须在 1–10,000 之间".into())),
                "越界页大小 {page_size} 不得进入连接获取路径",
            );
        }
    }

    #[tokio::test]
    async fn result_budget_page_size_command_accepts_boundaries_then_accesses_connection() {
        use tauri::Manager;

        let app = tauri::test::mock_builder()
            .manage(AppState::new())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let state = app.state::<AppState>();

        for page_size in [1, 10_000] {
            let manager = state.connection_manager.lock().await;
            let mut query = Box::pin(query_table_data(
                state.clone(),
                "missing-connection".into(),
                "fixture".into(),
                "items".into(),
                1,
                page_size,
                None,
                None,
                None,
                Some(true),
                None,
                None,
            ));
            assert!(
                futures_util::poll!(query.as_mut()).is_pending(),
                "合法页大小 {page_size} 应继续等待连接管理器",
            );
            drop(manager);
            assert_eq!(query.await.map(|_| ()), Err("连接不存在".into()));
        }
    }
}
