//! SQL 脚本导入语句执行与数据库导出。

use crate::db_ws::db::sql_utils::{sqlite_id, sqlite_str};
use crate::db_ws::db::table_query::TableQueryCancellation;
use deadpool_sqlite::Pool;
use std::collections::BTreeMap;

use super::*;

pub fn run_one_statement_on_conn(
    conn: &mut rusqlite::Connection,
    stmt: &str,
) -> Result<(), String> {
    let stmt = stmt.trim();
    if stmt.is_empty() {
        return Ok(());
    }
    conn.execute_batch(stmt)
        .map_err(|e| format!("导入 SQL 失败: {}", e))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteExportObject {
    pub object_type: String,
    pub name: String,
    pub table_name: String,
    pub sql: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteExportTable {
    pub name: String,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteExportMetadata {
    pub schema: String,
    pub objects: Vec<SqliteExportObject>,
    pub tables: Vec<SqliteExportTable>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteExportInsertBatch {
    pub table: String,
    pub columns: Vec<String>,
    pub rows: Vec<String>,
}

pub async fn load_export_metadata(
    pool: &Pool,
    schema: &str,
    table: Option<&str>,
    cancellation: &TableQueryCancellation,
) -> Result<SqliteExportMetadata, String> {
    let schema = schema.to_string();
    let table = table.map(str::to_owned);
    let worker_cancellation = cancellation.clone();
    interact_cancellable(pool, cancellation, move |conn| {
        load_export_metadata_on_conn(conn, &schema, table.as_deref(), &worker_cancellation)
    })
    .await
}

pub(super) fn load_export_metadata_on_conn(
    conn: &rusqlite::Connection,
    schema: &str,
    table: Option<&str>,
    cancellation: &TableQueryCancellation,
) -> Result<SqliteExportMetadata, String> {
    validate_sqlite_object_name("数据库名", schema)?;
    let object_sql = format!(
        "SELECT type, name, tbl_name, sql
         FROM {}.sqlite_schema
         WHERE type IN ('table', 'view', 'index', 'trigger')
           AND name NOT GLOB 'sqlite_*'
           AND (?1 IS NULL OR (tbl_name = ?1 AND type IN ('table', 'index')))
         ORDER BY CASE type
           WHEN 'table' THEN 1
           WHEN 'view' THEN 2
           WHEN 'index' THEN 3
           WHEN 'trigger' THEN 4
           ELSE 5
         END, name",
        sqlite_id(schema)
    );
    let mut stmt = conn
        .prepare(&object_sql)
        .map_err(|e| format!("查询 SQLite 导出对象失败: {}", e))?;
    let rows = stmt
        .query_map([table], |row| {
            Ok(SqliteExportObject {
                object_type: row.get("type")?,
                name: row.get("name")?,
                table_name: row.get("tbl_name")?,
                sql: row.get::<_, Option<String>>("sql")?.unwrap_or_default(),
            })
        })
        .map_err(|e| format!("查询 SQLite 导出对象失败: {}", e))?;
    let mut objects = Vec::new();
    for row in rows {
        cancellation.check()?;
        let object = row.map_err(|e| format!("读取 SQLite 导出对象失败: {}", e))?;
        if !object.sql.trim().is_empty() {
            objects.push(object);
        }
    }

    cancellation.check()?;
    let column_sql = format!(
        "SELECT m.name AS table_name,
                x.name AS column_name
         FROM {}.sqlite_schema AS m
         JOIN pragma_table_xinfo(m.name, ?1) AS x
         WHERE m.type = 'table'
           AND m.name NOT GLOB 'sqlite_*'
           AND (?2 IS NULL OR m.name = ?2)
           AND x.hidden = 0
         ORDER BY m.name, x.cid",
        sqlite_id(schema)
    );
    let mut column_stmt = conn
        .prepare(&column_sql)
        .map_err(|e| format!("查询 SQLite 导出列失败: {}", e))?;
    let column_rows = column_stmt
        .query_map(rusqlite::params![schema, table], |row| {
            Ok((
                row.get::<_, String>("table_name")?,
                row.get::<_, String>("column_name")?,
            ))
        })
        .map_err(|e| format!("查询 SQLite 导出列失败: {}", e))?;
    let mut columns_by_table: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in column_rows {
        cancellation.check()?;
        let (table_name, column_name) =
            row.map_err(|e| format!("读取 SQLite 导出列失败: {}", e))?;
        columns_by_table
            .entry(table_name)
            .or_default()
            .push(column_name);
    }

    let tables = objects
        .iter()
        .filter(|object| object.object_type == "table")
        .map(|object| SqliteExportTable {
            name: object.name.clone(),
            columns: columns_by_table.remove(&object.name).unwrap_or_default(),
        })
        .collect();

    Ok(SqliteExportMetadata {
        schema: schema.to_string(),
        objects,
        tables,
    })
}

pub(super) fn build_sqlite_export_data_query(
    schema: &str,
    tables: &[SqliteExportTable],
    max_rows: u64,
) -> Option<String> {
    let parts = tables
        .iter()
        .enumerate()
        .filter(|(_, table)| !table.columns.is_empty())
        .map(|(idx, table)| {
            let values_sql = table
                .columns
                .iter()
                .map(|column| format!("quote({})", sqlite_id(column)))
                .collect::<Vec<_>>()
                .join(" || ', ' || ");
            format!(
                "SELECT * FROM (SELECT {} AS table_order, {} AS table_name, {} AS values_sql FROM {} LIMIT {})",
                idx,
                sqlite_str(&table.name),
                values_sql,
                sqlite_qualified_id(schema, &table.name),
                max_rows
            )
        })
        .collect::<Vec<_>>();
    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "SELECT table_name, values_sql FROM ({}) AS exported_rows ORDER BY table_order",
        parts.join(" UNION ALL ")
    ))
}

pub async fn load_export_insert_batches(
    pool: &Pool,
    schema: &str,
    tables: &[SqliteExportTable],
    max_rows: u64,
    cancellation: &TableQueryCancellation,
) -> Result<(Vec<SqliteExportInsertBatch>, u64), String> {
    cancellation.check()?;
    let schema = schema.to_string();
    let tables = tables.to_vec();
    let worker_cancellation = cancellation.clone();
    interact_cancellable(pool, cancellation, move |conn| {
        let Some(sql) = build_sqlite_export_data_query(&schema, &tables, max_rows) else {
            return Ok((Vec::new(), 0));
        };
        worker_cancellation.check()?;
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("导出 SQLite 表数据失败: {}", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>("table_name")?,
                    row.get::<_, String>("values_sql")?,
                ))
            })
            .map_err(|e| format!("导出 SQLite 表数据失败: {}", e))?;
        let mut rows_by_table: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut total = 0u64;
        for row in rows {
            worker_cancellation.check()?;
            let (table_name, values_sql) =
                row.map_err(|e| format!("读取 SQLite 表数据失败: {}", e))?;
            total += 1;
            rows_by_table
                .entry(table_name)
                .or_default()
                .push(values_sql);
        }
        let batches = tables
            .into_iter()
            .filter_map(|table| {
                rows_by_table
                    .remove(&table.name)
                    .filter(|rows| !rows.is_empty())
                    .map(|rows| SqliteExportInsertBatch {
                        table: table.name,
                        columns: table.columns,
                        rows,
                    })
            })
            .collect();
        Ok((batches, total))
    })
    .await
}

pub(super) fn ensure_sqlite_semicolon(sql: &str) -> String {
    let trimmed = sql.trim();
    if trimmed.ends_with(';') {
        trimmed.to_string()
    } else {
        format!("{};", trimmed)
    }
}

pub(super) fn append_sqlite_ddl(out: &mut String, ddl: &str) {
    if ddl.trim().is_empty() {
        return;
    }
    out.push_str(&ensure_sqlite_semicolon(ddl));
    out.push('\n');
}

pub fn build_export_script(
    metadata: &SqliteExportMetadata,
    inserts: &[SqliteExportInsertBatch],
    cancellation: &TableQueryCancellation,
) -> Result<String, String> {
    cancellation.check()?;
    validate_sqlite_object_name("数据库名", &metadata.schema)?;
    let mut inserts_by_table = inserts
        .iter()
        .map(|batch| (batch.table.as_str(), batch))
        .collect::<BTreeMap<_, _>>();
    let mut out = String::new();
    out.push_str("-- DB Connect SQLite export\n");
    out.push_str("PRAGMA foreign_keys=OFF;\n");
    out.push_str("BEGIN TRANSACTION;\n");

    for object in metadata
        .objects
        .iter()
        .filter(|object| object.object_type == "table")
    {
        cancellation.check()?;
        append_sqlite_ddl(&mut out, &object.sql);
        if let Some(batch) = inserts_by_table.remove(object.name.as_str()) {
            let columns_sql = batch
                .columns
                .iter()
                .map(|column| sqlite_id(column))
                .collect::<Vec<_>>()
                .join(", ");
            for row in &batch.rows {
                cancellation.check()?;
                out.push_str(&format!(
                    "INSERT INTO {} ({}) VALUES ({});\n",
                    sqlite_id(&batch.table),
                    columns_sql,
                    row
                ));
            }
        }
    }

    for object_type in ["view", "index", "trigger"] {
        for object in metadata
            .objects
            .iter()
            .filter(|object| object.object_type == object_type)
        {
            cancellation.check()?;
            append_sqlite_ddl(&mut out, &object.sql);
        }
    }

    out.push_str("COMMIT;\n");
    out.push_str("PRAGMA foreign_keys=ON;\n");
    Ok(out)
}
