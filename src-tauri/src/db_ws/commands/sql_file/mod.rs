//! SQL 文件导入/导出命令：共享常量、进度事件与通用辅助函数。

use crate::db_ws::db::table_query::QueryCancellation;
use mysql_async::prelude::*;
use std::io::ErrorKind;
use std::io::Write;

mod clickhouse_export;
mod export;
mod import;
mod import_executor;
mod import_statements;
mod mysql_export;
mod postgres_export;
mod sqlserver_export;
#[cfg(test)]
mod tests;

use clickhouse_export::*;
pub use export::*;
pub use import::*;
use import_executor::*;
use import_statements::*;
use mysql_export::*;
use postgres_export::*;
use sqlserver_export::*;

const EXPORT_INSERT_BATCH: usize = 100;
const IMPORT_PROGRESS_EMIT_INTERVAL: usize = 25;
/// 流式导入遇到大单条语句时，至少每推进 256 KB 也上报一次进度
const IMPORT_PROGRESS_EMIT_BYTES_INTERVAL: u64 = 256 * 1024;
/// 异步数据库驱动流式导入的有界通道容量：兼顾磁盘预读与内存上限
const STREAM_IMPORT_CHANNEL_CAPACITY: usize = 4;
/// 失败详情最多记录条数，避免极大脚本时响应体过大
const MAX_RECORDED_IMPORT_FAILURES: usize = 80;
const MAX_IMPORT_FAILURE_STATEMENT_PREVIEW_CHARS: usize = 160;

fn format_fs_err(context: &str, e: std::io::Error) -> String {
    let hint = match e.kind() {
        ErrorKind::PermissionDenied => "（权限不足，请检查文件或目录是否可读写）",
        ErrorKind::NotFound => "（路径不存在或父目录缺失）",
        ErrorKind::AlreadyExists => "（目标已存在）",
        _ => "",
    };
    format!("{}{}: {}", context, hint, e)
}

#[derive(Clone, serde::Serialize, specta::Type)]
struct SqlImportProgress {
    current: u32,
    total: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes_read: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes_total: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
pub struct DangerousSqlStatementPreview {
    statement_index: u32,
    statement_preview: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
pub struct PreviewSqlFileImportResult {
    statements_total: u32,
    dangerous_statements_total: u32,
    dangerous_statements: Vec<DangerousSqlStatementPreview>,
}

#[derive(Clone, serde::Serialize, specta::Type)]
struct SqlExportProgress {
    current: u32,
    total: u32,
}

fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn is_select_like(sql: &str) -> bool {
    let t = sql.trim_start();
    starts_with_ignore_ascii_case(t, "SELECT")
        || starts_with_ignore_ascii_case(t, "SHOW")
        || starts_with_ignore_ascii_case(t, "DESCRIBE")
        || starts_with_ignore_ascii_case(t, "DESC ")
        || starts_with_ignore_ascii_case(t, "EXPLAIN")
        || starts_with_ignore_ascii_case(t, "WITH")
}

#[derive(Clone, Copy)]
struct SqlExportOptions<'a> {
    token: &'a QueryCancellation,
    database: &'a str,
    table: Option<&'a str>,
    include_data: bool,
    max_rows: u64,
}

fn ensure_semicolon(sql: &str) -> String {
    let trimmed = sql.trim();
    if trimmed.ends_with(';') {
        trimmed.to_string()
    } else {
        format!("{};", trimmed)
    }
}

fn write_export_script(
    mut file: impl Write,
    script: &str,
    token: &QueryCancellation,
) -> Result<(), String> {
    for chunk in script.as_bytes().chunks(64 * 1024) {
        token.check()?;
        file.write_all(chunk)
            .map_err(|e| format_fs_err("写入导出文件失败", e))?;
    }
    token.check()?;
    file.flush()
        .map_err(|e| format_fs_err("写入导出文件失败", e))
}

#[cfg(test)]
mod cancel_tests;
