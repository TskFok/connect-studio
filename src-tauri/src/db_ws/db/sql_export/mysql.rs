//! MySQL 导出：建表语句、数据分批写出。

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::data_tasks::adapters::mysql::is_generated_column;
use crate::db_ws::db::mysql_table_data::finish_mysql_table_query;
use crate::db_ws::db::sql_utils::{
    esc_id, esc_str, mysql_view_references, strip_export_schema_qualifiers,
};
use crate::db_ws::models::types::TableInfo;
use mysql_async::prelude::*;
use mysql_async::{Pool, Value as MyValue};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::time::Instant;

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

/// 触发器、事件、存储过程和函数可能含 `BEGIN ... END`，用 `DELIMITER` 避免导入时在语句体的分号处切断。
/// 结束符另起一行，不会落入语句体末尾的行注释。
pub(super) fn write_mysql_stored_program(
    file: &mut impl Write,
    kind: &str,
    name: &str,
    ddl: &str,
) -> Result<(), String> {
    writeln!(
        file,
        "\n/* {kind} `{name}` */\nDELIMITER ;;\n{ddl}\n;;\nDELIMITER ;"
    )
    .map_err(|e| format_fs_err("写入导出文件失败", e))
}

/// 自增列中的 0 在导入时默认会被换成新的自增值，写入数据期间关闭这一行为。
/// 只包住 INSERT：建表和创建触发器、存储过程时的 `sql_mode` 会被服务器记录下来。
const KEEP_ZERO_IDS: &str =
    "SET @OLD_SQL_MODE=@@SQL_MODE, SQL_MODE=CONCAT(@@SQL_MODE, ',NO_AUTO_VALUE_ON_ZERO');";
const RESTORE_SQL_MODE: &str = "SET SQL_MODE=@OLD_SQL_MODE;";

/// 按引用关系排列视图，被引用的在前，其余保持原来的顺序；传入名称和去掉库名的定义。
pub(super) fn sort_mysql_views(views: Vec<(String, String)>) -> Vec<(String, String)> {
    fn visit<'a>(
        name: &'a str,
        references: &HashMap<&'a str, Vec<&'a str>>,
        visited: &mut HashSet<&'a str>,
        order: &mut Vec<&'a str>,
    ) {
        if visited.insert(name) {
            for reference in &references[name] {
                visit(reference, references, visited, order);
            }
            order.push(name);
        }
    }

    let references: HashMap<&str, Vec<&str>> = views
        .iter()
        .map(|(name, ddl)| {
            let used = mysql_view_references(ddl);
            let others = views.iter().map(|(other, _)| other.as_str());
            let used = others.filter(|other| other != name && used.contains(*other));
            (name.as_str(), used.collect())
        })
        .collect();
    let mut visited = HashSet::new();
    let mut order = Vec::new();
    for (name, _) in &views {
        visit(name, &references, &mut visited, &mut order);
    }
    let positions: HashMap<String, usize> = order
        .iter()
        .enumerate()
        .map(|(i, name)| (name.to_string(), i))
        .collect();
    let mut views = views;
    views.sort_by_key(|(name, _)| positions[name]);
    views
}

/// 列出库中的存储过程和函数，返回类型（`FUNCTION` 或 `PROCEDURE`）和名称。
async fn list_mysql_routines(
    conn: &mut mysql_async::Conn,
    database: &str,
) -> Result<Vec<(String, String)>, String> {
    conn.query(format!(
        "SELECT ROUTINE_TYPE, ROUTINE_NAME FROM INFORMATION_SCHEMA.ROUTINES \
         WHERE ROUTINE_SCHEMA = {} AND ROUTINE_TYPE IN ('FUNCTION', 'PROCEDURE') \
         ORDER BY ROUTINE_TYPE, ROUTINE_NAME",
        esc_str(database)
    ))
    .await
    .map_err(|e| format!("列出存储过程和函数失败: {}", e))
}

/// 读取存储过程或函数的定义。没有权限时服务器返回空定义，此时报错，避免导出文件悄悄缺少对象。
async fn load_mysql_routine(
    conn: &mut mysql_async::Conn,
    database: &str,
    kind: &str,
    name: &str,
) -> Result<String, String> {
    let row: Option<mysql_async::Row> = conn
        .query_first(format!(
            "SHOW CREATE {kind} {}.{}",
            esc_id(database),
            esc_id(name)
        ))
        .await
        .map_err(|e| format!("SHOW CREATE {kind} `{name}` 失败: {e}"))?;
    let column = if kind == "FUNCTION" {
        "Create Function"
    } else {
        "Create Procedure"
    };
    row.and_then(|row| row.get::<Option<String>, _>(column).flatten())
        .map(|ddl| strip_export_schema_qualifiers(&ddl, database))
        .ok_or_else(|| {
            format!("当前账号没有权限读取 {kind} `{name}` 的定义，无法完整导出；请换用有权限的账号，或逐表导出")
        })
}

pub(super) fn finish_mysql_export(mut file: impl Write) -> Result<(), String> {
    writeln!(file, "\nSET FOREIGN_KEY_CHECKS=1;")
        .and_then(|_| file.flush())
        .map_err(|e| format_fs_err("写入导出文件失败", e))
}

fn write_relation(file: &mut impl Write, name: &str, ddl: &str) -> Result<(), String> {
    writeln!(file, "\n/* `{name}` */\n{ddl};").map_err(|e| format_fs_err("写入导出文件失败", e))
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

/// 生成列不接受显式值，不写入 INSERT。
pub(super) async fn write_mysql_export_data(
    conn: &mut mysql_async::Conn,
    file: &mut (impl Write + Send),
    options: SqlExportOptions<'_>,
    table: &str,
) -> Result<u64, String> {
    let token = options.token;
    token.check()?;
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
    if columns.is_empty() {
        return Ok(0);
    }
    let query = format!(
        "SELECT {} FROM {table_ref} LIMIT {}",
        columns.join(", "),
        options.max_rows
    );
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
        if count == 0 && batch.len() == 1 {
            writeln!(file, "{KEEP_ZERO_IDS}").map_err(|e| format_fs_err("写入导出文件失败", e))?;
        }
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
    if count > 0 {
        writeln!(file, "{RESTORE_SQL_MODE}").map_err(|e| format_fs_err("写入导出文件失败", e))?;
    }
    Ok(count)
}

pub(super) async fn export_mysql_table_to_file(
    conn: &mut mysql_async::Conn,
    options: SqlExportOptions<'_>,
    table: &str,
    mut file: SqlExportFile,
) -> Result<SqlExportSummary, String> {
    let start = Instant::now();
    let ddl = load_mysql_create_relation(conn, options.database, table, false)
        .await?
        .ok_or_else(|| format!("找不到可导出的表「{}」", table))?;
    write_mysql_export_header(&mut file, options)?;
    writeln!(file, "{}", ensure_semicolon(&ddl))
        .map_err(|e| format_fs_err("写入导出文件失败", e))?;

    let mut insert_rows = 0;
    if options.include_data {
        insert_rows = write_mysql_export_data(conn, &mut file, options, table).await?;
    }
    finish_mysql_export(file)?;
    Ok(SqlExportSummary {
        tables_exported: 1,
        views_exported: 0,
        triggers_exported: 0,
        events_exported: 0,
        insert_rows,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

pub async fn export(
    pool: &Pool,
    options: SqlExportOptions<'_>,
    file: SqlExportFile,
) -> Result<SqlExportSummary, String> {
    let token = options.token;
    // select! 只丢弃借用连接的查询，连接本身必须活到取消清理结束。
    let mut conn = token.run(get_conn_with_retry(pool)).await?;
    let result = token.run(export_on_conn(&mut conn, options, file)).await;
    finish_mysql_table_query(conn, result, token).await
}

async fn export_on_conn(
    conn: &mut mysql_async::Conn,
    options: SqlExportOptions<'_>,
    mut file: SqlExportFile,
) -> Result<SqlExportSummary, String> {
    let SqlExportOptions {
        database,
        table,
        include_data,
        token,
        progress,
        ..
    } = options;
    if let Some(table) = table {
        return export_mysql_table_to_file(conn, options, table, file).await;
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

    token.check()?;
    let routines = list_mysql_routines(conn, database).await?;

    let total_steps = tables.len() + routines.len() + trigger_names.len() + event_names.len();
    let total_steps_u32 = total_steps as u32;
    progress(0, total_steps_u32.max(1));

    let start = Instant::now();

    token.check()?;
    write_mysql_export_header(&mut file, options)?;

    let mut tables_exported: u32 = 0;
    let mut views_exported: u32 = 0;
    let mut insert_rows: u64 = 0;
    let mut triggers_exported: u32 = 0;
    let mut events_exported: u32 = 0;
    let mut step: u32 = 0;

    for t in tables.iter().filter(|t| t.table_type == "TABLE") {
        token.check()?;
        if let Some(ddl) = load_mysql_create_relation(conn, database, &t.name, true).await? {
            write_relation(&mut file, &t.name, &ddl)?;
            tables_exported += 1;
            if include_data {
                insert_rows += write_mysql_export_data(conn, &mut file, options, &t.name).await?;
            }
        }

        step += 1;
        progress(step, total_steps_u32.max(1));
    }

    // 视图可以调用函数，创建视图时函数必须已存在；函数体引用的对象在创建时不检查。
    for (kind, name) in &routines {
        token.check()?;
        let ddl = load_mysql_routine(conn, database, kind, name).await?;
        write_mysql_stored_program(&mut file, &kind.to_lowercase(), name, &ddl)?;
        step += 1;
        progress(step, total_steps_u32.max(1));
    }

    let mut views = Vec::new();
    for t in tables.iter().filter(|t| t.table_type != "TABLE") {
        token.check()?;
        if let Some(ddl) = load_mysql_create_relation(conn, database, &t.name, true).await? {
            views.push((t.name.clone(), ddl));
        }
        step += 1;
        progress(step, total_steps_u32.max(1));
    }
    for (name, ddl) in sort_mysql_views(views) {
        write_relation(&mut file, &name, &ddl)?;
        views_exported += 1;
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
                    write_mysql_stored_program(&mut file, "trigger", name, &ddl)?;
                    triggers_exported += 1;
                }
            }
            step += 1;
            progress(step, total_steps_u32.max(1));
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
                    write_mysql_stored_program(&mut file, "event", ev_name, &ddl)?;
                    events_exported += 1;
                }
            }
            step += 1;
            progress(step, total_steps_u32.max(1));
        }
    }

    progress(total_steps_u32.max(1), total_steps_u32.max(1));

    token.check()?;
    finish_mysql_export(file)?;

    Ok(SqlExportSummary {
        tables_exported,
        views_exported,
        triggers_exported,
        events_exported,
        insert_rows,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}
