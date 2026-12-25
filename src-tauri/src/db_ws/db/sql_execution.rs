//! SQL 编辑器执行的登记入口。登记表由应用状态持有，命令层把它借给适配器：
//! 各引擎能够登记的时机不同，由适配器决定何时登记。

use crate::db_ws::db::mysql_query::MysqlQueryRegistry;
use crate::db_ws::db::postgres::PostgresCancelHandle;
use crate::db_ws::db::table_query::QueryCancellation;
use std::collections::HashMap;
use std::future::Future;
use tokio::sync::Mutex;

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
