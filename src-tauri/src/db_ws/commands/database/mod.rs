#[cfg(test)]
mod batch_tests;

pub mod column_ops;
mod mysql_catalog_access;
pub mod structure_preview;

use crate::db_ws::db::adapter::DatabaseCharset;
use crate::db_ws::db::connection::{get_conn_with_retry, DatabasePoolHandle};
use crate::db_ws::db::metadata_batch::{group_tables, normalize_databases};
use crate::db_ws::db::postgres_ddl;
use crate::db_ws::db::sql_utils::{esc_id, esc_str, validate_column_extra, validate_column_type};
use crate::db_ws::db::table_pagination::{
    invalidate_table_metadata, with_table_metadata_invalidation,
};
use crate::db_ws::db::{clickhouse, postgres, sqlite, sqlserver};
use crate::db_ws::models::types::{
    ColumnInfo, CreateTableRequest, DatabaseInfo, DatabaseTableList, SqlCompletionColumn,
    SqlCompletionMetadata, SqlCompletionTable, TableInfo,
};
use crate::db_ws::AppState;
use mysql_async::params;
use mysql_async::prelude::*;
use std::collections::BTreeSet;
use tauri::State;

/// 获取数据库列表
#[tauri::command]
pub async fn list_databases(
    state: State<'_, AppState>,
    conn_id: String,
) -> Result<Vec<String>, String> {
    let pool_handle = {
        let mut manager = state.connection_manager.lock().await;
        manager.get_database_pool_and_touch(&conn_id)?
    };

    let pool = match pool_handle {
        DatabasePoolHandle::MySql(pool) => pool,
        DatabasePoolHandle::Postgres(handle) => return postgres::list_schemas(&handle.pool).await,
        DatabasePoolHandle::Sqlite(handle) => return sqlite::list_databases(&handle.pool).await,
        DatabasePoolHandle::SqlServer(handle) => {
            return sqlserver::list_schemas(&handle.pool).await
        }
        DatabasePoolHandle::ClickHouse(handle) => {
            return clickhouse::list_databases(&handle.client).await;
        }
    };

    let mut conn = get_conn_with_retry(&pool).await?;

    let databases: Vec<String> = conn
        .query("SHOW DATABASES")
        .await
        .map_err(|e| format!("查询数据库列表失败: {}", e))?;

    Ok(databases)
}

/// 单库兼容入口与批量目录共享查询及字段映射。
#[tauri::command]
pub async fn list_tables(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
) -> Result<Vec<TableInfo>, String> {
    let pool_handle = {
        let mut manager = state.connection_manager.lock().await;
        manager.get_database_pool_and_touch(&conn_id)?
    };
    match pool_handle {
        DatabasePoolHandle::MySql(pool) => {
            let mut groups = list_mysql_tables_batch(&pool, &[database]).await?;
            Ok(groups.remove(0).tables)
        }
        DatabasePoolHandle::Postgres(handle) => {
            postgres::list_tables(&handle.pool, &database).await
        }
        DatabasePoolHandle::Sqlite(handle) => sqlite::list_tables(&handle.pool, &database).await,
        DatabasePoolHandle::SqlServer(handle) => {
            sqlserver::list_tables(&handle.pool, &database).await
        }
        DatabasePoolHandle::ClickHouse(handle) => {
            clickhouse::list_tables(&handle.client, &database).await
        }
    }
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
    let pool_handle = {
        let mut manager = state.connection_manager.lock().await;
        manager.get_database_pool_and_touch(&conn_id)?
    };
    match pool_handle {
        DatabasePoolHandle::MySql(pool) => list_mysql_tables_batch(&pool, &databases).await,
        DatabasePoolHandle::Postgres(handle) => {
            postgres::list_tables_batch(&handle.pool, &databases).await
        }
        DatabasePoolHandle::Sqlite(handle) => {
            sqlite::list_tables_batch(&handle.pool, &databases).await
        }
        DatabasePoolHandle::SqlServer(handle) => {
            sqlserver::list_tables_batch(&handle.pool, &databases).await
        }
        DatabasePoolHandle::ClickHouse(handle) => {
            clickhouse::list_tables_batch(&handle.client, &databases).await
        }
    }
}

pub(crate) fn mysql_catalog_query(databases: &[String]) -> (String, Vec<mysql_async::Value>) {
    mysql_catalog_query_with_access(databases, None)
}

fn mysql_catalog_query_with_access(
    databases: &[String],
    partial_revokes_available: Option<bool>,
) -> (String, Vec<mysql_async::Value>) {
    // MySQL 5.7 也支持派生请求集合；仅构造 SQL，不逐库执行。
    let requested = databases
        .iter()
        .enumerate()
        .map(|(index, _)| format!("SELECT {} AS request_order, CAST(? AS CHAR CHARACTER SET utf8mb4) AS database_name", index))
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    let placeholders = vec!["?"; databases.len()].join(", ");
    let access_fields = match partial_revokes_available {
        Some(true) => "@@lower_case_table_names AS mysql_access_lowercase, @@GLOBAL.partial_revokes AS mysql_access_literal, ",
        Some(false) => "@@lower_case_table_names AS mysql_access_lowercase, 0 AS mysql_access_literal, ",
        None => "",
    };
    // MySQL 5.7 会将普通派生 IN 条件合并到外连接，从而扫描全部数据库。
    // 最大 LIMIT 保持结果完整，同时禁止 TABLES 派生表合并，让目录扫描先受请求集合约束。
    let sql = format!(
        "SELECT {}r.request_order, s.SCHEMA_NAME AS visible_database, \
                t.TABLE_NAME AS name, t.ENGINE AS engine, t.TABLE_ROWS AS rows_est, \
                t.DATA_LENGTH AS data_length, t.INDEX_LENGTH AS index_length, \
                t.TABLE_COMMENT AS comment \
         FROM ({}) AS r \
         LEFT JOIN (SELECT SCHEMA_NAME FROM INFORMATION_SCHEMA.SCHEMATA \
                    WHERE SCHEMA_NAME IN ({})) s ON \
           ((@@lower_case_table_names = 0 AND BINARY s.SCHEMA_NAME = BINARY r.database_name) \
            OR (@@lower_case_table_names <> 0 AND BINARY LOWER(s.SCHEMA_NAME) = BINARY LOWER(r.database_name))) \
         LEFT JOIN (SELECT TABLE_SCHEMA, TABLE_NAME, ENGINE, TABLE_ROWS, DATA_LENGTH, INDEX_LENGTH, TABLE_COMMENT \
                    FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA IN ({}) \
                    LIMIT 18446744073709551615) t ON BINARY t.TABLE_SCHEMA = BINARY s.SCHEMA_NAME \
         ORDER BY r.request_order, BINARY t.TABLE_NAME",
        access_fields, requested, placeholders, placeholders
    );
    (
        sql,
        databases
            .iter()
            .chain(databases.iter())
            .chain(databases.iter())
            .map(|name| mysql_async::Value::from(name.as_str()))
            .collect(),
    )
}

struct MySqlCatalogRow {
    request_order: usize,
    visible_database: Option<String>,
    name: Option<String>,
    engine: Option<String>,
    rows: Option<u64>,
    data_length: Option<u64>,
    index_length: Option<u64>,
    comment: Option<String>,
}

fn map_mysql_catalog_rows(
    databases: &[String],
    rows: Vec<MySqlCatalogRow>,
) -> Result<Vec<DatabaseTableList>, String> {
    let mut mapped = Vec::new();
    for row in rows {
        let database = databases
            .get(row.request_order)
            .ok_or_else(|| "目录查询返回了无效的请求序号".to_string())?;
        if row.visible_database.is_none() {
            return Err(format!("数据库 {} 不存在或无权访问", database));
        }
        if let Some(name) = row.name {
            mapped.push((
                database.clone(),
                TableInfo {
                    name,
                    table_type: if row.engine.is_some() {
                        "TABLE"
                    } else {
                        "VIEW"
                    }
                    .to_string(),
                    engine: row.engine,
                    rows: row.rows,
                    data_length: row.data_length,
                    index_length: row.index_length,
                    comment: row.comment.unwrap_or_default(),
                },
            ));
        }
    }
    group_tables(databases, mapped)
}

/// INFORMATION_SCHEMA 与 SHOW TABLE STATUS 都按表权限过滤；SCHEMATA 不可见时整批失败。
/// MySQL 8 的空目录还须核验库操作权限：整批至多补充一次有效授权读取。
pub(crate) async fn list_mysql_tables_batch(
    pool: &mysql_async::Pool,
    databases: &[String],
) -> Result<Vec<DatabaseTableList>, String> {
    let databases = normalize_databases(databases)?;
    if databases.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = get_conn_with_retry(pool).await?;
    // 来自握手，不增加探测 SQL；MariaDB 10/11 不引用 MySQL 专属变量。
    let version = conn.server_version();
    let verify_empty_access = matches!(version.0, 8 | 9);
    let (sql, params) = if verify_empty_access {
        mysql_catalog_query_with_access(&databases, Some(version >= (8, 0, 16)))
    } else {
        mysql_catalog_query(&databases)
    };
    let rows: Vec<mysql_async::Row> = conn
        .exec(sql, params)
        .await
        .map_err(|e| format!("查询表列表失败: {}", e))?;
    let access_modes = if verify_empty_access {
        Some((
            rows.first()
                .and_then(|row| row.get::<u8, _>("mysql_access_lowercase"))
                .ok_or("无法验证空目录访问权限：缺少大小写模式")?
                != 0,
            rows.first()
                .and_then(|row| row.get::<u8, _>("mysql_access_literal"))
                .ok_or("无法验证空目录访问权限：缺少授权匹配模式")?
                != 0,
        ))
    } else {
        None
    };
    let rows = rows
        .into_iter()
        .map(|row| MySqlCatalogRow {
            request_order: row.get::<u64, _>("request_order").unwrap_or(u64::MAX) as usize,
            visible_database: row.get("visible_database").flatten(),
            name: row.get("name").flatten(),
            engine: row.get("engine").flatten(),
            rows: row.get("rows_est").flatten(),
            data_length: row.get("data_length").flatten(),
            index_length: row.get("index_length").flatten(),
            comment: row.get("comment").flatten(),
        })
        .collect();
    let groups = map_mysql_catalog_rows(&databases, rows)?;
    if let Some((lowercase, literal)) = access_modes {
        let empty_databases = groups
            .iter()
            .filter(|group| group.tables.is_empty())
            .map(|group| group.database.as_str())
            .collect::<Vec<_>>();
        if !empty_databases.is_empty() {
            // 裸 SHOW GRANTS 在同一连接聚合当前启用角色及 partial revoke。
            // 不按库循环查询，不缓存权限；解析失败明确报错，不伪装空目录。
            let grants: Vec<String> = conn
                .query("SHOW GRANTS")
                .await
                .map_err(|_| "无法验证空目录访问权限：读取当前有效授权失败".to_string())?;
            mysql_catalog_access::validate_empty_databases(
                &grants,
                &empty_databases,
                lowercase,
                literal,
            )?;
        }
    }
    Ok(groups)
}

/// 获取表结构 (列信息)
#[tauri::command]
pub async fn get_table_structure(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
) -> Result<Vec<ColumnInfo>, String> {
    let pool_handle = {
        let mut manager = state.connection_manager.lock().await;
        manager.get_database_pool_and_touch(&conn_id)?
    };

    let pool = match pool_handle {
        DatabasePoolHandle::MySql(pool) => pool,
        DatabasePoolHandle::Postgres(handle) => {
            return postgres::get_table_structure(&handle.pool, &database, &table).await;
        }
        DatabasePoolHandle::Sqlite(handle) => {
            return sqlite::get_table_structure(&handle.pool, &database, &table).await;
        }
        DatabasePoolHandle::SqlServer(handle) => {
            return sqlserver::get_table_structure(&handle.pool, &database, &table).await;
        }
        DatabasePoolHandle::ClickHouse(handle) => {
            return clickhouse::get_table_structure(&handle.client, &database, &table).await;
        }
    };

    let mut conn = get_conn_with_retry(&pool).await?;

    // 使用 SHOW FULL COLUMNS 获取完整列信息 (包含注释)
    let query = format!(
        "SHOW FULL COLUMNS FROM {}.{}",
        esc_id(&database),
        esc_id(&table)
    );
    let rows: Vec<mysql_async::Row> = conn
        .query(&query)
        .await
        .map_err(|e| format!("查询表结构失败: {}", e))?;

    let columns: Vec<ColumnInfo> = rows
        .iter()
        .map(|row| {
            // 注意: row.get::<String, _> 遇到 NULL 会 panic
            // 必须使用 row.get::<Option<String>, _> 来安全处理 NULL 值
            let nullable_str: String = row
                .get::<Option<String>, _>("Null")
                .flatten()
                .unwrap_or_default();
            ColumnInfo {
                name: row
                    .get::<Option<String>, _>("Field")
                    .flatten()
                    .unwrap_or_default(),
                column_type: row
                    .get::<Option<String>, _>("Type")
                    .flatten()
                    .unwrap_or_default(),
                nullable: nullable_str == "YES",
                key: row
                    .get::<Option<String>, _>("Key")
                    .flatten()
                    .unwrap_or_default(),
                default_value: row.get::<Option<String>, _>("Default").flatten(),
                extra: row
                    .get::<Option<String>, _>("Extra")
                    .flatten()
                    .unwrap_or_default(),
                comment: row
                    .get::<Option<String>, _>("Comment")
                    .flatten()
                    .unwrap_or_default(),
            }
        })
        .collect();

    Ok(columns)
}

/// 批量获取 SQL 补全元数据：数据库/schema、表、列。
#[tauri::command]
pub async fn get_sql_completion_metadata(
    state: State<'_, AppState>,
    conn_id: String,
    database: Option<String>,
) -> Result<SqlCompletionMetadata, String> {
    let pool_handle = {
        let mut manager = state.connection_manager.lock().await;
        manager.get_database_pool_and_touch(&conn_id)?
    };

    let database = database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    match pool_handle {
        DatabasePoolHandle::Postgres(handle) => {
            let databases = postgres::list_schemas(&handle.pool).await?;
            let Some(schema) = database else {
                return Ok(SqlCompletionMetadata {
                    databases,
                    tables: Vec::new(),
                    columns: Vec::new(),
                });
            };

            let client = postgres::get_client_with_retry(&handle.pool).await?;
            let rows = client
                .query(
                    "SELECT c.relname AS table_name, \
                            a.attname AS column_name, \
                            pg_catalog.format_type(a.atttypid, a.atttypmod) AS column_type \
                     FROM pg_catalog.pg_class c \
                     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                     LEFT JOIN pg_catalog.pg_attribute a \
                            ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
                     WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
                     ORDER BY c.relname, a.attnum",
                    &[&schema],
                )
                .await
                .map_err(|e| format!("查询 SQL 补全元数据失败: {}", e))?;

            let mut seen_tables = BTreeSet::new();
            let mut tables = Vec::new();
            let mut columns = Vec::new();

            for row in rows {
                let table_name: String = row.get("table_name");
                if seen_tables.insert(table_name.clone()) {
                    tables.push(SqlCompletionTable {
                        name: table_name.clone(),
                    });
                }
                let column_name: Option<String> = row.get("column_name");
                if let Some(name) = column_name {
                    columns.push(SqlCompletionColumn {
                        table: table_name,
                        name,
                        data_type: row.get("column_type"),
                    });
                }
            }

            Ok(SqlCompletionMetadata {
                databases,
                tables,
                columns,
            })
        }
        DatabasePoolHandle::MySql(pool) => {
            let mut conn = get_conn_with_retry(&pool).await?;
            let databases: Vec<String> = conn
                .query("SHOW DATABASES")
                .await
                .map_err(|e| format!("查询数据库列表失败: {}", e))?;

            let Some(db) = database else {
                return Ok(SqlCompletionMetadata {
                    databases,
                    tables: Vec::new(),
                    columns: Vec::new(),
                });
            };

            let rows: Vec<mysql_async::Row> = conn
                .exec(
                    "SELECT t.TABLE_NAME AS table_name, \
                            c.COLUMN_NAME AS column_name, \
                            c.COLUMN_TYPE AS column_type \
                     FROM information_schema.TABLES t \
                     LEFT JOIN information_schema.COLUMNS c \
                            ON c.TABLE_SCHEMA = t.TABLE_SCHEMA \
                           AND c.TABLE_NAME = t.TABLE_NAME \
                     WHERE t.TABLE_SCHEMA = :schema \
                     ORDER BY t.TABLE_NAME, c.ORDINAL_POSITION",
                    params! {
                        "schema" => &db,
                    },
                )
                .await
                .map_err(|e| format!("查询 SQL 补全元数据失败: {}", e))?;

            let mut seen_tables = BTreeSet::new();
            let mut tables = Vec::new();
            let mut columns = Vec::new();

            for row in rows {
                let table_name = row
                    .get::<Option<String>, _>("table_name")
                    .flatten()
                    .unwrap_or_default();
                if table_name.is_empty() {
                    continue;
                }
                if seen_tables.insert(table_name.clone()) {
                    tables.push(SqlCompletionTable {
                        name: table_name.clone(),
                    });
                }
                if let Some(name) = row.get::<Option<String>, _>("column_name").flatten() {
                    columns.push(SqlCompletionColumn {
                        table: table_name,
                        name,
                        data_type: row.get::<Option<String>, _>("column_type").flatten(),
                    });
                }
            }

            Ok(SqlCompletionMetadata {
                databases,
                tables,
                columns,
            })
        }
        DatabasePoolHandle::Sqlite(handle) => {
            sqlite::get_sql_completion_metadata(&handle.pool, database).await
        }
        DatabasePoolHandle::SqlServer(handle) => {
            sqlserver::get_sql_completion_metadata(&handle.pool, database).await
        }
        DatabasePoolHandle::ClickHouse(handle) => {
            clickhouse::get_sql_completion_metadata(&handle.client, database).await
        }
    }
}

/// 获取表的 CREATE TABLE/CREATE VIEW 语句
#[tauri::command]
pub async fn get_table_definition(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
) -> Result<String, String> {
    let pool_handle = {
        let mut manager = state.connection_manager.lock().await;
        manager.get_database_pool_and_touch(&conn_id)?
    };

    let pool = match pool_handle {
        DatabasePoolHandle::MySql(pool) => pool,
        DatabasePoolHandle::Postgres(handle) => {
            return postgres_ddl::get_table_definition(&handle.pool, &database, &table).await;
        }
        DatabasePoolHandle::Sqlite(_) => {
            return Err(DatabasePoolHandle::sqlite_unsupported_error());
        }
        DatabasePoolHandle::SqlServer(_) => {
            return Err(DatabasePoolHandle::sqlserver_unsupported_error());
        }
        DatabasePoolHandle::ClickHouse(_) => {
            return Err(DatabasePoolHandle::clickhouse_unsupported_error());
        }
    };

    let mut conn = get_conn_with_retry(&pool).await?;

    let query = format!("SHOW CREATE TABLE {}.{}", esc_id(&database), esc_id(&table));
    let rows: Vec<mysql_async::Row> = conn
        .query(&query)
        .await
        .map_err(|e| format!("查询表定义失败: {}", e))?;

    if let Some(row) = rows.first() {
        // 表返回 "Create Table"，视图返回 "Create View"
        let def: Option<String> = row.get::<Option<String>, _>("Create Table").flatten();
        if let Some(d) = def {
            return Ok(d);
        }
        let def: Option<String> = row.get::<Option<String>, _>("Create View").flatten();
        if let Some(d) = def {
            return Ok(d);
        }
        Err(format!("无法获取表 '{}' 的定义", table))
    } else {
        Err(format!("表 '{}' 不存在", table))
    }
}

/// 获取数据库信息 (字符集/排序规则)
#[tauri::command]
pub async fn get_database_info(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
) -> Result<DatabaseInfo, String> {
    let pool_handle = {
        let mut manager = state.connection_manager.lock().await;
        manager.get_database_pool_and_touch(&conn_id)?
    };

    let pool = match pool_handle {
        DatabasePoolHandle::MySql(pool) => pool,
        DatabasePoolHandle::Postgres(_handle) => {
            // PostgreSQL 的 schema 没有独立的字符集/排序规则概念，
            // 这些是数据库（cluster database）级别的设置；返回空字符串占位，
            // 前端会根据 capability 不展示字符集字段。
            return Ok(DatabaseInfo {
                name: database,
                character_set: String::new(),
                collation: String::new(),
            });
        }
        DatabasePoolHandle::Sqlite(_) => {
            return Err(DatabasePoolHandle::sqlite_unsupported_error());
        }
        DatabasePoolHandle::SqlServer(_) => {
            return Err(DatabasePoolHandle::sqlserver_unsupported_error());
        }
        DatabasePoolHandle::ClickHouse(_) => {
            return Ok(DatabaseInfo {
                name: database,
                character_set: String::new(),
                collation: String::new(),
            });
        }
    };

    let mut conn = get_conn_with_retry(&pool).await?;

    let query = format!(
        "SELECT SCHEMA_NAME, DEFAULT_CHARACTER_SET_NAME, DEFAULT_COLLATION_NAME \
         FROM INFORMATION_SCHEMA.SCHEMATA WHERE SCHEMA_NAME = {}",
        esc_str(&database)
    );

    let rows: Vec<mysql_async::Row> = conn
        .query(&query)
        .await
        .map_err(|e| format!("查询数据库信息失败: {}", e))?;

    let row = rows
        .first()
        .ok_or_else(|| format!("数据库 '{}' 不存在", database))?;

    Ok(DatabaseInfo {
        name: row
            .get::<Option<String>, _>("SCHEMA_NAME")
            .flatten()
            .unwrap_or_default(),
        character_set: row
            .get::<Option<String>, _>("DEFAULT_CHARACTER_SET_NAME")
            .flatten()
            .unwrap_or_default(),
        collation: row
            .get::<Option<String>, _>("DEFAULT_COLLATION_NAME")
            .flatten()
            .unwrap_or_default(),
    })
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

/// 重命名数据库 (创建新库 -> 迁移所有表 -> 删除旧库)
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
    let pool_handle = {
        let mut manager = state.connection_manager.lock().await;
        manager.get_database_pool_and_touch(&conn_id)?
    };

    let pool = match pool_handle {
        DatabasePoolHandle::MySql(pool) => pool,
        DatabasePoolHandle::Postgres(handle) => {
            return postgres::fetch_primary_keys(&handle.pool, &database, &table).await;
        }
        DatabasePoolHandle::Sqlite(handle) => {
            return sqlite::get_primary_keys(&handle.pool, &database, &table).await;
        }
        DatabasePoolHandle::SqlServer(handle) => {
            return sqlserver::fetch_edit_locator(&handle.pool, &database, &table).await;
        }
        DatabasePoolHandle::ClickHouse(handle) => {
            return clickhouse::fetch_primary_keys(&handle.client, &database, &table).await;
        }
    };

    let mut conn = get_conn_with_retry(&pool).await?;

    let query = format!(
        "SELECT COLUMN_NAME FROM INFORMATION_SCHEMA.COLUMNS \
         WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {} AND COLUMN_KEY = 'PRI' \
         ORDER BY ORDINAL_POSITION",
        esc_str(&database),
        esc_str(&table)
    );

    let pk_columns: Vec<String> = conn
        .query(&query)
        .await
        .map_err(|e| format!("查询主键信息失败: {}", e))?;

    Ok(pk_columns)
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
fn validate_create_table_request(request: &CreateTableRequest) -> Result<(), String> {
    if request.columns.is_empty() {
        return Err("至少需要定义一个列".to_string());
    }
    for column in &request.columns {
        validate_column_type(&column.column_type)?;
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
            validate_create_table_request(&request)?;
            let adapter = state
                .connection_manager
                .lock()
                .await
                .get_adapter_for_write(&conn_id)?;
            adapter.create_table(&database, &request).await
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::db::mysql_ddl::build_column_definition;
    use crate::db_ws::models::types::{
        AddColumnRequest, AlterColumnPlacement, AlterColumnRequest, CreateTableColumnDef,
    };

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
    fn test_get_primary_keys_sql_format() {
        let db = "myapp";
        let table = "users";
        let sql = format!(
            "SELECT COLUMN_NAME FROM INFORMATION_SCHEMA.COLUMNS \
             WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {} AND COLUMN_KEY = 'PRI' \
             ORDER BY ORDINAL_POSITION",
            esc_str(db),
            esc_str(table)
        );
        assert!(sql.contains("TABLE_SCHEMA = 'myapp'"));
        assert!(sql.contains("TABLE_NAME = 'users'"));
        assert!(sql.contains("COLUMN_KEY = 'PRI'"));
    }

    #[test]
    fn test_alter_column_modify_sql_format() {
        let db = "myapp";
        let table = "users";
        let request = AlterColumnRequest {
            old_name: "name".to_string(),
            new_name: "name".to_string(),
            column_type: "varchar(128)".to_string(),
            nullable: false,
            default_value: None,
            extra: "".to_string(),
            comment: "用户名".to_string(),
            is_primary: Some(false),
            column_placement: None,
        };
        let col_def = build_column_definition(
            &request.column_type,
            request.nullable,
            &request.default_value,
            &request.extra,
            &request.comment,
        );
        let position_sql = match &request.column_placement {
            None => String::new(),
            Some(AlterColumnPlacement::First) => " FIRST".to_string(),
            Some(AlterColumnPlacement::After { column }) => format!(" AFTER {}", esc_id(column)),
        };
        let sql = format!(
            "ALTER TABLE `{}`.`{}` MODIFY COLUMN `{}` {}{}",
            db, table, request.old_name, col_def, position_sql
        );
        assert_eq!(
            sql,
            "ALTER TABLE `myapp`.`users` MODIFY COLUMN `name` varchar(128) NOT NULL COMMENT '用户名'"
        );
    }

    #[test]
    fn test_alter_column_modify_sql_with_first_position() {
        let db = "myapp";
        let table = "users";
        let request = AlterColumnRequest {
            old_name: "name".to_string(),
            new_name: "name".to_string(),
            column_type: "varchar(128)".to_string(),
            nullable: false,
            default_value: None,
            extra: "".to_string(),
            comment: "用户名".to_string(),
            is_primary: Some(false),
            column_placement: Some(AlterColumnPlacement::First),
        };
        let col_def = build_column_definition(
            &request.column_type,
            request.nullable,
            &request.default_value,
            &request.extra,
            &request.comment,
        );
        let position_sql = match &request.column_placement {
            None => String::new(),
            Some(AlterColumnPlacement::First) => " FIRST".to_string(),
            Some(AlterColumnPlacement::After { column }) => format!(" AFTER {}", esc_id(column)),
        };
        let sql = format!(
            "ALTER TABLE `{}`.`{}` MODIFY COLUMN `{}` {}{}",
            db, table, request.old_name, col_def, position_sql
        );
        assert_eq!(
            sql,
            "ALTER TABLE `myapp`.`users` MODIFY COLUMN `name` varchar(128) NOT NULL COMMENT '用户名' FIRST"
        );
    }

    #[test]
    fn test_alter_column_change_sql_format() {
        let db = "myapp";
        let table = "users";
        let request = AlterColumnRequest {
            old_name: "username".to_string(),
            new_name: "user_name".to_string(),
            column_type: "varchar(128)".to_string(),
            nullable: true,
            default_value: Some("guest".to_string()),
            extra: "".to_string(),
            comment: "".to_string(),
            is_primary: None,
            column_placement: None,
        };
        let col_def = build_column_definition(
            &request.column_type,
            request.nullable,
            &request.default_value,
            &request.extra,
            &request.comment,
        );
        let sql = format!(
            "ALTER TABLE `{}`.`{}` CHANGE COLUMN `{}` `{}` {}",
            db, table, request.old_name, request.new_name, col_def
        );
        assert_eq!(
            sql,
            "ALTER TABLE `myapp`.`users` CHANGE COLUMN `username` `user_name` varchar(128) NULL DEFAULT 'guest'"
        );
    }

    #[test]
    fn test_add_column_sql_format() {
        let db = "myapp";
        let table = "users";
        let request = AddColumnRequest {
            name: "email".to_string(),
            column_type: "varchar(255)".to_string(),
            nullable: true,
            default_value: None,
            extra: "".to_string(),
            comment: "邮箱".to_string(),
            after_column: Some("username".to_string()),
        };
        let col_def = build_column_definition(
            &request.column_type,
            request.nullable,
            &request.default_value,
            &request.extra,
            &request.comment,
        );
        let position = match &request.after_column {
            Some(after) => format!(" AFTER `{}`", after),
            None => String::new(),
        };
        let sql = format!(
            "ALTER TABLE `{}`.`{}` ADD COLUMN `{}` {}{}",
            db, table, request.name, col_def, position
        );
        assert_eq!(
            sql,
            "ALTER TABLE `myapp`.`users` ADD COLUMN `email` varchar(255) NULL COMMENT '邮箱' AFTER `username`"
        );
    }

    #[test]
    fn test_add_column_at_end_sql_format() {
        let db = "myapp";
        let table = "users";
        let request = AddColumnRequest {
            name: "created_at".to_string(),
            column_type: "datetime".to_string(),
            nullable: false,
            default_value: Some("CURRENT_TIMESTAMP".to_string()),
            extra: "".to_string(),
            comment: "创建时间".to_string(),
            after_column: None,
        };
        let col_def = build_column_definition(
            &request.column_type,
            request.nullable,
            &request.default_value,
            &request.extra,
            &request.comment,
        );
        let position = match &request.after_column {
            Some(after) => format!(" AFTER `{}`", after),
            None => String::new(),
        };
        let sql = format!(
            "ALTER TABLE `{}`.`{}` ADD COLUMN `{}` {}{}",
            db, table, request.name, col_def, position
        );
        assert_eq!(
            sql,
            "ALTER TABLE `myapp`.`users` ADD COLUMN `created_at` datetime NOT NULL DEFAULT CURRENT_TIMESTAMP COMMENT '创建时间'"
        );
    }

    #[test]
    fn test_drop_column_sql_format() {
        let db = "myapp";
        let table = "users";
        let column_name = "old_field";
        let sql = format!(
            "ALTER TABLE `{}`.`{}` DROP COLUMN `{}`",
            db, table, column_name
        );
        assert_eq!(sql, "ALTER TABLE `myapp`.`users` DROP COLUMN `old_field`");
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
            validate_create_table_request(&request),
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
        assert!(validate_create_table_request(&request).is_err());
        request.columns[0].column_type = "int".to_string();
        assert!(validate_create_table_request(&request).is_ok());
    }
}
