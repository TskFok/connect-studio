//! MySQL 的 SQL 编辑器：执行语句、执行计划与会话信息。

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::mysql_query::{finish_mysql_execution, MysqlQueryGuard};
use crate::db_ws::db::mysql_value::mysql_row_to_json;
use crate::db_ws::db::result_budget::ResultBudget;
use crate::db_ws::db::sql_execution::SqlExecution;
use crate::db_ws::db::sql_script::SqlImportDialect;
use crate::db_ws::db::sql_utils::{
    ensure_single_explain_statement, esc_id, explain_statement,
    mysql_sql_editor_allowed_on_read_only_connection, validate_sql_input,
};
use crate::db_ws::models::types::{SessionInfo, SqlExecuteResult};
use mysql_async::prelude::*;
use mysql_async::{Pool, Row, Value as MyValue};
use std::time::Instant;

pub(crate) const MYSQL_READ_ONLY_ERROR: &str =
    "当前连接为只读模式，仅允许 SELECT/SHOW/DESCRIBE/EXPLAIN/WITH/TABLE 及 USE 等读操作";

fn is_use_statement(sql: &str) -> bool {
    let trimmed = sql.trim();
    let u = trimmed.to_uppercase();
    u.starts_with("USE ") || u == "USE"
}

/// SQL 编辑器中返回结果集、走行数上限保护的语句类型。
fn sql_editor_returns_result_set(sql: &str) -> bool {
    let u = sql.trim().to_uppercase();
    u.starts_with("SELECT")
        || u.starts_with("SHOW")
        || u.starts_with("DESCRIBE")
        || u.starts_with("DESC")
        || u.starts_with("WITH")
        || u.starts_with("EXPLAIN")
        || u.starts_with("TABLE ")
}

fn mysql_scalar_display(v: Option<&MyValue>) -> String {
    match v {
        None | Some(MyValue::NULL) => String::new(),
        Some(MyValue::Bytes(b)) => String::from_utf8_lossy(b).to_string(),
        Some(MyValue::Int(i)) => i.to_string(),
        Some(MyValue::UInt(u)) => u.to_string(),
        Some(MyValue::Float(f)) => f.to_string(),
        Some(MyValue::Double(d)) => d.to_string(),
        Some(MyValue::Date(y, m, d, h, mi, s, _)) => {
            if *h == 0 && *mi == 0 && *s == 0 {
                format!("{:04}-{:02}-{:02}", y, m, d)
            } else {
                format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m, d, h, mi, s)
            }
        }
        Some(MyValue::Time(neg, days, h, mi, s, _)) => {
            let sign = if *neg { "-" } else { "" };
            let total_hours = *days * 24 + (*h as u32);
            format!("{}{}:{:02}:{:02}", sign, total_hours, mi, s)
        }
    }
}

fn mysql_scalar_as_bool(v: Option<&MyValue>) -> bool {
    match v {
        Some(MyValue::Int(i)) => *i != 0,
        Some(MyValue::UInt(u)) => *u != 0,
        Some(MyValue::Bytes(b)) => {
            let s = String::from_utf8_lossy(b).trim().to_uppercase();
            s == "1" || s == "ON" || s == "YES" || s == "TRUE"
        }
        _ => false,
    }
}

fn mysql_scalar_as_u64(v: Option<&MyValue>) -> u64 {
    match v {
        Some(MyValue::UInt(u)) => *u,
        Some(MyValue::Int(i)) if *i >= 0 => *i as u64,
        Some(MyValue::Bytes(b)) => std::str::from_utf8(b)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0),
        _ => 0,
    }
}

/// 从 `SHOW GRANTS` 单行中取出 `GRANT` 与 ` ON ` 之间的权限列表。
fn extract_grant_privilege_list(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let upper = trimmed.to_uppercase();
    if !upper.starts_with("GRANT ") {
        return None;
    }
    let rest = trimmed.get(6..)?;
    let rest_upper = upper.get(6..)?;
    let on_pos = rest_upper.find(" ON ")?;
    Some(rest[..on_pos].trim())
}

/// 权限列表中是否出现 ALL PRIVILEGES 或任意非典型只读权限。
fn privilege_list_implies_write(list: &str) -> bool {
    let u = list.to_uppercase();
    if u.contains("ALL PRIVILEGES") {
        return true;
    }
    for part in list.split(',') {
        let seg = part.trim();
        if seg.is_empty() {
            continue;
        }
        let seg_u = seg.to_uppercase();
        match seg_u.as_str() {
            "USAGE" | "SELECT" | "SHOW VIEW" | "SHOW DATABASES" | "LOCK TABLES"
            | "REPLICATION SLAVE" | "REPLICATION CLIENT" | "PROCESS" => {}
            _ => {
                if seg_u.starts_with("SELECT (") {
                    continue;
                }
                return true;
            }
        }
    }
    false
}

/// 单行 `GRANT` 是否授予写类权限；含 `WITH GRANT OPTION` 视为可写。
fn grant_line_implies_write(line: &str) -> bool {
    let u = line.to_uppercase();
    if u.contains("WITH GRANT OPTION") {
        return true;
    }
    match extract_grant_privilege_list(line) {
        Some(plist) => privilege_list_implies_write(plist),
        None => true,
    }
}

/// 执行 `SHOW GRANTS FOR CURRENT_USER()`：任一行隐含写权限则返回 true。
/// 失败或空结果时返回 true，避免误伤。
async fn fetch_grant_write_capable(conn: &mut mysql_async::Conn) -> bool {
    let rows: Vec<Row> = match conn.query("SHOW GRANTS FOR CURRENT_USER()").await {
        Ok(r) => r,
        Err(_) => return true,
    };
    if rows.is_empty() {
        return true;
    }
    for row in rows {
        let line = mysql_scalar_display(row.as_ref(0));
        if line.is_empty() {
            continue;
        }
        if grant_line_implies_write(&line) {
            return true;
        }
    }
    false
}

async fn materialize_limited_select(
    conn: &mut mysql_async::Conn,
    sql: &str,
    start: Instant,
) -> Result<SqlExecuteResult, String> {
    let mut result = conn
        .query_iter(sql)
        .await
        .map_err(|e| format!("执行查询失败: {}", e))?;

    let mut json_rows = Vec::new();
    let columns: Vec<String> = result
        .columns_ref()
        .iter()
        .map(|c| c.name_str().to_string())
        .collect();
    let mut budget = ResultBudget::default();
    budget.add_columns(&columns)?;

    loop {
        let row = match result
            .next()
            .await
            .map_err(|e| format!("执行查询失败: {}", e))?
        {
            Some(r) => r,
            None => break,
        };

        let values = mysql_row_to_json(&row, columns.len());
        budget.add_row(&values)?;
        json_rows.push(values);
    }

    let elapsed = start.elapsed().as_millis() as u64;
    let row_count = json_rows.len();
    Ok(SqlExecuteResult {
        result_type: "select".to_string(),
        columns: Some(columns),
        rows: Some(json_rows),
        affected_rows: None,
        message: format!("返回 {} 行 (耗时 {}ms)", row_count, elapsed),
        execution_time_ms: elapsed,
    })
}

/// MySQL：`@@SESSION.max_execution_time`（毫秒）。MariaDB 无此变量，改用 `@@SESSION.max_statement_time`（秒）并换算为近似毫秒。
async fn fetch_session_query_timeout_ms(conn: &mut mysql_async::Conn) -> u64 {
    if let Ok(Some(ms)) = conn
        .query_first::<u64, _>("SELECT @@SESSION.max_execution_time")
        .await
    {
        return ms;
    }
    if let Ok(Some(secs)) = conn
        .query_first::<f64, _>("SELECT @@SESSION.max_statement_time")
        .await
    {
        if secs <= 0.0 {
            return 0;
        }
        return (secs * 1000.0).round().max(0.0) as u64;
    }
    0
}

/// 若指定了非空数据库名，则在该连接上执行 `USE <db>` 切库（标识符已转义）。
async fn use_database_if_set(
    conn: &mut mysql_async::Conn,
    database: Option<&str>,
) -> Result<(), String> {
    if let Some(db) = database.filter(|db| !db.is_empty()) {
        conn.query_drop(format!("USE {}", esc_id(db)))
            .await
            .map_err(|e| format!("切换数据库失败: {}", e))?;
    }
    Ok(())
}

/// 在给定连接上执行单条 SQL（结果集 / USE / DML-DDL 三类），不涉及连接获取与取消登记。
async fn run_sql_on_conn(
    conn: &mut mysql_async::Conn,
    sql: &str,
    read_only: bool,
    start: Instant,
) -> Result<SqlExecuteResult, String> {
    if sql_editor_returns_result_set(sql) {
        materialize_limited_select(conn, sql, start).await
    } else if is_use_statement(sql) {
        conn.query_drop(sql)
            .await
            .map_err(|e| format!("执行 SQL 失败: {}", e))?;

        let elapsed = start.elapsed().as_millis() as u64;
        let affected = conn.affected_rows();

        Ok(SqlExecuteResult {
            result_type: "modify".to_string(),
            columns: None,
            rows: None,
            affected_rows: Some(affected),
            message: format!("执行成功, 影响 {} 行 (耗时 {}ms)", affected, elapsed),
            execution_time_ms: elapsed,
        })
    } else {
        if read_only {
            return Err("当前连接为只读模式，不允许执行 DML/DDL".to_string());
        }
        conn.query_drop(sql)
            .await
            .map_err(|e| format!("执行 SQL 失败: {}", e))?;

        let elapsed = start.elapsed().as_millis() as u64;
        let affected = conn.affected_rows();

        Ok(SqlExecuteResult {
            result_type: "modify".to_string(),
            columns: None,
            rows: None,
            affected_rows: Some(affected),
            message: format!("执行成功, 影响 {} 行 (耗时 {}ms)", affected, elapsed),
            execution_time_ms: elapsed,
        })
    }
}

/// 带标识的执行任务独立持有连接：IPC 等待被丢弃也不提前释放租约。
/// 取消与自然完成在 finish 内仲裁，任何取消或错误都丢弃原连接。
pub(crate) async fn execute_mysql_sql(
    pool: Pool,
    guard: Option<MysqlQueryGuard>,
    database: Option<String>,
    sql: String,
    read_only: bool,
) -> Result<SqlExecuteResult, String> {
    if let Some(guard) = guard {
        return tokio::spawn(async move {
            let mut conn = guard.run(get_conn_with_retry(&pool)).await?;
            let result = async {
                guard.attach_connection(u64::from(conn.id()), conn.opts().clone())?;
                guard
                    .run(use_database_if_set(&mut conn, database.as_deref()))
                    .await?;
                guard
                    .run(run_sql_on_conn(&mut conn, &sql, read_only, Instant::now()))
                    .await
            }
            .await;
            finish_mysql_execution(conn, result, &guard).await
        })
        .await
        .map_err(|_| "查询任务异常退出，请刷新确认执行结果".to_string())?;
    }

    // 无执行标识沿用普通调用路径，不启用取消登记，也不重试用户 SQL。
    let mut conn = get_conn_with_retry(&pool).await?;
    let result = async {
        use_database_if_set(&mut conn, database.as_deref()).await?;
        run_sql_on_conn(&mut conn, &sql, read_only, Instant::now()).await
    }
    .await;
    if result.is_err() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.disconnect()).await;
    }
    result
}

/// 等待业务连接池前登记，早到取消与池等待期间的取消均可停止后续 SQL。
pub async fn execute_sql(
    pool: &Pool,
    database: Option<&str>,
    sql: &str,
    read_only: bool,
    execution: Option<SqlExecution<'_>>,
) -> Result<SqlExecuteResult, String> {
    if read_only && !mysql_sql_editor_allowed_on_read_only_connection(sql) {
        return Err(MYSQL_READ_ONLY_ERROR.to_string());
    }
    let guard = execution
        .map(|execution| {
            execution
                .mysql_queries
                .register(execution.connection, execution.id)
        })
        .transpose()?;
    execute_mysql_sql(
        pool.clone(),
        guard,
        database.map(str::to_string),
        sql.to_string(),
        read_only,
    )
    .await
}

/// 只读检查针对拼好的 EXPLAIN 语句。MySQL 的 `EXPLAIN ANALYZE` 不会写入 DML 的目标表，无需另行回滚。
pub async fn explain_sql(
    pool: &Pool,
    database: Option<&str>,
    sql: &str,
    analyze: bool,
    read_only: bool,
) -> Result<SqlExecuteResult, String> {
    let explain_stmt = explain_statement(sql, analyze);
    validate_sql_input(&explain_stmt)?;
    if read_only && !mysql_sql_editor_allowed_on_read_only_connection(&explain_stmt) {
        return Err(MYSQL_READ_ONLY_ERROR.to_string());
    }
    // 连接启用了多语句协议，服务器会依次执行所有语句。
    ensure_single_explain_statement(SqlImportDialect::MySql, &explain_stmt)?;

    let mut conn = get_conn_with_retry(pool).await?;
    use_database_if_set(&mut conn, database).await?;

    let start = Instant::now();
    let result = materialize_limited_select(&mut conn, &explain_stmt, start).await;
    if result.is_err() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.disconnect()).await;
    }
    result
}

pub async fn get_session_info(pool: &Pool, database: Option<&str>) -> Result<SessionInfo, String> {
    let mut conn = get_conn_with_retry(pool).await?;

    use_database_if_set(&mut conn, database).await?;

    let q = "SELECT @@version AS v, @@hostname AS h, @@read_only AS ro, \
             @@time_zone AS tz, DATABASE() AS db, CONNECTION_ID() AS cid";
    let rows: Vec<Row> = conn
        .query(q)
        .await
        .map_err(|e| format!("读取会话信息失败: {}", e))?;

    let row = rows.first().ok_or_else(|| "无法读取会话信息".to_string())?;

    let timeout_ms = fetch_session_query_timeout_ms(&mut conn).await;
    let grant_write_capable = fetch_grant_write_capable(&mut conn).await;

    Ok(SessionInfo {
        version: mysql_scalar_display(row.as_ref(0)),
        hostname: mysql_scalar_display(row.as_ref(1)),
        server_read_only: mysql_scalar_as_bool(row.as_ref(2)),
        max_execution_time_ms: timeout_ms,
        time_zone: mysql_scalar_display(row.as_ref(3)),
        database: match row.as_ref(4) {
            None | Some(MyValue::NULL) => None,
            Some(other) => {
                let s = mysql_scalar_display(Some(other));
                if s.is_empty() {
                    None
                } else {
                    Some(s)
                }
            }
        },
        connection_id: mysql_scalar_as_u64(row.as_ref(5)),
        grant_write_capable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sql_editor_classifies_with_and_table() {
        assert!(sql_editor_returns_result_set(
            "WITH a AS (SELECT 1) SELECT * FROM a"
        ));
        assert!(sql_editor_returns_result_set("TABLE mytbl"));
    }

    #[test]
    fn test_use_statement_detection() {
        assert!(is_use_statement("USE mydb"));
        assert!(is_use_statement("use `x`"));
        assert!(!is_use_statement("SELECT 1"));
    }

    #[test]
    fn test_grant_line_usage_only_not_write() {
        assert!(!grant_line_implies_write(
            "GRANT USAGE ON *.* TO `readonly`@`%`"
        ));
    }

    #[test]
    fn test_grant_line_select_only_not_write() {
        assert!(!grant_line_implies_write(
            "GRANT SELECT ON `db`.* TO `readonly`@`%`"
        ));
    }

    #[test]
    fn test_grant_line_select_show_view_not_write() {
        assert!(!grant_line_implies_write(
            "GRANT SELECT, SHOW VIEW ON `db`.* TO `u`@`%`"
        ));
    }

    #[test]
    fn test_grant_line_insert_implies_write() {
        assert!(grant_line_implies_write(
            "GRANT INSERT ON `db`.* TO `u`@`%`"
        ));
    }

    #[test]
    fn test_grant_line_grant_option_implies_write() {
        assert!(grant_line_implies_write(
            "GRANT SELECT ON *.* TO `u`@`%` WITH GRANT OPTION"
        ));
    }

    #[test]
    fn test_grant_line_all_privileges() {
        assert!(grant_line_implies_write(
            "GRANT ALL PRIVILEGES ON `db`.* TO `u`@`%`"
        ));
    }
}
