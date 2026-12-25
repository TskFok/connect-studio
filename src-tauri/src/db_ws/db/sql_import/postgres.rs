//! PostgreSQL 的 SQL 脚本导入。

use super::runner::{
    run_statements, ChannelStatementSource, ImportExecutor, TransactionalImportExecutor,
};
use super::{SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::postgres::{self, PostgresPoolHandle};
use crate::db_ws::db::postgres_ddl::format_pg_error;

impl ImportExecutor for deadpool_postgres::Client {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        self.simple_query(stmt)
            .await
            .map(|_| ())
            .map_err(|e| format_pg_error("导入 SQL", e))
    }
}

impl TransactionalImportExecutor for deadpool_postgres::Client {
    async fn begin_transaction(&mut self) -> Result<(), String> {
        self.batch_execute("BEGIN")
            .await
            .map_err(|e| format!("开启事务失败: {}", format_pg_error("导入 SQL", e)))
    }

    async fn commit_transaction(&mut self) -> Result<(), String> {
        self.batch_execute("COMMIT")
            .await
            .map_err(|e| format!("提交事务失败: {}", format_pg_error("导入 SQL", e)))
    }

    async fn rollback_transaction(&mut self) -> Result<(), String> {
        self.batch_execute("ROLLBACK")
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
    let mut client = token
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
        run_statements(
            dialect,
            transactional,
            &mut source,
            &gate,
            &mut client,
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
                Err::<(), String>("导入已中断".to_string()),
                handle,
            )
            .await;
            Ok(TxRunOutcome::InterruptedInFlight)
        }
        Ok(
            outcome
            @ (TxRunOutcome::RollbackFailed { .. } | TxRunOutcome::AbortedRollbackFailed(_)),
        ) => {
            drop(deadpool_postgres::Client::take(client));
            Ok(outcome)
        }
        other => postgres::finish_table_query(client, other, handle).await,
    }
}
