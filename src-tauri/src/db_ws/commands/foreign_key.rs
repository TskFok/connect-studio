use crate::db_ws::models::types::{
    AddForeignKeyRequest, ForeignKeyInfo, SqlCompletionForeignKeyResult,
};
use crate::db_ws::AppState;
use tauri::State;

/// 列出与指定表相关的外键：本表作为子表 (outgoing) 或作为父表被引用 (incoming)
#[tauri::command]
pub async fn list_foreign_keys(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
) -> Result<Vec<ForeignKeyInfo>, String> {
    if database.is_empty() || table.is_empty() {
        return Err("数据库名与表名不能为空".to_string());
    }

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.list_foreign_keys(&database, &table).await
}

/// 批量读取选中 namespace 相邻的真实外键，供 SQL JOIN 显式补全使用。
#[tauri::command]
pub async fn get_sql_completion_foreign_keys(
    state: State<'_, AppState>,
    conn_id: String,
    database: Option<String>,
) -> Result<SqlCompletionForeignKeyResult, String> {
    let Some(namespace) = database.as_deref().filter(|name| !name.trim().is_empty()) else {
        return Ok(SqlCompletionForeignKeyResult::ready(Vec::new()));
    };
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.sql_completion_foreign_keys(namespace).await
}

/// 添加外键（谨慎：会锁表；失败时由 MySQL 返回错误）
#[tauri::command]
pub async fn add_foreign_key(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    request: AddForeignKeyRequest,
) -> Result<(), String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter.add_foreign_key(&database, &table, &request).await
}

/// 删除外键（在子表上 DROP FOREIGN KEY）
#[tauri::command]
pub async fn drop_foreign_key(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    constraint_name: String,
) -> Result<(), String> {
    if constraint_name.trim().is_empty() {
        return Err("约束名不能为空".to_string());
    }

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter
        .drop_foreign_key(&database, &table, &constraint_name)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_foreign_key_info_serialization() {
        let fk = ForeignKeyInfo {
            constraint_name: "fk1".to_string(),
            direction: "outgoing".to_string(),
            table_schema: "db".to_string(),
            table_name: "child".to_string(),
            column_names: vec!["pid".to_string()],
            referenced_table_schema: "db".to_string(),
            referenced_table_name: "parent".to_string(),
            referenced_column_names: vec!["id".to_string()],
            update_rule: "CASCADE".to_string(),
            delete_rule: "RESTRICT".to_string(),
        };
        let j = serde_json::to_string(&fk).unwrap();
        let d: ForeignKeyInfo = serde_json::from_str(&j).unwrap();
        assert_eq!(d.constraint_name, "fk1");
        assert_eq!(d.direction, "outgoing");
    }
}
