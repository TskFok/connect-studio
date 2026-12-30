//! MySQL 的 SQL 脚本导入。

use super::runner::{
    run_statements, ChannelStatementSource, ImportExecutor, TransactionalImportExecutor,
};
use super::statements::{starts_with_ignore_ascii_case, transaction_controls, TransactionControl};
use super::{ScriptTransaction, SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::dialect::MYSQL_DIALECT;
use crate::db_ws::db::mysql_table_data::finish_mysql_table_query;
use crate::db_ws::db::sql_script::SqlImportDialect;
use crate::db_ws::db::sql_utils::esc_id;
use mysql_async::consts::StatusFlags;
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

/// 出错时服务器会回滚整个事务的错误：提交失败、开启 `innodb_rollback_on_timeout` 时的锁等待超时、
/// 锁表已满和死锁。
const TRANSACTION_ROLLED_BACK_ERRORS: [u16; 4] = [1180, 1205, 1206, 1213];

struct MysqlImport<'a> {
    conn: &'a mut mysql_async::Conn,
    transaction: ScriptTransaction,
}

impl MysqlImport<'_> {
    /// 服务器随每个成功的响应返回事务状态，隐式提交和 `autocommit = 0` 都反映在其中。
    fn in_transaction(&self) -> bool {
        self.conn.last_ok_packet().is_some_and(|ok| {
            ok.status_flags()
                .contains(StatusFlags::SERVER_STATUS_IN_TRANS)
        })
    }

    fn succeeded(&mut self, stmt: &str) {
        let in_transaction = self.in_transaction();
        let controls = transaction_controls(SqlImportDialect::MySql, stmt);
        // 事务中的 BEGIN 先提交当前事务。
        let ended = controls
            .iter()
            .flatten()
            .any(|control| *control != TransactionControl::RollbackToSavepoint);
        if ended || !in_transaction {
            self.transaction.ended();
        }
        // `COMMIT AND CHAIN` 之后已在新事务中，但它自己属于前一个事务。
        let ends_last = matches!(
            controls.last(),
            Some(Some(
                TransactionControl::Commit { .. } | TransactionControl::Rollback { .. }
            ))
        );
        // `autocommit = 0` 时查询也会开启事务，但没有需要提交的改动。
        let only_read = self.transaction.open == 0
            && MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(stmt);
        if in_transaction && !ends_last && !only_read {
            self.transaction.executed();
        }
    }

    /// 出错的响应不带事务状态，需要另外查询：大多数错误不影响事务，但死锁会回滚事务，
    /// 失败的 DDL 也已隐式提交。
    async fn failed(&mut self, error: &mysql_async::Error) {
        // 连接已断开时无法查询，服务器会回滚，因此保留现有计数。
        if self.transaction.open == 0 || self.conn.ping().await.is_err() || self.in_transaction() {
            return;
        }
        match error {
            mysql_async::Error::Server(error)
                if TRANSACTION_ROLLED_BACK_ERRORS.contains(&error.code) =>
            {
                self.transaction.rolled_back()
            }
            _ => self.transaction.ended(),
        }
    }
}

impl ImportExecutor for MysqlImport<'_> {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        let result = if is_select_like(stmt) {
            let rows: Result<Vec<mysql_async::Row>, _> = self.conn.query(stmt).await;
            rows.map(|_| ())
        } else {
            self.conn.query_drop(stmt).await
        };
        match &result {
            Ok(()) => self.succeeded(stmt),
            Err(error) => self.failed(error).await,
        }
        result.map_err(|e| format!("{}", e))
    }

    fn uncommitted(&self) -> u32 {
        self.transaction.uncommitted()
    }
}

impl TransactionalImportExecutor for MysqlImport<'_> {
    async fn begin_transaction(&mut self) -> Result<(), String> {
        self.conn
            .query_drop("SET autocommit = 0")
            .await
            .map_err(|e| format!("开启事务失败: {e}"))?;
        self.conn
            .query_drop("START TRANSACTION")
            .await
            .map_err(|e| format!("开启事务失败: {e}"))
    }

    async fn commit_transaction(&mut self) -> Result<(), String> {
        self.conn
            .query_drop("COMMIT")
            .await
            .map_err(|e| format!("提交事务失败: {e}"))
    }

    async fn rollback_transaction(&mut self) -> Result<(), String> {
        self.conn
            .query_drop("ROLLBACK")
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
        let mut executor = MysqlImport {
            conn: &mut conn,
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
            let _ = finish_mysql_table_query(
                conn,
                Err::<(), String>(super::IMPORT_CANCELLED.to_string()),
                token,
            )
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
        Ok(TxRunOutcome::NonTransactional) => {
            // 归还连接池时的重置也会回滚，但在后台进行；这里等待脚本遗留的事务回滚后再返回。
            if conn.query_drop("ROLLBACK").await.is_err() {
                conn.disconnect_immediately();
            }
            Ok(TxRunOutcome::NonTransactional)
        }
        Err(err) => finish_mysql_table_query(conn, Err(err), token).await,
    }
}
