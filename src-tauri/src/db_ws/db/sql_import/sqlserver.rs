//! SQL Server 的 SQL 脚本导入。

use super::runner::{
    run_statements, ChannelStatementSource, ImportExecutor, TransactionalImportExecutor,
};
use super::{ScriptTransaction, SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::dialect::SQLSERVER_DIALECT;
use crate::db_ws::db::sqlserver;
use futures_util::TryStreamExt;
use tiberius::BatchItem;

struct SqlServerImport<'a> {
    client: &'a mut sqlserver::SqlServerConnection,
    in_transaction: bool,
    transaction: ScriptTransaction,
}

impl SqlServerImport<'_> {
    /// 执行整个批次并更新事务状态。一个批次可以包含多条语句，服务器会按顺序报告事务的开始和结束；
    /// 嵌套事务只报告最外层。
    async fn run_batch(&mut self, stmt: &str) -> tiberius::Result<()> {
        let mut stream = self.client.batch(stmt).await?;
        // 批次中回滚了事务时，回滚前的语句数。
        let mut rolled_back = 0;
        let result = loop {
            match stream.try_next().await {
                Ok(Some(BatchItem::BeginTransaction)) => self.in_transaction = true,
                Ok(Some(BatchItem::CommitTransaction)) => {
                    self.in_transaction = false;
                    self.transaction.ended();
                }
                Ok(Some(BatchItem::RollbackTransaction)) => {
                    self.in_transaction = false;
                    rolled_back += std::mem::take(&mut self.transaction.open);
                }
                Ok(Some(_)) => {}
                Ok(None) => break Ok(()),
                Err(error) => break Err(error),
            }
        };
        if result.is_err() {
            // 例如开启 XACT_ABORT 后出错。批次没有出错时，回滚是脚本自己的要求。
            self.transaction.lost += rolled_back;
        } else if self.in_transaction {
            // `IMPLICIT_TRANSACTIONS` 开启时查询也会开启事务，但没有需要提交的改动。
            let only_read =
                self.transaction.open == 0 && SQLSERVER_DIALECT.leaves_session_unchanged(stmt);
            if !only_read {
                self.transaction.executed();
            }
        }
        result
    }
}

impl ImportExecutor for SqlServerImport<'_> {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        self.run_batch(stmt)
            .await
            .map_err(|e| sqlserver::normalize_sqlserver_error("导入 SQL", e.to_string()))
    }

    fn uncommitted(&self) -> u32 {
        self.transaction.uncommitted()
    }
}

impl TransactionalImportExecutor for SqlServerImport<'_> {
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
    let mut executor = SqlServerImport {
        client: &mut client,
        in_transaction: false,
        transaction: ScriptTransaction::default(),
    };
    let result = run_statements(
        dialect,
        transactional,
        &mut source,
        &gate,
        &mut executor,
        record,
        on_eof,
    )
    .await;
    drop(source);
    // 脚本可能留下未结束的事务或 `IMPLICIT_TRANSACTIONS` 等设置。连接池不会重置会话，
    // 归还后会影响之后的操作，因此总是关闭连接，由服务器回滚。
    drop(client.take());
    result
}
