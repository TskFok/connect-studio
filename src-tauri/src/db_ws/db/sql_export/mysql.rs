//! MySQL 导出：建表语句、数据分批写出。

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::data_tasks::adapters::mysql::is_generated_column;
use crate::db_ws::db::mysql_routines::{show_create_program, MysqlStoredProgram};
use crate::db_ws::db::mysql_table_data::finish_mysql_table_query;
use crate::db_ws::db::mysql_value::exact_float_expression;
use crate::db_ws::db::sql_script::{split_sql_statements_for_dialect, SqlImportDialect};
use crate::db_ws::db::sql_utils::{
    esc_id, esc_str, mysql_view_references, strip_export_schema_qualifiers,
    strip_program_schema_qualifiers,
};
use crate::db_ws::models::types::TableInfo;
use mysql_async::prelude::*;
use mysql_async::{Pool, Value as MyValue};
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
/// 结束符另起一行，不会落入语句体末尾的行注释。服务器按创建时的 `sql_mode` 解析和执行它们，
/// 因此新建前切换到原来的模式，之后恢复；事件还会记录创建时的会话时区，同样处理。
pub(super) fn write_mysql_stored_program(
    file: &mut impl Write,
    database: &str,
    kind: &str,
    name: &str,
    program: &MysqlStoredProgram,
) -> Result<(), String> {
    let ddl = strip_program_schema_qualifiers(&program.ddl, database, &program.sql_mode);
    // MySQL 8 已移除 NO_AUTO_CREATE_USER，设置它会报错；它只影响 GRANT 能否顺带新建用户。
    let sql_mode = program
        .sql_mode
        .split(',')
        .filter(|mode| *mode != "NO_AUTO_CREATE_USER")
        .collect::<Vec<_>>()
        .join(",");
    let create = format!(
        "/* {} `{name}` */\nDELIMITER ;;\n{ddl}\n;;\nDELIMITER ;",
        kind.to_lowercase()
    );
    // 导入时总把反斜杠当作转义符，NO_BACKSLASH_ESCAPES 下的 `'C:\'` 会使后面的语句并入其中。
    if split_sql_statements_for_dialect(SqlImportDialect::MySql, &format!("{create}\nSELECT 1;"))
        .last()
        .is_none_or(|last| last != "SELECT 1")
    {
        return Err(format!(
            "`{name}` 的定义在 NO_BACKSLASH_ESCAPES 模式下以反斜杠结束字符串，导入时无法正确拆分，已停止导出"
        ));
    }
    let (set_time_zone, restore_time_zone) = match &program.time_zone {
        Some(time_zone) => (
            format!(
                "SET @saved_time_zone = @@time_zone;\nSET time_zone = {};\n",
                esc_str(time_zone)
            ),
            "\nSET time_zone = @saved_time_zone;",
        ),
        None => (String::new(), ""),
    };
    writeln!(
        file,
        "\nSET @saved_sql_mode = @@sql_mode;\nSET sql_mode = {};\n{set_time_zone}{create}\n\
         SET sql_mode = @saved_sql_mode;{restore_time_zone}",
        esc_str(&sql_mode)
    )
    .map_err(|e| format_fs_err("写入导出文件失败", e))
}

/// 自增列中的 0 在导入时默认会被换成新的自增值，写入数据期间关闭这一行为。
/// 只包住 INSERT：建表和创建触发器、存储过程时的 `sql_mode` 会被服务器记录下来。
const KEEP_ZERO_IDS: &str =
    "SET @OLD_SQL_MODE=@@SQL_MODE, SQL_MODE=CONCAT(@@SQL_MODE, ',NO_AUTO_VALUE_ON_ZERO');";
const RESTORE_SQL_MODE: &str = "SET SQL_MODE=@OLD_SQL_MODE;";

/// `TIMESTAMP` 的数据和建表语句中的默认值都按会话时区显示和解析，导出和导入须使用同一时区。
/// 只包住表：事件会记录创建时的会话时区，不能在文件开头统一设置。
const EXPORT_TIME_ZONE: &str = "SET time_zone = '+00:00'";
const USE_EXPORT_TIME_ZONE: &str = "SET @OLD_TIME_ZONE=@@TIME_ZONE, TIME_ZONE='+00:00';";
const RESTORE_TIME_ZONE: &str = "SET TIME_ZONE=@OLD_TIME_ZONE;";

/// 按引用关系排列视图，被引用的在前，其余保持原来的顺序；传入名称和去掉库名的定义。
pub(super) fn sort_mysql_views(views: Vec<(String, String)>) -> Vec<(String, String)> {
    let references: Vec<Vec<usize>> = views
        .iter()
        .map(|(name, ddl)| {
            let used = mysql_view_references(ddl);
            let is_reference =
                |other: &usize| views[*other].0 != *name && used.contains(&views[*other].0);
            (0..views.len()).filter(is_reference).collect()
        })
        .collect();
    let mut views: Vec<_> = views.into_iter().map(Some).collect();
    references_first(&references)
        .into_iter()
        .filter_map(|index| views[index].take())
        .collect()
}

/// 列出库中的存储过程和函数，返回类型（`FUNCTION` 或 `PROCEDURE`）和名称。
/// 账号没有任何权限的例程不会列出，无从得知其存在。
async fn list_mysql_routines(
    conn: &mut mysql_async::Conn,
    database: &str,
) -> Result<Vec<(String, String)>, String> {
    // information_schema 比较库名时忽略大小写，而库名区分大小写时 `shop` 与 `Shop` 是两个库。
    let routines: Vec<(String, String)> = conn
        .exec(
            "SELECT ROUTINE_TYPE, ROUTINE_NAME FROM INFORMATION_SCHEMA.ROUTINES \
             WHERE ROUTINE_SCHEMA = ? AND (@@lower_case_table_names <> 0 \
             OR CAST(ROUTINE_SCHEMA AS BINARY) = CAST(? AS BINARY)) \
             ORDER BY ROUTINE_TYPE, ROUTINE_NAME",
            (database, database),
        )
        .await
        .map_err(|e| format!("列出存储过程和函数失败: {}", e))?;
    ensure_mysql_routines_exportable(&routines)?;
    Ok(routines)
}

/// MariaDB 还有 `PACKAGE` 与 `PACKAGE BODY`，它们只能在 Oracle 模式下创建。
pub(super) fn ensure_mysql_routines_exportable(
    routines: &[(String, String)],
) -> Result<(), String> {
    match routines
        .iter()
        .find(|(kind, _)| kind != "PROCEDURE" && kind != "FUNCTION")
    {
        Some((kind, name)) => Err(format!(
            "暂不支持导出 {kind} `{name}`，为避免遗漏已停止导出；可改为逐表导出"
        )),
        None => Ok(()),
    }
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

/// 导出数据时读取一列所用的表达式。
pub(super) fn export_column_expression(name: &str, column_type: &str) -> String {
    exact_float_expression(name, column_type).unwrap_or_else(|| esc_id(name))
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
        .filter_map(|row| {
            let name = row.get::<String, _>("Field")?;
            let column_type = row.get::<String, _>("Type").unwrap_or_default();
            Some((esc_id(&name), export_column_expression(&name, &column_type)))
        })
        .collect::<Vec<_>>();
    if columns.is_empty() {
        return Ok(0);
    }
    // 表达式在结果集中的列名不是原列名，INSERT 的列名因此取自表结构。
    let (names, expressions): (Vec<_>, Vec<_>) = columns.into_iter().unzip();
    let cols_sql = names.join(", ");
    let query = format!(
        "SELECT {} FROM {table_ref} LIMIT {}",
        expressions.join(", "),
        options.max_rows
    );
    token.check()?;
    let data_error = |e| format!("导出表 `{}` 数据失败: {}", table, e);
    // 逐行读取结果集，按固定大小写入文件。
    let mut result = conn.query_iter(query).await.map_err(data_error)?;
    let mut batch = Vec::with_capacity(EXPORT_INSERT_BATCH);
    let mut count = 0;
    while let Some(row) = result.next().await.map_err(data_error)? {
        token.check()?;
        batch.push(row);
        if count == 0 && batch.len() == 1 {
            writeln!(file, "{KEEP_ZERO_IDS}").map_err(|e| format_fs_err("写入导出文件失败", e))?;
        }
        if batch.len() == EXPORT_INSERT_BATCH {
            write_insert_batch(file, table, names.len(), &cols_sql, &batch)?;
            count += batch.len() as u64;
            batch.clear();
        }
    }
    if !batch.is_empty() {
        write_insert_batch(file, table, names.len(), &cols_sql, &batch)?;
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
    writeln!(file, "{USE_EXPORT_TIME_ZONE}\n{}", ensure_semicolon(&ddl))
        .map_err(|e| format_fs_err("写入导出文件失败", e))?;

    let mut insert_rows = 0;
    if options.include_data {
        insert_rows = write_mysql_export_data(conn, &mut file, options, table).await?;
    }
    writeln!(file, "{RESTORE_TIME_ZONE}").map_err(|e| format_fs_err("写入导出文件失败", e))?;
    finish_mysql_export(file)?;
    Ok(SqlExportSummary {
        tables_exported: 1,
        views_exported: 0,
        routines_exported: 0,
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
    // 归还连接池时会重置会话并重放用户的初始化语句；失败和取消时连接直接丢弃。
    conn.query_drop(EXPORT_TIME_ZONE)
        .await
        .map_err(|e| format!("设置导出时区失败: {}", e))?;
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

    writeln!(file, "{USE_EXPORT_TIME_ZONE}").map_err(|e| format_fs_err("写入导出文件失败", e))?;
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
    writeln!(file, "\n{RESTORE_TIME_ZONE}").map_err(|e| format_fs_err("写入导出文件失败", e))?;

    // 视图可以调用函数，创建视图时函数必须已存在；函数体引用的对象在创建时不检查。
    for (kind, name) in &routines {
        token.check()?;
        let program = show_create_program(conn, database, kind, name).await?;
        write_mysql_stored_program(&mut file, database, kind, name, &program)?;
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
            let program = show_create_program(conn, database, "TRIGGER", name).await?;
            write_mysql_stored_program(&mut file, database, "TRIGGER", name, &program)?;
            triggers_exported += 1;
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
            let program = show_create_program(conn, database, "EVENT", ev_name).await?;
            write_mysql_stored_program(&mut file, database, "EVENT", ev_name, &program)?;
            events_exported += 1;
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
        routines_exported: routines.len() as u32,
        triggers_exported,
        events_exported,
        insert_rows,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}
