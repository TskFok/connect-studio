//! SQL 脚本导入语句执行与数据库导出。

use crate::db_ws::db::sql_utils::{sqlite_id, sqlite_str};
use crate::db_ws::db::table_query::TableQueryCancellation;
use deadpool_sqlite::Pool;
use rusqlite::functions::FunctionFlags;
use std::collections::{BTreeMap, BTreeSet};

use super::virtual_tables::{
    load_fts5_settings, rebuild_full_text_sql, virtual_table_data, VirtualTableData,
};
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
    /// 需要原样复制的影子表所属的虚拟表。影子表随虚拟表创建，不单独导出定义。
    pub shadow_of: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteExportMetadata {
    pub schema: String,
    pub objects: Vec<SqliteExportObject>,
    pub tables: Vec<SqliteExportTable>,
    /// 内容保存在其他表中的全文索引，导入数据后需要重建。
    pub rebuild: Vec<String>,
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
    let (virtual_tables, shadows) =
        load_virtual_tables(conn, schema).map_err(|e| format!("查询 SQLite 虚拟表失败: {}", e))?;
    if let Some(table) = table.filter(|table| shadows.contains(*table)) {
        return Err(format!(
            "「{table}」是虚拟表的内部表，不能单独导出，请导出它所属的虚拟表"
        ));
    }
    objects.retain(|object| !shadows.contains(&object.table_name));

    let mut table_data = BTreeMap::new();
    for object in &mut objects {
        if object.object_type != "table" || !virtual_tables.contains(&object.name) {
            continue;
        }
        cancellation.check()?;
        let data = virtual_table_data(&object.name, &object.sql, &shadows)?;
        table_data.insert(object.name.clone(), data);
        // 只有 FTS5 有 config 影子表。设置紧跟在定义之后恢复，写入数据时即可生效。
        if shadows.contains(&format!("{}_config", object.name)) {
            let settings = load_fts5_settings(conn, schema, &object.name)
                .map_err(|e| format!("读取全文索引「{}」的设置失败: {}", object.name, e))?;
            object.sql = std::iter::once(ensure_sqlite_semicolon(&object.sql))
                .chain(settings)
                .collect::<Vec<_>>()
                .join("\n");
        }
    }

    cancellation.check()?;
    let copied_shadows: Vec<&String> = table_data
        .values()
        .filter_map(|data| match data {
            VirtualTableData::ShadowTables(names) => Some(names),
            _ => None,
        })
        .flatten()
        .collect();
    let copied_shadows = serde_json::json!(copied_shadows).to_string();
    let column_sql = format!(
        "SELECT m.name AS table_name,
                x.name AS column_name
         FROM {}.sqlite_schema AS m
         JOIN pragma_table_xinfo(m.name, ?1) AS x
         WHERE m.type = 'table'
           AND m.name NOT GLOB 'sqlite_*'
           AND (?2 IS NULL OR m.name = ?2 OR m.name IN (SELECT value FROM json_each(?3)))
           AND x.hidden = 0
         ORDER BY m.name, x.cid",
        sqlite_id(schema)
    );
    let mut column_stmt = conn
        .prepare(&column_sql)
        .map_err(|e| format!("查询 SQLite 导出列失败: {}", e))?;
    let column_rows = column_stmt
        .query_map(rusqlite::params![schema, table, copied_shadows], |row| {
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

    let mut tables = Vec::new();
    let mut rebuild = Vec::new();
    for object in objects.iter().filter(|o| o.object_type == "table") {
        let mut export = |name: String, columns: Vec<String>, shadow_of: Option<String>| {
            tables.push(SqliteExportTable {
                name,
                columns,
                shadow_of,
            })
        };
        let name = object.name.clone();
        let mut columns = columns_by_table.remove(&name).unwrap_or_default();
        match table_data.remove(&name) {
            None | Some(VirtualTableData::Rows { with_rowid: false }) => {
                export(name, columns, None);
            }
            Some(VirtualTableData::Rows { with_rowid: true }) => {
                columns.insert(0, "rowid".to_string());
                export(name, columns, None);
            }
            Some(VirtualTableData::None) => export(name, Vec::new(), None),
            Some(VirtualTableData::Rebuild) => {
                export(name.clone(), Vec::new(), None);
                rebuild.push(name);
            }
            Some(VirtualTableData::ShadowTables(shadow_names)) => {
                export(name.clone(), Vec::new(), None);
                for shadow in shadow_names {
                    let columns = columns_by_table.remove(&shadow).unwrap_or_default();
                    export(shadow, columns, Some(name.clone()));
                }
            }
        }
    }

    Ok(SqliteExportMetadata {
        schema: schema.to_string(),
        objects,
        tables,
        rebuild,
    })
}

/// 返回库中的虚拟表和影子表。名称相似但不属于虚拟表的普通表不在其中。
fn load_virtual_tables(
    conn: &rusqlite::Connection,
    schema: &str,
) -> rusqlite::Result<(BTreeSet<String>, BTreeSet<String>)> {
    let mut stmt = conn.prepare(
        "SELECT name, type = 'shadow' FROM pragma_table_list
         WHERE schema = ?1 COLLATE NOCASE AND type IN ('virtual', 'shadow')",
    )?;
    let mut rows = stmt.query([schema])?;
    let (mut virtual_tables, mut shadows) = (BTreeSet::new(), BTreeSet::new());
    while let Some(row) = rows.next()? {
        let names = if row.get(1)? {
            &mut shadows
        } else {
            &mut virtual_tables
        };
        names.insert(row.get(0)?);
    }
    Ok((virtual_tables, shadows))
}

const TEXT_LITERAL_FUNCTION: &str = "connect_studio_text_literal";

/// SQLite 的 `quote` 遇到 NUL 会截断文本，也会原样输出无效的 UTF-8，这两种文本改为由原始字节还原。
fn register_text_literal_function(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    conn.create_scalar_function(
        TEXT_LITERAL_FUNCTION,
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let bytes = context.get_raw(0).as_bytes()?;
            Ok(match std::str::from_utf8(bytes) {
                Ok(text) if !bytes.contains(&0) => sqlite_str(text),
                _ => {
                    let hex: String = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
                    format!("CAST(X'{hex}' AS TEXT)")
                }
            })
        },
    )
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
                .map(|column| {
                    let column = sqlite_id(column);
                    format!(
                        "CASE typeof({column}) WHEN 'text' \
                         THEN {TEXT_LITERAL_FUNCTION}({column}) ELSE quote({column}) END"
                    )
                })
                .collect::<Vec<_>>()
                .join(" || ', ' || ");
            format!(
                "SELECT * FROM (SELECT {} AS table_order, {} AS table_name, {} AS values_sql FROM {} LIMIT {})",
                idx,
                sqlite_str(&table.name),
                values_sql,
                sqlite_qualified_id(schema, &table.name),
                // 影子表不能截断，多读一行用来判断是否超出上限。
                max_rows.saturating_add(u64::from(table.shadow_of.is_some()))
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
        register_text_literal_function(conn)
            .map_err(|e| format!("导出 SQLite 表数据失败: {}", e))?;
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
        for table in &tables {
            let rows = rows_by_table.get(&table.name).map_or(0, Vec::len);
            if let Some(owner) = table.shadow_of.as_ref().filter(|_| rows as u64 > max_rows) {
                return Err(format!(
                    "全文索引「{owner}」无法逐行读出，只能完整导出索引数据，其行数超过每表上限 {max_rows}；请调高上限后重试"
                ));
            }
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
        let tables = metadata.tables.iter().filter(|table| {
            table.name == object.name || table.shadow_of.as_ref() == Some(&object.name)
        });
        for table in tables {
            let Some(batch) = inserts_by_table.remove(table.name.as_str()) else {
                continue;
            };
            if table.shadow_of.is_some() {
                // 清除创建虚拟表时写入的初始内容。
                out.push_str(&format!("DELETE FROM {};\n", sqlite_id(&table.name)));
            }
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
        // 内容可以来自视图；触发器可能同步索引，因此在触发器之前重建。
        if object_type == "trigger" && !metadata.rebuild.is_empty() {
            out.push_str("-- 以下全文索引根据外部内容表重建，单独导入时请先导入内容表\n");
            for name in &metadata.rebuild {
                out.push_str(&rebuild_full_text_sql(name));
                out.push('\n');
            }
        }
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
