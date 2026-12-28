//! 表结构只读 SQL 预览。只读取必要元数据，复用实际 DDL 构建器。

use crate::db_ws::models::types::{AddColumnRequest, AlterColumnRequest, CreateTableRequest};
use crate::db_ws::AppState;
use tauri::State;

#[tauri::command]
pub async fn preview_add_column(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    request: AddColumnRequest,
) -> Result<Vec<String>, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.add_column_sqls(&database, &table, &request)
}

#[tauri::command]
pub async fn preview_alter_column(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    request: AlterColumnRequest,
) -> Result<Vec<String>, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.alter_column_sqls(&database, &table, &request).await
}

#[tauri::command]
pub async fn preview_table_properties(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    new_name: String,
    engine: Option<String>,
) -> Result<Vec<String>, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.table_properties_sqls(&database, &table, &new_name, engine.as_deref())
}

#[tauri::command]
pub async fn preview_create_table(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    request: CreateTableRequest,
) -> Result<Vec<String>, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    super::validate_create_table_request(adapter.database_type(), &request)?;
    adapter.create_table_sqls(&database, &request)
}
