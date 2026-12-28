//! SQL 执行、EXPLAIN、补全元数据与会话信息。

use crate::db_ws::db::dialect::SQLITE_DIALECT;
use crate::db_ws::db::result_budget::ResultBudget;
use crate::db_ws::db::sql_execution::{
    run_registered, RunningQuery, ScriptOutcome, SqlExecution, SqlScript, TransactionEnd,
};
use crate::db_ws::db::sql_tokens::{sql_tokens, SqlTokenKind};
use crate::db_ws::db::sql_utils::sqlite_id;
use crate::db_ws::db::table_query::QueryCancellation;
use crate::db_ws::models::types::{
    SessionInfo, SqlCompletionColumn, SqlCompletionMetadata, SqlCompletionTable, SqlExecuteResult,
};
use deadpool_sqlite::Pool;
use std::collections::BTreeSet;
use std::time::Instant;

use super::*;

const CANCELLED: &str = "查询已取消";

/// 等待连接之前登记，等待期间和执行期间都可以取消。
pub async fn execute_script(
    pool: &Pool,
    script: &SqlScript,
    execution: Option<SqlExecution<'_>>,
) -> Result<ScriptOutcome, String> {
    let cancellation = QueryCancellation::with_message(CANCELLED);
    run_registered(
        execution,
        RunningQuery::Sqlite(cancellation.clone()),
        run_script(pool, script.clone(), &cancellation),
    )
    .await
}

/// 语句可能写入数据，因此取消生效前已经成功的语句仍返回成功。
pub(super) async fn run_script(
    pool: &Pool,
    script: SqlScript,
    cancellation: &QueryCancellation,
) -> Result<ScriptOutcome, String> {
    let queries_only = script
        .statements
        .iter()
        .all(|sql| SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql));
    let worker = cancellation.clone();
    let (conn, result) = interact_interruptible(pool, cancellation, move |conn| {
        // 中断写语句时 SQLite 会自行回滚整个事务，因此保留出错之前的状态。
        let mut in_transaction = false;
        for sql in &script.statements {
            let result = worker
                .check()
                .and_then(|()| script.stop.check())
                .and_then(|()| {
                    run_sql(conn, sql, script.read_only)
                        .map_err(|error| worker.check().err().unwrap_or(error))
                });
            match result {
                Ok(result) => (script.on_result)(result),
                Err(error) => return Ok((Some(error), in_transaction)),
            }
            in_transaction = !conn.is_autocommit();
        }
        Ok((None, in_transaction))
    })
    .await?;
    let (error, in_transaction) = result.unwrap_or_else(|error| (Some(error), false));
    // 查询语句不会开启事务，也不会留下需要清理的会话状态。
    if queries_only {
        return Ok(ScriptOutcome {
            error,
            transaction: TransactionEnd::Closed,
        });
    }
    // 关闭连接，使临时表、ATTACH、PRAGMA 等会话状态随之消失，SQLite 同时回滚未提交的事务。
    let _ = SqliteObject::take(conn).interact(close_connection).await;
    Ok(ScriptOutcome {
        error,
        transaction: if in_transaction {
            TransactionEnd::RolledBack
        } else {
            TransactionEnd::Closed
        },
    })
}

fn run_sql(
    conn: &mut rusqlite::Connection,
    sql: &str,
    read_only: bool,
) -> Result<SqlExecuteResult, String> {
    if read_only && !SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql) {
        return Err("当前连接为只读模式，仅允许 SELECT/EXPLAIN/安全 PRAGMA 等读操作".to_string());
    }
    run_sql_on_conn(conn, sql, Instant::now())
}

/// 语句是否为 INSERT、REPLACE、UPDATE 或 DELETE，包括以 WITH 开头的写法。
///
/// 只有它们的变更行数有意义：其他语句不重置 `sqlite3_changes`，得到的是上一条语句的行数；
/// 外键启用时 DROP TABLE 还会计入隐式删除的行，因此也不能根据计数是否变化来判断。
fn modifies_rows(sql: &str) -> bool {
    sql_tokens(sql, false)
        .find(|token| token.kind != SqlTokenKind::Comment && !token.is(";"))
        .is_some_and(|token| {
            ["INSERT", "REPLACE", "UPDATE", "DELETE", "WITH"]
                .iter()
                .any(|keyword| token.is(keyword))
        })
}

pub(super) fn run_sql_on_conn(
    conn: &mut rusqlite::Connection,
    sql: &str,
    start: Instant,
) -> Result<SqlExecuteResult, String> {
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("执行 SQL 失败: {}", e))?;
    let column_count = stmt.column_count();

    if column_count > 0 {
        let columns = stmt.column_names().map(str::to_string).collect::<Vec<_>>();
        let mut budget = ResultBudget::default();
        budget.add_columns(&columns)?;
        let mut query = stmt.query([]).map_err(|e| format!("执行查询失败: {}", e))?;
        let mut rows = Vec::new();

        while let Some(row) = query.next().map_err(|e| format!("执行查询失败: {}", e))? {
            let mut values = Vec::with_capacity(column_count);
            for idx in 0..column_count {
                let value = row
                    .get_ref(idx)
                    .map_err(|e| format!("读取查询结果失败: {}", e))?;
                values.push(sqlite_value_to_json(value));
            }
            budget.add_row(&values)?;
            rows.push(values);
        }

        let elapsed = start.elapsed().as_millis() as u64;
        let row_count = rows.len();
        return Ok(SqlExecuteResult {
            result_type: "select".to_string(),
            columns: Some(columns),
            rows: Some(rows),
            affected_rows: None,
            message: format!("返回 {} 行 (耗时 {}ms)", row_count, elapsed),
            execution_time_ms: elapsed,
            has_more: false,
        });
    }

    let changes = stmt
        .execute([])
        .map_err(|e| format!("执行 SQL 失败: {}", e))? as u64;
    let affected = if modifies_rows(sql) { changes } else { 0 };
    let elapsed = start.elapsed().as_millis() as u64;

    Ok(SqlExecuteResult {
        result_type: "modify".to_string(),
        columns: None,
        rows: None,
        affected_rows: Some(affected),
        message: format!("执行成功, 影响 {} 行 (耗时 {}ms)", affected, elapsed),
        execution_time_ms: elapsed,
        has_more: false,
    })
}

pub async fn explain_sql_on_pool(
    pool: &Pool,
    sql: &str,
    analyze: bool,
    start: Instant,
) -> Result<SqlExecuteResult, String> {
    if analyze {
        return Err("SQLite 暂不支持 EXPLAIN ANALYZE".to_string());
    }

    let trimmed = sql.trim();
    let explain_sql = if trimmed.to_uppercase().starts_with("EXPLAIN") {
        trimmed.to_string()
    } else {
        format!("EXPLAIN QUERY PLAN {}", trimmed)
    };
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| run_sql_on_conn(conn, &explain_sql, start))
        .await
        .map_err(|e| format!("SQLite 查询任务失败: {}", e))?
}

pub async fn get_sql_completion_metadata(
    pool: &Pool,
    database: Option<String>,
) -> Result<SqlCompletionMetadata, String> {
    let databases = list_databases(pool).await?;
    let Some(schema) = database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return Ok(SqlCompletionMetadata {
            databases,
            tables: Vec::new(),
            columns: Vec::new(),
        });
    };

    let schema_id = sqlite_id(&schema);
    let sql = format!(
        "SELECT m.name AS table_name, \
                x.name AS column_name, \
                x.type AS column_type \
         FROM {}.sqlite_schema AS m \
         LEFT JOIN pragma_table_xinfo(m.name, ?1) AS x \
         WHERE m.type IN ('table', 'view') \
           AND lower(m.name) NOT GLOB 'sqlite_*' \
         ORDER BY m.name, x.cid",
        schema_id
    );

    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    let (tables, columns) = conn
        .interact(move |conn| {
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([schema.as_str()], |row| {
                    Ok((
                        row.get::<_, String>("table_name")?,
                        row.get::<_, Option<String>>("column_name")?,
                        row.get::<_, Option<String>>("column_type")?,
                    ))
                })
                .map_err(|e| e.to_string())?;

            let mut seen_tables = BTreeSet::new();
            let mut tables = Vec::new();
            let mut columns = Vec::new();

            for row in rows {
                let (table_name, column_name, column_type) = row.map_err(|e| e.to_string())?;
                if seen_tables.insert(table_name.clone()) {
                    tables.push(SqlCompletionTable {
                        name: table_name.clone(),
                    });
                }
                if let Some(name) = column_name {
                    columns.push(SqlCompletionColumn {
                        table: table_name,
                        name,
                        data_type: column_type,
                    });
                }
            }

            Ok::<(Vec<SqlCompletionTable>, Vec<SqlCompletionColumn>), String>((tables, columns))
        })
        .await
        .map_err(|e| format!("SQLite 查询任务失败: {}", e))??;

    Ok(SqlCompletionMetadata {
        databases,
        tables,
        columns,
    })
}

pub async fn get_session_info(
    pool: &Pool,
    database: Option<String>,
    _path: Option<String>,
    read_only: bool,
) -> Result<SessionInfo, String> {
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("读取 SQLite 会话信息失败: {}", e))?;
    let version = conn
        .interact(|conn| {
            conn.query_row("SELECT sqlite_version()", [], |row| row.get::<_, String>(0))
                .map_err(|e| format!("读取 SQLite 版本失败: {}", e))
        })
        .await
        .map_err(|e| format!("SQLite 会话信息任务失败: {}", e))??;

    let database = database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| Some("main".to_string()));

    Ok(SessionInfo {
        version,
        hostname: "local".to_string(),
        server_read_only: read_only,
        max_execution_time_ms: 0,
        time_zone: "local".to_string(),
        database,
        default_schema: None,
        connection_id: 0,
        grant_write_capable: !read_only,
    })
}
