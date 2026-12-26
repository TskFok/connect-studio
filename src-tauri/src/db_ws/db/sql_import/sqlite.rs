//! SQLite 的 SQL 脚本导入：在阻塞线程上边读边执行。

use super::statements::{format_explicit_transaction_error, is_explicit_transaction_statement};
use super::{SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::sqlite;
use deadpool_sqlite::Pool;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub async fn import(pool: &Pool, request: SqlImportRequest) -> Result<TxRunOutcome, String> {
    if request.transactional {
        import_in_transaction(pool, request).await
    } else {
        import_statements(pool, request).await
    }
}

async fn import_statements(pool: &Pool, request: SqlImportRequest) -> Result<TxRunOutcome, String> {
    let SqlImportRequest {
        script,
        gate,
        record,
        on_eof,
        ..
    } = request;
    let token = &gate.token;
    let worker_token = token.clone();
    let worker_gate = gate.clone();
    let result = sqlite::interact_and_close(pool, token, move |conn| {
        let mut next_stmt = Some(script.first);
        let mut stream = script.stream;
        // 当前事务中成功的条数，以及随出错语句一起被 SQLite 回滚的条数。
        let (mut in_transaction, mut rolled_back) = (0, 0);
        loop {
            worker_token.check()?;
            let stmt = match next_stmt.take() {
                Some(s) => s,
                None => match stream.next_statement()? {
                    Some(s) => s,
                    None => {
                        on_eof();
                        break;
                    }
                },
            };
            let result = sqlite::run_one_statement_on_conn(conn, &stmt.sql);
            if result.is_err() {
                worker_token.check()?;
            }
            if conn.is_autocommit() {
                if result.is_err() {
                    rolled_back += in_transaction;
                }
                in_transaction = 0;
            } else if result.is_ok() {
                in_transaction += 1;
            }
            // 连接在结束时关闭，仍未提交的语句随之回滚。
            let uncommitted = rolled_back + in_transaction;
            worker_gate
                .uncommitted
                .store(uncommitted, Ordering::Release);
            record(&stmt, result);
        }
        Ok(TxRunOutcome::NonTransactional)
    })
    .await;
    result.map_err(|error| {
        if !token.is_cancelled() && gate.uncommitted.load(Ordering::Acquire) > 0 {
            format!("{error}（事务未提交，已自动回滚）")
        } else {
            error
        }
    })
}

async fn import_in_transaction(
    pool: &Pool,
    request: SqlImportRequest,
) -> Result<TxRunOutcome, String> {
    let SqlImportRequest {
        script,
        gate,
        record,
        on_eof,
        ..
    } = request;
    let token = gate.token.clone();
    let dialect = script.dialect;
    let tx_started = Arc::new(AtomicBool::new(false));
    let committed = Arc::new(AtomicBool::new(false));
    let rollback_failed = Arc::new(parking_lot::Mutex::new(None::<String>));
    let worker_token = token.clone();
    let worker_gate = gate;
    let worker_tx_started = tx_started.clone();
    let worker_committed = committed.clone();
    let worker_rollback_failed = rollback_failed.clone();
    let result = sqlite::interact_and_close(pool, &token, move |conn| {
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| format!("开启事务失败: {e}"))?;
        worker_tx_started.store(true, Ordering::Release);
        let mut next_stmt = Some(script.first);
        let mut stream = script.stream;
        let mut statement_index = 0u32;
        loop {
            worker_token.check()?;
            let stmt = match next_stmt.take() {
                Some(s) => s,
                None => match stream.next_statement() {
                    Ok(Some(s)) => s,
                    Ok(None) => {
                        on_eof();
                        break;
                    }
                    Err(stream_err) => {
                        let _ = worker_gate.close();
                        if !conn.is_autocommit() {
                            if let Err(rollback_err) = conn.execute_batch("ROLLBACK") {
                                return Err(format!(
                                    "{stream_err}（且回滚事务失败：回滚事务失败: {rollback_err}）"
                                ));
                            }
                        }
                        return Err(format!("{stream_err}（已回滚此前已执行的语句）"));
                    }
                },
            };
            statement_index = statement_index.saturating_add(1);
            if is_explicit_transaction_statement(dialect, &stmt.sql) {
                let _ = worker_gate.close();
                let rb_outcome = if !conn.is_autocommit() {
                    conn.execute_batch("ROLLBACK")
                        .map_err(|e| format!("回滚事务失败: {e}"))
                } else {
                    Ok(())
                };
                return Err(format_explicit_transaction_error(
                    statement_index,
                    &stmt.sql,
                    Some(rb_outcome),
                ));
            }
            let stmt_result = sqlite::run_one_statement_on_conn(conn, &stmt.sql);
            if let Err(err) = stmt_result {
                worker_token.check()?;
                record(&stmt, Err(err));
                let _ = worker_gate.close();
                if !conn.is_autocommit() {
                    if let Err(rollback_err) = conn.execute_batch("ROLLBACK") {
                        let msg = format!("回滚事务失败: {rollback_err}");
                        *worker_rollback_failed.lock() = Some(msg.clone());
                        return Err(msg);
                    }
                }
                return Ok(TxRunOutcome::RolledBackOnError);
            }
            record(&stmt, Ok(()));
        }
        if worker_gate.close().is_err() {
            return Err("导入已中断".to_string());
        }
        conn.execute_batch("COMMIT")
            .map_err(|e| format!("提交事务失败: {e}"))?;
        worker_committed.store(true, Ordering::Release);
        Ok(TxRunOutcome::Committed)
    })
    .await;
    if let Some(error) = rollback_failed.lock().take() {
        return Ok(TxRunOutcome::RollbackFailed {
            cancelled: false,
            error,
        });
    }
    match result {
        Ok(outcome) => Ok(outcome),
        Err(err) => {
            if token.is_cancelled()
                && tx_started.load(Ordering::Acquire)
                && !committed.load(Ordering::Acquire)
            {
                Ok(TxRunOutcome::InterruptedInFlight)
            } else {
                Err(err)
            }
        }
    }
}
