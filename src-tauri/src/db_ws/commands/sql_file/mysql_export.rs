//! MySQL 导出：建表语句、数据分批写出。

use crate::db_ws::db::data_tasks::adapters::mysql::is_generated_column;
use crate::db_ws::db::sql_utils::{esc_id, esc_str, strip_export_schema_qualifiers};
use crate::db_ws::db::table_query::QueryCancellation;
use crate::db_ws::models::types::{ExportSqlFileResult, TableInfo};
use mysql_async::Value as MyValue;
use std::io::BufWriter;
use std::io::Write;
use std::time::Instant;
use tauri::AppHandle;
use tauri::Emitter;

use super::*;

pub(super) fn format_cell_for_export(v: Option<&MyValue>) -> String {
    match v {
        None => "NULL".to_string(),
        Some(MyValue::NULL) => "NULL".to_string(),
        Some(MyValue::Int(i)) => i.to_string(),
        Some(MyValue::UInt(u)) => u.to_string(),
        Some(MyValue::Float(f)) => format!("{}", f),
        Some(MyValue::Double(d)) => format!("{}", d),
        Some(MyValue::Bytes(b)) => {
            if let Ok(s) = std::str::from_utf8(b) {
                esc_str(s)
            } else {
                let hex: String = b.iter().map(|x| format!("{:02X}", x)).collect();
                format!("X'{}'", hex)
            }
        }
        Some(MyValue::Date(y, m, d, h, mi, s, us)) => {
            if *h == 0 && *mi == 0 && *s == 0 && *us == 0 {
                esc_str(&format!("{:04}-{:02}-{:02}", y, m, d))
            } else {
                esc_str(&format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:06}",
                    y, m, d, h, mi, s, us
                ))
            }
        }
        Some(MyValue::Time(neg, days, h, mi, s, us)) => {
            let sign = if *neg { "-" } else { "" };
            let total_hours = *days * 24 + (*h as u32);
            esc_str(&format!(
                "{}{:}:{:02}:{:02}.{:06}",
                sign, total_hours, mi, s, us
            ))
        }
    }
}

pub(super) fn write_insert_batch<W: Write>(
    file: &mut W,
    table: &str,
    column_count: usize,
    cols_sql: &str,
    batch: &[mysql_async::Row],
) -> Result<(), String> {
    // 仅表名，依赖导入端已 USE 目标库（与本应用导入行为一致）
    let table_ref = esc_id(table);
    let mut values_parts: Vec<String> = Vec::new();
    for row in batch {
        let mut vals: Vec<String> = Vec::new();
        for i in 0..column_count {
            vals.push(format_cell_for_export(row.as_ref(i)));
        }
        values_parts.push(format!("({})", vals.join(", ")));
    }
    writeln!(
        file,
        "INSERT INTO {} ({}) VALUES {};",
        table_ref,
        cols_sql,
        values_parts.join(", ")
    )
    .map_err(|e| format_fs_err("写入导出文件失败", e))?;
    Ok(())
}

pub(super) fn write_mysql_export_header(
    file: &mut impl Write,
    options: SqlExportOptions<'_>,
) -> Result<(), String> {
    writeln!(file, "-- Exported by DB Connect\n-- Source database (metadata only): {} | include_data: {} | max_rows_per_table: {}\n-- Import: choose target database in app before import, or add a USE your_db line yourself\nSET NAMES utf8mb4;\nSET FOREIGN_KEY_CHECKS=0;\n",
        options.database.replace(['\r', '\n'], " "), options.include_data, options.max_rows)
        .map_err(|e| format_fs_err("写入导出文件失败", e))
}

pub(super) fn finish_mysql_export(mut file: impl Write) -> Result<(), String> {
    writeln!(file, "\nSET FOREIGN_KEY_CHECKS=1;")
        .and_then(|_| file.flush())
        .map_err(|e| format_fs_err("写入导出文件失败", e))
}

pub(super) async fn load_mysql_create_relation(
    conn: &mut mysql_async::Conn,
    database: &str,
    table: &str,
    allow_view: bool,
) -> Result<Option<String>, String> {
    let query = format!("SHOW CREATE TABLE {}.{}", esc_id(database), esc_id(table));
    let row: Option<mysql_async::Row> = conn
        .query_first(query)
        .await
        .map_err(|e| format!("SHOW CREATE TABLE `{}` 失败: {}", table, e))?;
    Ok(row
        .and_then(|row| {
            row.get::<String, _>("Create Table").or_else(|| {
                if allow_view {
                    row.get::<String, _>("Create View")
                } else {
                    None
                }
            })
        })
        .map(|ddl| strip_export_schema_qualifiers(&ddl, database)))
}

pub(super) async fn write_mysql_export_data(
    conn: &mut mysql_async::Conn,
    file: &mut (impl Write + Send),
    table: &str,
    query: String,
    token: &QueryCancellation,
) -> Result<u64, String> {
    token.check()?;
    let data_error = |e| format!("导出表 `{}` 数据失败: {}", table, e);
    // 逐行读取结果集，按固定大小写入文件。
    let mut result = conn.query_iter(query).await.map_err(data_error)?;
    let Some(columns) = result.columns() else {
        return Ok(0);
    };
    let cols_sql = columns
        .iter()
        .map(|col| esc_id(&col.name_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let mut batch = Vec::with_capacity(EXPORT_INSERT_BATCH);
    let mut count = 0;
    while let Some(row) = result.next().await.map_err(data_error)? {
        token.check()?;
        batch.push(row);
        if batch.len() == EXPORT_INSERT_BATCH {
            write_insert_batch(file, table, columns.len(), &cols_sql, &batch)?;
            count += batch.len() as u64;
            batch.clear();
        }
    }
    if !batch.is_empty() {
        write_insert_batch(file, table, columns.len(), &cols_sql, &batch)?;
        count += batch.len() as u64;
    }
    Ok(count)
}

pub(super) async fn export_mysql_table_to_file(
    conn: &mut mysql_async::Conn,
    options: SqlExportOptions<'_>,
    table: &str,
    file_path: String,
    mut file: BufWriter<std::fs::File>,
) -> Result<ExportSqlFileResult, String> {
    let start = Instant::now();
    let ddl = load_mysql_create_relation(conn, options.database, table, false)
        .await?
        .ok_or_else(|| format!("找不到可导出的表「{}」", table))?;
    write_mysql_export_header(&mut file, options)?;
    writeln!(file, "{}", ensure_semicolon(&ddl))
        .map_err(|e| format_fs_err("写入导出文件失败", e))?;

    let mut insert_rows = 0;
    if options.include_data {
        options.token.check()?;
        let table_ref = format!("{}.{}", esc_id(options.database), esc_id(table));
        let columns: Vec<mysql_async::Row> = conn
            .query(format!("SHOW COLUMNS FROM {table_ref}"))
            .await
            .map_err(|e| format!("读取表「{}」的列失败: {}", table, e))?;
        let columns = columns
            .iter()
            .filter(|row| {
                !row.get::<String, _>("Extra")
                    .is_some_and(|extra| is_generated_column(&extra))
            })
            .filter_map(|row| row.get::<String, _>("Field"))
            .map(|name| esc_id(&name))
            .collect::<Vec<_>>();
        if !columns.is_empty() {
            let query = format!(
                "SELECT {} FROM {table_ref} LIMIT {}",
                columns.join(", "),
                options.max_rows
            );
            insert_rows =
                write_mysql_export_data(conn, &mut file, table, query, options.token).await?;
        }
    }
    finish_mysql_export(file)?;
    Ok(ExportSqlFileResult {
        tables_exported: 1,
        views_exported: 0,
        triggers_exported: 0,
        events_exported: 0,
        insert_rows,
        file_path,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

pub(super) async fn export_mysql_database_to_file_impl(
    app: &AppHandle<impl tauri::Runtime>,
    conn: &mut mysql_async::Conn,
    options: SqlExportOptions<'_>,
    file_path: String,
    mut file: BufWriter<std::fs::File>,
) -> Result<ExportSqlFileResult, String> {
    let SqlExportOptions {
        database,
        table,
        include_data,
        max_rows,
        token,
    } = options;
    if let Some(table) = table {
        return export_mysql_table_to_file(conn, options, table, file_path, file).await;
    }

    let query = format!("SHOW TABLE STATUS FROM {}", esc_id(database));
    let rows: Vec<mysql_async::Row> = conn
        .query(&query)
        .await
        .map_err(|e| format!("列出表失败: {}", e))?;

    let mut tables: Vec<TableInfo> = rows
        .iter()
        .map(|row| {
            let engine: Option<String> = row.get("Engine").flatten();
            let table_type = if engine.is_some() {
                "TABLE".to_string()
            } else {
                "VIEW".to_string()
            };
            TableInfo {
                name: row
                    .get::<Option<String>, _>("Name")
                    .flatten()
                    .unwrap_or_default(),
                table_type,
                engine,
                rows: row.get::<Option<u64>, _>("Rows").flatten(),
                data_length: row.get::<Option<u64>, _>("Data_length").flatten(),
                index_length: row.get::<Option<u64>, _>("Index_length").flatten(),
                comment: row
                    .get::<Option<String>, _>("Comment")
                    .flatten()
                    .unwrap_or_default(),
            }
        })
        .collect();

    tables.sort_by(|a, b| {
        let oa = if a.table_type == "TABLE" { 0 } else { 1 };
        let ob = if b.table_type == "TABLE" { 0 } else { 1 };
        oa.cmp(&ob).then_with(|| a.name.cmp(&b.name))
    });

    token.check()?;
    let trig_q = format!("SHOW TRIGGERS FROM {}", esc_id(database));
    let trig_rows: Vec<mysql_async::Row> = conn
        .query(&trig_q)
        .await
        .map_err(|e| format!("列出触发器失败: {}", e))?;

    let mut trigger_names: Vec<String> = trig_rows
        .iter()
        .filter_map(|row| row.get::<Option<String>, _>("Trigger").flatten())
        .collect();
    trigger_names.sort();
    trigger_names.dedup();

    token.check()?;
    let ev_q = format!("SHOW EVENTS FROM {}", esc_id(database));
    let ev_rows: Vec<mysql_async::Row> = conn
        .query(&ev_q)
        .await
        .map_err(|e| format!("列出定时事件失败: {}", e))?;

    let mut event_names: Vec<String> = ev_rows
        .iter()
        .filter_map(|row| row.get::<Option<String>, _>("Name").flatten())
        .collect();
    event_names.sort();
    event_names.dedup();

    let total_steps = tables.len() + trigger_names.len() + event_names.len();
    let total_steps_u32 = total_steps as u32;
    let _ = app.emit(
        "sql-export-progress",
        SqlExportProgress {
            current: 0,
            total: total_steps_u32.max(1),
        },
    );

    let start = Instant::now();

    token.check()?;
    write_mysql_export_header(&mut file, options)?;

    let mut tables_exported: u32 = 0;
    let mut views_exported: u32 = 0;
    let mut insert_rows: u64 = 0;
    let mut triggers_exported: u32 = 0;
    let mut events_exported: u32 = 0;
    let mut step: u32 = 0;

    for t in &tables {
        token.check()?;
        if let Some(ddl) = load_mysql_create_relation(conn, database, &t.name, true).await? {
            writeln!(file).map_err(|e| format_fs_err("写入导出文件失败", e))?;
            writeln!(file, "/* `{}` */", t.name)
                .map_err(|e| format_fs_err("写入导出文件失败", e))?;
            writeln!(file, "{};", ddl).map_err(|e| format_fs_err("写入导出文件失败", e))?;

            if t.table_type == "TABLE" {
                tables_exported += 1;
            } else {
                views_exported += 1;
            }

            if include_data && t.table_type == "TABLE" {
                let query = format!(
                    "SELECT * FROM {}.{} LIMIT {}",
                    esc_id(database),
                    esc_id(&t.name),
                    max_rows
                );
                insert_rows +=
                    write_mysql_export_data(conn, &mut file, &t.name, query, token).await?;
            }
        }

        step += 1;
        let _ = app.emit(
            "sql-export-progress",
            SqlExportProgress {
                current: step,
                total: total_steps_u32.max(1),
            },
        );
    }

    if !trigger_names.is_empty() {
        writeln!(file).map_err(|e| format_fs_err("写入导出文件失败", e))?;
        writeln!(file, "/* Triggers */").map_err(|e| format_fs_err("写入导出文件失败", e))?;
        for name in &trigger_names {
            token.check()?;
            let def_q = format!("SHOW CREATE TRIGGER {}.{}", esc_id(database), esc_id(name));
            let def_rows: Vec<mysql_async::Row> = conn
                .query(&def_q)
                .await
                .map_err(|e| format!("SHOW CREATE TRIGGER `{}` 失败: {}", name, e))?;
            if let Some(row) = def_rows.first() {
                let ddl: Option<String> = row
                    .get::<Option<String>, _>("SQL Original Statement")
                    .flatten();
                if let Some(ddl) = ddl {
                    let ddl = strip_export_schema_qualifiers(&ddl, database);
                    writeln!(file).map_err(|e| format_fs_err("写入导出文件失败", e))?;
                    writeln!(file, "/* trigger `{}` */", name)
                        .map_err(|e| format_fs_err("写入导出文件失败", e))?;
                    writeln!(file, "{};", ddl).map_err(|e| format_fs_err("写入导出文件失败", e))?;
                    triggers_exported += 1;
                }
            }
            step += 1;
            let _ = app.emit(
                "sql-export-progress",
                SqlExportProgress {
                    current: step,
                    total: total_steps_u32.max(1),
                },
            );
        }
    }

    if !event_names.is_empty() {
        writeln!(file).map_err(|e| format_fs_err("写入导出文件失败", e))?;
        writeln!(file, "/* Events (event_scheduler) */")
            .map_err(|e| format_fs_err("写入导出文件失败", e))?;
        for ev_name in &event_names {
            token.check()?;
            let def_q = format!("SHOW CREATE EVENT {}.{}", esc_id(database), esc_id(ev_name));
            let def_rows: Vec<mysql_async::Row> = conn
                .query(&def_q)
                .await
                .map_err(|e| format!("SHOW CREATE EVENT `{}` 失败: {}", ev_name, e))?;
            if let Some(row) = def_rows.first() {
                let ddl: Option<String> = row.get::<Option<String>, _>("Create Event").flatten();
                if let Some(ddl) = ddl {
                    let ddl = strip_export_schema_qualifiers(&ddl, database);
                    writeln!(file).map_err(|e| format_fs_err("写入导出文件失败", e))?;
                    writeln!(file, "/* event `{}` */", ev_name)
                        .map_err(|e| format_fs_err("写入导出文件失败", e))?;
                    writeln!(file, "{};", ddl).map_err(|e| format_fs_err("写入导出文件失败", e))?;
                    events_exported += 1;
                }
            }
            step += 1;
            let _ = app.emit(
                "sql-export-progress",
                SqlExportProgress {
                    current: step,
                    total: total_steps_u32.max(1),
                },
            );
        }
    }

    let _ = app.emit(
        "sql-export-progress",
        SqlExportProgress {
            current: total_steps_u32.max(1),
            total: total_steps_u32.max(1),
        },
    );

    token.check()?;
    finish_mysql_export(file)?;

    Ok(ExportSqlFileResult {
        tables_exported,
        views_exported,
        triggers_exported,
        events_exported,
        insert_rows,
        file_path,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}
