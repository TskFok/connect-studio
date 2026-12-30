//! 逐条执行 SQL 脚本：取连接、切换库、可选的整体事务，以及取消后的连接清理。
//! 路径授权、打开文件、进度事件和统计汇总都由命令层负责。

use crate::db_ws::db::sql_script::{SqlImportDialect, SqlStatementStream, StreamedSqlStatement};
use crate::db_ws::db::table_query::{QueryCancellation, QueryGuard};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

pub mod clickhouse;
pub mod mysql;
pub mod postgres;
mod runner;
pub mod sqlite;
pub mod sqlserver;
pub mod statements;
#[cfg(test)]
mod tests;

/// 导入被用户中断时返回的错误。前端据此区分中断与失败，通过绑定读取该文案。
pub const IMPORT_CANCELLED: &str = "导入已中断";

pub struct SqlImportRequest {
    /// 执行前切换到的库；PostgreSQL 为 schema，SQLite 与 SQL Server 忽略。
    pub database: Option<String>,
    pub script: OpenedImportStream,
    /// 整份脚本放进单个事务，任意语句失败或中断时整体回滚。
    pub transactional: bool,
    /// 决定取消和提交谁先生效，同时携带取消信号。
    pub gate: Arc<CommitGate>,
    /// 每条语句执行后调用一次；被中断的语句不会报告。
    pub record: Box<dyn Fn(&StreamedSqlStatement, Result<(), String>) + Send + Sync>,
    /// 读到脚本末尾时调用一次，早于提交。
    pub on_eof: Box<dyn Fn() + Send + Sync>,
}

/// 已打开并读出第一条语句的脚本。
pub struct OpenedImportStream {
    /// 打开时使用的方言，后续识别事务语句时沿用。
    pub dialect: SqlImportDialect,
    pub first: StreamedSqlStatement,
    pub stream: SqlStatementStream<std::fs::File>,
    pub bytes_total: u64,
}

pub struct CommitGate {
    guard: parking_lot::Mutex<Option<QueryGuard>>,
    pub token: QueryCancellation,
    /// 执行成功、但所在事务由脚本自己开启且没有提交，因而被回滚的语句数。由引擎在执行中更新，
    /// 尚未结束的事务也先计入：脚本随时可能中断，而会话结束时服务器会回滚。
    pub uncommitted: AtomicU32,
}

impl CommitGate {
    pub fn new(guard: QueryGuard) -> Self {
        let token = guard.cancellation.clone();
        Self {
            guard: parking_lot::Mutex::new(Some(guard)),
            token,
            uncommitted: AtomicU32::new(0),
        }
    }

    /// 原子关闭取消窗口并检查是否已收到取消请求，避免提交与取消同时成功。
    pub fn close(&self) -> Result<(), String> {
        if let Some(guard) = self.guard.lock().take() {
            guard.finish()
        } else {
            self.token.check()
        }
    }

    /// 导入中途出错（例如读取文件失败）时，说明脚本自己开启的事务已经回滚。
    fn note_uncommitted(&self, error: String) -> String {
        if !self.token.is_cancelled() && self.uncommitted.load(Ordering::Acquire) > 0 {
            format!("{error}（事务未提交，已自动回滚）")
        } else {
            error
        }
    }
}

/// 统计脚本自己控制的事务中有多少条语句没有提交，见 [`CommitGate::uncommitted`]。
#[derive(Default)]
struct ScriptTransaction {
    /// 当前事务中成功的条数。
    open: u32,
    /// 已随事务丢失的条数。
    lost: u32,
}

impl ScriptTransaction {
    /// 一条语句在尚未结束的事务中执行成功。
    fn executed(&mut self) {
        self.open += 1;
    }

    /// 事务已提交，或按脚本的要求回滚：后者是脚本预期的结果，不计入。
    fn ended(&mut self) {
        self.open = 0;
    }

    /// 服务器因出错回滚了事务。
    fn rolled_back(&mut self) {
        self.lost += std::mem::take(&mut self.open);
    }

    fn uncommitted(&self) -> u32 {
        self.lost + self.open
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TxRunOutcome {
    NonTransactional,
    Committed,
    RolledBackOnError,
    RolledBackOnCancel,
    InterruptedInFlight,
    RollbackFailed {
        cancelled: bool,
        error: String,
    },
    /// 事务内遇到不可执行错误（如显式事务语句、流读取/UTF-8 错误），已成功回滚，需作为 Err 返回给调用方
    AbortedRolledBack(String),
    /// 事务内遇到不可执行错误且回滚失败（需丢弃连接），需作为 Err 返回给调用方
    AbortedRollbackFailed(String),
}
