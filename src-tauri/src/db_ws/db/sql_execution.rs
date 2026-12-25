//! SQL 编辑器执行的脚本、结果与登记入口。登记表由应用状态持有，命令层把它借给适配器：
//! 各引擎能够登记的时机不同，由适配器决定何时登记。

use crate::db_ws::db::mysql_query::MysqlQueryRegistry;
use crate::db_ws::db::postgres::PostgresCancelHandle;
use crate::db_ws::db::table_query::QueryCancellation;
use crate::db_ws::models::types::SqlExecuteResult;
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

/// 语句成功后立即回传结果，不等整个脚本结束，避免同时占用全部结果的内存。
/// 每条语句至少回传一个结果；有多个时，除最后一个外都设置 `has_more`。
pub type ResultSink = Arc<dyn Fn(SqlExecuteResult) + Send + Sync>;

/// 执行出错后检查事务状态的时间上限：未读完的结果可能需要很久才能排空。
pub const TRANSACTION_CHECK_BUDGET: Duration = Duration::from_secs(2);

/// 一次执行的全部语句，依次在同一个会话中运行，遇到错误即停止。
///
/// 会话状态（当前库、变量、临时表、事务）不会带到下一次执行，也不会影响表格编辑等其他操作。
#[derive(Clone)]
pub struct SqlScript {
    pub database: Option<String>,
    pub statements: Vec<String>,
    pub read_only: bool,
    pub on_result: ResultSink,
    /// 每条语句开始前检查：取消后不再执行后续语句，但不中断执行中的语句。
    pub stop: QueryCancellation,
}

impl SqlScript {
    /// 只读连接上的首条语句就不允许执行时，无需登记和建立连接即可拒绝。
    /// 后续语句由引擎在轮到它时检查，此前的查询照常执行。
    pub fn reject_first(&self, allowed: fn(&str) -> bool, message: &str) -> Option<ScriptOutcome> {
        let first = self.statements.first()?;
        (self.read_only && !allowed(first)).then(|| ScriptOutcome {
            error: Some(message.to_string()),
            transaction: TransactionEnd::Closed,
        })
    }
}

/// 脚本结束时会话中事务的去向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransactionEnd {
    /// 没有遗留事务。
    Closed,
    /// 遗留的事务已回滚。
    RolledBack,
    /// 未能确认事务状态，会话已关闭，由服务器回滚。
    Unknown,
}

impl TransactionEnd {
    /// 返回给用户的提示；没有遗留事务时为 `None`。
    pub fn notice(self) -> Option<&'static str> {
        match self {
            Self::Closed => None,
            Self::RolledBack => {
                Some("事务未提交，已自动回滚；请把 BEGIN 到 COMMIT 放在同一次执行中")
            }
            Self::Unknown => Some("无法确认事务是否已结束，会话已关闭，未提交的改动不会生效"),
        }
    }
}

/// 脚本的结束状态。`error` 属于第一条没有执行完的语句，它可能已经回传了一部分结果。
#[derive(Debug, PartialEq, Eq)]
pub struct ScriptOutcome {
    pub error: Option<String>,
    pub transaction: TransactionEnd,
}

#[derive(Clone)]
pub enum RunningQuery {
    Postgres(Box<PostgresCancelHandle>),
    Sqlite(QueryCancellation),
    /// 引擎不支持取消，附带返回给用户的说明。
    Unsupported(&'static str),
}

/// 正在执行的查询，键为执行标识。
pub type RunningQueries = Mutex<HashMap<String, RunningQuery>>;

/// 一次带执行标识的 SQL 执行，以及它可以使用的登记表。
#[derive(Clone, Copy)]
pub struct SqlExecution<'a> {
    pub connection: &'a str,
    pub id: &'a str,
    /// MySQL 专用：登记早于取得连接，并保留早到的取消。
    pub mysql_queries: &'a MysqlQueryRegistry,
    /// 其他引擎使用。
    pub running_queries: &'a RunningQueries,
}

impl SqlExecution<'_> {
    /// 取消 `running_queries` 中的登记项；没有登记（可能已经执行完毕）时返回 `false`。
    pub async fn cancel_running(self) -> Result<bool, String> {
        let running = self.running_queries.lock().await.get(self.id).cloned();
        match running {
            None => Ok(false),
            Some(RunningQuery::Postgres(handle)) => handle.cancel().await.map(|()| true),
            Some(RunningQuery::Sqlite(cancellation)) => {
                cancellation.cancel();
                Ok(true)
            }
            Some(RunningQuery::Unsupported(message)) => Err(message.to_string()),
        }
    }
}

/// 执行期间登记 `query`，结束后移除；没有执行标识时直接执行。
pub async fn run_registered<T>(
    execution: Option<SqlExecution<'_>>,
    query: RunningQuery,
    future: impl Future<Output = T>,
) -> T {
    let Some(SqlExecution {
        id,
        running_queries,
        ..
    }) = execution
    else {
        return future.await;
    };
    running_queries.lock().await.insert(id.to_string(), query);
    let result = future.await;
    running_queries.lock().await.remove(id);
    result
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub type Results = Arc<parking_lot::Mutex<Vec<SqlExecuteResult>>>;

    /// 把回传的结果收集起来的脚本。
    pub fn script(
        database: Option<String>,
        statements: &[&str],
        read_only: bool,
    ) -> (SqlScript, Results) {
        let results = Results::default();
        let sink = results.clone();
        let script = SqlScript {
            database,
            statements: statements.iter().map(|sql| sql.to_string()).collect(),
            read_only,
            on_result: Arc::new(move |result| sink.lock().push(result)),
            stop: QueryCancellation::default(),
        };
        (script, results)
    }

    /// 单条语句的脚本的执行结果。
    pub fn single(outcome: ScriptOutcome, results: &Results) -> Result<SqlExecuteResult, String> {
        match outcome.error {
            Some(error) => Err(error),
            None => Ok(results.lock().pop().expect("语句没有回传结果")),
        }
    }
}
