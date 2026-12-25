//! SQL 文件导入/导出命令：共享常量、进度事件与通用辅助函数。

use crate::db_ws::util::format_fs_err;

mod export;
mod import;
#[cfg(test)]
mod tests;

pub use export::*;
pub use import::*;

const IMPORT_PROGRESS_EMIT_INTERVAL: usize = 25;
/// 流式导入遇到大单条语句时，至少每推进 256 KB 也上报一次进度
const IMPORT_PROGRESS_EMIT_BYTES_INTERVAL: u64 = 256 * 1024;
/// 失败详情最多记录条数，避免极大脚本时响应体过大
const MAX_RECORDED_IMPORT_FAILURES: usize = 80;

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

#[cfg(test)]
mod cancel_tests;
#[cfg(test)]
mod engine_tests;
