//! MySQL 目录与表结构的只读查询，以及连接探活。

mod catalog_access;

#[cfg(test)]
mod batch_tests;

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::metadata_batch::{group_tables, normalize_databases};
use crate::db_ws::db::sql_utils::{esc_id, esc_str};
use crate::db_ws::models::types::{
    ColumnInfo, DatabaseInfo, DatabaseTableList, SqlCompletionColumn, SqlCompletionMetadata,
    SqlCompletionTable, TableInfo,
};
use mysql_async::params;
use mysql_async::prelude::*;
use mysql_async::{Conn, Pool};
use std::collections::BTreeSet;
use std::time::Duration;

/// 带超时的 `SELECT 1` 存活探测。
pub async fn ping_pool(pool: &Pool) -> bool {
    let probe = async {
        let mut conn = pool.get_conn().await.map_err(|e| e.to_string())?;
        let _: Vec<i64> = conn.query("SELECT 1").await.map_err(|e| e.to_string())?;
        Ok::<(), String>(())
    };

    matches!(
        tokio::time::timeout(Duration::from_secs(3), probe).await,
        Ok(Ok(()))
    )
}

/// 获取数据库列表。
pub async fn list_databases(pool: &Pool) -> Result<Vec<String>, String> {
    let mut conn = get_conn_with_retry(pool).await?;
    list_databases_on_conn(&mut conn).await
}

async fn list_databases_on_conn(conn: &mut mysql_async::Conn) -> Result<Vec<String>, String> {
    conn.query("SHOW DATABASES")
        .await
        .map_err(|e| format!("查询数据库列表失败: {}", e))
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
pub(crate) async fn list_tables_batch(
    pool: &Pool,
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
            catalog_access::validate_empty_databases(
                &grants,
                &empty_databases,
                lowercase,
                literal,
            )?;
        }
    }
    Ok(groups)
}

/// 获取表结构 (列信息)。
pub async fn get_table_structure(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>, String> {
    let mut conn = get_conn_with_retry(pool).await?;

    // 使用 SHOW FULL COLUMNS 获取完整列信息 (包含注释)
    let query = format!(
        "SHOW FULL COLUMNS FROM {}.{}",
        esc_id(database),
        esc_id(table)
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

/// 获取 SQL 补全元数据：数据库、表、列。
pub async fn get_sql_completion_metadata(
    pool: &Pool,
    database: Option<String>,
) -> Result<SqlCompletionMetadata, String> {
    let mut conn = get_conn_with_retry(pool).await?;
    let databases = list_databases_on_conn(&mut conn).await?;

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

/// 获取表的 CREATE TABLE/CREATE VIEW 语句。
pub async fn get_table_definition(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<String, String> {
    let mut conn = get_conn_with_retry(pool).await?;

    let query = format!("SHOW CREATE TABLE {}.{}", esc_id(database), esc_id(table));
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

/// 获取数据库的字符集和排序规则。
pub async fn get_database_info(pool: &Pool, database: &str) -> Result<DatabaseInfo, String> {
    let mut conn = get_conn_with_retry(pool).await?;

    let query = format!(
        "SELECT SCHEMA_NAME, DEFAULT_CHARACTER_SET_NAME, DEFAULT_COLLATION_NAME \
         FROM INFORMATION_SCHEMA.SCHEMATA WHERE SCHEMA_NAME = {}",
        esc_str(database)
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

/// 获取表的主键列。
pub async fn fetch_primary_keys(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<Vec<String>, String> {
    let mut conn = get_conn_with_retry(pool).await?;
    fetch_primary_keys_on_conn(&mut conn, database, table).await
}

/// 在已借出的连接上按主键中的顺序获取表的主键列。
pub async fn fetch_primary_keys_on_conn(
    conn: &mut Conn,
    database: &str,
    table: &str,
) -> Result<Vec<String>, String> {
    let columns = fetch_key_and_bit_columns_on_conn(conn, database, table).await?;
    Ok(columns
        .into_iter()
        .filter(|(_, _, is_key)| *is_key)
        .map(|(name, _, _)| name)
        .collect())
}

/// 写入行时需要了解的列：按主键中的顺序排列的主键列，以及值需要转换的 BIT 列。
/// 依次为列名、数据类型和是否为主键列。
/// 没有主键时，MySQL 把非空的单列唯一键也标为 `PRI`，它不在 PRIMARY 约束中。
pub async fn fetch_key_and_bit_columns_on_conn(
    conn: &mut Conn,
    database: &str,
    table: &str,
) -> Result<Vec<(String, String, bool)>, String> {
    let query = format!(
        "SELECT c.COLUMN_NAME, c.DATA_TYPE, c.COLUMN_KEY = 'PRI' FROM INFORMATION_SCHEMA.COLUMNS c \
         LEFT JOIN INFORMATION_SCHEMA.KEY_COLUMN_USAGE k ON k.TABLE_SCHEMA = c.TABLE_SCHEMA \
          AND k.TABLE_NAME = c.TABLE_NAME AND k.COLUMN_NAME = c.COLUMN_NAME AND k.CONSTRAINT_NAME = 'PRIMARY' \
         WHERE c.TABLE_SCHEMA = {} AND c.TABLE_NAME = {} \
          AND (c.COLUMN_KEY = 'PRI' OR c.DATA_TYPE = 'bit') \
         ORDER BY k.ORDINAL_POSITION, c.ORDINAL_POSITION",
        esc_str(database),
        esc_str(table)
    );

    conn.query(&query)
        .await
        .map_err(|e| format!("查询主键信息失败: {}", e))
}
