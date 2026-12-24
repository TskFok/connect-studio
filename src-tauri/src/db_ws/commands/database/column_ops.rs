//! 列级操作命令：新增 / 修改 / 删除列。

use crate::db_ws::db::table_pagination::{
    invalidate_table_metadata, with_table_metadata_invalidation,
};
use crate::db_ws::models::types::{AddColumnRequest, AlterColumnRequest};
use crate::db_ws::AppState;
use tauri::State;

/// 修改列定义
#[tauri::command]
pub async fn alter_column(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    request: AlterColumnRequest,
) -> Result<(), String> {
    with_table_metadata_invalidation(&conn_id, &[(Some(&database), Some(&table))], async {
        let adapter = state
            .connection_manager
            .lock()
            .await
            .get_adapter_for_write(&conn_id)?;
        adapter
            .alter_column(&database, &table, &request, &|| {
                invalidate_table_metadata(&conn_id, Some(&database), Some(&table))
            })
            .await
    })
    .await
}

/// 新增列
#[tauri::command]
pub async fn add_column(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    request: AddColumnRequest,
) -> Result<(), String> {
    with_table_metadata_invalidation(&conn_id, &[(Some(&database), Some(&table))], async {
        let adapter = state
            .connection_manager
            .lock()
            .await
            .get_adapter_for_write(&conn_id)?;
        adapter.add_column(&database, &table, &request).await
    })
    .await
}

/// 删除列
#[tauri::command]
pub async fn drop_column(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    column_name: String,
) -> Result<(), String> {
    with_table_metadata_invalidation(&conn_id, &[(Some(&database), Some(&table))], async {
        let adapter = state
            .connection_manager
            .lock()
            .await
            .get_adapter_for_write(&conn_id)?;
        adapter.drop_column(&database, &table, &column_name).await
    })
    .await
}
