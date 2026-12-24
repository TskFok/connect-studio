use crate::db_ws::db::table_pagination::with_table_metadata_invalidation;
use crate::db_ws::models::types::{CreateIndexRequest, IndexInfo};
use crate::db_ws::AppState;
use tauri::State;

/// 获取指定表的索引列表
#[tauri::command]
pub async fn list_indexes(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
) -> Result<Vec<IndexInfo>, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.list_indexes(&database, &table).await
}

fn validate_request(request: &CreateIndexRequest) -> Result<(), String> {
    if request.index_name.is_empty() {
        return Err("索引名称不能为空".to_string());
    }
    if request.columns.is_empty() {
        return Err("至少需要选择一列".to_string());
    }
    Ok(())
}

/// 创建索引
#[tauri::command]
pub async fn create_index(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    request: CreateIndexRequest,
) -> Result<(), String> {
    validate_request(&request)?;

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    with_table_metadata_invalidation(
        &conn_id,
        &[(Some(&database), Some(&table))],
        adapter.create_index(&database, &table, &request),
    )
    .await
}

/// 用新定义替换已有索引；失败时保留旧索引。
#[tauri::command]
pub async fn rebuild_index(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    original_name: String,
    request: CreateIndexRequest,
) -> Result<(), String> {
    if original_name.is_empty() {
        return Err("索引名称不能为空".to_string());
    }
    validate_request(&request)?;

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    with_table_metadata_invalidation(
        &conn_id,
        &[(Some(&database), Some(&table))],
        adapter.rebuild_index(&database, &table, &original_name, &request),
    )
    .await
}

/// 删除索引
#[tauri::command]
pub async fn delete_index(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    index_name: String,
) -> Result<(), String> {
    if index_name.is_empty() {
        return Err("索引名称不能为空".to_string());
    }

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    with_table_metadata_invalidation(
        &conn_id,
        &[(Some(&database), Some(&table))],
        adapter.drop_index(&database, &table, &index_name),
    )
    .await
}

/// 只读预览索引新增或重建；仅约束索引的删除方式需要读取元数据。
#[tauri::command]
pub async fn preview_index(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    request: CreateIndexRequest,
    original_name: Option<String>,
) -> Result<Vec<String>, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter
        .index_sqls(&database, &table, &request, original_name.as_deref())
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::models::types::{CreateIndexColumn, IndexColumnInfo};

    #[test]
    fn test_index_info_serialization() {
        let index = IndexInfo {
            name: "idx_user_name".to_string(),
            unique: false,
            index_type: "BTREE".to_string(),
            columns: vec![
                IndexColumnInfo {
                    column_name: "user_id".to_string(),
                    seq_in_index: 1,
                    collation: Some("A".to_string()),
                    sub_part: None,
                },
                IndexColumnInfo {
                    column_name: "name".to_string(),
                    seq_in_index: 2,
                    collation: Some("A".to_string()),
                    sub_part: Some(10),
                },
            ],
            is_primary: false,
            comment: "用户名索引".to_string(),
        };

        let json = serde_json::to_string(&index).unwrap();
        let deserialized: IndexInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.name, "idx_user_name");
        assert!(!deserialized.unique);
        assert_eq!(deserialized.index_type, "BTREE");
        assert_eq!(deserialized.columns.len(), 2);
        assert!(!deserialized.is_primary);
        assert_eq!(deserialized.comment, "用户名索引");
    }

    #[test]
    fn test_create_index_request_serialization() {
        let request = CreateIndexRequest {
            index_name: "idx_email".to_string(),
            index_type: "UNIQUE".to_string(),
            index_method: Some("BTREE".to_string()),
            columns: vec![CreateIndexColumn {
                column_name: "email".to_string(),
                length: None,
                order: None,
            }],
            comment: Some("邮箱唯一索引".to_string()),
        };

        let json = serde_json::to_string(&request).unwrap();
        let deserialized: CreateIndexRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.index_name, "idx_email");
        assert_eq!(deserialized.index_type, "UNIQUE");
        assert_eq!(deserialized.index_method, Some("BTREE".to_string()));
        assert_eq!(deserialized.columns.len(), 1);
        assert_eq!(deserialized.comment, Some("邮箱唯一索引".to_string()));
    }
}
