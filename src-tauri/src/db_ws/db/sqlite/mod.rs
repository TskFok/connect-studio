//! SQLite 适配器：连接池、值转换与各子模块共享的辅助函数。

pub use crate::db_ws::db::batch_update::RowUpdate as SqliteRowUpdate;
use crate::db_ws::db::sql_utils::{sqlite_id, validate_where_clause};
use crate::db_ws::db::table_query::TableQueryCancellation;
use crate::db_ws::models::types::ConnectionConfig;
use deadpool_sqlite::{Config as SqliteConfig, Object as SqliteObject, Pool, Runtime};
use rusqlite::types::ValueRef;
use rusqlite::OptionalExtension;
use serde_json::Value as JsonValue;
use std::path::Path;

mod data;
mod ddl;
mod foreign_keys;
mod metadata;
mod script;
mod sql;
#[cfg(test)]
mod tests;
mod triggers;
mod virtual_tables;

pub use data::*;
pub use ddl::*;
pub use foreign_keys::*;
pub use metadata::*;
pub use script::*;
pub use sql::*;
pub use triggers::*;
pub(in crate::db_ws::db) use virtual_tables::unquoted;

const JS_MAX_SAFE_INTEGER: i64 = 9007199254740991;
const JS_MIN_SAFE_INTEGER: i64 = -9007199254740991;
const SQLITE_NO_PRIMARY_KEY_EDIT_ERROR: &str = "SQLite 表没有主键，无法安全定位要修改的行";
const SQLITE_VIEW_TABLE_OPERATION_ERROR: &str = "SQLite 视图不支持该表操作";

#[derive(Clone)]
pub struct SqlitePoolHandle {
    pub pool: Pool,
}

pub fn sqlite_path_from_config(config: &ConnectionConfig) -> Result<String, String> {
    let path = config
        .sqlite_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "SQLite 连接需要选择数据库文件".to_string())?;
    Ok(path.to_string())
}

pub fn build_sqlite_pool(config: &ConnectionConfig) -> Result<SqlitePoolHandle, String> {
    let path = sqlite_path_from_config(config)?;
    if !Path::new(&path).exists() {
        return Err("SQLite 数据库文件不存在".to_string());
    }
    let cfg = SqliteConfig::new(path);
    let pool = cfg
        .create_pool(Runtime::Tokio1)
        .map_err(|e| format!("构造 SQLite 连接池失败: {}", e))?;
    Ok(SqlitePoolHandle { pool })
}

/// 关闭连接池，并等待空闲连接真正释放数据库文件。
///
/// deadpool 丢弃连接时只把关闭动作交给后台阻塞线程，`Pool::close` 返回时文件可能仍被打开，
/// 此时 Windows 会拒绝删除或移动数据库文件。借出中的连接不在等待范围内，归还后由后台线程关闭。
pub async fn close_pool(pool: &Pool) -> Result<(), String> {
    let idle = pool.retain(|_, _| false).removed;
    pool.close();
    let mut result = Ok(());
    for connection in idle {
        let closed = connection
            .interact(close_connection)
            .await
            .map_err(|e| format!("SQLite 关闭任务失败: {}", e))
            .and_then(|closed| closed.map_err(|e| format!("关闭 SQLite 连接失败: {}", e)));
        result = result.and(closed);
    }
    result
}

/// 在阻塞线程内同步关闭连接。interact 只提供可变引用，因此换入内存库以取得所有权。
fn close_connection(connection: &mut rusqlite::Connection) -> rusqlite::Result<()> {
    let placeholder = rusqlite::Connection::open_in_memory()?;
    std::mem::replace(connection, placeholder)
        .close()
        .map_err(|(_, error)| error)
}

pub async fn test_pool(pool: &Pool) -> Result<(), String> {
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(|conn| {
        conn.query_row("SELECT 1", [], |_row| Ok(()))
            .map_err(|e| format!("查询测试失败: {}", e))
    })
    .await
    .map_err(|e| format!("SQLite 连接任务失败: {}", e))?
}

pub async fn ping_pool(pool: &Pool) -> bool {
    tokio::time::timeout(std::time::Duration::from_secs(3), test_pool(pool))
        .await
        .is_ok_and(|r| r.is_ok())
}

pub async fn list_databases(pool: &Pool) -> Result<Vec<String>, String> {
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(|conn| {
        let mut stmt = conn
            .prepare("PRAGMA database_list")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    })
    .await
    .map_err(|e| format!("SQLite 查询任务失败: {}", e))?
}

/// 无穷大的显示内容，也是 SQLite 表示无穷大的数值写法。
///
/// REAL、NUMERIC、INTEGER 列会把写入或参与比较的这段文本转换为无穷大，不会存有同样的文本，
/// 因此写回、定位和生成的 SQL 都可以按普通文本处理；TEXT 列只存文本，内容保持不变。
/// 没有类型的列不做转换，与超出安全范围的整数一样，写回后是文本。
const INFINITY_LITERAL: &str = "9e999";

pub fn sqlite_value_to_json(value: ValueRef<'_>) -> JsonValue {
    match value {
        ValueRef::Null => JsonValue::Null,
        ValueRef::Integer(i) => {
            if (JS_MIN_SAFE_INTEGER..=JS_MAX_SAFE_INTEGER).contains(&i) {
                serde_json::json!(i)
            } else {
                JsonValue::String(i.to_string())
            }
        }
        // JSON 没有无穷大，直接转换会变成 null，与真正的 NULL 无法区分。
        ValueRef::Real(f64::INFINITY) => JsonValue::String(INFINITY_LITERAL.to_string()),
        ValueRef::Real(f64::NEG_INFINITY) => JsonValue::String(format!("-{INFINITY_LITERAL}")),
        ValueRef::Real(n) => serde_json::json!(n),
        ValueRef::Text(bytes) => JsonValue::String(match std::str::from_utf8(bytes) {
            Ok(text) => text.to_string(),
            Err(_) => format!("{INVALID_TEXT_PREFIX}{}{INVALID_TEXT_SUFFIX}", bytes.len()),
        }),
        ValueRef::Blob(bytes) => JsonValue::String(format!("[binary {} bytes]", bytes.len())),
    }
}

/// SQLite 不检查文本编码。不是有效 UTF-8 的文本显示为 `[非 UTF-8 文本 N 字节]`，
/// 前端 `useInsertStatementOutput` 按同样的格式识别。
const INVALID_TEXT_PREFIX: &str = "[非 UTF-8 文本 ";
const INVALID_TEXT_SUFFIX: &str = " 字节]";

/// 占位内容不是原始数据：写回会覆盖原文，用作主键也找不到原来的行。
fn reject_invalid_text_placeholders<'a>(
    values: impl IntoIterator<Item = &'a JsonValue>,
) -> Result<(), String> {
    let contains_placeholder = |text: &str| {
        text.split(INVALID_TEXT_PREFIX).skip(1).any(|rest| {
            let digits = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            digits.len() < rest.len() && digits.starts_with(INVALID_TEXT_SUFFIX)
        })
    };
    if values
        .into_iter()
        .filter_map(JsonValue::as_str)
        .any(contains_placeholder)
    {
        return Err(
            "内容包含「[非 UTF-8 文本 N 字节]」占位符，它不是原始数据，不能写回或用来定位行；请改用 SQL 编辑器处理"
                .to_string(),
        );
    }
    Ok(())
}

pub fn build_order_by_sql(fields: &[(&str, &str)]) -> String {
    if fields.is_empty() {
        return String::new();
    }
    let mut parts = Vec::new();
    for (column, order) in fields {
        let col = column.trim();
        if col.is_empty() {
            continue;
        }
        let safe_order = if order.to_uppercase() == "DESC" {
            "DESC"
        } else {
            "ASC"
        };
        parts.push(format!("{} {}", sqlite_id(col), safe_order));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ORDER BY {}", parts.join(", "))
    }
}

/// 执行可中断的任务，返回所用连接和任务自身的结果。
///
/// 返回时后台线程一定已经退出，连接可以安全归还。任务可能在取消生效前就已成功，
/// 如何解释这种结果、是否清理事务由调用方决定。只有任务尚未开始时才直接返回错误。
async fn interact_interruptible<T, F>(
    pool: &Pool,
    cancellation: &TableQueryCancellation,
    query: F,
) -> Result<(SqliteObject, Result<T, String>), String>
where
    T: Send + 'static,
    F: FnOnce(&mut rusqlite::Connection) -> Result<T, String> + Send + 'static,
{
    let conn = cancellation
        .run(async {
            pool.get()
                .await
                .map_err(|e| format!("获取 SQLite 连接失败: {}", e))
        })
        .await?;
    let interrupt = cancellation
        .run(async {
            conn.interact(|conn| conn.get_interrupt_handle())
                .await
                .map_err(|e| format!("SQLite 查询任务失败: {}", e))
        })
        .await?;

    let worker_cancellation = cancellation.clone();
    let worker = conn.interact(move |conn| {
        worker_cancellation.check()?;
        // interrupt 对尚未开始的语句无效；progress handler 覆盖多条 SQL 之间的间隙。
        conn.progress_handler(1000, Some(move || worker_cancellation.is_cancelled()))
            .map_err(|e| format!("设置 SQLite 查询中断失败: {}", e))?;
        let result = query(conn);
        conn.progress_handler(0, None::<fn() -> bool>)
            .map_err(|e| format!("清理 SQLite 查询中断失败: {}", e))?;
        result
    });
    let result = {
        tokio::pin!(worker);
        let mut finished = None;
        let _ = cancellation
            .run(async {
                finished = Some((&mut worker).await);
                Ok(())
            })
            .await;
        match finished {
            Some(result) => result,
            None => {
                interrupt.interrupt();
                // 丢弃 interact future 不会停止后台线程；等它退出后才可归还连接。
                worker.await
            }
        }
    };
    let result = result
        .map_err(|e| format!("SQLite 查询任务失败: {}", e))
        .and_then(|result| result);
    Ok((conn, result))
}

/// 执行只读查询或自行管理事务的任务：一经取消就返回取消错误，出错或取消时回滚遗留的事务。
pub(crate) async fn interact_cancellable<T, F>(
    pool: &Pool,
    cancellation: &TableQueryCancellation,
    query: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&mut rusqlite::Connection) -> Result<T, String> + Send + 'static,
{
    let (conn, result) = interact_interruptible(pool, cancellation, query).await?;
    let cancelled = cancellation.check().err();
    if cancelled.is_some() || result.is_err() {
        // 中断 SELECT 或提交/回滚出错时，确保不会把仍有未提交事务的连接归还到连接池。
        let cleanup = conn
            .interact(|conn| {
                if conn.is_autocommit() {
                    Ok(())
                } else {
                    conn.execute_batch("ROLLBACK")
                }
            })
            .await;
        if !matches!(cleanup, Ok(Ok(()))) {
            drop(SqliteObject::take(conn));
        }
        if let Some(cancelled) = cancelled {
            return Err(cancelled);
        }
    }
    result
}

/// 执行导入脚本，结束后关闭所用连接而不归还：脚本可能留下未结束的事务、临时表、ATTACH 或 PRAGMA。
/// 返回时连接已经关闭，未提交的事务已由 SQLite 回滚。
pub(crate) async fn interact_and_close<T, F>(
    pool: &Pool,
    cancellation: &TableQueryCancellation,
    task: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&mut rusqlite::Connection) -> Result<T, String> + Send + 'static,
{
    let (conn, result) = interact_interruptible(pool, cancellation, task).await?;
    let _ = SqliteObject::take(conn).interact(close_connection).await;
    cancellation.check()?;
    result
}

fn ensure_not_view(conn: &rusqlite::Connection, database: &str, table: &str) -> Result<(), String> {
    if sqlite_object_type(conn, database, table)?.as_deref() == Some("view") {
        return Err(SQLITE_VIEW_TABLE_OPERATION_ERROR.to_string());
    }
    Ok(())
}

fn sqlite_object_type(
    conn: &rusqlite::Connection,
    database: &str,
    table: &str,
) -> Result<Option<String>, String> {
    let sql = format!(
        "SELECT type FROM {}.sqlite_schema WHERE name = ?1 AND type IN ('table', 'view')",
        sqlite_id(database)
    );
    conn.query_row(&sql, [table], |row| row.get::<_, String>(0))
        .optional()
        .map_err(|e| format!("查询 SQLite 对象类型失败: {}", e))
}

fn build_where_sql(where_clause: &Option<String>) -> Result<String, String> {
    match where_clause {
        Some(w) if !w.trim().is_empty() => {
            validate_where_clause(w)?;
            Ok(format!(" WHERE {}", w))
        }
        _ => Ok(String::new()),
    }
}

fn build_select_part(select_columns: &Option<Vec<String>>) -> String {
    match select_columns {
        Some(cols) if !cols.is_empty() => {
            let columns = cols
                .iter()
                .map(|c| c.trim())
                .filter(|c| !c.is_empty())
                .map(sqlite_id)
                .collect::<Vec<_>>();
            if columns.is_empty() {
                "*".to_string()
            } else {
                columns.join(", ")
            }
        }
        _ => "*".to_string(),
    }
}

fn i64_to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}
