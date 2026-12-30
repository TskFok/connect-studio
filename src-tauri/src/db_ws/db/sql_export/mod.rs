//! 把整库或单表导出为 SQL 脚本，写入调用方给出的文件。
//! 路径授权、临时文件的创建与替换、进度事件的发送都由命令层负责。

use crate::db_ws::db::table_query::QueryCancellation;
use crate::db_ws::util::format_fs_err;
use std::io::Write;

pub mod clickhouse;
pub mod mysql;
pub mod postgres;
pub mod sqlite;
pub mod sqlserver;
#[cfg(test)]
mod tests;

const EXPORT_INSERT_BATCH: usize = 100;

pub type SqlExportFile = std::io::BufWriter<std::fs::File>;

/// 导出被用户取消时返回的错误。前端据此区分取消与失败，通过绑定读取该文案。
pub const EXPORT_CANCELLED: &str = "导出已取消";

#[derive(Clone, Copy)]
pub struct SqlExportOptions<'a> {
    pub token: &'a QueryCancellation,
    /// PostgreSQL 与 SQL Server 下指 schema。
    pub database: &'a str,
    /// 为 `None` 时导出整库。
    pub table: Option<&'a str>,
    pub include_data: bool,
    /// 每张表最多导出的行数。
    pub max_rows: u64,
    /// 以 `(已完成, 总数)` 报告步数；MySQL 单表导出不报告。
    pub progress: &'a (dyn Fn(u32, u32) + Send + Sync),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlExportSummary {
    pub tables_exported: u32,
    pub views_exported: u32,
    /// 存储过程与函数。
    pub routines_exported: u32,
    pub triggers_exported: u32,
    pub events_exported: u32,
    pub insert_rows: u64,
    /// 不含等待连接的时间。
    pub elapsed_ms: u64,
}

fn ensure_export_table_exists(table: Option<&str>, found: bool) -> Result<(), String> {
    if let Some(table) = table.filter(|_| !found) {
        return Err(format!("找不到可导出的表「{}」", table));
    }
    Ok(())
}

fn ensure_semicolon(sql: &str) -> String {
    let trimmed = sql.trim();
    if trimmed.ends_with(';') {
        trimmed.to_string()
    } else {
        format!("{};", trimmed)
    }
}

/// 排列编号为 `0..references.len()` 的对象，`references[i]` 是 `i` 引用的对象：
/// 被引用的在前，其余保持原来的顺序，循环引用不影响终止。
fn references_first(references: &[Vec<usize>]) -> Vec<usize> {
    fn visit(
        index: usize,
        references: &[Vec<usize>],
        visited: &mut [bool],
        order: &mut Vec<usize>,
    ) {
        if !std::mem::replace(&mut visited[index], true) {
            for &reference in &references[index] {
                visit(reference, references, visited, order);
            }
            order.push(index);
        }
    }

    let mut visited = vec![false; references.len()];
    let mut order = Vec::with_capacity(references.len());
    for index in 0..references.len() {
        visit(index, references, &mut visited, &mut order);
    }
    order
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
