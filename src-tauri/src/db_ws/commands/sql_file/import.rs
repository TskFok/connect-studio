//! SQL 文件导入命令：危险语句预览、任务登记与取消、路径授权、进度事件与统计汇总。

use crate::db_ws::db::sql_import::statements::{
    format_explicit_transaction_error, import_statement_parts, is_explicit_transaction_statement,
    starts_with_ignore_ascii_case, summarize_import_statement,
};
use crate::db_ws::db::sql_import::{
    CommitGate, OpenedImportStream, SqlImportRequest, TxRunOutcome,
};
use crate::db_ws::db::sql_script::{SqlImportDialect, SqlStatementStream, StreamedSqlStatement};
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
        for part in import_statement_parts(database_type.trim(), &stmt.sql) {
            if !is_dangerous_import_statement(&part) {
                continue;
            }
            dangerous_statements_total = dangerous_statements_total.saturating_add(1);
            if dangerous_statements.len() < MAX_RECORDED_IMPORT_FAILURES {
                dangerous_statements.push(DangerousSqlStatementPreview {
                    statement_index: statements_total,
                    statement_preview: summarize_import_statement(&part),
                });
            }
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

#[derive(Default)]
pub(super) struct ImportRuntimeState {
    pub(super) report: ImportSqlFileResult,
    pub(super) bytes_read: u64,
    pub(super) bytes_total: Option<u64>,
    pub(super) last_emitted_bytes: u64,
    pub(super) eof_reached: bool,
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
            dialect,
            first,
            stream,
            bytes_total,
        })
    })
    .await
    .map_err(|e| format!("读取 SQL 文件任务失败: {}", e))?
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
        let adapter = token
            .run(async {
                state
                    .connection_manager
                    .lock()
                    .await
                    .get_adapter_for_write(&conn_id)
            })
            .await?;
        adapter.validate_sql_import(transactional)?;
        let dialect = adapter.sql_import_dialect();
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

        adapter
            .import_sql(SqlImportRequest {
                database,
                script: opened,
                transactional,
                gate: gate.clone(),
                record: Box::new(record),
                on_eof: Box::new(on_eof),
            })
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
