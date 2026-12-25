//! MySQL 的 SQL 脚本导入。

use super::runner::{
    run_statements, ChannelStatementSource, ImportExecutor, TransactionalImportExecutor,
};
use super::statements::starts_with_ignore_ascii_case;
use super::{SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::mysql_table_data::finish_mysql_table_query;
use crate::db_ws::db::sql_utils::esc_id;
use mysql_async::prelude::*;
use mysql_async::Pool;

fn is_select_like(sql: &str) -> bool {
    let t = sql.trim_start();
    starts_with_ignore_ascii_case(t, "SELECT")
        || starts_with_ignore_ascii_case(t, "SHOW")
        || starts_with_ignore_ascii_case(t, "DESCRIBE")
        || starts_with_ignore_ascii_case(t, "DESC ")
        || starts_with_ignore_ascii_case(t, "EXPLAIN")
        || starts_with_ignore_ascii_case(t, "WITH")
}

impl ImportExecutor for mysql_async::Conn {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        if is_select_like(stmt) {
            let _: Vec<mysql_async::Row> = self.query(stmt).await.map_err(|e| format!("{}", e))?;
        } else {
            self.query_drop(stmt).await.map_err(|e| format!("{}", e))?;
        }
        Ok(())
    }
}

impl TransactionalImportExecutor for mysql_async::Conn {
    async fn begin_transaction(&mut self) -> Result<(), String> {
        self.query_drop("SET autocommit = 0")
            .await
            .map_err(|e| format!("开启事务失败: {e}"))?;
        self.query_drop("START TRANSACTION")
            .await
            .map_err(|e| format!("开启事务失败: {e}"))
    }

    async fn commit_transaction(&mut self) -> Result<(), String> {
        self.query_drop("COMMIT")
            .await
            .map_err(|e| format!("提交事务失败: {e}"))
    }

    async fn rollback_transaction(&mut self) -> Result<(), String> {
        self.query_drop("ROLLBACK")
            .await
            .map_err(|e| format!("回滚事务失败: {e}"))
    }
}

pub async fn import(pool: &Pool, request: SqlImportRequest) -> Result<TxRunOutcome, String> {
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
    let mut conn = token.run(get_conn_with_retry(pool)).await?;
    let mut source = ChannelStatementSource::spawn(script, token.clone());
    let result = async {
        if let Some(db) = database.as_deref().filter(|db| !db.is_empty()) {
            token
                .run(async {
                    conn.query_drop(format!("USE {}", esc_id(db)))
                        .await
                        .map_err(|e| format!("切换数据库失败: {e}"))
                })
                .await?;
        }
        run_statements(
            dialect,
            transactional,
            &mut source,
            &gate,
            &mut conn,
            record,
            on_eof,
        )
        .await
    }
    .await;
    drop(source);
    match result {
        Ok(
            outcome @ (TxRunOutcome::Committed
            | TxRunOutcome::RolledBackOnError
            | TxRunOutcome::RolledBackOnCancel
            | TxRunOutcome::AbortedRolledBack(_)),
        ) => {
            // 归还连接前恢复会话 autocommit；若恢复失败则丢弃连接，避免污染连接池。
            if conn.query_drop("SET autocommit = 1").await.is_err() {
                conn.disconnect_immediately();
            }
            Ok(outcome)
        }
        Ok(TxRunOutcome::InterruptedInFlight) => {
            let _ =
                finish_mysql_table_query(conn, Err::<(), String>("导入已中断".to_string()), token)
                    .await;
            Ok(TxRunOutcome::InterruptedInFlight)
        }
        Ok(
            outcome
            @ (TxRunOutcome::RollbackFailed { .. } | TxRunOutcome::AbortedRollbackFailed(_)),
        ) => {
            conn.disconnect_immediately();
            Ok(outcome)
        }
        Ok(TxRunOutcome::NonTransactional) => Ok(TxRunOutcome::NonTransactional),
        Err(err) => finish_mysql_table_query(conn, Err(err), token).await,
    }
}
