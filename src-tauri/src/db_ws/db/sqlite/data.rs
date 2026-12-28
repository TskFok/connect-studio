//! 表数据分页查询与行级增删改。

use crate::db_ws::db::batch_update::RowUpdate as SqliteRowUpdate;
use crate::db_ws::db::batch_update::{
    build_batch_update_statements, BatchDialect, BatchUpdateStatement,
};
use crate::db_ws::db::result_budget::ResultBudget;
use crate::db_ws::db::sql_utils::{sqlite_count_query, sqlite_id, sqlite_paginated_select};
use crate::db_ws::db::table_query::TableQueryCancellation;
use crate::db_ws::db::table_request::TableDataRequest;
use crate::db_ws::models::types::QueryResult;
use deadpool_sqlite::Pool;
use rusqlite::params_from_iter;
use rusqlite::types::Value as SqliteValue;
use serde_json::Value as JsonValue;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use super::*;

pub async fn query_table_count(
    pool: &Pool,
    database: &str,
    table: &str,
    where_clause: Option<String>,
    cancellation: &TableQueryCancellation,
) -> Result<u64, String> {
    let where_sql = build_where_sql(&where_clause)?;
    let count_sql = sqlite_count_query(database, table, &where_sql);
    interact_cancellable(pool, cancellation, move |conn| {
        let count = conn
            .query_row(&count_sql, [], |row| row.get::<_, i64>(0))
            .map_err(|e| e.to_string())?;
        Ok(i64_to_u64(count))
    })
    .await
}

pub async fn query_table_data(
    pool: &Pool,
    request: &TableDataRequest,
    cancellation: &TableQueryCancellation,
) -> Result<QueryResult, String> {
    let start = Instant::now();
    let where_sql = build_where_sql(&request.where_clause)?;
    let select_part = build_select_part(&request.select_columns);
    let offset = (request.page.saturating_sub(1) as u64) * request.page_size as u64;
    let count_sql = sqlite_count_query(&request.database, &request.table, &where_sql);
    let skip_count = request.skip_count == Some(true);
    let request = request.clone();
    let (columns, rows, total) = interact_cancellable(pool, cancellation, move |conn| {
        let total = if skip_count {
            0
        } else {
            let count = conn
                .query_row(&count_sql, [], |row| row.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            i64_to_u64(count)
        };

        let primary_keys = if request.sort_fields.is_empty() {
            Vec::new()
        } else {
            get_primary_keys_on_conn(conn, &request.database, &request.table)?
        };
        let data_sql = sqlite_paginated_select(
            &select_part,
            &request.database,
            &request.table,
            &where_sql,
            &build_order_by_sql(&request.stable_sort_pairs(&primary_keys)),
            request.page_size as u64,
            offset,
        );
        let (columns, rows) = select_json_rows(conn, &data_sql, &[])?;
        Ok::<(Vec<String>, Vec<Vec<JsonValue>>, u64), String>((columns, rows, total))
    })
    .await?;

    Ok(QueryResult {
        columns,
        rows,
        total,
        execution_time_ms: start.elapsed().as_millis() as u64,
    })
}

pub async fn get_primary_keys(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<Vec<String>, String> {
    let database = database.to_string();
    let table = table.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| get_primary_keys_on_conn(conn, &database, &table))
        .await
        .map_err(|e| format!("SQLite 查询任务失败: {}", e))?
}

pub(super) fn get_primary_keys_on_conn(
    conn: &rusqlite::Connection,
    database: &str,
    table: &str,
) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_xinfo(?1, ?2) WHERE pk > 0 ORDER BY pk")
        .map_err(|e| format!("查询主键信息失败: {}", e))?;
    let rows = stmt
        .query_map([table, database], |row| row.get::<_, String>(0))
        .map_err(|e| format!("查询主键信息失败: {}", e))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("读取主键信息失败: {}", e))?);
    }
    Ok(out)
}

pub fn json_to_sqlite_value(value: &JsonValue) -> SqliteValue {
    match value {
        JsonValue::Null => SqliteValue::Null,
        JsonValue::Bool(b) => SqliteValue::Integer(if *b { 1 } else { 0 }),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                SqliteValue::Integer(i)
            } else if let Some(u) = n.as_u64() {
                if let Ok(i) = i64::try_from(u) {
                    SqliteValue::Integer(i)
                } else {
                    SqliteValue::Real(n.as_f64().unwrap_or(0.0))
                }
            } else {
                SqliteValue::Real(n.as_f64().unwrap_or(0.0))
            }
        }
        JsonValue::String(s) => SqliteValue::Text(s.clone()),
        other => SqliteValue::Text(other.to_string()),
    }
}

pub(super) fn map_entries(values: &HashMap<String, JsonValue>) -> Vec<(String, SqliteValue)> {
    let mut entries = values
        .iter()
        .map(|(k, v)| (k.clone(), json_to_sqlite_value(v)))
        .collect::<Vec<_>>();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

pub(super) fn ensure_primary_key_table(primary_key_columns: &[String]) -> Result<(), String> {
    if primary_key_columns.is_empty() {
        Err(SQLITE_NO_PRIMARY_KEY_EDIT_ERROR.to_string())
    } else {
        Ok(())
    }
}

pub(super) fn ordered_primary_key_entries(
    primary_key_columns: &[String],
    values: &HashMap<String, JsonValue>,
    missing_message: &str,
) -> Result<Vec<(String, SqliteValue)>, String> {
    ensure_primary_key_table(primary_key_columns)?;
    primary_key_columns
        .iter()
        .map(|column| {
            values
                .get(column)
                .map(|value| (column.clone(), json_to_sqlite_value(value)))
                .ok_or_else(|| missing_message.to_string())
        })
        .collect()
}

pub fn build_insert_statement(
    database: &str,
    table: &str,
    entries: &[(String, SqliteValue)],
) -> (String, Vec<SqliteValue>) {
    if entries.is_empty() {
        let sql = format!(
            "INSERT INTO {}.{} DEFAULT VALUES",
            sqlite_id(database),
            sqlite_id(table)
        );
        return (sql, Vec::new());
    }
    let columns = entries
        .iter()
        .map(|(column, _)| sqlite_id(column))
        .collect::<Vec<_>>()
        .join(", ");
    let placeholders = (1..=entries.len())
        .map(|idx| format!("?{}", idx))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "INSERT INTO {}.{} ({}) VALUES ({})",
        sqlite_id(database),
        sqlite_id(table),
        columns,
        placeholders
    );
    let params = entries.iter().map(|(_, value)| value.clone()).collect();
    (sql, params)
}

pub fn build_update_statement(
    database: &str,
    table: &str,
    primary_keys: &[(String, SqliteValue)],
    updates: &[(String, SqliteValue)],
) -> (String, Vec<SqliteValue>) {
    let mut idx = 1usize;
    let mut params = Vec::with_capacity(primary_keys.len() + updates.len());

    let set_parts = updates
        .iter()
        .map(|(column, value)| {
            let part = format!("{} = ?{}", sqlite_id(column), idx);
            idx += 1;
            params.push(value.clone());
            part
        })
        .collect::<Vec<_>>();
    let where_parts = primary_keys
        .iter()
        .map(|(column, value)| {
            let part = format!("{} = ?{}", sqlite_id(column), idx);
            idx += 1;
            params.push(value.clone());
            part
        })
        .collect::<Vec<_>>();

    let sql = format!(
        "UPDATE {}.{} SET {} WHERE {}",
        sqlite_id(database),
        sqlite_id(table),
        set_parts.join(", "),
        where_parts.join(" AND ")
    );
    (sql, params)
}

pub(super) fn build_delete_statement(
    database: &str,
    table: &str,
    primary_keys: &[(String, SqliteValue)],
) -> (String, Vec<SqliteValue>) {
    let where_parts = primary_keys
        .iter()
        .enumerate()
        .map(|(idx, (column, _))| format!("{} = ?{}", sqlite_id(column), idx + 1))
        .collect::<Vec<_>>();
    let sql = format!(
        "DELETE FROM {}.{} WHERE {}",
        sqlite_id(database),
        sqlite_id(table),
        where_parts.join(" AND ")
    );
    let params = primary_keys
        .iter()
        .map(|(_, value)| value.clone())
        .collect::<Vec<_>>();
    (sql, params)
}

pub async fn insert_row(
    pool: &Pool,
    database: &str,
    table: &str,
    values: HashMap<String, JsonValue>,
) -> Result<u64, String> {
    reject_invalid_text_placeholders(values.values())?;
    let primary_key_columns = get_primary_keys(pool, database, table).await?;
    ensure_primary_key_table(&primary_key_columns)?;

    let entries = map_entries(&values);
    let (sql, params) = build_insert_statement(database, table, &entries);
    execute_write(pool, "插入数据", sql, params).await
}

pub async fn update_row(
    pool: &Pool,
    database: &str,
    table: &str,
    primary_keys: HashMap<String, JsonValue>,
    updates: HashMap<String, JsonValue>,
) -> Result<u64, String> {
    if updates.is_empty() {
        return Err("没有提供要更新的数据".to_string());
    }
    if primary_keys.is_empty() {
        return Err("没有提供主键信息".to_string());
    }
    reject_invalid_text_placeholders(primary_keys.values().chain(updates.values()))?;

    let primary_key_columns = get_primary_keys(pool, database, table).await?;
    let pk_entries =
        ordered_primary_key_entries(&primary_key_columns, &primary_keys, "存在缺少主键信息的行")?;
    let update_entries = map_entries(&updates);
    let (sql, params) = build_update_statement(database, table, &pk_entries, &update_entries);
    execute_write(pool, "更新数据", sql, params).await
}

pub async fn batch_update_rows(
    pool: &Pool,
    database: &str,
    table: &str,
    rows: Vec<SqliteRowUpdate>,
) -> Result<u64, String> {
    if rows.is_empty() {
        return Err("没有提供要更新的数据".to_string());
    }
    reject_invalid_text_placeholders(
        rows.iter()
            .flat_map(|row| row.primary_keys.values().chain(row.updates.values())),
    )?;
    let primary_key_columns = get_primary_keys(pool, database, table).await?;
    ensure_primary_key_table(&primary_key_columns)?;
    let statements = build_batch_update_statements(
        BatchDialect::Sqlite,
        database,
        table,
        &primary_key_columns,
        &rows,
    )?;
    execute_batch_updates_in_transaction(pool, statements).await
}

pub async fn delete_rows(
    pool: &Pool,
    database: &str,
    table: &str,
    primary_keys: Vec<HashMap<String, JsonValue>>,
) -> Result<u64, String> {
    if primary_keys.is_empty() {
        return Err("没有提供要删除的行".to_string());
    }
    reject_invalid_text_placeholders(primary_keys.iter().flat_map(HashMap::values))?;

    let primary_key_columns = get_primary_keys(pool, database, table).await?;
    ensure_primary_key_table(&primary_key_columns)?;
    let statements = primary_keys
        .iter()
        .map(|row| {
            let pk_entries =
                ordered_primary_key_entries(&primary_key_columns, row, "存在主键信息不完整的行")?;
            Ok(build_delete_statement(database, table, &pk_entries))
        })
        .collect::<Result<Vec<_>, String>>()?;
    execute_writes_in_transaction(pool, "删除数据", statements).await
}

pub async fn query_full_rows(
    pool: &Pool,
    database: &str,
    table: &str,
    primary_key_column: &str,
    primary_key_values: Vec<JsonValue>,
) -> Result<QueryResult, String> {
    if primary_key_values.is_empty() {
        return Err("没有提供主键值".to_string());
    }
    let primary_keys = primary_key_values
        .into_iter()
        .map(|value| HashMap::from([(primary_key_column.to_string(), value)]))
        .collect::<Vec<_>>();

    query_full_rows_by_primary_keys(pool, database, table, primary_keys).await
}

pub async fn query_full_rows_by_primary_keys(
    pool: &Pool,
    database: &str,
    table: &str,
    primary_keys: Vec<HashMap<String, JsonValue>>,
) -> Result<QueryResult, String> {
    if primary_keys.is_empty() {
        return Err("没有提供主键信息".to_string());
    }
    reject_invalid_text_placeholders(primary_keys.iter().flat_map(HashMap::values))?;

    let start = Instant::now();
    let database = database.to_string();
    let table = table.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    let (columns, rows) = conn
        .interact(move |conn| select_full_rows(conn, &database, &table, &primary_keys))
        .await
        .map_err(|e| format!("SQLite 查询任务失败: {}", e))??;

    Ok(QueryResult {
        total: rows.len() as u64,
        columns,
        rows,
        execution_time_ms: start.elapsed().as_millis() as u64,
    })
}

/// 用同一条预编译语句逐行按主键读取，行数不受表达式深度和绑定参数数量的限制。
/// 全部读取位于一个事务中，结果来自同一份快照。
fn select_full_rows(
    conn: &mut rusqlite::Connection,
    database: &str,
    table: &str,
    primary_keys: &[HashMap<String, JsonValue>],
) -> Result<(Vec<String>, Vec<Vec<JsonValue>>), String> {
    let query_error = |e: rusqlite::Error| format!("查询完整行数据失败: {}", e);
    let tx = conn.transaction().map_err(query_error)?;
    let primary_key_columns = get_primary_keys_on_conn(&tx, database, table)?;
    let locators = primary_keys
        .iter()
        .map(|row| ordered_primary_key_entries(&primary_key_columns, row, "存在主键信息不完整的行"))
        .collect::<Result<Vec<_>, _>>()?;
    let where_sql = primary_key_columns
        .iter()
        .map(|column| format!("{} = ?", sqlite_id(column)))
        .collect::<Vec<_>>()
        .join(" AND ");
    let mut stmt = tx
        .prepare(&format!(
            "SELECT * FROM {}.{} WHERE {}",
            sqlite_id(database),
            sqlite_id(table),
            where_sql
        ))
        .map_err(query_error)?;
    let columns = stmt.column_names().map(str::to_string).collect::<Vec<_>>();
    let key_indexes = primary_key_columns
        .iter()
        .map(|key| columns.iter().position(|column| column == key))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "查询结果缺少主键列，无法识别重复的行".to_string())?;

    let mut budget = ResultBudget::default();
    budget.add_columns(&columns)?;
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for locator in &locators {
        let mut query = stmt
            .query(params_from_iter(locator.iter().map(|(_, value)| value)))
            .map_err(query_error)?;
        while let Some(row) = query.next().map_err(query_error)? {
            // 写法不同的主键值可能按列类型或排序规则指向同一行，因此比较实际存储的主键。
            let stored_key = key_indexes
                .iter()
                .map(|&idx| row.get_ref(idx).map(|value| format!("{value:?}")))
                .collect::<Result<Vec<_>, _>>()
                .map_err(query_error)?;
            if seen.insert(stored_key) {
                let values = row_to_json(row, columns.len())?;
                budget.add_row(&values)?;
                rows.push(values);
            }
        }
    }
    Ok((columns, rows))
}

fn row_to_json(row: &rusqlite::Row<'_>, column_count: usize) -> Result<Vec<JsonValue>, String> {
    (0..column_count)
        .map(|idx| row.get_ref(idx).map(sqlite_value_to_json))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("读取完整行数据失败: {}", e))
}

pub(super) fn select_json_rows(
    conn: &rusqlite::Connection,
    sql: &str,
    params: &[SqliteValue],
) -> Result<(Vec<String>, Vec<Vec<JsonValue>>), String> {
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("查询完整行数据失败: {}", e))?;
    let columns = stmt.column_names().map(str::to_string).collect::<Vec<_>>();
    let mut budget = ResultBudget::default();
    budget.add_columns(&columns)?;
    let col_count = stmt.column_count();
    let mut query = stmt
        .query(params_from_iter(params.iter()))
        .map_err(|e| format!("查询完整行数据失败: {}", e))?;
    let mut rows = Vec::new();
    while let Some(row) = query
        .next()
        .map_err(|e| format!("查询完整行数据失败: {}", e))?
    {
        let values = row_to_json(row, col_count)?;
        budget.add_row(&values)?;
        rows.push(values);
    }
    Ok((columns, rows))
}

pub(super) async fn execute_write(
    pool: &Pool,
    action: &str,
    sql: String,
    params: Vec<SqliteValue>,
) -> Result<u64, String> {
    let action = action.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| {
        conn.execute(&sql, params_from_iter(params.iter()))
            .map(|affected| affected as u64)
            .map_err(|e| format!("{}失败: {}", action, e))
    })
    .await
    .map_err(|e| format!("SQLite 写入任务失败: {}", e))?
}

pub(super) async fn execute_batch_updates_in_transaction(
    pool: &Pool,
    statements: Vec<BatchUpdateStatement>,
) -> Result<u64, String> {
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| {
        let tx = conn
            .transaction()
            .map_err(|e| format!("开启事务失败: {}", e))?;
        let result = (|| -> Result<u64, String> {
            let mut seen = HashSet::new();
            // 先校验全部分组和分块，数据库按实际类型及排序规则识别重复目标。
            for statement in &statements {
                let params = statement
                    .validation_params
                    .iter()
                    .map(json_to_sqlite_value)
                    .collect::<Vec<_>>();
                let mut query = tx
                    .prepare(&statement.validation_sql)
                    .map_err(|e| e.to_string())?;
                let targets = query
                    .query_map(params_from_iter(params.iter()), |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, i32>(1)?))
                    })
                    .map_err(|e| e.to_string())?;
                let mut target_count = 0;
                for target in targets {
                    let (identity, matches) = target.map_err(|e| e.to_string())?;
                    if matches > 1 || !seen.insert(identity) {
                        return Err("批量更新存在重复目标行".to_string());
                    }
                    target_count += 1;
                }
                if statement
                    .expected_matches
                    .is_some_and(|expected| target_count != expected)
                {
                    return Err("批量更新目标数据已变更，请刷新后重试".to_string());
                }
            }

            let mut total = 0;
            // 一次执行一个集合 UPDATE 块，不按输入行执行 SQL。
            for statement in &statements {
                let params = statement
                    .params
                    .iter()
                    .map(json_to_sqlite_value)
                    .collect::<Vec<_>>();
                total += tx
                    .execute(&statement.sql, params_from_iter(params.iter()))
                    .map_err(|e| e.to_string())? as u64;
            }
            Ok(total)
        })();
        match result {
            Ok(total) => {
                tx.commit().map_err(|e| format!("提交事务失败: {}", e))?;
                Ok(total)
            }
            Err(error) => {
                let _ = tx.rollback();
                Err(format!("批量更新失败，已回滚（未提交任何修改）: {}", error))
            }
        }
    })
    .await
    .map_err(|e| format!("SQLite 写入任务失败: {}", e))?
}

pub(super) async fn execute_writes_in_transaction(
    pool: &Pool,
    action: &str,
    statements: Vec<(String, Vec<SqliteValue>)>,
) -> Result<u64, String> {
    let action = action.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| {
        let tx = conn
            .transaction()
            .map_err(|e| format!("开启事务失败: {}", e))?;
        let mut total = 0u64;
        for (sql, params) in &statements {
            match tx.execute(sql, params_from_iter(params.iter())) {
                Ok(affected) => total += affected as u64,
                Err(e) => {
                    let _ = tx.rollback();
                    return Err(format!("{}失败，已回滚（未提交任何修改）: {}", action, e));
                }
            }
        }
        tx.commit().map_err(|e| format!("提交事务失败: {}", e))?;
        Ok(total)
    })
    .await
    .map_err(|e| format!("SQLite 写入任务失败: {}", e))?
}
