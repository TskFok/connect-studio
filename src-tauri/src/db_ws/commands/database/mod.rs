pub mod column_ops;
pub mod structure_preview;

use crate::db_ws::db::adapter::DatabaseCharset;
use crate::db_ws::db::metadata_batch::normalize_databases;
use crate::db_ws::db::sql_utils::{validate_column_extra, validate_column_type};
use crate::db_ws::db::table_pagination::{
    invalidate_table_metadata, with_table_metadata_invalidation,
};
use crate::db_ws::models::types::{
    ColumnInfo, CreateTableRequest, DatabaseInfo, DatabaseTableList, DatabaseType,
    SqlCompletionMetadata, TableInfo,
};
use crate::db_ws::AppState;
use tauri::State;

/// 获取数据库列表
#[tauri::command]
pub async fn list_databases(
    state: State<'_, AppState>,
    conn_id: String,
) -> Result<Vec<String>, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.list_databases().await
}

/// 单库兼容入口与批量目录共享查询及字段映射。
#[tauri::command]
pub async fn list_tables(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
) -> Result<Vec<TableInfo>, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.list_tables(&database).await
}

/// 集合读取请求目录；空输入和超限在借出任何连接之前处理。
#[tauri::command]
pub async fn list_tables_batch(
    state: State<'_, AppState>,
    conn_id: String,
    databases: Vec<String>,
) -> Result<Vec<DatabaseTableList>, String> {
    let databases = normalize_databases(&databases)?;
    if databases.is_empty() {
        return Ok(Vec::new());
    }
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.list_tables_batch(&databases).await
}

/// 获取表结构 (列信息)
#[tauri::command]
pub async fn get_table_structure(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
) -> Result<Vec<ColumnInfo>, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.table_structure(&database, &table).await
}

/// 批量获取 SQL 补全元数据：数据库/schema、表、列。
#[tauri::command]
pub async fn get_sql_completion_metadata(
    state: State<'_, AppState>,
    conn_id: String,
    database: Option<String>,
) -> Result<SqlCompletionMetadata, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    let database = database.as_deref().map(str::trim).filter(|s| !s.is_empty());
    adapter.sql_completion_metadata(database).await
}

/// 获取表的 CREATE TABLE/CREATE VIEW 语句
#[tauri::command]
pub async fn get_table_definition(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
) -> Result<String, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.table_definition(&database, &table).await
}

/// 获取数据库信息 (字符集/排序规则)
#[tauri::command]
pub async fn get_database_info(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
) -> Result<DatabaseInfo, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.database_info(&database).await
}

/// 显式刷新先等待此命令，再加载目录；没有数据库网络操作。
#[tauri::command]
pub async fn invalidate_table_metadata_cache(
    state: State<'_, AppState>,
    conn_id: String,
    database: Option<String>,
    table: Option<String>,
) -> Result<(), String> {
    if table.is_some() && database.is_none() {
        return Err("指定表时必须同时指定数据库/schema".to_string());
    }
    {
        let manager = state.connection_manager.lock().await;
        if !manager.has_connection(&conn_id) {
            return Err("连接不存在".to_string());
        }
    }
    invalidate_table_metadata(&conn_id, database.as_deref(), table.as_deref());
    Ok(())
}

/// 修改数据库字符集和排序规则
#[tauri::command]
pub async fn alter_database_charset(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    character_set: String,
    collation: String,
) -> Result<(), String> {
    with_table_metadata_invalidation(&conn_id, &[(Some(&database), None)], async {
        let adapter = state
            .connection_manager
            .lock()
            .await
            .get_adapter_for_write(&conn_id)?;
        adapter
            .alter_database_charset(
                &database,
                DatabaseCharset {
                    character_set: &character_set,
                    collation: &collation,
                },
            )
            .await
    })
    .await
}

/// 删除数据库（DROP DATABASE）
#[tauri::command]
pub async fn drop_database(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
) -> Result<(), String> {
    with_table_metadata_invalidation(&conn_id, &[(Some(&database), None)], async {
        let adapter = state
            .connection_manager
            .lock()
            .await
            .get_adapter_for_write(&conn_id)?;
        adapter.drop_database(&database).await
    })
    .await
}

/// 创建数据库（指定字符集和排序规则）
#[tauri::command]
pub async fn create_database(
    state: State<'_, AppState>,
    conn_id: String,
    name: String,
    character_set: String,
    collation: String,
) -> Result<(), String> {
    with_table_metadata_invalidation(&conn_id, &[(Some(&name), None)], async {
        let adapter = state
            .connection_manager
            .lock()
            .await
            .get_adapter_for_write(&conn_id)?;
        adapter
            .create_database(
                &name,
                DatabaseCharset {
                    character_set: &character_set,
                    collation: &collation,
                },
            )
            .await
    })
    .await
}

/// 重命名数据库 (MySQL：确认库中只有表 -> 创建新库 -> 迁移所有表 -> 删除旧库)
#[tauri::command]
pub async fn rename_database(
    state: State<'_, AppState>,
    conn_id: String,
    old_name: String,
    new_name: String,
    character_set: String,
    collation: String,
) -> Result<(), String> {
    with_table_metadata_invalidation(
        &conn_id,
        &[(Some(&old_name), None), (Some(&new_name), None)],
        async {
            let adapter = state
                .connection_manager
                .lock()
                .await
                .get_adapter_for_write(&conn_id)?;
            adapter
                .rename_database(
                    &old_name,
                    &new_name,
                    DatabaseCharset {
                        character_set: &character_set,
                        collation: &collation,
                    },
                    &|database| invalidate_table_metadata(&conn_id, Some(database), None),
                )
                .await
        },
    )
    .await
}

/// 重命名表
#[tauri::command]
pub async fn rename_table(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    old_name: String,
    new_name: String,
) -> Result<(), String> {
    with_table_metadata_invalidation(
        &conn_id,
        &[
            (Some(&database), Some(&old_name)),
            (Some(&database), Some(&new_name)),
        ],
        async {
            let adapter = state
                .connection_manager
                .lock()
                .await
                .get_adapter_for_write(&conn_id)?;
            adapter.rename_table(&database, &old_name, &new_name).await
        },
    )
    .await
}

/// 修改表引擎
#[tauri::command]
pub async fn alter_table_engine(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    engine: String,
) -> Result<(), String> {
    with_table_metadata_invalidation(&conn_id, &[(Some(&database), Some(&table))], async {
        let adapter = state
            .connection_manager
            .lock()
            .await
            .get_adapter_for_write(&conn_id)?;
        adapter.alter_table_engine(&database, &table, &engine).await
    })
    .await
}

/// 获取表的主键列信息
#[tauri::command]
pub async fn get_primary_keys(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
) -> Result<Vec<String>, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.primary_keys(&database, &table).await
}

/// 删除表
#[tauri::command]
pub async fn drop_table(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
) -> Result<(), String> {
    with_table_metadata_invalidation(&conn_id, &[(Some(&database), Some(&table))], async {
        let adapter = state
            .connection_manager
            .lock()
            .await
            .get_adapter_for_write(&conn_id)?;
        adapter.drop_table(&database, &table).await
    })
    .await
}

/// 清空表（TRUNCATE TABLE）
#[tauri::command]
pub async fn truncate_table(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
) -> Result<(), String> {
    with_table_metadata_invalidation(&conn_id, &[(Some(&database), Some(&table))], async {
        let adapter = state
            .connection_manager
            .lock()
            .await
            .get_adapter_for_write(&conn_id)?;
        adapter.truncate_table(&database, &table).await
    })
    .await
}

/// 建表请求的通用校验，预览和执行共用。
fn validate_create_table_request(
    database_type: DatabaseType,
    request: &CreateTableRequest,
) -> Result<(), String> {
    if request.columns.is_empty() {
        return Err("至少需要定义一个列".to_string());
    }
    for column in &request.columns {
        validate_column_type(database_type, &column.column_type)?;
        validate_column_extra(&column.extra)?;
    }
    Ok(())
}

/// 新建表
#[tauri::command]
pub async fn create_table(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    request: CreateTableRequest,
) -> Result<(), String> {
    with_table_metadata_invalidation(
        &conn_id,
        &[(Some(&database), Some(&request.table_name))],
        async {
            let adapter = state
                .connection_manager
                .lock()
                .await
                .get_adapter_for_write(&conn_id)?;
            validate_create_table_request(adapter.database_type(), &request)?;
            adapter.create_table(&database, &request).await
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::models::types::CreateTableColumnDef;

    // 注意: 这些测试验证的是 SQL 查询逻辑的正确性
    // 实际的数据库交互测试需要集成测试环境

    #[test]
    fn test_table_type_detection() {
        // 模拟: 有 engine 的是表，无 engine 的是视图
        let engine_some: Option<String> = Some("InnoDB".to_string());
        let engine_none: Option<String> = None;

        let table_type = if engine_some.is_some() {
            "TABLE"
        } else {
            "VIEW"
        };
        assert_eq!(table_type, "TABLE");

        let view_type = if engine_none.is_some() {
            "TABLE"
        } else {
            "VIEW"
        };
        assert_eq!(view_type, "VIEW");
    }

    #[test]
    fn test_nullable_parsing() {
        let yes = "YES".to_string();
        let no = "NO".to_string();
        let empty = "".to_string();

        assert!(yes == "YES");
        assert!(no != "YES");
        assert!(empty != "YES");
    }

    #[test]
    fn create_table_request_rejects_empty_columns_and_invalid_types() {
        let mut request = CreateTableRequest {
            table_name: "t".to_string(),
            columns: vec![],
            primary_keys: vec![],
            engine: String::new(),
            order_by: None,
            comment: String::new(),
        };
        assert_eq!(
            validate_create_table_request(DatabaseType::MySql, &request),
            Err("至少需要定义一个列".to_string())
        );
        request.columns.push(CreateTableColumnDef {
            name: "id".to_string(),
            column_type: "int; DROP TABLE t".to_string(),
            nullable: false,
            default_value: None,
            extra: String::new(),
            comment: String::new(),
        });
        assert!(validate_create_table_request(DatabaseType::MySql, &request).is_err());
        request.columns[0].column_type = "int".to_string();
        assert!(validate_create_table_request(DatabaseType::MySql, &request).is_ok());

        for (column_type, database_type) in [
            ("\"Status\"[]", DatabaseType::Postgres),
            ("Enum8('a' = 1, 'b' = 2)", DatabaseType::ClickHouse),
        ] {
            request.columns[0].column_type = column_type.to_string();
            assert!(validate_create_table_request(database_type, &request).is_ok());
            assert!(validate_create_table_request(DatabaseType::MySql, &request).is_err());
        }
    }
}
