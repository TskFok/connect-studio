//! 建表、改列、重命名、清空等 DDL。

use crate::db_ws::db::sql_tokens::sql_tokens;
use crate::db_ws::db::sql_utils::{
    is_numeric_default, sqlite_id, sqlite_str, validate_column_type,
};
use crate::db_ws::models::types::{AddColumnRequest, CreateTableRequest, DatabaseType};
use deadpool_sqlite::Pool;

use super::*;

pub fn build_sqlite_column_definition(
    column_type: &str,
    nullable: bool,
    default_value: &Option<String>,
) -> Result<String, String> {
    validate_column_type(DatabaseType::Sqlite, column_type)?;
    let mut parts = vec![column_type.trim().to_string()];
    if !nullable {
        parts.push("NOT NULL".to_string());
    }
    if let Some(default) = default_value.as_deref().map(str::trim) {
        if !default.is_empty() {
            parts.push(format!("DEFAULT {}", sqlite_default_sql(default)?));
        }
    }
    Ok(parts.join(" "))
}

/// 用户填写的默认值对应的 SQL：关键字、数字、字面量和表达式按 SQL 解析，其余视为文本并加上引号。
/// 非常量默认值能否用于 `ADD COLUMN` 由 SQLite 判断并报错。
pub(in crate::db_ws::db) fn sqlite_default_sql(default: &str) -> Result<String, String> {
    if default.contains(';')
        || default.contains("--")
        || default.contains("/*")
        || default.contains("*/")
    {
        return Err("SQLite 默认值包含非法字符".to_string());
    }
    let upper = default.to_uppercase();
    let raw = upper == "NULL"
        || upper == "TRUE"
        || upper == "FALSE"
        || upper.starts_with("CURRENT_TIMESTAMP")
        || upper.starts_with("CURRENT_DATE")
        || upper.starts_with("CURRENT_TIME")
        || is_numeric_default(default)
        || is_blob_literal(default)
        || is_string_literal(default)
        || is_parenthesized(default);
    if raw {
        Ok(default.to_string())
    } else if is_function_call(default) {
        // SQLite 要求函数调用放在括号里。
        Ok(format!("({default})"))
    } else {
        Ok(sqlite_str(default))
    }
}

/// 首尾为单引号，且中间的单引号都已双写。
fn is_string_literal(value: &str) -> bool {
    value
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
        .is_some_and(|inner| !inner.replace("''", "").contains('\''))
}

/// 形如 `x'01AB'` 的二进制字面量。
fn is_blob_literal(value: &str) -> bool {
    value
        .strip_prefix(['x', 'X'])
        .and_then(|rest| rest.strip_prefix('\''))
        .and_then(|rest| rest.strip_suffix('\''))
        .is_some_and(|hex| hex.len() % 2 == 0 && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

/// 形如 `datetime('now')` 的单个函数调用。
fn is_function_call(value: &str) -> bool {
    let Some(open) = value.find('(') else {
        return false;
    };
    let (name, arguments) = value.split_at(open);
    name.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_alphanumeric() || c == '_')
        && is_parenthesized(arguments)
}

/// 是否恰好为一对括号及其中的内容。
fn is_parenthesized(text: &str) -> bool {
    let mut depth = 0usize;
    for token in sql_tokens(text, false) {
        match token.text {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 {
            return token.is(")") && token.end == text.len();
        }
    }
    false
}

pub fn build_create_table_sql(
    database: &str,
    request: &CreateTableRequest,
) -> Result<String, String> {
    if request.columns.is_empty() {
        return Err("至少需要定义一个列".to_string());
    }
    let mut parts = request
        .columns
        .iter()
        .map(|column| {
            let def = build_sqlite_column_definition(
                &column.column_type,
                column.nullable,
                &column.default_value,
            )?;
            Ok(format!("  {} {}", sqlite_id(&column.name), def))
        })
        .collect::<Result<Vec<_>, String>>()?;
    if !request.primary_keys.is_empty() {
        let pk_cols = request
            .primary_keys
            .iter()
            .map(|column| sqlite_id(column))
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(format!("  PRIMARY KEY ({})", pk_cols));
    }
    Ok(format!(
        "CREATE TABLE {}.{} (\n{}\n)",
        sqlite_id(database),
        sqlite_id(&request.table_name),
        parts.join(",\n")
    ))
}

pub async fn create_table(
    pool: &Pool,
    database: &str,
    request: &CreateTableRequest,
) -> Result<(), String> {
    let sql = build_create_table_sql(database, request)?;
    execute_ddl(pool, "新建表", sql).await
}

pub fn build_add_column_sql(
    database: &str,
    table: &str,
    request: &AddColumnRequest,
) -> Result<String, String> {
    let def = build_sqlite_column_definition(
        &request.column_type,
        request.nullable,
        &request.default_value,
    )?;
    Ok(format!(
        "ALTER TABLE {}.{} ADD COLUMN {} {}",
        sqlite_id(database),
        sqlite_id(table),
        sqlite_id(&request.name),
        def
    ))
}

pub async fn add_column(
    pool: &Pool,
    database: &str,
    table: &str,
    request: &AddColumnRequest,
) -> Result<(), String> {
    let sql = build_add_column_sql(database, table, request)?;
    execute_table_ddl(pool, "新增列", database, table, sql).await
}

pub async fn drop_column(
    pool: &Pool,
    database: &str,
    table: &str,
    column_name: &str,
) -> Result<(), String> {
    let sql = format!(
        "ALTER TABLE {}.{} DROP COLUMN {}",
        sqlite_id(database),
        sqlite_id(table),
        sqlite_id(column_name)
    );
    execute_table_ddl(pool, "删除列", database, table, sql).await
}

pub async fn drop_table(pool: &Pool, database: &str, table: &str) -> Result<(), String> {
    let sql = format!("DROP TABLE {}.{}", sqlite_id(database), sqlite_id(table));
    execute_table_ddl(pool, "删除表", database, table, sql).await
}

pub fn build_rename_table_sql(database: &str, old_name: &str, new_name: &str) -> String {
    format!(
        "ALTER TABLE {}.{} RENAME TO {}",
        sqlite_id(database),
        sqlite_id(old_name),
        sqlite_id(new_name)
    )
}

pub async fn rename_table(
    pool: &Pool,
    database: &str,
    old_name: &str,
    new_name: &str,
) -> Result<(), String> {
    let sql = build_rename_table_sql(database, old_name, new_name);
    execute_table_ddl(pool, "重命名表", database, old_name, sql).await
}

pub async fn truncate_table(pool: &Pool, database: &str, table: &str) -> Result<(), String> {
    let sql = format!("DELETE FROM {}.{}", sqlite_id(database), sqlite_id(table));
    execute_table_ddl(pool, "清空表", database, table, sql).await
}

pub(super) async fn execute_ddl(pool: &Pool, action: &str, sql: String) -> Result<(), String> {
    let action = action.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| {
        conn.execute(&sql, [])
            .map(|_| ())
            .map_err(|e| format!("{}失败: {}", action, e))
    })
    .await
    .map_err(|e| format!("SQLite DDL 任务失败: {}", e))?
}

/// 在同一事务内依次执行；任一语句失败时全部回滚。
pub(in crate::db_ws) async fn execute_ddl_transaction(
    pool: &Pool,
    action: &str,
    sqls: Vec<String>,
) -> Result<(), String> {
    let action = action.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| {
        let mut run = || {
            let tx = conn.transaction()?;
            for sql in &sqls {
                tx.execute(sql, [])?;
            }
            tx.commit()
        };
        run().map_err(|e: rusqlite::Error| format!("{}失败: {}", action, e))
    })
    .await
    .map_err(|e| format!("SQLite DDL 任务失败: {}", e))?
}

pub(super) async fn execute_table_ddl(
    pool: &Pool,
    action: &str,
    database: &str,
    table: &str,
    sql: String,
) -> Result<(), String> {
    let action = action.to_string();
    let database = database.to_string();
    let table = table.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| {
        ensure_not_view(conn, &database, &table)?;
        conn.execute(&sql, [])
            .map(|_| ())
            .map_err(|e| format!("{}失败: {}", action, e))
    })
    .await
    .map_err(|e| format!("SQLite DDL 任务失败: {}", e))?
}
