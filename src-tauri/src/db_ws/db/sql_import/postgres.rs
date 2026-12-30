//! PostgreSQL 的 SQL 脚本导入。

use super::runner::{
    run_statements, ChannelStatementSource, ImportExecutor, TransactionalImportExecutor,
};
use super::statements::{transaction_controls, TransactionControl};
use super::{ScriptTransaction, SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::postgres::{self, PostgresPoolHandle};
use crate::db_ws::db::postgres_ddl::format_pg_error;
use crate::db_ws::db::sql_script::SqlImportDialect;
use tokio_postgres::error::SqlState;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionState {
    Idle,
    InTransaction,
    /// 事务中有语句出错：此后的语句都会失败，`COMMIT` 会执行成功，但实际是回滚。
    Aborted,
}

/// tokio-postgres 不提供事务状态。会话中一次只执行一条语句，因此可以由语句及其结果推出。
struct PostgresImport<'a> {
    client: &'a deadpool_postgres::Client,
    state: SessionState,
    transaction: ScriptTransaction,
}

impl PostgresImport<'_> {
    fn succeeded(&mut self, control: Option<TransactionControl>) {
        use SessionState::*;
        let after = |chain| if chain { InTransaction } else { Idle };
        match (self.state, control) {
            (Idle, Some(TransactionControl::Begin)) => {
                self.state = InTransaction;
                self.transaction.executed();
            }
            // 不在事务中时，多余的 COMMIT 和 ROLLBACK 只产生警告。
            (Idle, _) => {}
            (InTransaction, Some(TransactionControl::Commit { chain }))
            | (_, Some(TransactionControl::Rollback { chain })) => {
                self.transaction.ended();
                self.state = after(chain);
            }
            (Aborted, Some(TransactionControl::Commit { chain })) => {
                self.transaction.executed();
                self.transaction.rolled_back();
                self.state = after(chain);
            }
            (_, Some(TransactionControl::RollbackToSavepoint)) => {
                self.transaction.executed();
                self.state = InTransaction;
            }
            _ => self.transaction.executed(),
        }
    }

    fn failed(&mut self, control: Option<TransactionControl>, code: Option<&SqlState>) {
        match (self.state, control) {
            (SessionState::Idle, _) => {}
            // 提交时才发现的错误（例如延迟检查的约束）会结束事务；有语法错误的语句则没有执行。
            (SessionState::InTransaction, Some(TransactionControl::Commit { .. }))
                if code != Some(&SqlState::SYNTAX_ERROR) =>
            {
                self.transaction.rolled_back();
                self.state = SessionState::Idle;
            }
            _ => self.state = SessionState::Aborted,
        }
    }
}

impl ImportExecutor for PostgresImport<'_> {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        let result = self.client.simple_query(stmt).await;
        let control = transaction_controls(SqlImportDialect::Postgres, stmt)
            .into_iter()
            .next()
            .flatten();
        match result {
            Ok(_) => {
                self.succeeded(control);
                Ok(())
            }
            Err(error) => {
                self.failed(control, error.code());
                Err(format_pg_error("导入 SQL", error))
            }
        }
    }

    fn uncommitted(&self) -> u32 {
        self.transaction.uncommitted()
    }
}

impl TransactionalImportExecutor for PostgresImport<'_> {
    async fn begin_transaction(&mut self) -> Result<(), String> {
        self.client
            .batch_execute("BEGIN")
            .await
            .map_err(|e| format!("开启事务失败: {}", format_pg_error("导入 SQL", e)))
    }

    async fn commit_transaction(&mut self) -> Result<(), String> {
        self.client
            .batch_execute("COMMIT")
            .await
            .map_err(|e| format!("提交事务失败: {}", format_pg_error("导入 SQL", e)))
    }

    async fn rollback_transaction(&mut self) -> Result<(), String> {
        self.client
            .batch_execute("ROLLBACK")
            .await
            .map_err(|e| format!("回滚事务失败: {}", format_pg_error("导入 SQL", e)))
    }
}

pub async fn import(
    handle: &PostgresPoolHandle,
    request: SqlImportRequest,
) -> Result<TxRunOutcome, String> {
    let SqlImportRequest {
        database,
        script,
        transactional,
        gate,
        record,
        on_eof,
    } = request;
    let token = &gate.token;
    let dialect = script.dialect;
    let client = token
        .run(postgres::get_client_with_retry(&handle.pool))
        .await?;
    let mut source = ChannelStatementSource::spawn(script, token.clone());
    let result = async {
        token
            .run(postgres::set_search_path_if_set(
                &client,
                database.as_deref(),
            ))
            .await?;
        let mut executor = PostgresImport {
            client: &client,
            state: SessionState::Idle,
            transaction: ScriptTransaction::default(),
        };
        run_statements(
            dialect,
            transactional,
            &mut source,
            &gate,
            &mut executor,
            record,
            on_eof,
        )
        .await
    }
    .await;
    drop(source);
    match result {
        Ok(TxRunOutcome::InterruptedInFlight) => {
            let _ = postgres::finish_table_query(
                client,
                Err::<(), String>(super::IMPORT_CANCELLED.to_string()),
                handle,
            )
            .await;
            Ok(TxRunOutcome::InterruptedInFlight)
        }
        Ok(outcome) => {
            // 脚本可能留下 `search_path` 等设置或未结束的事务，关闭连接使其随之消失。
            drop(deadpool_postgres::Client::take(client));
            Ok(outcome)
        }
        Err(error) => postgres::finish_table_query(client, Err(error), handle).await,
    }
}
