//! SQL Server 的 SQL 脚本导入。

use super::runner::{
    run_statements, ChannelStatementSource, ImportExecutor, TransactionalImportExecutor,
};
use super::{SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::sqlserver;

impl ImportExecutor for sqlserver::SqlServerConnection {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        self.simple_query(stmt)
            .await
            .map_err(|e| sqlserver::normalize_sqlserver_error("导入 SQL", e.to_string()))?
            .into_results()
            .await
            .map(|_| ())
            .map_err(|e| sqlserver::normalize_sqlserver_error("导入 SQL", e.to_string()))
    }
}

impl TransactionalImportExecutor for sqlserver::SqlServerConnection {
    async fn begin_transaction(&mut self) -> Result<(), String> {
        self.run_statement("BEGIN TRANSACTION")
            .await
            .map_err(|e| format!("开启事务失败: {e}"))
    }

    async fn commit_transaction(&mut self) -> Result<(), String> {
        self.run_statement("COMMIT TRANSACTION")
            .await
            .map_err(|e| format!("提交事务失败: {e}"))
    }

    async fn rollback_transaction(&mut self) -> Result<(), String> {
        self.run_statement("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION")
            .await
            .map_err(|e| format!("回滚事务失败: {e}"))
    }
}

pub async fn import(
    pool: &sqlserver::SqlServerPool,
    request: SqlImportRequest,
) -> Result<TxRunOutcome, String> {
    let SqlImportRequest {
        script,
        transactional,
        gate,
        record,
        on_eof,
        ..
    } = request;
    let token = &gate.token;
    let dialect = script.dialect;
    let mut client = token.run(sqlserver::get_client_with_retry(pool)).await?;
    let mut source = ChannelStatementSource::spawn(script, token.clone());
    let result = run_statements(
        dialect,
        transactional,
        &mut source,
        &gate,
        &mut *client,
        record,
        on_eof,
    )
    .await;
    drop(source);
    match result {
        Ok(TxRunOutcome::InterruptedInFlight) => {
            let _ = client.discard_on_error(Err::<(), String>("导入已中断".to_string()));
            Ok(TxRunOutcome::InterruptedInFlight)
        }
        Ok(
            outcome
            @ (TxRunOutcome::RollbackFailed { .. } | TxRunOutcome::AbortedRollbackFailed(_)),
        ) => {
            let _ = client.discard_on_error(Err::<(), String>("回滚事务失败".to_string()));
            Ok(outcome)
        }
        other => client.discard_on_error(other),
    }
}
