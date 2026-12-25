//! SQL 文件导入：危险语句预览、流式读取、事务化执行与取消。

use crate::db_ws::db::connection::{get_conn_with_retry, DatabasePoolHandle};
use crate::db_ws::db::postgres;
use crate::db_ws::db::sql_script::{SqlImportDialect, SqlStatementStream, StreamedSqlStatement};
use crate::db_ws::db::sql_utils::esc_id;
use crate::db_ws::db::sqlite;
use crate::db_ws::db::sqlserver;
use crate::db_ws::db::table_query::QueryCancellation;
use crate::db_ws::models::types::{ImportSqlFileResult, ImportSqlStatementFailure};
use crate::db_ws::AppState;
use crate::local_paths::LocalPathGrants;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use tauri::AppHandle;
use tauri::Emitter;
use tauri::State;

use super::*;

pub(super) fn summarize_import_statement(stmt: &str) -> String {
    let mut preview = String::new();
    let mut char_count = 0usize;
    let mut truncated = false;
    for word in stmt.split_whitespace() {
        if !preview.is_empty() {
            if char_count >= MAX_IMPORT_FAILURE_STATEMENT_PREVIEW_CHARS {
                truncated = true;
                break;
            }
            preview.push(' ');
            char_count += 1;
        }
        for ch in word.chars() {
            if char_count >= MAX_IMPORT_FAILURE_STATEMENT_PREVIEW_CHARS {
                truncated = true;
                break;
            }
            preview.push(ch);
            char_count += 1;
        }
        if truncated {
            break;
        }
    }
    if truncated {
        preview.push_str("...");
    }
    preview
}

pub(super) fn record_import_failure(
    failures: &mut Vec<ImportSqlStatementFailure>,
    statement_index: u32,
    stmt: &str,
    error: String,
) {
    if failures.len() >= MAX_RECORDED_IMPORT_FAILURES {
        return;
    }
    failures.push(ImportSqlStatementFailure {
        statement_index,
        statement_preview: summarize_import_statement(stmt),
        error,
    });
}

pub(super) fn open_sql_import_file(file_path: &Path) -> Result<(std::fs::File, u64), String> {
    let meta =
        std::fs::metadata(file_path).map_err(|e| format_fs_err("无法读取 SQL 文件信息", e))?;
    if meta.is_dir() {
        return Err("所选路径是目录，请选择 SQL 文件".to_string());
    }
    let file = std::fs::File::open(file_path).map_err(|e| format_fs_err("读取 SQL 文件失败", e))?;
    Ok((file, meta.len()))
}

pub(super) fn is_dangerous_import_statement(stmt: &str) -> bool {
    let trimmed = stmt.trim_start();
    starts_with_ignore_ascii_case(trimmed, "TRUNCATE")
        || starts_with_ignore_ascii_case(trimmed, "DROP DATABASE")
        || starts_with_ignore_ascii_case(trimmed, "DROP SCHEMA")
}

pub(super) fn preview_sql_file_dangerous_statements_from_reader<R: std::io::Read>(
    database_type: &str,
    reader: R,
) -> Result<PreviewSqlFileImportResult, String> {
    let dialect = SqlImportDialect::from_database_type(database_type);
    let mut stream = SqlStatementStream::new(reader, dialect);
    let mut statements_total = 0u32;
    let mut dangerous_statements_total = 0u32;
    let mut dangerous_statements = Vec::new();

    while let Some(stmt) = stream.next_statement()? {
        statements_total = statements_total.saturating_add(1);
        if !is_dangerous_import_statement(&stmt.sql) {
            continue;
        }
        dangerous_statements_total = dangerous_statements_total.saturating_add(1);
        if dangerous_statements.len() < MAX_RECORDED_IMPORT_FAILURES {
            dangerous_statements.push(DangerousSqlStatementPreview {
                statement_index: statements_total,
                statement_preview: summarize_import_statement(&stmt.sql),
            });
        }
    }

    Ok(PreviewSqlFileImportResult {
        statements_total,
        dangerous_statements_total,
        dangerous_statements,
    })
}

#[cfg(test)]
pub(super) fn preview_sql_file_dangerous_statements(
    database_type: &str,
    sql_text: &str,
) -> PreviewSqlFileImportResult {
    preview_sql_file_dangerous_statements_from_reader(database_type, sql_text.as_bytes())
        .expect("in-memory UTF-8 SQL preview should succeed")
}

#[tauri::command]
pub async fn preview_sql_file_import(
    grants: State<'_, LocalPathGrants>,
    database_type: Option<String>,
    file_path: String,
) -> Result<PreviewSqlFileImportResult, String> {
    let database_type = database_type.unwrap_or_else(|| "mysql".to_string());
    let file_path = grants.require_read_file(&file_path)?;
    tokio::task::spawn_blocking(move || -> Result<PreviewSqlFileImportResult, String> {
        let (file, _) = open_sql_import_file(&file_path)?;
        preview_sql_file_dangerous_statements_from_reader(&database_type, file)
    })
    .await
    .map_err(|e| format!("预检 SQL 文件任务失败: {}", e))?
}

#[tauri::command]
pub async fn cancel_sql_import(
    state: State<'_, AppState>,
    import_id: String,
) -> Result<bool, String> {
    Ok(!import_id.trim().is_empty() && state.running_sql_files.cancel("import", import_id.trim()))
}

pub(super) struct CommitGate {
    pub(super) guard: parking_lot::Mutex<Option<crate::db_ws::db::table_query::QueryGuard>>,
    pub(super) token: QueryCancellation,
}

impl CommitGate {
    pub(super) fn new(guard: crate::db_ws::db::table_query::QueryGuard) -> Self {
        let token = guard.cancellation.clone();
        Self {
            guard: parking_lot::Mutex::new(Some(guard)),
            token,
        }
    }

    /// 原子关闭取消窗口并检查是否已收到取消请求，避免提交与取消同时成功。
    pub(super) fn close(&self) -> Result<(), String> {
        if let Some(guard) = self.guard.lock().take() {
            guard.finish()
        } else {
            self.token.check()
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum TxRunOutcome {
    NonTransactional,
    Committed,
    RolledBackOnError,
    RolledBackOnCancel,
    InterruptedInFlight,
    RollbackFailed {
        cancelled: bool,
        error: String,
    },
    /// 事务内遇到不可执行错误（如显式事务语句、流读取/UTF-8 错误），已成功回滚，需作为 Err 返回给调用方
    AbortedRolledBack(String),
    /// 事务内遇到不可执行错误且回滚失败（需丢弃连接），需作为 Err 返回给调用方
    AbortedRollbackFailed(String),
}

#[derive(Default)]
pub(super) struct ImportRuntimeState {
    pub(super) report: ImportSqlFileResult,
    pub(super) bytes_read: u64,
    pub(super) bytes_total: Option<u64>,
    pub(super) last_emitted_bytes: u64,
    pub(super) eof_reached: bool,
}

pub(super) struct OpenedImportStream {
    pub(super) first: StreamedSqlStatement,
    pub(super) stream: SqlStatementStream<std::fs::File>,
    pub(super) bytes_total: u64,
}

pub(super) async fn open_import_statement_stream(
    file_path: String,
    dialect: &'static str,
    transactional: bool,
) -> Result<OpenedImportStream, String> {
    tokio::task::spawn_blocking(move || -> Result<OpenedImportStream, String> {
        let (file, bytes_total) = open_sql_import_file(Path::new(&file_path))?;
        let stream_dialect = SqlImportDialect::from_database_type(dialect);
        let mut stream = SqlStatementStream::new(file, stream_dialect);
        let Some(first) = stream.next_statement()? else {
            return Err("未解析到任何 SQL 语句".to_string());
        };
        if transactional && is_explicit_transaction_statement(dialect, &first.sql) {
            return Err(format_explicit_transaction_error(1, &first.sql, None));
        }
        Ok(OpenedImportStream {
            first,
            stream,
            bytes_total,
        })
    })
    .await
    .map_err(|e| format!("读取 SQL 文件任务失败: {}", e))?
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
            None => Err("导入已中断".to_string()),
        }
    }
}

/// 从用户选择的 UTF-8 SQL 文件流式读取并依次执行语句（SELECT 类会执行并丢弃结果）。
/// 当 `transactional` 为 `Some(true)` 时，整份脚本在单个事务中执行，任意语句失败或导入被中断时整体回滚。
#[tauri::command]
pub async fn import_sql_file<R: tauri::Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    grants: State<'_, LocalPathGrants>,
    conn_id: String,
    database: Option<String>,
    file_path: String,
    import_id: Option<String>,
    transactional: Option<bool>,
) -> Result<ImportSqlFileResult, String> {
    let transactional = transactional.unwrap_or(false);
    let guard = state.running_sql_files.register_with_message(
        "import",
        import_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty()),
        "导入已中断",
    )?;
    let gate = Arc::new(CommitGate::new(guard));
    let token = gate.token.clone();
    let start = Instant::now();
    let _ = app.emit(
        "sql-import-progress",
        SqlImportProgress {
            current: 0,
            total: 0,
            bytes_read: Some(0),
            bytes_total: None,
        },
    );
    // SQLite 在阻塞线程上执行。中断时即使工作线程返回错误，也要保留已处理的统计。
    let runtime_state = Arc::new(parking_lot::Mutex::new(ImportRuntimeState::default()));
    let result = async {
        token.check()?;
        let pool = token
            .run(async {
                state
                    .connection_manager
                    .lock()
                    .await
                    .get_database_pool_for_write(&conn_id)
            })
            .await?;
        if transactional && matches!(&pool, DatabasePoolHandle::ClickHouse(_)) {
            return Err(
                "ClickHouse 不支持整体事务回滚，请取消勾选「失败或中断时整体回滚」后重试。"
                    .to_string(),
            );
        }
        let dialect = match &pool {
            DatabasePoolHandle::MySql(_) => "mysql",
            DatabasePoolHandle::Postgres(_) => "postgres",
            DatabasePoolHandle::Sqlite(_) => "sqlite",
            DatabasePoolHandle::SqlServer(_) => "sqlserver",
            DatabasePoolHandle::ClickHouse(_) => "clickhouse",
        };
        // 已取消的导入不触碰文件；授权检查放在真正打开文件之前。
        let file_path = grants
            .require_read_file(&file_path)?
            .to_string_lossy()
            .into_owned();
        let opened = token
            .run(open_import_statement_stream(
                file_path,
                dialect,
                transactional,
            ))
            .await?;
        let bytes_total = opened.bytes_total;
        runtime_state.lock().bytes_total = Some(bytes_total);
        let _ = app.emit(
            "sql-import-progress",
            SqlImportProgress {
                current: 0,
                total: 0,
                bytes_read: Some(0),
                bytes_total: Some(bytes_total),
            },
        );

        let record_state = runtime_state.clone();
        let app_for_record = app.clone();
        let record = move |stmt: &StreamedSqlStatement, outcome: Result<(), String>| {
            let mut st = record_state.lock();
            let current = st.report.statements_ok + st.report.statements_failed + 1;
            match outcome {
                Ok(()) => st.report.statements_ok += 1,
                Err(error) => {
                    st.report.statements_failed += 1;
                    record_import_failure(&mut st.report.failures, current, &stmt.sql, error);
                }
            }
            st.bytes_read = stmt.bytes_consumed;
            let should_emit = current == 1
                || current.is_multiple_of(IMPORT_PROGRESS_EMIT_INTERVAL as u32)
                || stmt.bytes_consumed.saturating_sub(st.last_emitted_bytes)
                    >= IMPORT_PROGRESS_EMIT_BYTES_INTERVAL;
            let bytes_total = st.bytes_total;
            if should_emit {
                st.last_emitted_bytes = stmt.bytes_consumed;
            }
            drop(st);
            if should_emit {
                let _ = app_for_record.emit(
                    "sql-import-progress",
                    SqlImportProgress {
                        current,
                        total: 0,
                        bytes_read: Some(stmt.bytes_consumed),
                        bytes_total,
                    },
                );
            }
        };

        let eof_state = runtime_state.clone();
        let on_eof = move || {
            let mut st = eof_state.lock();
            st.eof_reached = true;
            if let Some(total_bytes) = st.bytes_total {
                st.bytes_read = total_bytes;
            }
        };

        execute_import(
            pool,
            database,
            dialect,
            opened,
            &token,
            gate.clone(),
            transactional,
            record,
            on_eof,
        )
        .await
    }
    .await;

    let (cancelled, rolled_back, rollback_error) = match result {
        Ok(TxRunOutcome::NonTransactional) => (gate.close().is_err(), false, None),
        Ok(TxRunOutcome::Committed) => {
            let _ = gate.close();
            (false, false, None)
        }
        Ok(TxRunOutcome::RolledBackOnError) => {
            let _ = gate.close();
            (false, true, None)
        }
        Ok(TxRunOutcome::RolledBackOnCancel | TxRunOutcome::InterruptedInFlight) => {
            let _ = gate.close();
            (true, true, None)
        }
        Ok(TxRunOutcome::RollbackFailed { cancelled, error }) => {
            let _ = gate.close();
            (cancelled, false, Some(error))
        }
        Ok(TxRunOutcome::AbortedRolledBack(err) | TxRunOutcome::AbortedRollbackFailed(err)) => {
            let _ = gate.close();
            return Err(err);
        }
        Err(err) => {
            let cancelled = gate.close().is_err();
            if !cancelled {
                return Err(err);
            }
            (true, false, None)
        }
    };
    let runtime = std::mem::take(&mut *runtime_state.lock());
    let mut report = runtime.report;
    let executed = report.statements_ok + report.statements_failed;
    report.statements_total = executed;
    report.stopped_before_eof = !runtime.eof_reached && runtime.bytes_total.is_some();
    report.cancelled = cancelled;
    report.rolled_back = rolled_back;
    report.rollback_error = rollback_error;
    report.elapsed_ms = start.elapsed().as_millis() as u64;
    let _ = app.emit(
        "sql-import-progress",
        SqlImportProgress {
            current: executed,
            total: if runtime.eof_reached { executed } else { 0 },
            bytes_read: Some(runtime.bytes_read),
            bytes_total: runtime.bytes_total,
        },
    );
    Ok(report)
}

pub(super) async fn run_import_statements(
    source: &mut impl AsyncStatementSource,
    token: &QueryCancellation,
    executor: &mut impl ImportExecutor,
    record: impl Fn(&StreamedSqlStatement, Result<(), String>),
    on_eof: impl Fn(),
) -> Result<(), String> {
    // 连接由调用者持有。丢弃执行 future 后，先清理协议状态，再结束命令。
    token
        .run(async {
            while let Some(stmt) = source.next_statement().await? {
                token.check()?;
                let outcome = executor.run_statement(&stmt.sql).await;
                record(&stmt, outcome);
            }
            on_eof();
            Ok(())
        })
        .await
}

pub(super) async fn run_transactional_import_statements(
    dialect: &str,
    source: &mut impl AsyncStatementSource,
    token: &QueryCancellation,
    gate: &CommitGate,
    executor: &mut impl TransactionalImportExecutor,
    record: impl Fn(&StreamedSqlStatement, Result<(), String>),
    on_eof: impl Fn(),
) -> Result<TxRunOutcome, String> {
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

#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_import(
    pool: DatabasePoolHandle,
    database: Option<String>,
    dialect: &'static str,
    opened: OpenedImportStream,
    token: &QueryCancellation,
    gate: Arc<CommitGate>,
    transactional: bool,
    record: impl Fn(&StreamedSqlStatement, Result<(), String>) + Send + Sync + 'static,
    on_eof: impl Fn() + Send + Sync + 'static,
) -> Result<TxRunOutcome, String> {
    match pool {
        DatabasePoolHandle::MySql(pool) => {
            let mut conn = token.run(get_conn_with_retry(&pool)).await?;
            let mut source = ChannelStatementSource::spawn(opened, token.clone());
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
                if transactional {
                    run_transactional_import_statements(
                        dialect,
                        &mut source,
                        token,
                        &gate,
                        &mut conn,
                        record,
                        on_eof,
                    )
                    .await
                } else {
                    run_import_statements(&mut source, token, &mut conn, record, on_eof)
                        .await
                        .map(|()| TxRunOutcome::NonTransactional)
                }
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
                    let _ = crate::db_ws::db::mysql_table_data::finish_mysql_table_query(
                        conn,
                        Err::<(), String>("导入已中断".to_string()),
                        token,
                    )
                    .await;
                    Ok(TxRunOutcome::InterruptedInFlight)
                }
                Ok(
                    outcome @ (TxRunOutcome::RollbackFailed { .. }
                    | TxRunOutcome::AbortedRollbackFailed(_)),
                ) => {
                    conn.disconnect_immediately();
                    Ok(outcome)
                }
                Ok(TxRunOutcome::NonTransactional) => Ok(TxRunOutcome::NonTransactional),
                Err(err) => {
                    crate::db_ws::db::mysql_table_data::finish_mysql_table_query(
                        conn,
                        Err(err),
                        token,
                    )
                    .await
                }
            }
        }
        DatabasePoolHandle::Postgres(handle) => {
            let mut client = token
                .run(postgres::get_client_with_retry(&handle.pool))
                .await?;
            let mut source = ChannelStatementSource::spawn(opened, token.clone());
            let result = async {
                token
                    .run(postgres::set_search_path_if_set(
                        &client,
                        database.as_deref(),
                    ))
                    .await?;
                if transactional {
                    run_transactional_import_statements(
                        dialect,
                        &mut source,
                        token,
                        &gate,
                        &mut client,
                        record,
                        on_eof,
                    )
                    .await
                } else {
                    run_import_statements(&mut source, token, &mut client, record, on_eof)
                        .await
                        .map(|()| TxRunOutcome::NonTransactional)
                }
            }
            .await;
            drop(source);
            match result {
                Ok(TxRunOutcome::InterruptedInFlight) => {
                    let _ = postgres::finish_table_query(
                        client,
                        Err::<(), String>("导入已中断".to_string()),
                        &handle,
                    )
                    .await;
                    Ok(TxRunOutcome::InterruptedInFlight)
                }
                Ok(
                    outcome @ (TxRunOutcome::RollbackFailed { .. }
                    | TxRunOutcome::AbortedRollbackFailed(_)),
                ) => {
                    drop(deadpool_postgres::Client::take(client));
                    Ok(outcome)
                }
                other => postgres::finish_table_query(client, other, &handle).await,
            }
        }
        DatabasePoolHandle::Sqlite(handle) => {
            if !transactional {
                let worker_token = token.clone();
                sqlite::interact_cancellable(&handle.pool, token, move |conn| {
                    let mut next_stmt = Some(opened.first);
                    let mut stream = opened.stream;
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
                        record(&stmt, result);
                    }
                    Ok(TxRunOutcome::NonTransactional)
                })
                .await
            } else {
                use std::sync::atomic::{AtomicBool, Ordering};
                let tx_started = Arc::new(AtomicBool::new(false));
                let committed = Arc::new(AtomicBool::new(false));
                let rollback_failed = Arc::new(parking_lot::Mutex::new(None::<String>));
                let worker_token = token.clone();
                let worker_gate = gate;
                let worker_tx_started = tx_started.clone();
                let worker_committed = committed.clone();
                let worker_rollback_failed = rollback_failed.clone();
                let result = sqlite::interact_cancellable(&handle.pool, token, move |conn| {
                    conn.execute_batch("BEGIN IMMEDIATE")
                        .map_err(|e| format!("开启事务失败: {e}"))?;
                    worker_tx_started.store(true, Ordering::Release);
                    let mut next_stmt = Some(opened.first);
                    let mut stream = opened.stream;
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
                                    return Err(format!(
                                        "{stream_err}（已回滚此前已执行的语句）"
                                    ));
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
                                    *worker_rollback_failed
                                        .lock() = Some(msg.clone());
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
        }
        DatabasePoolHandle::SqlServer(handle) => {
            let mut client = token
                .run(sqlserver::get_client_with_retry(&handle.pool))
                .await?;
            let mut source = ChannelStatementSource::spawn(opened, token.clone());
            let result = if transactional {
                run_transactional_import_statements(
                    dialect,
                    &mut source,
                    token,
                    &gate,
                    &mut *client,
                    record,
                    on_eof,
                )
                .await
            } else {
                run_import_statements(&mut source, token, &mut *client, record, on_eof)
                    .await
                    .map(|()| TxRunOutcome::NonTransactional)
            };
            drop(source);
            match result {
                Ok(TxRunOutcome::InterruptedInFlight) => {
                    let _ = client.discard_on_error(Err::<(), String>("导入已中断".to_string()));
                    Ok(TxRunOutcome::InterruptedInFlight)
                }
                Ok(
                    outcome @ (TxRunOutcome::RollbackFailed { .. }
                    | TxRunOutcome::AbortedRollbackFailed(_)),
                ) => {
                    let _ = client.discard_on_error(Err::<(), String>("回滚事务失败".to_string()));
                    Ok(outcome)
                }
                other => client.discard_on_error(other),
            }
        }
        DatabasePoolHandle::ClickHouse(handle) => {
            if transactional {
                return Err(
                    "ClickHouse 不支持整体事务回滚，请取消勾选「失败或中断时整体回滚」后重试。"
                        .to_string(),
                );
            }
            let mut client = match database
                .as_deref()
                .map(str::trim)
                .filter(|db| !db.is_empty())
            {
                Some(db) => handle.client.as_ref().clone().with_database(db.to_string()),
                None => handle.client.as_ref().clone(),
            };
            let mut source = ChannelStatementSource::spawn(opened, token.clone());
            let res = run_import_statements(&mut source, token, &mut client, record, on_eof)
                .await
                .map(|()| TxRunOutcome::NonTransactional);
            drop(source);
            res
        }
    }
}
