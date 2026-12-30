//! 异步驱动共用的语句读取与执行流程。SQLite 在阻塞线程上执行，不经过这里。

use super::statements::{format_explicit_transaction_error, is_explicit_transaction_statement};
use super::{CommitGate, OpenedImportStream, TxRunOutcome};
use crate::db_ws::db::sql_script::{SqlImportDialect, StreamedSqlStatement};
use crate::db_ws::db::table_query::QueryCancellation;
use std::sync::atomic::Ordering;

/// 有界通道容量：兼顾磁盘预读与内存上限。
const STREAM_IMPORT_CHANNEL_CAPACITY: usize = 4;

pub(super) trait ImportExecutor {
    fn run_statement(
        &mut self,
        stmt: &str,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;

    /// 脚本自己开启的事务中没有提交的语句数，见 [`CommitGate::uncommitted`]。
    fn uncommitted(&self) -> u32 {
        0
    }
}

pub(super) trait TransactionalImportExecutor: ImportExecutor {
    fn begin_transaction(&mut self)
        -> impl std::future::Future<Output = Result<(), String>> + Send;
    fn commit_transaction(
        &mut self,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;
    fn rollback_transaction(
        &mut self,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;
}

pub(super) trait AsyncStatementSource {
    fn next_statement(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<StreamedSqlStatement>, String>> + Send;
}

pub(super) enum StreamChannelMessage {
    Statement(StreamedSqlStatement),
    Eof,
    Error(String),
}

pub(super) struct ChannelStatementSource {
    pub(super) first: Option<StreamedSqlStatement>,
    pub(super) rx: tokio::sync::mpsc::Receiver<StreamChannelMessage>,
    pub(super) eof_reached: bool,
}

impl ChannelStatementSource {
    pub(super) fn spawn(opened: OpenedImportStream, token: QueryCancellation) -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel(STREAM_IMPORT_CHANNEL_CAPACITY);
        let mut stream = opened.stream;
        tokio::task::spawn_blocking(move || {
            while !token.is_cancelled() {
                match stream.next_statement() {
                    Ok(Some(stmt)) => {
                        if tx
                            .blocking_send(StreamChannelMessage::Statement(stmt))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(None) => {
                        let _ = tx.blocking_send(StreamChannelMessage::Eof);
                        break;
                    }
                    Err(err) => {
                        let _ = tx.blocking_send(StreamChannelMessage::Error(err));
                        break;
                    }
                }
            }
        });
        Self {
            first: Some(opened.first),
            rx,
            eof_reached: false,
        }
    }
}

impl AsyncStatementSource for ChannelStatementSource {
    async fn next_statement(&mut self) -> Result<Option<StreamedSqlStatement>, String> {
        if let Some(first) = self.first.take() {
            return Ok(Some(first));
        }
        if self.eof_reached {
            return Ok(None);
        }
        match self.rx.recv().await {
            Some(StreamChannelMessage::Statement(stmt)) => Ok(Some(stmt)),
            Some(StreamChannelMessage::Eof) => {
                self.eof_reached = true;
                Ok(None)
            }
            Some(StreamChannelMessage::Error(err)) => Err(err),
            None => Err(super::IMPORT_CANCELLED.to_string()),
        }
    }
}

/// 支持整体事务的引擎按 `transactional` 选择流程；事务外的语句失败后继续执行。
pub(super) async fn run_statements(
    dialect: SqlImportDialect,
    transactional: bool,
    source: &mut impl AsyncStatementSource,
    gate: &CommitGate,
    executor: &mut impl TransactionalImportExecutor,
    record: impl Fn(&StreamedSqlStatement, Result<(), String>),
    on_eof: impl Fn(),
) -> Result<TxRunOutcome, String> {
    if transactional {
        run_transactional_import_statements(dialect, source, gate, executor, record, on_eof).await
    } else {
        run_import_statements(source, gate, executor, record, on_eof)
            .await
            .map(|()| TxRunOutcome::NonTransactional)
    }
}

pub(super) async fn run_import_statements(
    source: &mut impl AsyncStatementSource,
    gate: &CommitGate,
    executor: &mut impl ImportExecutor,
    record: impl Fn(&StreamedSqlStatement, Result<(), String>),
    on_eof: impl Fn(),
) -> Result<(), String> {
    let token = &gate.token;
    // 连接由调用者持有。丢弃执行 future 后，先清理协议状态，再结束命令。
    token
        .run(async {
            while let Some(stmt) = source.next_statement().await? {
                token.check()?;
                let outcome = executor.run_statement(&stmt.sql).await;
                gate.uncommitted
                    .store(executor.uncommitted(), Ordering::Release);
                record(&stmt, outcome);
            }
            on_eof();
            Ok(())
        })
        .await
        .map_err(|error| gate.note_uncommitted(error))
}

pub(super) async fn run_transactional_import_statements(
    dialect: SqlImportDialect,
    source: &mut impl AsyncStatementSource,
    gate: &CommitGate,
    executor: &mut impl TransactionalImportExecutor,
    record: impl Fn(&StreamedSqlStatement, Result<(), String>),
    on_eof: impl Fn(),
) -> Result<TxRunOutcome, String> {
    let token = &gate.token;
    token.run(executor.begin_transaction()).await?;
    let mut statement_index = 0u32;

    loop {
        if token.is_cancelled() {
            return Ok(match executor.rollback_transaction().await {
                Ok(()) => TxRunOutcome::RolledBackOnCancel,
                Err(error) => TxRunOutcome::RollbackFailed {
                    cancelled: true,
                    error,
                },
            });
        }
        let stmt = match token.run(source.next_statement()).await {
            Ok(Some(stmt)) => stmt,
            Ok(None) => {
                on_eof();
                break;
            }
            Err(err) => {
                if token.is_cancelled() {
                    return Ok(match executor.rollback_transaction().await {
                        Ok(()) => TxRunOutcome::RolledBackOnCancel,
                        Err(error) => TxRunOutcome::RollbackFailed {
                            cancelled: true,
                            error,
                        },
                    });
                }
                let _ = gate.close();
                return Ok(match executor.rollback_transaction().await {
                    Ok(()) => {
                        TxRunOutcome::AbortedRolledBack(format!("{err}（已回滚此前已执行的语句）"))
                    }
                    Err(rb_err) => TxRunOutcome::AbortedRollbackFailed(format!(
                        "{err}（且回滚事务失败：{rb_err}）"
                    )),
                });
            }
        };

        statement_index = statement_index.saturating_add(1);
        if is_explicit_transaction_statement(dialect, &stmt.sql) {
            let _ = gate.close();
            return Ok(match executor.rollback_transaction().await {
                Ok(()) => TxRunOutcome::AbortedRolledBack(format_explicit_transaction_error(
                    statement_index,
                    &stmt.sql,
                    Some(Ok(())),
                )),
                Err(rb_err) => {
                    TxRunOutcome::AbortedRollbackFailed(format_explicit_transaction_error(
                        statement_index,
                        &stmt.sql,
                        Some(Err(rb_err)),
                    ))
                }
            });
        }

        match token
            .run(async { Ok(executor.run_statement(&stmt.sql).await) })
            .await
        {
            Err(_) => {
                // 语句执行途中被中断：future 已被丢弃，连接协议流可能未读完，交由连接关闭/终止会话回滚。
                return Ok(TxRunOutcome::InterruptedInFlight);
            }
            Ok(Ok(())) => record(&stmt, Ok(())),
            Ok(Err(stmt_err)) => {
                record(&stmt, Err(stmt_err));
                let _ = gate.close();
                return Ok(match executor.rollback_transaction().await {
                    Ok(()) => TxRunOutcome::RolledBackOnError,
                    Err(error) => TxRunOutcome::RollbackFailed {
                        cancelled: false,
                        error,
                    },
                });
            }
        }
    }

    if gate.close().is_err() {
        return Ok(match executor.rollback_transaction().await {
            Ok(()) => TxRunOutcome::RolledBackOnCancel,
            Err(error) => TxRunOutcome::RollbackFailed {
                cancelled: true,
                error,
            },
        });
    }

    executor.commit_transaction().await?;
    Ok(TxRunOutcome::Committed)
}
