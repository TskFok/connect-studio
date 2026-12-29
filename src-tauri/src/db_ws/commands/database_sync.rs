use super::connection::load_saved_connections_internal;
use super::database_compare::load_target_name_keys;
use super::temporary_database::{
    find_saved_connection, merge_operation_and_cleanup, merge_single_operation_and_cleanup,
    redact_error_text, temporary_connection_error, validate_endpoint_configs, validate_sync_target,
    TemporaryDatabaseConnection,
};
use crate::db_ws::db::adapter::DatabaseAdapter;
use crate::db_ws::db::schema_compare::{compare_schema_snapshots, NameKeys, SchemaNames};
use crate::db_ws::db::schema_sync::{
    build_database_sync_preview, load_sync_schema_snapshot, normalize_selected_tables, SyncDialect,
    SyncSchemaSnapshot,
};
use crate::db_ws::db::table_pagination::invalidate_table_metadata;
use crate::db_ws::models::types::{
    CompareEndpointInfo, ConnectionConfig, DatabaseSyncExecutionResult,
    DatabaseSyncExecutionStatus, DatabaseSyncFailure, DatabaseSyncOperation, DatabaseSyncPreview,
    DatabaseSyncProgress, DatabaseSyncProgressPhase, DatabaseSyncRequest, DatabaseSyncRisk,
    DatabaseSyncStatementSuccess, ExecuteDatabaseSyncRequest,
};
use crate::db_ws::AppState;
use std::future::Future;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

const DATABASE_SYNC_PROGRESS_EVENT: &str = "database-sync-progress";
type DatabaseSyncProgressSink = Arc<dyn Fn(DatabaseSyncProgress) + Send + Sync>;

#[tauri::command]
pub async fn preview_database_sync(
    app: AppHandle,
    request: DatabaseSyncRequest,
) -> Result<DatabaseSyncPreview, String> {
    let saved = redact_preview_result(load_saved_connections_internal(&app), &[])?;
    let result = preview_database_sync_with_saved(&saved, &request).await;
    redact_preview_result(result, &saved)
}

#[tauri::command]
pub async fn execute_database_sync(
    app: AppHandle,
    state: State<'_, AppState>,
    input: ExecuteDatabaseSyncRequest,
) -> Result<DatabaseSyncExecutionResult, String> {
    let progress_app = app.clone();
    let progress_sink: DatabaseSyncProgressSink = Arc::new(move |progress| {
        let _ = progress_app.emit(DATABASE_SYNC_PROGRESS_EVENT, progress);
    });
    let target = input.request.target.clone();
    let result = execute_database_sync_command_with_loader(
        input,
        || load_saved_connections_internal(&app),
        progress_sink,
    )
    .await;
    if result
        .as_ref()
        .is_ok_and(|result| !result.completed_statements.is_empty())
    {
        let connections = {
            let manager = state.connection_manager.lock().await;
            manager.connection_ids_for_saved(&target.saved_connection_id)
        };
        invalidate_metadata_after_sync_result(&connections, &target.database, &result);
    }
    result
}

fn invalidate_metadata_after_sync_result(
    connections: &[String],
    database: &str,
    result: &Result<DatabaseSyncExecutionResult, String>,
) {
    if result
        .as_ref()
        .is_ok_and(|result| !result.completed_statements.is_empty())
    {
        // 纯内存失效；部分成功也必须刷新已执行 DDL 的目标库。
        for connection in connections {
            invalidate_table_metadata(connection, Some(database), None);
        }
    }
}

async fn execute_database_sync_command_with_loader<L>(
    input: ExecuteDatabaseSyncRequest,
    load_saved: L,
    progress_sink: DatabaseSyncProgressSink,
) -> Result<DatabaseSyncExecutionResult, String>
where
    L: FnOnce() -> Result<Vec<ConnectionConfig>, String>,
{
    emit_database_sync_progress(
        Some(&progress_sink),
        &input.plan_fingerprint,
        DatabaseSyncProgressPhase::Validating,
        0,
        0,
    );
    let saved = load_saved().map_err(|error| redact_error_text(error, &[]))?;
    let result = execute_database_sync_with_saved(&saved, input, Some(progress_sink)).await;
    redact_execution_result(result, &saved)
}

fn emit_database_sync_progress(
    progress_sink: Option<&DatabaseSyncProgressSink>,
    plan_fingerprint: &str,
    phase: DatabaseSyncProgressPhase,
    current: usize,
    total: usize,
) {
    let Some(progress_sink) = progress_sink else {
        return;
    };
    progress_sink(DatabaseSyncProgress {
        plan_fingerprint: plan_fingerprint.to_string(),
        phase,
        current,
        total,
    });
}

fn redact_preview_result<T>(
    result: Result<T, String>,
    saved: &[ConnectionConfig],
) -> Result<T, String> {
    result.map_err(|error| redact_error_text(error, saved))
}

fn redact_execution_result(
    result: Result<DatabaseSyncExecutionResult, String>,
    saved: &[ConnectionConfig],
) -> Result<DatabaseSyncExecutionResult, String> {
    result
        .map(|mut result| {
            if let Some(failed) = result.failed.as_mut() {
                failed.error = redact_error_text(std::mem::take(&mut failed.error), saved);
            }
            for error in &mut result.cleanup_errors {
                *error = redact_error_text(std::mem::take(error), saved);
            }
            result
        })
        .map_err(|error| redact_error_text(error, saved))
}

fn validate_plan_fingerprint(confirmed: &str, current: &str) -> Result<(), String> {
    if confirmed == current {
        Ok(())
    } else {
        Err("数据库结构已变化，请重新对比并预览同步计划".to_string())
    }
}

fn validate_executable_preview(
    preview: &DatabaseSyncPreview,
    include_drops: bool,
) -> Result<(), String> {
    if !preview.blockers.is_empty() {
        return Err("同步计划包含阻塞项，不能执行".to_string());
    }
    if preview.operations.is_empty() {
        return Err("同步计划没有可执行操作".to_string());
    }
    if !preview.can_execute
        || preview
            .operations
            .iter()
            .any(|operation| operation.sql.is_empty())
    {
        return Err("同步计划包含不可执行操作".to_string());
    }
    if !include_drops
        && preview.operations.iter().any(|operation| {
            operation.risk == DatabaseSyncRisk::Destructive
                || matches!(
                    operation.kind,
                    crate::db_ws::models::types::DatabaseSyncOperationKind::DropColumn
                        | crate::db_ws::models::types::DatabaseSyncOperationKind::DropTable
                )
        })
    {
        return Err("同步计划包含删除操作，但请求未开启包含删除操作".to_string());
    }
    Ok(())
}

async fn execute_operations_with_progress<F, Fut, P>(
    operations: &[DatabaseSyncOperation],
    mut execute: F,
    mut on_progress: P,
) -> DatabaseSyncExecutionResult
where
    F: FnMut(&str) -> Fut,
    Fut: Future<Output = Result<(), String>>,
    P: FnMut(usize, usize),
{
    let total = operations.iter().map(|operation| operation.sql.len()).sum();
    let mut completed = Vec::new();
    on_progress(0, total);

    for (operation_index, operation) in operations.iter().enumerate() {
        for (statement_index, sql) in operation.sql.iter().enumerate() {
            if let Err(error) = execute(sql).await {
                return DatabaseSyncExecutionResult {
                    status: if completed.is_empty() {
                        DatabaseSyncExecutionStatus::Failed
                    } else {
                        DatabaseSyncExecutionStatus::PartiallySucceeded
                    },
                    completed_statements: completed,
                    failed: Some(DatabaseSyncFailure {
                        operation_id: operation.id.clone(),
                        statement_index,
                        error,
                    }),
                    pending_operation_ids: operations[operation_index + 1..]
                        .iter()
                        .map(|item| item.id.clone())
                        .collect(),
                    cleanup_errors: Vec::new(),
                    latest_compare_result: None,
                };
            }
            completed.push(DatabaseSyncStatementSuccess {
                operation_id: operation.id.clone(),
                statement_index,
            });
            on_progress(completed.len(), total);
        }
    }
    DatabaseSyncExecutionResult {
        status: DatabaseSyncExecutionStatus::Succeeded,
        completed_statements: completed,
        failed: None,
        pending_operation_ids: Vec::new(),
        cleanup_errors: Vec::new(),
        latest_compare_result: None,
    }
}

fn resolve_sync_configs(
    saved: &[ConnectionConfig],
    request: &DatabaseSyncRequest,
) -> Result<(ConnectionConfig, ConnectionConfig), String> {
    let source = find_saved_connection(saved, &request.source.saved_connection_id, "源端")?;
    let target = find_saved_connection(saved, &request.target.saved_connection_id, "目标端")?;
    validate_endpoint_configs(&source, &target)?;
    validate_sync_target(&target)?;
    Ok((source, target))
}

fn normalize_sync_request(request: &DatabaseSyncRequest) -> Result<DatabaseSyncRequest, String> {
    let mut normalized = request.clone();
    normalized.selected_tables = normalize_selected_tables(&request.selected_tables)?;
    Ok(normalized)
}

fn selected_database_error(
    side: &str,
    connection_name: &str,
    database: &str,
    error: &str,
) -> String {
    format!("{side}连接「{connection_name}」读取数据库/schema「{database}」失败: {error}")
}

fn validate_selected_database(
    side: &str,
    connection_name: &str,
    selected_database: &str,
    databases: &[String],
) -> Result<(), String> {
    if databases
        .iter()
        .any(|database| database == selected_database)
    {
        Ok(())
    } else {
        Err(format!(
            "{side}连接「{connection_name}」中的数据库/schema「{selected_database}」不存在"
        ))
    }
}

fn combine_endpoint_results<S, T>(
    source: Result<S, String>,
    target: Result<T, String>,
) -> Result<(S, T), String> {
    match (source, target) {
        (Ok(source), Ok(target)) => Ok((source, target)),
        (Err(source_error), Ok(_)) => Err(source_error),
        (Ok(_), Err(target_error)) => Err(target_error),
        (Err(source_error), Err(target_error)) => Err(format!("{source_error}；{target_error}")),
    }
}

#[allow(clippy::too_many_arguments)]
async fn with_temporary_connections<
    C,
    H,
    T,
    Open,
    OpenFuture,
    Handle,
    Operation,
    OperationFuture,
    Close,
    CloseFuture,
>(
    source_config: ConnectionConfig,
    target_config: ConnectionConfig,
    source_name: &str,
    target_name: &str,
    open: Open,
    handle: Handle,
    operation: Operation,
    close: Close,
) -> Result<T, String>
where
    Open: Fn(ConnectionConfig) -> OpenFuture,
    OpenFuture: Future<Output = Result<C, String>>,
    Handle: Fn(&C) -> H,
    Operation: FnOnce(H, H) -> OperationFuture,
    OperationFuture: Future<Output = Result<T, String>>,
    Close: Fn(C) -> CloseFuture,
    CloseFuture: Future<Output = Result<(), String>>,
{
    let (source_open, target_open) = tokio::join!(open(source_config), open(target_config));
    let (source_connection, target_connection) = match (source_open, target_open) {
        (Ok(source_connection), Ok(target_connection)) => (source_connection, target_connection),
        (Ok(source_connection), Err(error)) => {
            let operation = Err(temporary_connection_error("目标端", target_name, error));
            return merge_single_operation_and_cleanup(
                operation,
                "源端",
                close(source_connection).await,
            );
        }
        (Err(error), Ok(target_connection)) => {
            let operation = Err(temporary_connection_error("源端", source_name, error));
            return merge_single_operation_and_cleanup(
                operation,
                "目标端",
                close(target_connection).await,
            );
        }
        (Err(source_error), Err(target_error)) => {
            return Err(format!(
                "{}；{}",
                temporary_connection_error("源端", source_name, source_error),
                temporary_connection_error("目标端", target_name, target_error)
            ));
        }
    };

    let operation = operation(handle(&source_connection), handle(&target_connection)).await;
    let (source_cleanup, target_cleanup) =
        tokio::join!(close(source_connection), close(target_connection));
    merge_operation_and_cleanup(operation, source_cleanup, target_cleanup)
}

#[allow(clippy::too_many_arguments)]
async fn with_temporary_execution_connections<
    C,
    H,
    Open,
    OpenFuture,
    Handle,
    Operation,
    OperationFuture,
    Close,
    CloseFuture,
>(
    source_config: ConnectionConfig,
    target_config: ConnectionConfig,
    source_name: &str,
    target_name: &str,
    open: Open,
    handle: Handle,
    operation: Operation,
    close: Close,
) -> Result<DatabaseSyncExecutionResult, String>
where
    Open: Fn(ConnectionConfig) -> OpenFuture,
    OpenFuture: Future<Output = Result<C, String>>,
    Handle: Fn(&C) -> H,
    Operation: FnOnce(H, H) -> OperationFuture,
    OperationFuture: Future<Output = Result<DatabaseSyncExecutionResult, String>>,
    Close: Fn(C) -> CloseFuture,
    CloseFuture: Future<Output = Result<(), String>>,
{
    let (source_open, target_open) = tokio::join!(open(source_config), open(target_config));
    let (source_connection, target_connection) = match (source_open, target_open) {
        (Ok(source_connection), Ok(target_connection)) => (source_connection, target_connection),
        (Ok(source_connection), Err(error)) => {
            let operation = Err(temporary_connection_error("目标端", target_name, error));
            return merge_single_operation_and_cleanup(
                operation,
                "源端",
                close(source_connection).await,
            );
        }
        (Err(error), Ok(target_connection)) => {
            let operation = Err(temporary_connection_error("源端", source_name, error));
            return merge_single_operation_and_cleanup(
                operation,
                "目标端",
                close(target_connection).await,
            );
        }
        (Err(source_error), Err(target_error)) => {
            return Err(format!(
                "{}；{}",
                temporary_connection_error("源端", source_name, source_error),
                temporary_connection_error("目标端", target_name, target_error)
            ));
        }
    };

    let operation = operation(handle(&source_connection), handle(&target_connection)).await;
    let (source_cleanup, target_cleanup) =
        tokio::join!(close(source_connection), close(target_connection));
    merge_execution_and_cleanup(operation, source_cleanup, target_cleanup)
}

#[allow(clippy::too_many_arguments)]
async fn build_preview_with_loaders<
    P,
    List,
    ListFuture,
    Load,
    LoadFuture,
    LoadKeys,
    LoadKeysFuture,
>(
    dialect: &dyn SyncDialect,
    source_name: &str,
    target_name: &str,
    source_pool: P,
    target_pool: P,
    request: &DatabaseSyncRequest,
    list_databases: List,
    load_snapshot: Load,
    load_name_keys: LoadKeys,
) -> Result<DatabaseSyncPreview, String>
where
    P: Clone,
    List: Fn(P) -> ListFuture,
    ListFuture: Future<Output = Result<Vec<String>, String>>,
    Load: Fn(P, String) -> LoadFuture,
    LoadFuture: Future<Output = Result<SyncSchemaSnapshot, String>>,
    LoadKeys: FnOnce(P, SchemaNames) -> LoadKeysFuture,
    LoadKeysFuture: Future<Output = Result<NameKeys, String>>,
{
    let (source_databases, target_databases) = tokio::join!(
        list_databases(source_pool.clone()),
        list_databases(target_pool.clone())
    );
    let source_databases = source_databases.map_err(|error| {
        selected_database_error("源端", source_name, &request.source.database, &error)
    });
    let target_databases = target_databases.map_err(|error| {
        selected_database_error("目标端", target_name, &request.target.database, &error)
    });
    let (source_databases, target_databases) =
        combine_endpoint_results(source_databases, target_databases)?;
    combine_endpoint_results(
        validate_selected_database(
            "源端",
            source_name,
            &request.source.database,
            &source_databases,
        ),
        validate_selected_database(
            "目标端",
            target_name,
            &request.target.database,
            &target_databases,
        ),
    )?;

    let (source_snapshot, target_snapshot) = tokio::join!(
        load_snapshot(source_pool, request.source.database.clone()),
        load_snapshot(target_pool.clone(), request.target.database.clone())
    );
    let source_snapshot = source_snapshot.map_err(|error| {
        selected_database_error("源端", source_name, &request.source.database, &error)
    });
    let target_snapshot = target_snapshot.map_err(|error| {
        selected_database_error("目标端", target_name, &request.target.database, &error)
    });
    let (source_snapshot, target_snapshot) =
        combine_endpoint_results(source_snapshot, target_snapshot)?;
    let names = SchemaNames::new(&source_snapshot.tables, &target_snapshot.tables);
    let name_keys = load_name_keys(target_pool, names).await?;
    build_database_sync_preview(
        dialect,
        &name_keys,
        request,
        &source_snapshot,
        &target_snapshot,
    )
}

async fn list_adapter_databases(adapter: Arc<dyn DatabaseAdapter>) -> Result<Vec<String>, String> {
    adapter.list_databases().await
}

async fn load_adapter_snapshot(
    adapter: Arc<dyn DatabaseAdapter>,
    database: String,
) -> Result<SyncSchemaSnapshot, String> {
    load_sync_schema_snapshot(adapter.as_ref(), &database).await
}

async fn preview_database_sync_with_saved(
    saved: &[ConnectionConfig],
    request: &DatabaseSyncRequest,
) -> Result<DatabaseSyncPreview, String> {
    let (source_config, target_config) = resolve_sync_configs(saved, request)?;
    let request = normalize_sync_request(request)?;
    let source_name = source_config.name.clone();
    let target_name = target_config.name.clone();
    with_temporary_connections(
        source_config,
        target_config,
        &source_name,
        &target_name,
        TemporaryDatabaseConnection::open,
        |connection| connection.adapter(),
        |source_adapter, target_adapter| async {
            build_preview_with_loaders(
                source_adapter.sync_dialect(),
                &source_name,
                &target_name,
                source_adapter,
                target_adapter,
                &request,
                list_adapter_databases,
                load_adapter_snapshot,
                |target, names| load_target_name_keys(&target_name, target, names),
            )
            .await
        },
        |connection| connection.close(),
    )
    .await
}

async fn execute_database_sync_with_saved(
    saved: &[ConnectionConfig],
    input: ExecuteDatabaseSyncRequest,
    progress_sink: Option<DatabaseSyncProgressSink>,
) -> Result<DatabaseSyncExecutionResult, String> {
    let (source_config, target_config) = resolve_sync_configs(saved, &input.request)?;
    let request = normalize_sync_request(&input.request)?;
    let source_name = source_config.name.clone();
    let target_name = target_config.name.clone();

    with_temporary_execution_connections(
        source_config,
        target_config,
        &source_name,
        &target_name,
        TemporaryDatabaseConnection::open,
        |connection| connection.adapter(),
        |source_adapter, target_adapter| async {
            execute_database_sync_on_adapters(
                &source_name,
                &target_name,
                source_adapter,
                target_adapter,
                &request,
                &input.plan_fingerprint,
                progress_sink,
            )
            .await
        },
        |connection| connection.close(),
    )
    .await
}

fn merge_execution_and_cleanup(
    operation: Result<DatabaseSyncExecutionResult, String>,
    source_cleanup: Result<(), String>,
    target_cleanup: Result<(), String>,
) -> Result<DatabaseSyncExecutionResult, String> {
    match operation {
        Ok(mut result) => {
            result.cleanup_errors.extend(
                [
                    source_cleanup.err().map(|error| format!("源端: {error}")),
                    target_cleanup.err().map(|error| format!("目标端: {error}")),
                ]
                .into_iter()
                .flatten(),
            );
            Ok(result)
        }
        Err(error) => merge_operation_and_cleanup(Err(error), source_cleanup, target_cleanup),
    }
}

async fn execute_database_sync_on_adapters(
    source_name: &str,
    target_name: &str,
    source_adapter: Arc<dyn DatabaseAdapter>,
    target_adapter: Arc<dyn DatabaseAdapter>,
    request: &DatabaseSyncRequest,
    confirmed_fingerprint: &str,
    progress_sink: Option<DatabaseSyncProgressSink>,
) -> Result<DatabaseSyncExecutionResult, String> {
    let database_type = source_adapter.database_type();
    let dialect = source_adapter.sync_dialect();
    let preview = build_preview_with_loaders(
        dialect,
        source_name,
        target_name,
        source_adapter.clone(),
        target_adapter.clone(),
        request,
        list_adapter_databases,
        load_adapter_snapshot,
        |target, names| load_target_name_keys(target_name, target, names),
    )
    .await?;
    validate_plan_fingerprint(confirmed_fingerprint, &preview.plan_fingerprint)?;
    validate_executable_preview(&preview, request.include_drops)?;

    let target_adapter_for_execute = target_adapter.clone();
    let progress_sink_for_execute = progress_sink.clone();
    let progress_fingerprint = confirmed_fingerprint.to_string();
    let mut result = execute_operations_with_progress(
        &preview.operations,
        move |sql| {
            let target_adapter = target_adapter_for_execute.clone();
            let sql = sql.to_string();
            async move { target_adapter.execute_sync_statement(&sql).await }
        },
        move |current, total| {
            emit_database_sync_progress(
                progress_sink_for_execute.as_ref(),
                &progress_fingerprint,
                DatabaseSyncProgressPhase::Executing,
                current,
                total,
            );
        },
    )
    .await;
    add_execution_failure_context(&mut result, &preview.operations, target_name, request);
    if result.status != DatabaseSyncExecutionStatus::Succeeded {
        return Ok(result);
    }

    emit_database_sync_progress(
        progress_sink.as_ref(),
        confirmed_fingerprint,
        DatabaseSyncProgressPhase::Refreshing,
        result.completed_statements.len(),
        result.completed_statements.len(),
    );

    let (source_snapshot, target_snapshot) = tokio::join!(
        load_sync_schema_snapshot(source_adapter.as_ref(), &request.source.database),
        load_sync_schema_snapshot(target_adapter.as_ref(), &request.target.database)
    );
    let source_snapshot = source_snapshot.map_err(|error| {
        selected_database_error("源端", source_name, &request.source.database, &error)
    });
    let target_snapshot = target_snapshot.map_err(|error| {
        selected_database_error("目标端", target_name, &request.target.database, &error)
    });
    let snapshots = match combine_endpoint_results(source_snapshot, target_snapshot) {
        Ok((source, target)) => load_target_name_keys(
            target_name,
            target_adapter,
            SchemaNames::new(&source.tables, &target.tables),
        )
        .await
        .map(|name_keys| (source, target, name_keys)),
        Err(error) => Err(error),
    };
    match snapshots {
        Ok((source_snapshot, target_snapshot, name_keys)) => {
            let compared_at = OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .map_err(|_| "生成对比时间失败".to_string());
            match compared_at {
                Ok(compared_at) => {
                    result.latest_compare_result = Some(compare_schema_snapshots(
                        database_type,
                        dialect.column_rules(),
                        &name_keys,
                        compare_endpoint(&request.source, source_name),
                        compare_endpoint(&request.target, target_name),
                        compared_at,
                        source_snapshot.tables,
                        target_snapshot.tables,
                    ));
                }
                Err(error) => result
                    .cleanup_errors
                    .push(format!("同步 DDL 已完成，但重新对比失败: {error}")),
            }
        }
        Err(error) => result
            .cleanup_errors
            .push(format!("同步 DDL 已完成，但重新对比失败: {error}")),
    }
    Ok(result)
}

fn compare_endpoint(
    endpoint: &crate::db_ws::models::types::DatabaseCompareEndpointRequest,
    connection_name: &str,
) -> CompareEndpointInfo {
    CompareEndpointInfo {
        connection_id: endpoint.saved_connection_id.clone(),
        connection_name: connection_name.to_string(),
        database: endpoint.database.clone(),
    }
}

fn add_execution_failure_context(
    result: &mut DatabaseSyncExecutionResult,
    operations: &[DatabaseSyncOperation],
    target_name: &str,
    request: &DatabaseSyncRequest,
) {
    let Some(failed) = result.failed.as_mut() else {
        return;
    };
    let Some(operation) = operations
        .iter()
        .find(|operation| operation.id == failed.operation_id)
    else {
        return;
    };
    failed.error = format!(
        "目标端连接「{}」数据库/schema「{}」执行同步操作「{}」（表「{}」）失败: {}",
        target_name, request.target.database, operation.summary, operation.table_name, failed.error
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::db::adapter::MySqlDatabaseAdapter;
    use crate::db_ws::db::schema_compare::{mysql, TableSnapshot};
    use crate::db_ws::db::schema_sync::mysql::MySqlSyncDialect;
    use crate::db_ws::models::types::{
        ColumnSnapshot, ConnectionConfig, DatabaseCompareEndpointRequest,
        DatabaseSyncExecutionStatus, DatabaseSyncOperation, DatabaseSyncOperationKind,
        DatabaseSyncPreview, DatabaseSyncRequest, DatabaseSyncRisk, DatabaseType,
        ExecuteDatabaseSyncRequest,
    };
    use parking_lot::Mutex;
    use std::collections::{BTreeMap, HashMap};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use uuid::Uuid;

    fn config(id: &str, database_type: DatabaseType, read_only: bool) -> ConnectionConfig {
        ConnectionConfig {
            id: Some(id.to_string()),
            database_type,
            name: format!("连接-{id}"),
            host: "127.0.0.1".to_string(),
            port: 3306,
            username: "tester".to_string(),
            password: None,
            database: None,
            sqlite_path: None,
            ssh: None,
            ssl_mode: None,
            ssl_ca_path: None,
            ssl_pkcs12_path: None,
            ssl_pkcs12_password: None,
            ssl_tls_hostname: None,
            client_charset: None,
            session_init_commands: None,
            read_only: Some(read_only),
            skip_dangerous_sql_confirm: None,
            group_id: None,
        }
    }

    fn request(selected_tables: Vec<&str>, include_drops: bool) -> DatabaseSyncRequest {
        DatabaseSyncRequest {
            source: DatabaseCompareEndpointRequest {
                saved_connection_id: "source".to_string(),
                database: "app".to_string(),
            },
            target: DatabaseCompareEndpointRequest {
                saved_connection_id: "target".to_string(),
                database: "app_copy".to_string(),
            },
            selected_tables: selected_tables.into_iter().map(str::to_string).collect(),
            include_drops,
        }
    }

    fn operation(id: &str, sql: Vec<&str>) -> DatabaseSyncOperation {
        DatabaseSyncOperation {
            id: id.to_string(),
            table_name: format!("table-{id}"),
            kind: DatabaseSyncOperationKind::CreateTable,
            summary: format!("执行 {id}"),
            risk: DatabaseSyncRisk::Normal,
            sql: sql.into_iter().map(str::to_string).collect(),
        }
    }

    fn sqlite_fixture_paths() -> (PathBuf, PathBuf) {
        let id = Uuid::new_v4();
        let directory = std::env::temp_dir();
        (
            directory.join(format!("db-connect-sync-source-{id}.sqlite")),
            directory.join(format!("db-connect-sync-target-{id}.sqlite")),
        )
    }

    fn sqlite_config(id: &str, path: &Path) -> ConnectionConfig {
        let mut config = config(id, DatabaseType::Sqlite, false);
        config.sqlite_path = Some(path.to_string_lossy().into_owned());
        config
    }

    fn sqlite_request(selected_tables: Vec<&str>, include_drops: bool) -> DatabaseSyncRequest {
        DatabaseSyncRequest {
            source: DatabaseCompareEndpointRequest {
                saved_connection_id: "source".to_string(),
                database: "main".to_string(),
            },
            target: DatabaseCompareEndpointRequest {
                saved_connection_id: "target".to_string(),
                database: "main".to_string(),
            },
            selected_tables: selected_tables.into_iter().map(str::to_string).collect(),
            include_drops,
        }
    }

    fn sqlite_sync_fixture() -> (Vec<ConnectionConfig>, DatabaseSyncRequest, PathBuf, PathBuf) {
        let (source_path, target_path) = sqlite_fixture_paths();
        rusqlite::Connection::open(&source_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);\
                 CREATE TABLE audit (id INTEGER PRIMARY KEY);\
                 CREATE TABLE obsolete_columns (id INTEGER PRIMARY KEY);",
            )
            .unwrap();
        rusqlite::Connection::open(&target_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE users (id INTEGER PRIMARY KEY);\
                 CREATE TABLE obsolete_columns (id INTEGER PRIMARY KEY, legacy TEXT);\
                 CREATE TABLE old_table (id INTEGER PRIMARY KEY);",
            )
            .unwrap();
        (
            vec![
                sqlite_config("source", &source_path),
                sqlite_config("target", &target_path),
            ],
            sqlite_request(
                vec!["audit", "obsolete_columns", "old_table", "users"],
                true,
            ),
            source_path,
            target_path,
        )
    }

    fn sqlite_add_column_fixture() -> (Vec<ConnectionConfig>, DatabaseSyncRequest, PathBuf, PathBuf)
    {
        let (source_path, target_path) = sqlite_fixture_paths();
        rusqlite::Connection::open(&source_path)
            .unwrap()
            .execute_batch("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);")
            .unwrap();
        rusqlite::Connection::open(&target_path)
            .unwrap()
            .execute_batch("CREATE TABLE users (id INTEGER PRIMARY KEY);")
            .unwrap();
        (
            vec![
                sqlite_config("source", &source_path),
                sqlite_config("target", &target_path),
            ],
            sqlite_request(vec!["users"], false),
            source_path,
            target_path,
        )
    }

    fn sqlite_column_names(path: &Path, table: &str) -> Vec<String> {
        let connection = rusqlite::Connection::open(path).unwrap();
        let sql = format!("PRAGMA table_info(\"{}\")", table.replace('"', "\"\""));
        let mut statement = connection.prepare(&sql).unwrap();
        statement
            .query_map([], |row| row.get(1))
            .unwrap()
            .collect::<Result<Vec<String>, _>>()
            .unwrap()
    }

    fn remove_sqlite_fixture(source_path: PathBuf, target_path: PathBuf) {
        std::fs::remove_file(source_path).unwrap();
        std::fs::remove_file(target_path).unwrap();
    }

    #[test]
    fn metadata_cache_structure_sync_invalidates_only_changed_target_database() {
        use crate::db_ws::db::table_pagination::{
            cached_table_metadata, remember_metadata, Engine, PageContext, TableMetadata,
        };
        let ctx = PageContext {
            engine: Engine::MySql,
            connection: uuid::Uuid::new_v4().to_string(),
            database: "target".into(),
            table: "items".into(),
            filter: String::new(),
            sort: vec![],
            page_size: 2,
        };
        let other = PageContext {
            database: "other".into(),
            ..ctx.clone()
        };
        remember_metadata(&ctx, TableMetadata::new(vec![], false));
        remember_metadata(&other, TableMetadata::new(vec![], false));
        let mut result = fake_execution_result();
        result.completed_statements.clear();
        let ids = vec![ctx.connection.clone()];
        invalidate_metadata_after_sync_result(&ids, "target", &Ok(result.clone()));
        assert!(cached_table_metadata(&ctx).is_some());
        invalidate_metadata_after_sync_result(&ids, "target", &Err("失败".into()));
        assert!(cached_table_metadata(&ctx).is_some());
        invalidate_metadata_after_sync_result(&ids, "target", &Ok(fake_execution_result()));
        assert!(cached_table_metadata(&ctx).is_none());
        assert!(cached_table_metadata(&other).is_some());
    }

    #[tokio::test]
    async fn execution_progress_reports_initial_total_and_only_successful_statements() {
        let operations = vec![
            operation("op-0001", vec!["SQL 1"]),
            operation("op-0002", vec!["SQL 2", "SQL 3"]),
            operation("op-0003", vec!["SQL 4"]),
        ];
        let progress = Arc::new(Mutex::new(Vec::new()));
        let progress_for_callback = progress.clone();

        let result = execute_operations_with_progress(
            &operations,
            |sql| {
                let sql = sql.to_string();
                async move {
                    if sql == "SQL 3" {
                        Err("模拟失败".to_string())
                    } else {
                        Ok(())
                    }
                }
            },
            move |current, total| {
                progress_for_callback.lock().push((current, total));
            },
        )
        .await;

        assert_eq!(*progress.lock(), vec![(0, 4), (1, 4), (2, 4)]);
        assert_eq!(
            result.status,
            DatabaseSyncExecutionStatus::PartiallySucceeded
        );
        assert_eq!(result.completed_statements.len(), 2);
    }

    #[tokio::test]
    async fn execution_stops_at_first_failed_statement_and_reports_pending_operations() {
        let operations = vec![
            operation("op-0001", vec!["SQL 1"]),
            operation("op-0002", vec!["SQL 2", "SQL 3"]),
            operation("op-0003", vec!["SQL 4"]),
        ];
        let seen = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let seen_for_execute = seen.clone();

        let result = execute_operations_with_progress(
            &operations,
            move |sql| {
                let seen = seen_for_execute.clone();
                let sql = sql.to_string();
                async move {
                    seen.lock().await.push(sql.clone());
                    if sql == "SQL 3" {
                        Err("模拟失败".to_string())
                    } else {
                        Ok(())
                    }
                }
            },
            |_, _| {},
        )
        .await;

        assert_eq!(*seen.lock().await, vec!["SQL 1", "SQL 2", "SQL 3"]);
        assert_eq!(
            result.status,
            DatabaseSyncExecutionStatus::PartiallySucceeded
        );
        assert_eq!(result.completed_statements.len(), 2);
        assert_eq!(result.failed.unwrap().operation_id, "op-0002");
        assert_eq!(result.pending_operation_ids, vec!["op-0003"]);
    }

    #[tokio::test]
    async fn first_statement_failure_reports_failed_without_following_calls() {
        let operations = vec![
            operation("op-0001", vec!["FAIL", "SQL 2"]),
            operation("op-0002", vec!["SQL 3"]),
        ];
        let seen = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let seen_for_execute = seen.clone();

        let result = execute_operations_with_progress(
            &operations,
            move |sql| {
                let seen = seen_for_execute.clone();
                let sql = sql.to_string();
                async move {
                    seen.lock().await.push(sql);
                    Err("首条失败".to_string())
                }
            },
            |_, _| {},
        )
        .await;

        assert_eq!(*seen.lock().await, vec!["FAIL"]);
        assert_eq!(result.status, DatabaseSyncExecutionStatus::Failed);
        assert!(result.completed_statements.is_empty());
        assert_eq!(result.pending_operation_ids, vec!["op-0002"]);
    }

    #[test]
    fn fingerprint_mismatch_is_rejected_before_execution() {
        let error = validate_plan_fingerprint("confirmed", "current").unwrap_err();

        assert_eq!(error, "数据库结构已变化，请重新对比并预览同步计划");
    }

    #[test]
    fn execution_gate_rejects_blocked_empty_and_unexecutable_plans() {
        let mut preview = DatabaseSyncPreview {
            plan_fingerprint: "fingerprint".to_string(),
            summary: Default::default(),
            operations: Vec::new(),
            skipped_items: Vec::new(),
            blockers: Vec::new(),
            can_execute: false,
        };
        assert_eq!(
            validate_executable_preview(&preview, false).unwrap_err(),
            "同步计划没有可执行操作"
        );

        preview
            .blockers
            .push(crate::db_ws::models::types::DatabaseSyncBlocker {
                table_name: "users".to_string(),
                summary: "无法修改 users".to_string(),
                reason: "模拟阻塞".to_string(),
            });
        assert_eq!(
            validate_executable_preview(&preview, false).unwrap_err(),
            "同步计划包含阻塞项，不能执行"
        );

        preview.blockers.clear();
        preview.can_execute = true;
        preview.operations.push(operation("op-0001", Vec::new()));
        assert_eq!(
            validate_executable_preview(&preview, false).unwrap_err(),
            "同步计划包含不可执行操作"
        );
    }

    #[test]
    fn execution_gate_requires_drop_guard_for_destructive_plan() {
        let mut destructive = operation("op-0001", vec!["DROP TABLE users"]);
        destructive.kind = DatabaseSyncOperationKind::DropTable;
        destructive.risk = DatabaseSyncRisk::Destructive;
        let preview = DatabaseSyncPreview {
            plan_fingerprint: "fingerprint".to_string(),
            summary: Default::default(),
            operations: vec![destructive],
            skipped_items: Vec::new(),
            blockers: Vec::new(),
            can_execute: true,
        };

        assert_eq!(
            validate_executable_preview(&preview, false).unwrap_err(),
            "同步计划包含删除操作，但请求未开启包含删除操作"
        );
        assert!(validate_executable_preview(&preview, true).is_ok());
    }

    #[test]
    fn execute_command_is_registered_with_fingerprint_and_request_contract() {
        #[derive(serde::Deserialize, specta::Type)]
        struct ExecuteCommandArguments {
            input: ExecuteDatabaseSyncRequest,
        }

        let lib_source = include_str!("../../lib.rs");
        assert!(lib_source.contains("database_sync::execute_database_sync"));

        let payload = serde_json::json!({
            "input": {
                "request": {
                    "source": { "saved_connection_id": "source", "database": "main" },
                    "target": { "saved_connection_id": "target", "database": "main" },
                    "selected_tables": ["users"],
                    "include_drops": false
                },
                "plan_fingerprint": "preview-fingerprint"
            }
        });
        let arguments: ExecuteCommandArguments = serde_json::from_value(payload).unwrap();

        assert_eq!(arguments.input.plan_fingerprint, "preview-fingerprint");
        assert_eq!(arguments.input.request.selected_tables, vec!["users"]);
    }

    #[test]
    fn execution_result_redaction_covers_statement_and_cleanup_errors() {
        let mut saved = config("source", DatabaseType::MySql, false);
        saved.password = Some("sync-secret".to_string());
        let result = crate::db_ws::models::types::DatabaseSyncExecutionResult {
            status: DatabaseSyncExecutionStatus::Failed,
            completed_statements: Vec::new(),
            failed: Some(crate::db_ws::models::types::DatabaseSyncFailure {
                operation_id: "op-0001".to_string(),
                statement_index: 0,
                error: "DDL 失败: sync-secret".to_string(),
            }),
            pending_operation_ids: vec!["op-0001".to_string()],
            cleanup_errors: vec!["清理失败: sync-secret".to_string()],
            latest_compare_result: None,
        };

        let redacted = redact_execution_result(Ok(result), &[saved]).unwrap();

        assert_eq!(redacted.failed.unwrap().error, "DDL 失败: ••••••••");
        assert_eq!(redacted.cleanup_errors, vec!["清理失败: ••••••••"]);
    }

    #[tokio::test]
    async fn sqlite_round_trip_creates_adds_drops_and_returns_no_remaining_diff() {
        let (saved, request, source_path, target_path) = sqlite_sync_fixture();
        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview");
        assert!(preview.can_execute, "preview: {preview:#?}");
        assert!(preview.summary.destructive_operations >= 2);

        let result = execute_database_sync_with_saved(
            &saved,
            ExecuteDatabaseSyncRequest {
                request,
                plan_fingerprint: preview.plan_fingerprint,
            },
            None,
        )
        .await
        .expect("execute");

        assert_eq!(result.status, DatabaseSyncExecutionStatus::Succeeded);
        assert!(result.failed.is_none());
        assert!(result.cleanup_errors.is_empty());
        assert!(result
            .latest_compare_result
            .as_ref()
            .expect("latest compare")
            .tables
            .is_empty());
        assert_eq!(
            sqlite_column_names(&target_path, "users"),
            vec!["id", "name"]
        );
        assert!(sqlite_column_names(&target_path, "audit").contains(&"id".to_string()));
        assert_eq!(
            sqlite_column_names(&target_path, "obsolete_columns"),
            vec!["id"]
        );
        assert!(rusqlite::Connection::open(&target_path)
            .unwrap()
            .query_row(
                "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'old_table'",
                [],
                |_| Ok(()),
            )
            .is_err());
        remove_sqlite_fixture(source_path, target_path);
    }

    /// 由环境变量 `variable` 中的地址得到保存连接。
    fn live_config(id: &str, database_type: DatabaseType, variable: &str) -> ConnectionConfig {
        let url = std::env::var(variable).expect(variable);
        let url = reqwest::Url::parse(&url).unwrap();
        let mut config = config(id, database_type, false);
        config.host = url.host_str().unwrap().to_string();
        config.port = url.port().unwrap();
        config.username = url.username().to_string();
        config.password = url.password().map(str::to_string);
        config.database = Some(url.path().trim_start_matches('/').to_string());
        if database_type == DatabaseType::SqlServer {
            config.ssl_mode = Some("required_insecure".to_string());
        }
        config
    }

    /// 源端和目标端是同一测试库中的两个 schema，各用一个保存连接，与界面的用法一致。
    fn live_fixture(
        database_type: DatabaseType,
        source_schema: &str,
        target_schema: &str,
        selected_tables: Vec<&str>,
    ) -> (Vec<ConnectionConfig>, DatabaseSyncRequest) {
        let variable = match database_type {
            DatabaseType::SqlServer => "DB_CONNECT_TEST_SQLSERVER_URL",
            DatabaseType::Postgres => "DB_CONNECT_TEST_POSTGRES_URL",
            DatabaseType::MySql => "DB_CONNECT_TEST_MYSQL_URL",
            _ => unreachable!("没有对应的真实库测试"),
        };
        let saved = ["source", "target"].map(|id| live_config(id, database_type, variable));
        let mut request = request(selected_tables, true);
        request.source.database = source_schema.to_string();
        request.target.database = target_schema.to_string();
        (saved.to_vec(), request)
    }

    async fn live_execute(adapter: &dyn DatabaseAdapter, statements: &[&str]) {
        for sql in statements {
            adapter
                .execute_sync_statement(sql)
                .await
                .unwrap_or_else(|error| panic!("{sql}: {error}"));
        }
    }

    /// 预览并执行同步，返回执行后重新对比仍有差异的表。
    async fn live_sync(
        saved: &[ConnectionConfig],
        request: &DatabaseSyncRequest,
    ) -> Vec<crate::db_ws::models::types::TableDiff> {
        let preview = preview_database_sync_with_saved(saved, request)
            .await
            .expect("preview");
        assert!(preview.can_execute, "{:#?}", preview.blockers);
        let input = ExecuteDatabaseSyncRequest {
            request: request.clone(),
            plan_fingerprint: preview.plan_fingerprint,
        };
        let result = execute_database_sync_with_saved(saved, input, None)
            .await
            .expect("execute");
        assert_eq!(
            result.status,
            DatabaseSyncExecutionStatus::Succeeded,
            "{:#?}",
            result.failed
        );
        assert!(
            result.cleanup_errors.is_empty(),
            "{:?}",
            result.cleanup_errors
        );
        result.latest_compare_result.expect("latest compare").tables
    }

    /// 每列的名称、类型、可空性、默认值、是否主键、额外属性和注释。
    async fn live_columns(adapter: &dyn DatabaseAdapter, schema: &str, table: &str) -> Vec<String> {
        let snapshot = load_sync_schema_snapshot(adapter, schema).await.unwrap();
        let table = snapshot.tables.iter().find(|item| item.name == table);
        table
            .unwrap()
            .columns
            .iter()
            .map(|(name, column)| {
                format!(
                    "{name}|{}|{}|{}|{}|{}|{}",
                    column.column_type,
                    if column.nullable { "null" } else { "not null" },
                    column.default_value.as_deref().unwrap_or_default(),
                    if column.primary_key { "pk" } else { "" },
                    column.extra,
                    column.comment
                )
            })
            .collect()
    }

    /// 在真实 SQL Server 上对比、预览并执行同步，覆盖普通类型、用户定义类型、默认值和主键。
    /// 运行方式见 `db/sqlserver_ddl_transaction_tests.rs` 文件头。
    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
    async fn sqlserver_live_ddl_sync_round_trip_leaves_no_remaining_diff() {
        let (saved, mut request) = live_fixture(
            DatabaseType::SqlServer,
            "sync_src",
            "sync_dst",
            vec!["created", "it]e'ms", "keyed", "obsolete", "trimmed"],
        );
        let connection = TemporaryDatabaseConnection::open(saved[0].clone())
            .await
            .unwrap();
        let adapter = connection.adapter();
        live_execute(
            adapter.as_ref(),
            &[
                "CREATE SCHEMA sync_types",
                "CREATE SCHEMA sync_src",
                "CREATE SCHEMA sync_dst",
                "CREATE TYPE sync_types.[pho]]ne] FROM varchar(20) NOT NULL",
                // 仅源端存在，主键列序与字段序不同。
                "CREATE TABLE sync_src.created (\
                   id int IDENTITY(1,1) NOT NULL, \
                   code varchar(10) NOT NULL, \
                   name nvarchar(50) NOT NULL DEFAULT N'it''s', \
                   amount decimal(18,4) NULL DEFAULT -1.5, \
                   total int NOT NULL DEFAULT 7, \
                   ratio float NULL, \
                   short_ratio real NULL, \
                   active bit NOT NULL DEFAULT 1, \
                   made_at datetime2(3) NOT NULL DEFAULT SYSUTCDATETIME(), \
                   token uniqueidentifier NOT NULL DEFAULT NEWID(), \
                   body nvarchar(max) NULL, \
                   raw varbinary(max) NULL, \
                   version rowversion NOT NULL, \
                   PRIMARY KEY (code, id))",
                "EXEC sys.sp_addextendedproperty N'MS_Description', N'表注释', \
                   N'SCHEMA', N'sync_src', N'TABLE', N'created'",
                "EXEC sys.sp_addextendedproperty N'MS_Description', N'编码', \
                   N'SCHEMA', N'sync_src', N'TABLE', N'created', N'COLUMN', N'code'",
                // 两端都有，新增字段，且共用同一个用户定义类型。
                "CREATE TABLE sync_src.[it]]e'ms] (\
                   id int NOT NULL PRIMARY KEY, \
                   phone sync_types.[pho]]ne] DEFAULT 'none', \
                   added int NOT NULL DEFAULT 3, \
                   note nvarchar(20) NULL)",
                "CREATE TABLE sync_dst.[it]]e'ms] (\
                   id int NOT NULL PRIMARY KEY, \
                   phone sync_types.[pho]]ne] DEFAULT 'none')",
                "INSERT INTO sync_dst.[it]]e'ms] (id) VALUES (1)",
                // 主键字段换类型，同时修改其他字段的类型、可空性、默认值和注释。
                "CREATE TABLE sync_src.keyed (\
                   id bigint NOT NULL PRIMARY KEY, \
                   note nvarchar(50) NOT NULL DEFAULT N'a', \
                   amount int NULL DEFAULT 2, \
                   price decimal(10,2) NULL CONSTRAINT df_price DEFAULT 5, \
                   quantity int NULL DEFAULT 2, \
                   weight bigint NULL DEFAULT 2)",
                "EXEC sys.sp_addextendedproperty N'MS_Description', N'备注', \
                   N'SCHEMA', N'sync_src', N'TABLE', N'keyed', N'COLUMN', N'note'",
                "CREATE TABLE sync_dst.keyed (\
                   id int NOT NULL PRIMARY KEY, \
                   note nvarchar(20) NULL DEFAULT N'a', \
                   amount int NULL DEFAULT 1, \
                   price int NULL, \
                   quantity int NULL CONSTRAINT df_quantity DEFAULT 1, \
                   weight int NULL CONSTRAINT df_weight DEFAULT 1)",
                "INSERT INTO sync_dst.keyed (id) VALUES (1)",
                // 目标端多出带默认值的字段。
                "CREATE TABLE sync_src.trimmed (id int NOT NULL)",
                "CREATE TABLE sync_dst.trimmed (\
                   id int NOT NULL, \
                   legacy sync_types.[pho]]ne] DEFAULT 'x')",
                "CREATE TABLE sync_dst.obsolete (phone sync_types.[pho]]ne])",
                // 两端一致。
                "CREATE TABLE sync_src.same (phone sync_types.[pho]]ne] PRIMARY KEY)",
                "CREATE TABLE sync_dst.same (phone sync_types.[pho]]ne] PRIMARY KEY)",
            ],
        )
        .await;

        let created = [
            "id|int|not null||pk|identity|",
            "code|varchar(10)|not null||pk||编码",
            "name|nvarchar(50)|not null|(N'it''s')|||",
            "amount|decimal(18,4)|null|((-1.5))|||",
            "total|int|not null|((7))|||",
            "ratio|float(53)|null||||",
            "short_ratio|real|null||||",
            "active|bit|not null|((1))|||",
            "made_at|datetime2(3)|not null|(sysutcdatetime())|||",
            "token|uniqueidentifier|not null|(newid())|||",
            "body|nvarchar(max)|null||||",
            "raw|varbinary(max)|null||||",
            "version|timestamp|not null||||",
        ];
        assert_eq!(
            live_columns(adapter.as_ref(), "sync_src", "created").await,
            created
        );

        let remaining = live_sync(&saved, &request).await;
        assert!(remaining.is_empty(), "{remaining:#?}");
        assert_eq!(
            live_columns(adapter.as_ref(), "sync_dst", "created").await,
            created
        );
        assert_eq!(
            live_columns(adapter.as_ref(), "sync_dst", "it]e'ms").await,
            [
                "id|int|not null||pk||",
                "phone|[sync_types].[pho]]ne]|not null|('none')|||",
                "added|int|not null|((3))|||",
                "note|nvarchar(20)|null||||",
            ]
        );
        assert_eq!(
            live_columns(adapter.as_ref(), "sync_dst", "keyed").await,
            [
                "id|bigint|not null||pk||",
                "note|nvarchar(50)|not null|(N'a')|||备注",
                "amount|int|null|((2))|||",
                "price|decimal(10,2)|null|((5))|||",
                "quantity|int|null|((2))|||",
                "weight|bigint|null|((2))|||",
            ]
        );

        // 同步过的表再次变化时仍可继续同步，说明约束名、主键等原生元数据也已对齐。
        live_execute(
            adapter.as_ref(),
            &[
                "ALTER TABLE sync_src.created ADD later int NULL",
                "ALTER TABLE sync_src.[it]]e'ms] ADD later int NULL",
                "ALTER TABLE sync_src.keyed ADD later int NULL",
            ],
        )
        .await;
        request.selected_tables = ["created", "it]e'ms", "keyed"].map(str::to_string).to_vec();
        request.include_drops = false;
        let remaining = live_sync(&saved, &request).await;
        assert!(remaining.is_empty(), "{remaining:#?}");

        live_execute(
            adapter.as_ref(),
            &[
                "DROP TABLE sync_src.created, sync_src.[it]]e'ms], sync_src.keyed, \
                   sync_src.trimmed, sync_src.same",
                "DROP TABLE sync_dst.created, sync_dst.[it]]e'ms], sync_dst.keyed, \
                   sync_dst.trimmed, sync_dst.same",
                "DROP TYPE sync_types.[pho]]ne]",
                "DROP SCHEMA sync_src",
                "DROP SCHEMA sync_dst",
                "DROP SCHEMA sync_types",
            ],
        )
        .await;
        connection.close().await.unwrap();
    }

    /// 同名用户定义类型分属不同 schema 时视为不同类型；含用户定义类型的字段不自动创建。
    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
    async fn sqlserver_live_ddl_sync_blocks_unmatched_user_defined_types() {
        let (saved, request) = live_fixture(
            DatabaseType::SqlServer,
            "sync_udt_src",
            "sync_udt_dst",
            vec!["contacts", "created"],
        );
        let connection = TemporaryDatabaseConnection::open(saved[0].clone())
            .await
            .unwrap();
        let adapter = connection.adapter();
        live_execute(
            adapter.as_ref(),
            &[
                "CREATE SCHEMA sync_udt_src",
                "CREATE SCHEMA sync_udt_dst",
                "CREATE TYPE sync_udt_src.phone FROM varchar(20)",
                "CREATE TYPE sync_udt_dst.phone FROM varchar(20)",
                "CREATE TABLE sync_udt_src.contacts (phone sync_udt_src.phone)",
                "CREATE TABLE sync_udt_dst.contacts (phone sync_udt_dst.phone)",
                "CREATE TABLE sync_udt_src.created (phone sync_udt_src.phone)",
            ],
        )
        .await;

        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview");
        assert!(!preview.can_execute);
        assert!(preview.operations.is_empty(), "{:#?}", preview.operations);
        let blockers = preview
            .blockers
            .iter()
            .map(|blocker| (blocker.table_name.as_str(), blocker.reason.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            blockers,
            [
                (
                    "contacts",
                    "SQL Server identity/computed/用户定义类型原生元数据不一致，无法安全转换"
                ),
                (
                    "created",
                    "用户定义类型字段 created.phone 使用 sync_udt_src.phone，无法证明目标端类型存在"
                ),
            ]
        );

        live_execute(
            adapter.as_ref(),
            &[
                "DROP TABLE sync_udt_src.contacts, sync_udt_src.created, sync_udt_dst.contacts",
                "DROP TYPE sync_udt_src.phone",
                "DROP TYPE sync_udt_dst.phone",
                "DROP SCHEMA sync_udt_src",
                "DROP SCHEMA sync_udt_dst",
            ],
        )
        .await;
        connection.close().await.unwrap();
    }

    /// 删除列后留下的序号空洞不算顺序差异，也不妨碍同步；真实的顺序差异仍会阻塞。
    async fn assert_live_sync_ignores_dropped_column_gaps(database_type: DatabaseType) {
        let (saved, mut request) = live_fixture(
            database_type,
            "sync_gap_src",
            "sync_gap_dst",
            vec!["appended", "trimmed"],
        );
        let connection = TemporaryDatabaseConnection::open(saved[0].clone())
            .await
            .unwrap();
        let adapter = connection.adapter();
        live_execute(
            adapter.as_ref(),
            &[
                "CREATE SCHEMA sync_gap_src",
                "CREATE SCHEMA sync_gap_dst",
                // 仅一端删过列，现有字段完全一致。
                "CREATE TABLE sync_gap_src.same (a int, x int, b int)",
                "ALTER TABLE sync_gap_src.same DROP COLUMN x",
                "CREATE TABLE sync_gap_dst.same (a int, b int)",
                // 源端删除中间列，目标端尚未删除。
                "CREATE TABLE sync_gap_src.trimmed (a int, x int, b int)",
                "ALTER TABLE sync_gap_src.trimmed DROP COLUMN x",
                "CREATE TABLE sync_gap_dst.trimmed (a int, x int, b int)",
                // 目标端删过列，且末尾有独有字段；源端在末尾新增字段。
                "CREATE TABLE sync_gap_src.appended (a int, b int, later int)",
                "CREATE TABLE sync_gap_dst.appended (x int, a int, y int, b int, legacy int)",
                "ALTER TABLE sync_gap_dst.appended DROP COLUMN x",
                "ALTER TABLE sync_gap_dst.appended DROP COLUMN y",
                // 共有字段的先后顺序不同。
                "CREATE TABLE sync_gap_src.reordered (a int, b int)",
                "CREATE TABLE sync_gap_dst.reordered (b int, a int)",
                // 新增字段位于共有字段之间。
                "CREATE TABLE sync_gap_src.inserted (a int, later int, b int)",
                "CREATE TABLE sync_gap_dst.inserted (a int, x int, y int, b int)",
                "ALTER TABLE sync_gap_dst.inserted DROP COLUMN x",
                "ALTER TABLE sync_gap_dst.inserted DROP COLUMN y",
            ],
        )
        .await;

        // 不删除目标端独有字段时，仍可新增字段，且只剩独有字段的差异。
        request.selected_tables = vec!["appended".to_string()];
        request.include_drops = false;
        let remaining = live_sync(&saved, &request).await;
        let summary = remaining
            .iter()
            .map(|table| {
                let columns = table
                    .columns
                    .iter()
                    .map(|column| (column.name.as_str(), column.changed_fields.join(",")))
                    .collect::<Vec<_>>();
                (table.name.as_str(), columns)
            })
            .collect::<Vec<_>>();
        let order = || "ordinal_position".to_string();
        assert_eq!(
            summary,
            [
                ("appended", vec![("legacy", String::new())]),
                ("inserted", vec![("later", String::new())]),
                ("reordered", vec![("a", order()), ("b", order())]),
                ("trimmed", vec![("x", String::new())]),
            ]
        );

        request.selected_tables = ["appended", "trimmed"].map(str::to_string).to_vec();
        request.include_drops = true;
        let remaining = live_sync(&saved, &request).await;
        let names = remaining.iter().map(|table| table.name.as_str());
        assert_eq!(names.collect::<Vec<_>>(), ["inserted", "reordered"]);

        request.selected_tables = ["inserted", "reordered"].map(str::to_string).to_vec();
        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview");
        assert!(preview.operations.is_empty(), "{:#?}", preview.operations);
        let blockers = preview
            .blockers
            .iter()
            .map(|blocker| blocker.summary.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            blockers,
            [
                "无法新增字段 inserted.later",
                "无法调整字段 reordered.a 的物理顺序",
                "无法调整字段 reordered.b 的物理顺序",
            ]
        );

        for schema in ["sync_gap_src", "sync_gap_dst"] {
            for table in ["same", "trimmed", "appended", "reordered", "inserted"] {
                live_execute(adapter.as_ref(), &[&format!("DROP TABLE {schema}.{table}")]).await;
            }
            live_execute(adapter.as_ref(), &[&format!("DROP SCHEMA {schema}")]).await;
        }
        connection.close().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
    async fn sqlserver_live_ddl_sync_ignores_dropped_column_gaps() {
        assert_live_sync_ignores_dropped_column_gaps(DatabaseType::SqlServer).await;
    }

    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
    async fn postgres_live_ddl_sync_ignores_dropped_column_gaps() {
        assert_live_sync_ignores_dropped_column_gaps(DatabaseType::Postgres).await;
    }

    /// 同步修改目标端已有字段时保留其原排序规则；两端仅排序规则不同不算差异。
    async fn assert_live_sync_keeps_target_collation(
        database_type: DatabaseType,
        [source_collation, target_collation]: [&str; 2],
        expected_collate: &str,
        collations_sql: &str,
    ) {
        let (saved, request) = live_fixture(
            database_type,
            "sync_coll_src",
            "sync_coll_dst",
            vec!["items"],
        );
        let connection = TemporaryDatabaseConnection::open(saved[0].clone())
            .await
            .unwrap();
        let adapter = connection.adapter();
        live_execute(
            adapter.as_ref(),
            &[
                "CREATE SCHEMA sync_coll_src",
                "CREATE SCHEMA sync_coll_dst",
                &format!(
                    "CREATE TABLE sync_coll_src.items (\
                       code varchar(40) COLLATE {source_collation} NOT NULL, \
                       amount int NULL)"
                ),
                &format!(
                    "CREATE TABLE sync_coll_dst.items (\
                       code varchar(20) COLLATE {target_collation} NOT NULL, \
                       amount smallint NULL)"
                ),
                &format!(
                    "CREATE TABLE sync_coll_src.same (code varchar(20) COLLATE {source_collation})"
                ),
                &format!(
                    "CREATE TABLE sync_coll_dst.same (code varchar(20) COLLATE {target_collation})"
                ),
            ],
        )
        .await;

        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview");
        let sql = preview
            .operations
            .iter()
            .flat_map(|operation| &operation.sql)
            .cloned()
            .collect::<Vec<_>>()
            .join(";\n");
        assert_eq!(sql.matches(" COLLATE ").count(), 1, "{sql}");
        assert!(sql.contains(expected_collate), "{sql}");
        assert!(live_sync(&saved, &request).await.is_empty());
        // 目标端字段的排序规则由独立查询核对，不依赖同步自身读取的元数据。
        live_execute(adapter.as_ref(), &[collations_sql]).await;

        let mut same = request.clone();
        same.selected_tables = vec!["same".to_string()];
        let error = preview_database_sync_with_saved(&saved, &same)
            .await
            .expect_err("仅排序规则不同");
        assert!(format!("{error:?}").contains("已不存在差异"), "{error:?}");

        for schema in ["sync_coll_src", "sync_coll_dst"] {
            live_execute(
                adapter.as_ref(),
                &[
                    &format!("DROP TABLE {schema}.items"),
                    &format!("DROP TABLE {schema}.same"),
                    &format!("DROP SCHEMA {schema}"),
                ],
            )
            .await;
        }
        connection.close().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
    async fn sqlserver_live_ddl_sync_keeps_target_collation() {
        assert_live_sync_keeps_target_collation(
            DatabaseType::SqlServer,
            ["Latin1_General_100_CS_AS", "Latin1_General_BIN2"],
            "ALTER COLUMN [code] varchar(40) COLLATE Latin1_General_BIN2 NOT NULL",
            "IF NOT EXISTS (SELECT 1 FROM sys.columns \
               WHERE object_id = OBJECT_ID(N'sync_coll_dst.items') AND name = N'code' \
                 AND max_length = 40 AND collation_name = N'Latin1_General_BIN2') \
             THROW 50000, N'collation lost', 1",
        )
        .await;
    }

    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
    async fn postgres_live_ddl_sync_keeps_target_collation() {
        assert_live_sync_keeps_target_collation(
            DatabaseType::Postgres,
            [r#""POSIX""#, r#""C""#],
            r#"ALTER COLUMN "code" TYPE character varying(40) COLLATE "pg_catalog"."C""#,
            "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_attribute \
               WHERE attrelid = 'sync_coll_dst.items'::regclass AND attname = 'code' \
                 AND format_type(atttypid, atttypmod) = 'character varying(40)' \
                 AND attcollation = '\"C\"'::regcollation) \
             THEN RAISE 'collation lost'; END IF; END $$",
        )
        .await;
    }

    /// 仅生成列表达式或主键顺序不同的表须出现在对比结果中，并能进入同步预览；相同的结构没有差异。
    async fn assert_live_compare_finds_expressions_and_key_order(database_type: DatabaseType) {
        let suffix = Uuid::new_v4().simple().to_string();
        let source = &format!("cmp_src_{suffix}");
        let target = &format!("cmp_dst_{suffix}");
        let (saved, request) = live_fixture(database_type, source, target, vec!["keys_t"]);
        let connection = TemporaryDatabaseConnection::open(saved[0].clone())
            .await
            .unwrap();
        let adapter = connection.adapter();
        // SQL Server 的表达式在 `extra` 中，由已有的比较负责。
        let (generated, stored, field) = match database_type {
            DatabaseType::SqlServer => ("AS", "PERSISTED", "extra"),
            DatabaseType::Postgres => {
                ("int GENERATED ALWAYS AS", "STORED", "generation_expression")
            }
            _ => ("int AS", "STORED", "generation_expression"),
        };
        for (schema, expression, key) in [(source, "x + 1", "p, q"), (target, "x * 100", "q, p")] {
            live_execute(
                adapter.as_ref(),
                &[
                    &format!("CREATE SCHEMA {schema}"),
                    &format!(
                        "CREATE TABLE {schema}.expr (x int, y {generated} ({expression}) {stored})"
                    ),
                    &format!(
                        "CREATE TABLE {schema}.keys_t \
                           (p int NOT NULL, q int NOT NULL, note int, PRIMARY KEY ({key}))"
                    ),
                    &format!(
                        "CREATE TABLE {schema}.same (p int NOT NULL, q int NOT NULL, \
                           y {generated} ((p + 1) * q) {stored}, CONSTRAINT same_key PRIMARY KEY (q, p))"
                    ),
                    &format!("INSERT INTO {schema}.keys_t VALUES (1, 2, 3)"),
                ],
            )
            .await;
        }

        let tables = compared_tables(&saved, &request).await;
        assert_eq!(
            live_summary(&tables),
            ["expr Changed y", "keys_t Changed p,q"]
        );
        let y = &tables[0].columns[0];
        assert_eq!(y.changed_fields, [field]);
        if field == "generation_expression" {
            for (side, operator) in [(&y.source, "+ 1"), (&y.target, "* 100")] {
                let expression = side.as_ref().unwrap().generation_expression.as_deref();
                assert!(expression.unwrap().contains(operator), "{expression:?}");
            }
        }
        for (column, ordinals) in tables[1].columns.iter().zip([(1, 2), (2, 1)]) {
            assert_eq!(column.changed_fields, ["primary_key_ordinal"]);
            let ordinal = |side: &Option<crate::db_ws::models::types::ColumnSnapshot>| {
                side.as_ref().unwrap().primary_key_ordinal
            };
            assert_eq!(ordinal(&column.source), Some(ordinals.0));
            assert_eq!(ordinal(&column.target), Some(ordinals.1));
        }

        // 主键顺序可以同步；没有变化的字段定义不必修改。
        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview");
        let sql = preview.operations[0].sql.join("; ");
        assert!(
            !sql.contains("MODIFY") && !sql.contains("ALTER COLUMN"),
            "{sql}"
        );
        let remaining = live_sync(&saved, &request).await;
        assert_eq!(live_summary(&remaining), ["expr Changed y"]);

        let mut request = request;
        request.selected_tables = vec!["expr".to_string()];
        if database_type == DatabaseType::MySql {
            let remaining = live_sync(&saved, &request).await;
            assert!(remaining.is_empty(), "{remaining:#?}");
        } else {
            let preview = preview_database_sync_with_saved(&saved, &request)
                .await
                .expect("preview");
            assert!(!preview.can_execute);
            assert!(
                preview.blockers[0].summary.contains("expr.y"),
                "{preview:#?}"
            );
        }
        request.selected_tables = vec!["same".to_string()];
        let error = preview_database_sync_with_saved(&saved, &request)
            .await
            .unwrap_err();
        assert_eq!(error, "所选表 same 已不存在差异，请重新对比");

        for schema in [source, target] {
            for table in ["expr", "keys_t", "same"] {
                live_execute(adapter.as_ref(), &[&format!("DROP TABLE {schema}.{table}")]).await;
            }
            live_execute(adapter.as_ref(), &[&format!("DROP SCHEMA {schema}")]).await;
        }
        connection.close().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
    async fn mysql_live_compare_finds_expressions_and_key_order() {
        assert_live_compare_finds_expressions_and_key_order(DatabaseType::MySql).await;
    }

    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
    async fn postgres_live_compare_finds_expressions_and_key_order() {
        assert_live_compare_finds_expressions_and_key_order(DatabaseType::Postgres).await;
    }

    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
    async fn sqlserver_live_compare_finds_expressions_and_key_order() {
        assert_live_compare_finds_expressions_and_key_order(DatabaseType::SqlServer).await;
    }

    #[tokio::test]
    async fn successful_command_reports_validating_executing_and_refreshing_in_order() {
        let (saved, request, source_path, target_path) = sqlite_add_column_fixture();
        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview");
        let progress = Arc::new(Mutex::new(Vec::new()));
        let progress_for_load = progress.clone();
        let progress_for_sink = progress.clone();
        let target_path_for_sink = target_path.clone();
        let sink: DatabaseSyncProgressSink = Arc::new(move |event| {
            if event.phase == DatabaseSyncProgressPhase::Refreshing {
                assert_eq!(
                    sqlite_column_names(&target_path_for_sink, "users"),
                    vec!["id", "name"]
                );
            }
            progress_for_sink.lock().push(event);
        });

        let result = execute_database_sync_command_with_loader(
            ExecuteDatabaseSyncRequest {
                request,
                plan_fingerprint: preview.plan_fingerprint.clone(),
            },
            || {
                assert_eq!(
                    progress_for_load
                        .lock()
                        .iter()
                        .map(|event| event.phase)
                        .collect::<Vec<_>>(),
                    vec![DatabaseSyncProgressPhase::Validating]
                );
                Ok(saved)
            },
            sink,
        )
        .await
        .expect("execute");

        assert_eq!(result.status, DatabaseSyncExecutionStatus::Succeeded);
        assert!(result.latest_compare_result.is_some());
        assert_eq!(
            *progress.lock(),
            vec![
                DatabaseSyncProgress {
                    plan_fingerprint: preview.plan_fingerprint.clone(),
                    phase: DatabaseSyncProgressPhase::Validating,
                    current: 0,
                    total: 0,
                },
                DatabaseSyncProgress {
                    plan_fingerprint: preview.plan_fingerprint.clone(),
                    phase: DatabaseSyncProgressPhase::Executing,
                    current: 0,
                    total: 1,
                },
                DatabaseSyncProgress {
                    plan_fingerprint: preview.plan_fingerprint.clone(),
                    phase: DatabaseSyncProgressPhase::Executing,
                    current: 1,
                    total: 1,
                },
                DatabaseSyncProgress {
                    plan_fingerprint: preview.plan_fingerprint,
                    phase: DatabaseSyncProgressPhase::Refreshing,
                    current: 1,
                    total: 1,
                },
            ]
        );
        remove_sqlite_fixture(source_path, target_path);
    }

    #[tokio::test]
    async fn sqlite_sync_preserves_exact_selected_table_name_with_spaces() {
        let (source_path, target_path) = sqlite_fixture_paths();
        rusqlite::Connection::open(&source_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE users (id INTEGER PRIMARY KEY);\
                 CREATE TABLE \" users \" (id INTEGER PRIMARY KEY, exact_only TEXT);",
            )
            .unwrap();
        rusqlite::Connection::open(&target_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE users (id INTEGER PRIMARY KEY);\
                 CREATE TABLE \" users \" (id INTEGER PRIMARY KEY);",
            )
            .unwrap();
        let saved = vec![
            sqlite_config("source", &source_path),
            sqlite_config("target", &target_path),
        ];
        let request = sqlite_request(vec![" users "], false);

        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview exact table");
        assert_eq!(preview.operations.len(), 1);
        assert_eq!(preview.operations[0].table_name, " users ");
        assert!(preview.operations[0]
            .sql
            .iter()
            .all(|sql| sql.contains("\" users \"") && !sql.contains(".\"users\"")));

        let result = execute_database_sync_with_saved(
            &saved,
            ExecuteDatabaseSyncRequest {
                request,
                plan_fingerprint: preview.plan_fingerprint,
            },
            None,
        )
        .await
        .expect("execute exact table");
        assert_eq!(result.status, DatabaseSyncExecutionStatus::Succeeded);
        assert_eq!(
            sqlite_column_names(&target_path, " users "),
            vec!["id", "exact_only"]
        );
        assert_eq!(sqlite_column_names(&target_path, "users"), vec!["id"]);
        remove_sqlite_fixture(source_path, target_path);
    }

    #[tokio::test]
    async fn sqlite_sync_ignores_position_offsets_from_target_only_columns() {
        let (source_path, target_path) = sqlite_fixture_paths();
        rusqlite::Connection::open(&source_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE trimmed (a INTEGER, x TEXT, b TEXT);\
                 ALTER TABLE trimmed DROP COLUMN x;\
                 CREATE TABLE appended (a INTEGER, b TEXT, later TEXT);\
                 CREATE TABLE inserted (a INTEGER, later TEXT, b TEXT);\
                 CREATE TABLE reordered (a INTEGER, b TEXT);",
            )
            .unwrap();
        rusqlite::Connection::open(&target_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE trimmed (a INTEGER, x TEXT, b TEXT);\
                 CREATE TABLE appended (a INTEGER, x TEXT, b TEXT);\
                 CREATE TABLE inserted (a INTEGER, b TEXT);\
                 CREATE TABLE reordered (b TEXT, a INTEGER);",
            )
            .unwrap();
        let saved = vec![
            sqlite_config("source", &source_path),
            sqlite_config("target", &target_path),
        ];

        // 未开启删除时，独有字段只会被跳过，不影响新增字段。
        let preview = preview_database_sync_with_saved(
            &saved,
            &sqlite_request(vec!["trimmed", "appended"], false),
        )
        .await
        .expect("preview without drops");
        assert!(preview.blockers.is_empty(), "{:#?}", preview.blockers);
        assert_eq!(preview.operations.len(), 1, "{:#?}", preview.operations);

        let request = sqlite_request(vec!["trimmed", "appended"], true);
        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview with drops");
        assert!(preview.blockers.is_empty(), "{:#?}", preview.blockers);
        let result = execute_database_sync_with_saved(
            &saved,
            ExecuteDatabaseSyncRequest {
                request,
                plan_fingerprint: preview.plan_fingerprint,
            },
            None,
        )
        .await
        .expect("execute sync");
        assert_eq!(result.status, DatabaseSyncExecutionStatus::Succeeded);
        assert_eq!(sqlite_column_names(&target_path, "trimmed"), ["a", "b"]);
        assert_eq!(
            sqlite_column_names(&target_path, "appended"),
            ["a", "b", "later"]
        );
        let latest = result.latest_compare_result.expect("latest compare");
        let remaining = latest.tables.iter().map(|table| table.name.as_str());
        assert_eq!(remaining.collect::<Vec<_>>(), ["inserted", "reordered"]);

        // 插入到共有字段之间或真正调整顺序时仍须阻止。
        let preview = preview_database_sync_with_saved(
            &saved,
            &sqlite_request(vec!["inserted", "reordered"], true),
        )
        .await
        .expect("preview blocked tables");
        assert!(preview.operations.is_empty(), "{:#?}", preview.operations);
        let blockers = preview
            .blockers
            .iter()
            .map(|blocker| blocker.summary.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            blockers,
            [
                "无法新增字段 inserted.later",
                "无法修改字段 reordered.a",
                "无法修改字段 reordered.b",
            ]
        );
        remove_sqlite_fixture(source_path, target_path);
    }

    #[tokio::test]
    async fn sqlite_composite_primary_key_round_trip_keeps_native_ordinal_order() {
        let (source_path, target_path) = sqlite_fixture_paths();
        rusqlite::Connection::open(&source_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE memberships (\
                   a INTEGER NOT NULL,\
                   b INTEGER NOT NULL,\
                   PRIMARY KEY (b, a)\
                 );",
            )
            .unwrap();
        rusqlite::Connection::open(&target_path).unwrap();
        let saved = vec![
            sqlite_config("source", &source_path),
            sqlite_config("target", &target_path),
        ];
        let request = sqlite_request(vec!["memberships"], false);

        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview composite primary key");
        assert_eq!(preview.operations.len(), 1);
        assert!(preview.operations[0].sql[0].contains("PRIMARY KEY (\"b\", \"a\")"));
        let result = execute_database_sync_with_saved(
            &saved,
            ExecuteDatabaseSyncRequest {
                request: request.clone(),
                plan_fingerprint: preview.plan_fingerprint,
            },
            None,
        )
        .await
        .expect("execute composite primary key");
        assert_eq!(result.status, DatabaseSyncExecutionStatus::Succeeded);
        assert!(result
            .latest_compare_result
            .as_ref()
            .expect("latest compare")
            .tables
            .is_empty());

        let target = rusqlite::Connection::open(&target_path).unwrap();
        let mut statement = target
            .prepare(
                "SELECT name FROM pragma_table_xinfo('memberships', 'main') \
                 WHERE pk > 0 ORDER BY pk",
            )
            .unwrap();
        let primary_keys = statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(primary_keys, vec!["b", "a"]);
        drop(statement);
        drop(target);
        assert_eq!(
            preview_database_sync_with_saved(&saved, &request)
                .await
                .unwrap_err(),
            "所选表 memberships 已不存在差异，请重新对比"
        );
        remove_sqlite_fixture(source_path, target_path);
    }

    #[tokio::test]
    async fn sqlite_primary_key_order_mismatch_blocks_append_preview() {
        let (source_path, target_path) = sqlite_fixture_paths();
        rusqlite::Connection::open(&source_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE memberships (\
                   a INTEGER NOT NULL,\
                   b INTEGER NOT NULL,\
                   note TEXT,\
                   PRIMARY KEY (b, a)\
                 );",
            )
            .unwrap();
        rusqlite::Connection::open(&target_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE memberships (\
                   a INTEGER NOT NULL,\
                   b INTEGER NOT NULL,\
                   PRIMARY KEY (a, b)\
                 );",
            )
            .unwrap();
        let saved = vec![
            sqlite_config("source", &source_path),
            sqlite_config("target", &target_path),
        ];

        let preview =
            preview_database_sync_with_saved(&saved, &sqlite_request(vec!["memberships"], false))
                .await
                .expect("preview primary key mismatch");

        assert!(!preview.can_execute);
        assert!(preview.operations.is_empty());
        assert_eq!(preview.blockers.len(), 1);
        assert!(preview.blockers[0].reason.contains("主键顺序"));
        remove_sqlite_fixture(source_path, target_path);
    }

    #[tokio::test]
    async fn sqlite_strict_mismatch_blocks_append_preview() {
        let (source_path, target_path) = sqlite_fixture_paths();
        rusqlite::Connection::open(&source_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE strict_users (\
                   id INTEGER PRIMARY KEY,\
                   note TEXT\
                 ) STRICT;",
            )
            .unwrap();
        rusqlite::Connection::open(&target_path)
            .unwrap()
            .execute_batch("CREATE TABLE strict_users (id INTEGER PRIMARY KEY);")
            .unwrap();
        let saved = vec![
            sqlite_config("source", &source_path),
            sqlite_config("target", &target_path),
        ];

        let preview =
            preview_database_sync_with_saved(&saved, &sqlite_request(vec!["strict_users"], false))
                .await
                .expect("preview strict mismatch");

        assert!(!preview.can_execute);
        assert!(preview.operations.is_empty());
        assert_eq!(preview.blockers.len(), 1);
        assert!(preview.blockers[0].reason.contains("表后缀"));
        remove_sqlite_fixture(source_path, target_path);
    }

    #[tokio::test]
    async fn sqlite_without_rowid_mismatch_blocks_append_preview() {
        let (source_path, target_path) = sqlite_fixture_paths();
        rusqlite::Connection::open(&source_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE compact_users (\
                   id TEXT NOT NULL PRIMARY KEY,\
                   note TEXT\
                 ) WITHOUT ROWID;",
            )
            .unwrap();
        rusqlite::Connection::open(&target_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE compact_users (\
                   id TEXT NOT NULL PRIMARY KEY\
                 );",
            )
            .unwrap();
        let saved = vec![
            sqlite_config("source", &source_path),
            sqlite_config("target", &target_path),
        ];

        let preview =
            preview_database_sync_with_saved(&saved, &sqlite_request(vec!["compact_users"], false))
                .await
                .expect("preview without rowid mismatch");

        assert!(!preview.can_execute);
        assert!(preview.operations.is_empty());
        assert_eq!(preview.blockers.len(), 1);
        assert!(preview.blockers[0].reason.contains("表后缀"));
        remove_sqlite_fixture(source_path, target_path);
    }

    #[tokio::test]
    async fn sqlite_drift_rejects_execution_before_any_planned_ddl() {
        let (saved, request, source_path, target_path) = sqlite_add_column_fixture();
        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview");
        rusqlite::Connection::open(&target_path)
            .unwrap()
            .execute_batch("ALTER TABLE users ADD COLUMN external_change TEXT")
            .unwrap();

        let error = execute_database_sync_with_saved(
            &saved,
            ExecuteDatabaseSyncRequest {
                request,
                plan_fingerprint: preview.plan_fingerprint,
            },
            None,
        )
        .await
        .unwrap_err();

        assert_eq!(error, "数据库结构已变化，请重新对比并预览同步计划");
        let columns = sqlite_column_names(&target_path, "users");
        assert!(columns.contains(&"external_change".to_string()));
        assert!(!columns.contains(&"name".to_string()));
        remove_sqlite_fixture(source_path, target_path);
    }

    fn sqlite_databases(source: &str, target: &str) -> (Vec<ConnectionConfig>, PathBuf, PathBuf) {
        let (source_path, target_path) = sqlite_fixture_paths();
        for (path, sql) in [(&source_path, source), (&target_path, target)] {
            let connection = rusqlite::Connection::open(path).unwrap();
            connection.execute_batch(sql).unwrap();
        }
        let saved = vec![
            sqlite_config("source", &source_path),
            sqlite_config("target", &target_path),
        ];
        (saved, source_path, target_path)
    }

    /// 走对比命令的路径，返回仍有差异的表。
    async fn compared_tables(
        saved: &[ConnectionConfig],
        request: &DatabaseSyncRequest,
    ) -> Vec<crate::db_ws::models::types::TableDiff> {
        super::super::database_compare::compare_databases_with_saved(
            saved,
            request.source.clone(),
            request.target.clone(),
        )
        .await
        .expect("compare")
        .tables
    }

    fn sqlite_text(path: &Path, sql: &str) -> String {
        rusqlite::Connection::open(path)
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    #[tokio::test]
    async fn sqlite_names_differing_only_in_ascii_case_are_not_differences() {
        let (saved, source_path, target_path) = sqlite_databases(
            "CREATE TABLE Users (id INTEGER PRIMARY KEY, name TEXT);\
             CREATE TABLE t (id INTEGER PRIMARY KEY, Name TEXT);",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);\
             INSERT INTO users VALUES (1, 'kept');\
             CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT);\
             INSERT INTO t VALUES (1, 'kept');",
        );
        let remaining = compared_tables(&saved, &sqlite_request(vec!["t"], true)).await;
        assert!(remaining.is_empty(), "{remaining:#?}");

        // 无论按哪一端的写法选择，都不能得到建表、删表或增删字段的计划。
        for (table, reason) in [
            ("Users", "已不存在，请重新对比"),
            ("users", "已不存在差异，请重新对比"),
            ("t", "已不存在差异，请重新对比"),
        ] {
            let request = sqlite_request(vec![table], true);
            let error = preview_database_sync_with_saved(&saved, &request)
                .await
                .unwrap_err();
            assert_eq!(error, format!("所选表 {table} {reason}"));
        }
        for table in ["users", "t"] {
            let sql = format!("SELECT name FROM {table} WHERE id = 1");
            assert_eq!(sqlite_text(&target_path, &sql), "kept");
        }
        remove_sqlite_fixture(source_path, target_path);
    }

    /// 只有生成列表达式或主键顺序不同的表须能选中，并说明不能同步的原因。
    #[tokio::test]
    async fn sqlite_compare_lists_generated_expression_and_key_order_differences() {
        let (saved, source_path, target_path) = sqlite_databases(
            "CREATE TABLE expr (x INT, y INT GENERATED ALWAYS AS (x + 1) STORED);\
             CREATE TABLE keys (p INT NOT NULL, q INT NOT NULL, PRIMARY KEY (p, q));\
             CREATE TABLE same (Name TEXT, x INT, y TEXT AS (upper(Name) || 'A' || x) VIRTUAL,\
               PRIMARY KEY (x, Name));",
            "CREATE TABLE expr (x INT, y INT GENERATED ALWAYS AS (x * 100) STORED);\
             CREATE TABLE keys (p INT NOT NULL, q INT NOT NULL, PRIMARY KEY (q, p));\
             CREATE TABLE same (name TEXT, x INT,\
               y TEXT AS (UPPER( \"name\" )||'A'||[X]) VIRTUAL, PRIMARY KEY (X, NAME));",
        );
        let request = sqlite_request(vec!["same"], true);
        let tables = compared_tables(&saved, &request).await;
        assert_eq!(
            live_summary(&tables),
            ["expr Changed y", "keys Changed p,q"]
        );
        let y = &tables[0].columns[0];
        assert_eq!(y.changed_fields, ["generation_expression"]);
        for (side, expected) in [(&y.source, "x + 1"), (&y.target, "x * 100")] {
            let expression = &side.as_ref().unwrap().generation_expression;
            assert_eq!(expression.as_deref(), Some(expected));
        }
        for column in &tables[1].columns {
            assert_eq!(column.changed_fields, ["primary_key_ordinal"]);
        }
        for (table, reason) in [("expr", "不重建表修改已有字段"), ("keys", "主键顺序")]
        {
            let request = sqlite_request(vec![table], true);
            let preview = preview_database_sync_with_saved(&saved, &request)
                .await
                .expect("preview");
            assert!(!preview.can_execute && preview.operations.is_empty());
            assert!(preview.blockers[0].reason.contains(reason), "{preview:#?}");
        }
        let error = preview_database_sync_with_saved(&saved, &request)
            .await
            .unwrap_err();
        assert_eq!(error, "所选表 same 已不存在差异，请重新对比");
        remove_sqlite_fixture(source_path, target_path);
    }

    #[tokio::test]
    async fn sqlite_sync_applies_real_differences_to_case_variant_names() {
        let (saved, source_path, target_path) = sqlite_databases(
            "CREATE TABLE Users (ID INTEGER PRIMARY KEY, Name TEXT, Email TEXT DEFAULT 'none');",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, legacy TEXT, name TEXT);\
             INSERT INTO users VALUES (7, 'old', 'kept');",
        );
        let request = sqlite_request(vec!["users"], true);
        let compared = compared_tables(&saved, &request).await;
        assert_eq!(compared.len(), 1);
        assert_eq!(compared[0].name, "users");
        let columns = compared[0].columns.iter().map(|item| item.name.as_str());
        assert_eq!(columns.collect::<Vec<_>>(), ["legacy", "Email"]);

        // 关闭删除开关时，独有字段只能跳过。
        let without_drops =
            preview_database_sync_with_saved(&saved, &sqlite_request(vec!["users"], false))
                .await
                .expect("preview without drops");
        assert_eq!(without_drops.summary.destructive_operations, 0);
        assert_eq!(without_drops.skipped_items.len(), 1);

        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview");
        let sql = preview.operations.iter().flat_map(|item| &item.sql);
        assert_eq!(
            sql.collect::<Vec<_>>(),
            [
                "ALTER TABLE \"main\".\"users\" ADD COLUMN \"Email\" TEXT DEFAULT 'none'",
                "ALTER TABLE \"main\".\"users\" DROP COLUMN \"legacy\"",
            ]
        );
        assert_eq!(preview.operations[1].risk, DatabaseSyncRisk::Destructive);

        // 源表名与所选名称的大小写不同，它的变化仍须使已确认的计划失效。
        let source = rusqlite::Connection::open(&source_path).unwrap();
        source
            .execute_batch("ALTER TABLE Users ADD COLUMN Later TEXT")
            .unwrap();
        let input = ExecuteDatabaseSyncRequest {
            request: request.clone(),
            plan_fingerprint: preview.plan_fingerprint,
        };
        let error = execute_database_sync_with_saved(&saved, input, None)
            .await
            .unwrap_err();
        assert_eq!(error, "数据库结构已变化，请重新对比并预览同步计划");
        source
            .execute_batch("ALTER TABLE Users DROP COLUMN Later")
            .unwrap();
        // Windows 不能删除仍被打开的文件，清理前须先关闭。
        drop(source);

        let remaining = live_sync(&saved, &request).await;
        assert!(remaining.is_empty(), "{remaining:#?}");
        assert_eq!(
            sqlite_column_names(&target_path, "users"),
            ["id", "name", "Email"]
        );
        assert_eq!(
            sqlite_text(
                &target_path,
                "SELECT id || name || Email FROM users WHERE id = 7"
            ),
            "7keptnone"
        );
        remove_sqlite_fixture(source_path, target_path);
    }

    #[tokio::test]
    async fn sqlite_case_variant_columns_still_report_definition_differences() {
        let (saved, source_path, target_path) = sqlite_databases(
            "CREATE TABLE Items (A TEXT, B TEXT DEFAULT 'x', C TEXT NOT NULL, PRIMARY KEY (A));\
             CREATE TABLE Pairs (A TEXT, B TEXT, PRIMARY KEY (A, B));",
            "CREATE TABLE items (a INTEGER, b TEXT DEFAULT 'y', c TEXT, PRIMARY KEY (c));\
             CREATE TABLE pairs (a TEXT, b TEXT, PRIMARY KEY (b, a));",
        );
        let request = sqlite_request(vec!["items", "pairs"], true);
        let compared = compared_tables(&saved, &request).await;
        assert_eq!(live_summary(&compared)[1..], ["pairs Changed a,b"]);
        let changes = compared[0]
            .columns
            .iter()
            .map(|column| (column.name.as_str(), column.changed_fields.join(",")))
            .collect::<Vec<_>>();
        assert_eq!(
            changes,
            [
                ("a", "column_type,primary_key".to_string()),
                ("b", "default_value".to_string()),
                ("c", "nullable,primary_key".to_string()),
            ]
        );

        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview");
        assert!(preview.operations.is_empty(), "{:#?}", preview.operations);
        let blockers = preview.blockers.iter().map(|item| item.summary.as_str());
        assert_eq!(
            blockers.collect::<Vec<_>>(),
            ["无法修改表 items 的主键顺序", "无法修改表 pairs 的主键顺序"]
        );
        remove_sqlite_fixture(source_path, target_path);
    }

    #[tokio::test]
    async fn sqlite_names_differing_in_non_ascii_case_stay_distinct() {
        let (saved, source_path, target_path) = sqlite_databases(
            "CREATE TABLE \"É\" (id INTEGER PRIMARY KEY);\
             CREATE TABLE t (id INTEGER PRIMARY KEY, \"Ü\" TEXT);",
            "CREATE TABLE \"é\" (id INTEGER PRIMARY KEY);\
             CREATE TABLE T (id INTEGER PRIMARY KEY, \"ü\" TEXT);",
        );
        let request = sqlite_request(vec!["É", "é", "T"], true);
        let compared = compared_tables(&saved, &request).await;
        let names = compared.iter().map(|table| table.name.as_str());
        assert_eq!(names.collect::<Vec<_>>(), ["T", "É", "é"]);

        let remaining = live_sync(&saved, &request).await;
        assert!(remaining.is_empty(), "{remaining:#?}");
        assert_eq!(sqlite_column_names(&target_path, "T"), ["id", "Ü"]);
        assert_eq!(
            sqlite_text(
                &target_path,
                "SELECT group_concat(name) FROM \
                 (SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name)"
            ),
            "T,É"
        );
        remove_sqlite_fixture(source_path, target_path);
    }

    /// MySQL 的字段名不区分大小写。自增主键尤其危险：旧字段和“新”字段在同一条 `ALTER TABLE`
    /// 中先删后加，语句会成功，但原有编号全部丢失。
    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
    async fn mysql_live_sync_matches_columns_ignoring_case() {
        use mysql_async::prelude::Queryable;

        let suffix = Uuid::new_v4().simple().to_string();
        let source = &format!("case_src_{suffix}");
        let target = &format!("case_dst_{suffix}");
        let (saved, request) = live_fixture(
            DatabaseType::MySql,
            source,
            target,
            vec!["changed", "keyed"],
        );
        let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").unwrap();
        let mut conn = mysql_async::Conn::from_url(url).await.unwrap();
        conn.query_drop("SET NAMES utf8mb4").await.unwrap();
        for sql in [
            format!("CREATE DATABASE {source} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"),
            format!("CREATE DATABASE {target} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"),
            format!("CREATE TABLE {source}.same (Id int PRIMARY KEY, `É` int, `Имя` int)"),
            format!("CREATE TABLE {target}.same (id int PRIMARY KEY, `é` int, `имя` int)"),
            format!(
                "CREATE TABLE {source}.changed \
                 (Id int PRIMARY KEY, Name varchar(100) NOT NULL, Added int, Later int)"
            ),
            format!(
                "CREATE TABLE {target}.changed \
                 (id int PRIMARY KEY, name varchar(50), later int, legacy int)"
            ),
            format!("INSERT INTO {target}.changed VALUES (1, 'kept', 3, 4)"),
            format!("CREATE TABLE {source}.keyed (Id int AUTO_INCREMENT PRIMARY KEY, Note int)"),
            format!("CREATE TABLE {target}.keyed (id int AUTO_INCREMENT PRIMARY KEY)"),
            format!("INSERT INTO {target}.keyed VALUES (5), (9)"),
        ] {
            conn.query_drop(sql).await.unwrap();
        }

        let compared = compared_tables(&saved, &request).await;
        let names = compared.iter().map(|table| table.name.as_str());
        assert_eq!(names.collect::<Vec<_>>(), ["changed", "keyed"]);

        let remaining = live_sync(&saved, &request).await;
        assert!(remaining.is_empty(), "{remaining:#?}");
        let rows = conn
            .query_iter(format!("SELECT * FROM {target}.changed"))
            .await
            .unwrap();
        let columns = rows.columns().unwrap();
        let names = columns.iter().map(|column| column.name_str().into_owned());
        assert_eq!(names.collect::<Vec<_>>(), ["id", "name", "Added", "later"]);
        let rows: Vec<(i32, String, Option<i32>, i32)> = rows.collect_and_drop().await.unwrap();
        assert_eq!(rows, [(1, "kept".to_string(), None, 3)]);
        let ids: Vec<i32> = conn
            .query(format!("SELECT id FROM {target}.keyed ORDER BY id"))
            .await
            .unwrap();
        assert_eq!(ids, [5, 9]);
        for database in [source, target] {
            let sql = format!("DROP DATABASE {database}");
            conn.query_drop(sql).await.unwrap();
        }
        conn.disconnect().await.unwrap();
    }

    /// 生成列表达式中的字段引用只有大小写不同时不需要同步，字符串内容不同时必须同步。
    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
    async fn mysql_live_sync_ignores_column_case_in_generation_expressions() {
        use mysql_async::prelude::Queryable;

        let suffix = Uuid::new_v4().simple().to_string();
        let source = &format!("case_src_{suffix}");
        let target = &format!("case_dst_{suffix}");
        let (saved, request) =
            live_fixture(DatabaseType::MySql, source, target, vec!["changed", "same"]);
        let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").unwrap();
        let mut conn = mysql_async::Conn::from_url(url).await.unwrap();
        conn.query_drop("SET NAMES utf8mb4").await.unwrap();
        for sql in [
            format!("CREATE DATABASE {source} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"),
            format!("CREATE DATABASE {target} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"),
            format!(
                "CREATE TABLE {source}.same (Id int PRIMARY KEY, Name varchar(20), `Upper` varchar(20), \
                 s varchar(40) AS (upper(`Name`)) STORED, v varchar(40) AS (upper(`Name`)) VIRTUAL, \
                 f varchar(40) AS (upper(`Upper`)) VIRTUAL, \
                 q varchar(80) AS (concat(NAME, 'it''s \\\\ `Name`')) VIRTUAL, Added int)"
            ),
            format!(
                "CREATE TABLE {target}.same (id int PRIMARY KEY, name varchar(20), `upper` varchar(20), \
                 s varchar(40) AS (upper(`name`)) STORED, v varchar(40) AS (upper(`name`)) VIRTUAL, \
                 f varchar(40) AS (upper(`upper`)) VIRTUAL, \
                 q varchar(80) AS (concat(name, 'it''s \\\\ `Name`')) VIRTUAL)"
            ),
            // MySQL 执行之后的 `ALTER` 时会把 `_latin1'A'` 改写为 `_utf8mb4'A'`，`charset` 须最后修改。
            format!(
                "CREATE TABLE {source}.changed (Id int PRIMARY KEY, Name varchar(20), Doc varchar(80), \
                 same varchar(40) AS (upper(`Name`)) STORED, \
                 text varchar(40) AS (concat(`Name`, 'A')) STORED, \
                 quoted varchar(40) AS (concat(`Name`, '`Name`')) VIRTUAL, \
                 path varchar(40) AS (json_unquote(json_extract(`Doc`, '$.Name'))) VIRTUAL, \
                 func varchar(40) AS (upper(`Name`)) VIRTUAL, \
                 charset varchar(40) AS (concat(`Name`, _latin1'A')) VIRTUAL)"
            ),
            format!(
                "CREATE TABLE {target}.changed (id int PRIMARY KEY, name varchar(20), doc varchar(80), \
                 same varchar(40) AS (upper(`name`)) STORED, \
                 text varchar(40) AS (concat(`name`, 'a')) STORED, \
                 quoted varchar(40) AS (concat(`name`, '`name`')) VIRTUAL, \
                 path varchar(40) AS (json_unquote(json_extract(`doc`, '$.name'))) VIRTUAL, \
                 func varchar(40) AS (lower(`name`)) VIRTUAL, \
                 charset varchar(40) AS (concat(`name`, _latin1'a')) VIRTUAL)"
            ),
            format!("INSERT INTO {target}.same (id, name, `upper`) VALUES (1, 'x', 'y')"),
            format!(
                "INSERT INTO {target}.changed (id, name, doc) \
                 VALUES (1, 'x', '{{\"name\": \"low\", \"Name\": \"cap\"}}')"
            ),
        ] {
            conn.query_drop(&sql)
                .await
                .unwrap_or_else(|error| panic!("{sql}: {error}"));
        }

        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview");
        let clauses = preview
            .operations
            .iter()
            .flat_map(|operation| &operation.sql)
            .map(|sql| {
                let words = sql.split_whitespace().collect::<Vec<_>>();
                words[2..6].join(" ").replace(&format!("`{target}`."), "")
            })
            .collect::<Vec<_>>();
        assert_eq!(
            clauses,
            [
                "`same` ADD COLUMN `Added`",
                "`changed` MODIFY COLUMN `text`",
                "`changed` MODIFY COLUMN `quoted`",
                "`changed` MODIFY COLUMN `path`",
                "`changed` MODIFY COLUMN `func`",
                "`changed` MODIFY COLUMN `charset`",
            ],
            "{:#?}",
            preview.operations
        );

        let remaining = live_sync(&saved, &request).await;
        assert!(remaining.is_empty(), "{remaining:#?}");
        for table in ["changed", "same"] {
            let mut request = request.clone();
            request.selected_tables = vec![table.to_string()];
            let error = preview_database_sync_with_saved(&saved, &request)
                .await
                .unwrap_err();
            assert_eq!(error, format!("所选表 {table} 已不存在差异，请重新对比"));
        }
        let rows: Vec<(i32, String, String, String, String, Option<i32>)> = conn
            .query(format!(
                "SELECT id, name, s, v, concat(f, q), Added FROM {target}.same"
            ))
            .await
            .unwrap();
        let [name, s, v, text] = ["x", "X", "X", "Yxit's \\ `Name`"].map(str::to_string);
        assert_eq!(rows, [(1, name, s, v, text, None)]);
        let rows: Vec<(String, String, String, String, String, String)> = conn
            .query(format!(
                "SELECT same, text, quoted, path, func, charset FROM {target}.changed"
            ))
            .await
            .unwrap();
        let [same, text, quoted, path, func, charset] =
            ["X", "xA", "x`Name`", "cap", "X", "xA"].map(str::to_string);
        assert_eq!(rows, [(same, text, quoted, path, func, charset)]);
        for database in [source, target] {
            let sql = format!("DROP DATABASE {database}");
            conn.query_drop(sql).await.unwrap();
        }
        conn.disconnect().await.unwrap();
    }

    /// 默认值表达式中的字段引用只有大小写不同时不算差异，字符串等内容不同时必须同步。
    /// MySQL 5.7 不支持表达式默认值。
    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向 MySQL 8.0 或 MariaDB 隔离测试数据库"]
    async fn mysql_live_sync_ignores_column_case_in_default_expressions() {
        use mysql_async::prelude::Queryable;

        let suffix = Uuid::new_v4().simple().to_string();
        let source = &format!("case_src_{suffix}");
        let target = &format!("case_dst_{suffix}");
        let (saved, request) =
            live_fixture(DatabaseType::MySql, source, target, vec!["changed", "same"]);
        let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").unwrap();
        let mut conn = mysql_async::Conn::from_url(url).await.unwrap();
        conn.query_drop("SET NAMES utf8mb4").await.unwrap();
        let same = "e varchar(40) DEFAULT (upper(`Name`)), \
                    q varchar(80) DEFAULT (concat(NAME, 'it''s \\\\ `Name`'))";
        for sql in [
            format!("CREATE DATABASE {source} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"),
            format!("CREATE DATABASE {target} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"),
            format!("CREATE TABLE {source}.only_case (Id int PRIMARY KEY, Name varchar(20), {same})"),
            format!(
                "CREATE TABLE {target}.only_case (id int PRIMARY KEY, name varchar(20), {})",
                same.replace("(`Name`)", "(`name`)").replace("NAME", "name")
            ),
            format!(
                "CREATE TABLE {source}.same (Id int PRIMARY KEY, Name varchar(20), {same}, Added int)"
            ),
            format!(
                "CREATE TABLE {target}.same (id int PRIMARY KEY, name varchar(20), {})",
                same.replace("(`Name`)", "(`name`)").replace("NAME", "name")
            ),
            // `literal` 的默认值是文本，恰好与字段同名。
            format!(
                "CREATE TABLE {source}.changed (Id int PRIMARY KEY, Name varchar(20), \
                 same varchar(40) DEFAULT (upper(`Name`)), \
                 literal varchar(40) DEFAULT 'Name', \
                 text varchar(40) DEFAULT (concat(`Name`, 'A')), \
                 quoted varchar(40) DEFAULT (concat(`Name`, '`Name`')), \
                 func varchar(40) DEFAULT (upper(`Name`)), \
                 charset varchar(40) DEFAULT (concat(`Name`, _latin1'A')))"
            ),
            format!(
                "CREATE TABLE {target}.changed (id int PRIMARY KEY, name varchar(20), \
                 same varchar(40) DEFAULT (upper(`name`)), \
                 literal varchar(40) DEFAULT 'name', \
                 text varchar(40) DEFAULT (concat(`name`, 'a')), \
                 quoted varchar(40) DEFAULT (concat(`name`, '`name`')), \
                 func varchar(40) DEFAULT (lower(`name`)), \
                 charset varchar(40) DEFAULT (concat(`name`, _latin1'a')))"
            ),
            format!("INSERT INTO {target}.same (id, name) VALUES (1, 'x')"),
            format!("INSERT INTO {target}.changed (id, name) VALUES (1, 'x')"),
        ] {
            conn.query_drop(&sql)
                .await
                .unwrap_or_else(|error| panic!("{sql}: {error}"));
        }

        let changed = ["literal", "text", "quoted", "func", "charset"];
        let compared = compared_tables(&saved, &request).await;
        assert_eq!(
            live_summary(&compared),
            [
                format!("changed Changed {}", changed.join(",")),
                "same Changed Added".to_string()
            ],
            "{compared:#?}"
        );
        for column in &compared[0].columns {
            assert_eq!(column.changed_fields, ["default_value"], "{}", column.name);
        }

        let preview = preview_database_sync_with_saved(&saved, &request)
            .await
            .expect("preview");
        let clauses = preview
            .operations
            .iter()
            .flat_map(|operation| &operation.sql)
            .map(|sql| {
                let words = sql.split_whitespace().collect::<Vec<_>>();
                words[2..6].join(" ").replace(&format!("`{target}`."), "")
            })
            .collect::<Vec<_>>();
        let mut expected = vec!["`same` ADD COLUMN `Added`".to_string()];
        expected.extend(changed.map(|name| format!("`changed` MODIFY COLUMN `{name}`")));
        assert_eq!(clauses, expected, "{:#?}", preview.operations);

        let remaining = live_sync(&saved, &request).await;
        assert!(remaining.is_empty(), "{remaining:#?}");
        assert!(compared_tables(&saved, &request).await.is_empty());
        for table in ["changed", "same", "only_case"] {
            let mut request = request.clone();
            request.selected_tables = vec![table.to_string()];
            let error = preview_database_sync_with_saved(&saved, &request)
                .await
                .unwrap_err();
            assert_eq!(error, format!("所选表 {table} 已不存在差异，请重新对比"));
        }

        // 已有数据不变，新插入的行使用同步后的默认值。
        for table in ["same", "changed"] {
            conn.query_drop(format!(
                "INSERT INTO {target}.{table} (id, name) VALUES (2, 'y')"
            ))
            .await
            .unwrap();
        }
        let rows: Vec<(i32, String, String, String, Option<i32>)> = conn
            .query(format!(
                "SELECT id, name, e, q, Added FROM {target}.same ORDER BY id"
            ))
            .await
            .unwrap();
        let text = |value: &str| value.to_string();
        assert_eq!(
            rows,
            [
                (1, text("x"), text("X"), text("xit's \\ `Name`"), None),
                (2, text("y"), text("Y"), text("yit's \\ `Name`"), None),
            ]
        );
        let rows: Vec<String> = conn
            .query(format!(
                "SELECT concat_ws('|', id, name, same, literal, text, quoted, func, charset) \
                 FROM {target}.changed ORDER BY id"
            ))
            .await
            .unwrap();
        assert_eq!(
            rows,
            ["1|x|X|name|xa|x`name`|x|xa", "2|y|Y|Name|yA|y`Name`|Y|yA"]
        );
        for database in [source, target] {
            let sql = format!("DROP DATABASE {database}");
            conn.query_drop(sql).await.unwrap();
        }
        conn.disconnect().await.unwrap();
    }

    /// 名称冲突的表只能得到阻断项，按该计划执行必须被拒绝。
    async fn assert_live_name_conflict(
        saved: &[ConnectionConfig],
        request: &DatabaseSyncRequest,
        tables: &[&str],
        reason: &str,
    ) {
        for table in tables {
            let mut request = request.clone();
            request.selected_tables = vec![table.to_string()];
            let preview = preview_database_sync_with_saved(saved, &request)
                .await
                .expect("preview");
            assert!(preview.operations.is_empty(), "{:#?}", preview.operations);
            assert_eq!(preview.blockers.len(), 1);
            assert!(preview.blockers[0].reason.contains(reason), "{preview:#?}");
            let input = ExecuteDatabaseSyncRequest {
                request,
                plan_fingerprint: preview.plan_fingerprint,
            };
            let error = execute_database_sync_with_saved(saved, input, None)
                .await
                .unwrap_err();
            assert_eq!(error, "同步计划包含阻塞项，不能执行");
        }
    }

    /// 每张有差异的表的名称、状态和差异字段。
    fn live_summary(tables: &[crate::db_ws::models::types::TableDiff]) -> Vec<String> {
        tables
            .iter()
            .map(|table| {
                let columns = table.columns.iter().map(|column| column.name.as_str());
                let columns = columns.collect::<Vec<_>>().join(",");
                format!("{} {:?} {columns}", table.name, table.status)
            })
            .collect()
    }

    /// 选择目标端的 `users` 并开启删除时，计划中的操作类型。
    async fn live_operation_kinds(
        saved: &[ConnectionConfig],
        request: &DatabaseSyncRequest,
    ) -> Vec<DatabaseSyncOperationKind> {
        let mut request = request.clone();
        request.selected_tables = vec!["users".to_string()];
        let preview = preview_database_sync_with_saved(saved, &request)
            .await
            .expect("preview");
        assert!(preview.can_execute, "{:#?}", preview.blockers);
        request.include_drops = false;
        let without_drops = preview_database_sync_with_saved(saved, &request)
            .await
            .expect("preview without drops");
        assert_eq!(without_drops.summary.destructive_operations, 0);
        assert_eq!(without_drops.skipped_items.len(), 1);
        preview.operations.iter().map(|item| item.kind).collect()
    }

    /// 源端和目标端可以是设置不同的服务器，表名是否相同只取决于目标端的 `lower_case_table_names`。
    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 与 DB_CONNECT_TEST_MYSQL_TARGET_URL 指向隔离测试数据库"]
    async fn mysql_live_sync_matches_table_names_by_target_setting() {
        use mysql_async::prelude::Queryable;

        const VARIABLES: [&str; 2] = [
            "DB_CONNECT_TEST_MYSQL_URL",
            "DB_CONNECT_TEST_MYSQL_TARGET_URL",
        ];
        let suffix = Uuid::new_v4().simple();
        let databases = [format!("case_src_{suffix}"), format!("case_dst_{suffix}")];
        let saved = [("source", VARIABLES[0]), ("target", VARIABLES[1])]
            .map(|(id, variable)| live_config(id, DatabaseType::MySql, variable));
        let mut request = request(vec!["users"], true);
        request.source.database.clone_from(&databases[0]);
        request.target.database.clone_from(&databases[1]);
        let mut connections = Vec::new();
        let mut settings = Vec::new();
        for (variable, database) in VARIABLES.into_iter().zip(&databases) {
            let url = std::env::var(variable).expect(variable);
            let mut conn = mysql_async::Conn::from_url(url).await.unwrap();
            conn.query_drop("SET NAMES utf8mb4").await.unwrap();
            conn.query_drop(format!("CREATE DATABASE {database}"))
                .await
                .unwrap();
            conn.query_drop(format!("USE {database}")).await.unwrap();
            let setting: Option<u8> = conn
                .query_first("SELECT @@lower_case_table_names")
                .await
                .unwrap();
            settings.push(setting.unwrap());
            connections.push(conn);
        }
        // 不使用 `int`：各版本对显示宽度的写法不同，会被视为字段差异。
        for (index, sql) in [
            (0, "CREATE TABLE Same (id decimal(9,0) PRIMARY KEY)"),
            (1, "CREATE TABLE same (id decimal(9,0) PRIMARY KEY)"),
            (0, "CREATE TABLE `Été` (id decimal(9,0) PRIMARY KEY)"),
            (1, "CREATE TABLE `été` (id decimal(9,0) PRIMARY KEY)"),
            (
                0,
                "CREATE TABLE Users \
                 (Id decimal(9,0) PRIMARY KEY, Name varchar(100), Added decimal(9,0))",
            ),
            (
                1,
                "CREATE TABLE users \
                 (id decimal(9,0) PRIMARY KEY, name varchar(50), legacy decimal(9,0))",
            ),
            (1, "INSERT INTO users VALUES (5, 'kept', 1)"),
            (0, "CREATE TABLE Fresh (id decimal(9,0) PRIMARY KEY)"),
            (1, "CREATE TABLE extra (id decimal(9,0) PRIMARY KEY)"),
        ] {
            connections[index].query_drop(sql).await.unwrap();
        }

        let compared = live_summary(&compared_tables(&saved, &request).await);
        let fresh = if settings[0] == 1 { "fresh" } else { "Fresh" };
        let matches = settings[0] == 1 || settings[1] != 0;
        if matches {
            let mut expected = [
                format!("{fresh} SourceOnly "),
                "extra TargetOnly ".to_string(),
                "users Changed name,Added,legacy".to_string(),
            ];
            expected.sort();
            assert_eq!(compared, expected);
            let kinds = live_operation_kinds(&saved, &request).await;
            assert!(kinds.contains(&DatabaseSyncOperationKind::DropColumn));
            assert!(!kinds.contains(&DatabaseSyncOperationKind::DropTable));
            assert!(!kinds.contains(&DatabaseSyncOperationKind::CreateTable));

            request.selected_tables = ["extra", fresh, "users"].map(str::to_string).to_vec();
            let remaining = live_sync(&saved, &request).await;
            assert!(remaining.is_empty(), "{remaining:#?}");
            let rows: Vec<(i32, String, Option<i32>)> = connections[1]
                .query("SELECT CAST(id AS SIGNED), name, CAST(Added AS SIGNED) FROM users")
                .await
                .unwrap();
            assert_eq!(rows, [(5, "kept".to_string(), None)]);
            let tables: Vec<String> = connections[1].query("SHOW TABLES").await.unwrap();
            let mut tables = tables.iter().map(|name| name.to_lowercase());
            assert_eq!(tables.len(), 4);
            assert!(!tables.any(|name| name == "extra"));
        } else {
            // 目标端区分大小写，`Users` 与 `users` 确实是两张表。
            assert_eq!(
                compared,
                [
                    "Fresh SourceOnly ",
                    "Same SourceOnly ",
                    "Users SourceOnly ",
                    "extra TargetOnly ",
                    "same TargetOnly ",
                    "users TargetOnly ",
                    "Été SourceOnly ",
                    "été TargetOnly ",
                ]
            );
            let kinds = live_operation_kinds(&saved, &request).await;
            assert_eq!(kinds, [DatabaseSyncOperationKind::DropTable]);
        }

        // 只有区分大小写的源端才能同时存在 `Pair` 与 `pair`。
        if settings[0] == 0 {
            for (index, sql) in [
                (0, "CREATE TABLE Pair (id decimal(9,0) PRIMARY KEY, a decimal(9,0))"),
                (0, "CREATE TABLE pair (id decimal(9,0), b decimal(9,0) PRIMARY KEY)"),
                (1, "CREATE TABLE pair (id decimal(9,0), b decimal(9,0) PRIMARY KEY, c decimal(9,0))"),
                (1, "INSERT INTO pair VALUES (1, 2, 3)"),
            ] {
                connections[index].query_drop(sql).await.unwrap();
            }
            let compared = live_summary(&compared_tables(&saved, &request).await);
            for expected in ["Pair SourceOnly ", "pair Changed c"] {
                assert!(compared.contains(&expected.to_string()), "{compared:?}");
            }
            if matches {
                assert_live_name_conflict(
                    &saved,
                    &request,
                    &["Pair", "pair"],
                    "表名 Pair、pair 视为同一个名称",
                )
                .await;
            } else {
                request.selected_tables = ["Pair", "pair"].map(str::to_string).to_vec();
                let remaining = live_summary(&live_sync(&saved, &request).await);
                assert!(!remaining
                    .iter()
                    .any(|table| table.to_lowercase().starts_with("pair")));
            }
            let kept: Vec<(i32, i32)> = connections[1]
                .query("SELECT CAST(id AS SIGNED), CAST(b AS SIGNED) FROM pair")
                .await
                .unwrap();
            assert_eq!(kept, [(1, 2)]);
        }

        for (mut conn, database) in connections.into_iter().zip(&databases) {
            conn.query_drop(format!("DROP DATABASE {database}"))
                .await
                .unwrap();
            conn.disconnect().await.unwrap();
        }
    }

    /// 对象名按目标数据库的目录排序规则比较，与服务器和源端数据库的排序规则无关。
    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
    async fn sqlserver_live_sync_matches_names_by_target_catalog_collation() {
        const CI: &str = "COLLATE Latin1_General_100_CI_AS";
        const CS: &str = "COLLATE Latin1_General_100_CS_AS";
        const CI_AI: &str = "COLLATE Latin1_General_100_CI_AI";
        // 包含数据库的对象名始终不区分大小写，与数据库的排序规则无关。
        const CONTAINED_CS: &str = "CONTAINMENT = PARTIAL COLLATE Latin1_General_100_CS_AS";

        let server = live_config(
            "source",
            DatabaseType::SqlServer,
            "DB_CONNECT_TEST_SQLSERVER_URL",
        );
        let server = TemporaryDatabaseConnection::open(server).await.unwrap();
        live_execute(
            server.adapter().as_ref(),
            &["EXEC sp_configure 'contained database authentication', 1; RECONFIGURE"],
        )
        .await;
        for (source_options, target_options) in [
            (CI, CI),
            (CS, CI),
            (CI, CS),
            (CS, CS),
            (CS, CONTAINED_CS),
            (CI, CI_AI),
        ] {
            let case = format!("{source_options} -> {target_options}");
            let matches = target_options != CS;
            let suffix = Uuid::new_v4().simple();
            let mut saved = ["source", "target"].map(|id| {
                live_config(id, DatabaseType::SqlServer, "DB_CONNECT_TEST_SQLSERVER_URL")
            });
            let mut connections = Vec::new();
            for (config, options) in saved.iter_mut().zip([source_options, target_options]) {
                let database = format!("case_{}_{suffix}", config.id.as_deref().unwrap());
                let sql = format!("CREATE DATABASE {database} {options}");
                live_execute(server.adapter().as_ref(), &[&sql]).await;
                config.database = Some(database);
                let connection = TemporaryDatabaseConnection::open(config.clone()).await;
                connections.push(connection.unwrap());
            }
            let mut request = request(vec!["users"], true);
            request.source.database = "dbo".to_string();
            request.target.database = "dbo".to_string();
            live_execute(
                connections[0].adapter().as_ref(),
                &[
                    "CREATE TABLE [Café] (id int)",
                    "CREATE TABLE cols (Id int, Name int)",
                    "CREATE TABLE Fresh (id int)",
                    "CREATE TABLE Same (id int)",
                    "CREATE TABLE Users (Id int NOT NULL, Name nvarchar(100), Added int, \
                     CONSTRAINT pk_users PRIMARY KEY (Id))",
                ],
            )
            .await;
            live_execute(
                connections[1].adapter().as_ref(),
                &[
                    "CREATE TABLE [cafe] (id int)",
                    "CREATE TABLE cols (id int, name int)",
                    "INSERT cols VALUES (1, 2)",
                    "CREATE TABLE extra (id int)",
                    "CREATE TABLE same (id int)",
                    "CREATE TABLE users (id int NOT NULL, name nvarchar(50), legacy int, \
                     CONSTRAINT pk_users PRIMARY KEY (id))",
                    "INSERT users VALUES (5, N'kept', 1)",
                ],
            )
            .await;

            let compared = live_summary(&compared_tables(&saved, &request).await);
            let accents: &[&str] = if target_options == CI_AI {
                &[]
            } else {
                &["Café SourceOnly ", "cafe TargetOnly "]
            };
            let others: &[&str] = if matches {
                &[
                    "Fresh SourceOnly ",
                    "extra TargetOnly ",
                    "users Changed name,Added,legacy",
                ]
            } else {
                &[
                    "Fresh SourceOnly ",
                    "Same SourceOnly ",
                    "Users SourceOnly ",
                    "cols Changed Id,id,Name,name",
                    "extra TargetOnly ",
                    "same TargetOnly ",
                    "users TargetOnly ",
                ]
            };
            let mut expected = [accents, others].concat();
            expected.sort_unstable();
            assert_eq!(compared, expected, "{case}");

            let kinds = live_operation_kinds(&saved, &request).await;
            if matches {
                assert!(kinds.contains(&DatabaseSyncOperationKind::DropColumn));
                assert!(!kinds.contains(&DatabaseSyncOperationKind::DropTable));
                assert!(!kinds.contains(&DatabaseSyncOperationKind::CreateTable));
                request.selected_tables = ["Fresh", "extra", "users"].map(str::to_string).to_vec();
                let remaining = live_summary(&live_sync(&saved, &request).await);
                assert_eq!(remaining, accents, "{case}");
                live_execute(
                    connections[1].adapter().as_ref(),
                    &[
                        "IF NOT EXISTS (SELECT 1 FROM users WHERE id = 5 AND name = N'kept' \
                         AND Added IS NULL) THROW 50000, 'users 数据丢失', 1",
                        "IF NOT EXISTS (SELECT 1 FROM cols WHERE id = 1 AND name = 2) \
                         THROW 50000, 'cols 数据丢失', 1",
                        "IF OBJECT_ID('extra') IS NOT NULL THROW 50000, 'extra 未删除', 1",
                    ],
                )
                .await;
            } else {
                assert_eq!(kinds, [DatabaseSyncOperationKind::DropTable], "{case}");
            }

            if source_options == CS && matches {
                live_execute(
                    connections[0].adapter().as_ref(),
                    &[
                        "CREATE TABLE Pair (id int)",
                        "CREATE TABLE pair (id int, b int)",
                        "CREATE TABLE twins (Name int, name int)",
                    ],
                )
                .await;
                live_execute(
                    connections[1].adapter().as_ref(),
                    &[
                        "CREATE TABLE pair (id int)",
                        "INSERT pair VALUES (1)",
                        "CREATE TABLE twins (name int)",
                        "INSERT twins VALUES (1)",
                    ],
                )
                .await;
                assert_live_name_conflict(
                    &saved,
                    &request,
                    &["Pair", "pair"],
                    "表名 Pair、pair 视为同一个名称",
                )
                .await;
                assert_live_name_conflict(
                    &saved,
                    &request,
                    &["twins"],
                    "字段名 Name、name 视为同一个名称",
                )
                .await;
                live_execute(
                    connections[1].adapter().as_ref(),
                    &["IF (SELECT COUNT(*) FROM pair, twins) <> 1 THROW 50000, '数据丢失', 1"],
                )
                .await;
            }

            for connection in connections {
                connection.close().await.unwrap();
            }
            for config in &saved {
                let database = config.database.as_deref().unwrap();
                let sql = format!(
                    "ALTER DATABASE {database} SET SINGLE_USER WITH ROLLBACK IMMEDIATE; \
                     DROP DATABASE {database}"
                );
                live_execute(server.adapter().as_ref(), &[&sql]).await;
            }
        }
        server.close().await.unwrap();
    }

    #[test]
    fn resolve_sync_configs_rejects_read_only_target() {
        let saved = vec![
            config("source", DatabaseType::Postgres, false),
            config("target", DatabaseType::Postgres, true),
        ];

        let error = resolve_sync_configs(&saved, &request(vec!["users"], false)).unwrap_err();

        assert_eq!(error, "目标端保存连接配置为只读，不能执行数据库同步");
    }

    #[test]
    fn endpoint_error_mentions_side_connection_and_database() {
        let error = selected_database_error("目标端", "测试库", "app_copy", "无权限");

        assert_eq!(
            error,
            "目标端连接「测试库」读取数据库/schema「app_copy」失败: 无权限"
        );
    }

    #[test]
    fn preview_command_is_registered_with_request_payload_contract() {
        #[derive(serde::Deserialize, specta::Type)]
        struct PreviewCommandArguments {
            request: DatabaseSyncRequest,
        }

        let lib_source = include_str!("../../lib.rs");
        assert!(lib_source.contains("database_sync::preview_database_sync"));

        let payload = serde_json::json!({
            "request": {
                "source": {
                    "saved_connection_id": "source",
                    "database": "app"
                },
                "target": {
                    "saved_connection_id": "target",
                    "database": "app_copy"
                },
                "selected_tables": ["users", "orders"],
                "include_drops": true
            }
        });
        let arguments: PreviewCommandArguments = serde_json::from_value(payload).unwrap();

        assert_eq!(arguments.request.selected_tables, vec!["users", "orders"]);
        assert!(arguments.request.include_drops);
    }

    #[test]
    fn preview_command_boundary_redacts_saved_connection_secrets() {
        let mut saved = config("source", DatabaseType::MySql, false);
        saved.password = Some("sync-secret".to_string());

        let error =
            redact_preview_result::<()>(Err("读取快照失败: sync-secret".to_string()), &[saved])
                .unwrap_err();

        assert_eq!(error, "读取快照失败: ••••••••");
        assert!(!error.contains("sync-secret"));
    }

    #[test]
    fn sync_request_preflight_rejects_empty_and_blank_selection() {
        assert_eq!(
            normalize_sync_request(&request(Vec::new(), false)).unwrap_err(),
            "请至少选择一张差异表"
        );
        assert_eq!(
            normalize_sync_request(&request(vec!["   "], false)).unwrap_err(),
            "同步表名不能为空"
        );
    }

    #[test]
    fn sync_request_preflight_preserves_exact_table_names_and_drop_guard() {
        let normalized = normalize_sync_request(&request(
            vec![" users ", "orders", "users", " users "],
            true,
        ))
        .unwrap();

        assert_eq!(
            normalized.selected_tables,
            vec![" users ", "orders", "users"]
        );
        assert!(normalized.include_drops);
    }

    #[derive(Clone)]
    struct FakeTemporaryConnection {
        side: &'static str,
        cleanup_error: Option<&'static str>,
    }

    async fn run_lifecycle_case(
        source_open: Result<FakeTemporaryConnection, String>,
        target_open: Result<FakeTemporaryConnection, String>,
        operation: Result<u32, String>,
    ) -> (Result<u32, String>, Vec<&'static str>) {
        let outcomes = Arc::new(Mutex::new(HashMap::from([
            ("source".to_string(), source_open),
            ("target".to_string(), target_open),
        ])));
        let closed = Arc::new(Mutex::new(Vec::new()));
        let result = with_temporary_connections(
            config("source", DatabaseType::MySql, false),
            config("target", DatabaseType::MySql, false),
            "连接-source",
            "连接-target",
            {
                let outcomes = outcomes.clone();
                move |config| {
                    let outcome = outcomes
                        .lock()
                        .remove(config.id.as_deref().unwrap())
                        .unwrap();
                    async move { outcome }
                }
            },
            |connection| connection.side,
            move |source, target| async move {
                assert_eq!((source, target), ("源端", "目标端"));
                operation
            },
            {
                let closed = closed.clone();
                move |connection: FakeTemporaryConnection| {
                    let closed = closed.clone();
                    async move {
                        closed.lock().push(connection.side);
                        connection
                            .cleanup_error
                            .map_or(Ok(()), |error| Err(error.to_string()))
                    }
                }
            },
        )
        .await;
        let mut closed = closed.lock().clone();
        closed.sort_unstable();
        (result, closed)
    }

    fn fake_connection(
        side: &'static str,
        cleanup_error: Option<&'static str>,
    ) -> FakeTemporaryConnection {
        FakeTemporaryConnection {
            side,
            cleanup_error,
        }
    }

    fn fake_execution_result() -> crate::db_ws::models::types::DatabaseSyncExecutionResult {
        crate::db_ws::models::types::DatabaseSyncExecutionResult {
            status: DatabaseSyncExecutionStatus::PartiallySucceeded,
            completed_statements: vec![crate::db_ws::models::types::DatabaseSyncStatementSuccess {
                operation_id: "op-0001".to_string(),
                statement_index: 0,
            }],
            failed: Some(crate::db_ws::models::types::DatabaseSyncFailure {
                operation_id: "op-0002".to_string(),
                statement_index: 0,
                error: "DDL 失败".to_string(),
            }),
            pending_operation_ids: vec!["op-0002".to_string()],
            cleanup_errors: Vec::new(),
            latest_compare_result: None,
        }
    }

    async fn run_execution_lifecycle_case(
        source_open: Result<FakeTemporaryConnection, String>,
        target_open: Result<FakeTemporaryConnection, String>,
        operation: Result<crate::db_ws::models::types::DatabaseSyncExecutionResult, String>,
    ) -> (
        Result<crate::db_ws::models::types::DatabaseSyncExecutionResult, String>,
        Vec<&'static str>,
    ) {
        let outcomes = Arc::new(Mutex::new(HashMap::from([
            ("source".to_string(), source_open),
            ("target".to_string(), target_open),
        ])));
        let closed = Arc::new(Mutex::new(Vec::new()));
        let result = with_temporary_execution_connections(
            config("source", DatabaseType::MySql, false),
            config("target", DatabaseType::MySql, false),
            "连接-source",
            "连接-target",
            {
                let outcomes = outcomes.clone();
                move |config| {
                    let outcome = outcomes
                        .lock()
                        .remove(config.id.as_deref().unwrap())
                        .unwrap();
                    async move { outcome }
                }
            },
            |connection| connection.side,
            move |source, target| async move {
                assert_eq!((source, target), ("源端", "目标端"));
                operation
            },
            {
                let closed = closed.clone();
                move |connection: FakeTemporaryConnection| {
                    let closed = closed.clone();
                    async move {
                        closed.lock().push(connection.side);
                        connection
                            .cleanup_error
                            .map_or(Ok(()), |error| Err(error.to_string()))
                    }
                }
            },
        )
        .await;
        let mut closed = closed.lock().clone();
        closed.sort_unstable();
        (result, closed)
    }

    #[tokio::test]
    async fn execution_lifecycle_preserves_partial_result_and_appends_cleanup_errors() {
        let (result, closed) = run_execution_lifecycle_case(
            Ok(fake_connection("源端", Some("源关闭失败"))),
            Ok(fake_connection("目标端", Some("目标关闭失败"))),
            Ok(fake_execution_result()),
        )
        .await;

        assert_eq!(closed, vec!["源端", "目标端"]);
        let result = result.expect("部分执行结果不得因清理失败丢失");
        assert_eq!(
            result.status,
            DatabaseSyncExecutionStatus::PartiallySucceeded
        );
        assert_eq!(result.completed_statements.len(), 1);
        assert_eq!(
            result.cleanup_errors,
            vec!["源端: 源关闭失败", "目标端: 目标关闭失败"]
        );
    }

    #[tokio::test]
    async fn execution_lifecycle_closes_the_only_open_endpoint_on_peer_open_failure() {
        let (result, closed) = run_execution_lifecycle_case(
            Err("源建连失败".to_string()),
            Ok(fake_connection("目标端", None)),
            Ok(fake_execution_result()),
        )
        .await;

        assert_eq!(closed, vec!["目标端"]);
        assert_eq!(
            result.unwrap_err(),
            "源端连接「连接-source」建立临时连接失败: 源建连失败"
        );
    }

    #[tokio::test]
    async fn temporary_lifecycle_cleans_open_connections_for_all_open_outcomes() {
        let (result, closed) = run_lifecycle_case(
            Ok(fake_connection("源端", None)),
            Ok(fake_connection("目标端", None)),
            Ok(7),
        )
        .await;
        assert_eq!(result, Ok(7));
        assert_eq!(closed, vec!["源端", "目标端"]);

        let (result, closed) = run_lifecycle_case(
            Err("源建连失败".to_string()),
            Ok(fake_connection("目标端", None)),
            Ok(7),
        )
        .await;
        assert_eq!(
            result.unwrap_err(),
            "源端连接「连接-source」建立临时连接失败: 源建连失败"
        );
        assert_eq!(closed, vec!["目标端"]);

        let (result, closed) = run_lifecycle_case(
            Ok(fake_connection("源端", None)),
            Err("目标建连失败".to_string()),
            Ok(7),
        )
        .await;
        assert_eq!(
            result.unwrap_err(),
            "目标端连接「连接-target」建立临时连接失败: 目标建连失败"
        );
        assert_eq!(closed, vec!["源端"]);

        let (result, closed) = run_lifecycle_case(
            Err("源建连失败".to_string()),
            Err("目标建连失败".to_string()),
            Ok(7),
        )
        .await;
        assert_eq!(
            result.unwrap_err(),
            "源端连接「连接-source」建立临时连接失败: 源建连失败；目标端连接「连接-target」建立临时连接失败: 目标建连失败"
        );
        assert!(closed.is_empty());
    }

    #[tokio::test]
    async fn temporary_lifecycle_merges_operation_and_both_cleanup_failures() {
        let (result, closed) = run_lifecycle_case(
            Ok(fake_connection("源端", Some("源关闭失败"))),
            Ok(fake_connection("目标端", Some("目标关闭失败"))),
            Err("计划失败".to_string()),
        )
        .await;

        assert_eq!(closed, vec!["源端", "目标端"]);
        assert_eq!(
            result.unwrap_err(),
            "计划失败；清理临时连接失败: 源端: 源关闭失败；目标端: 目标关闭失败"
        );
    }

    #[tokio::test]
    async fn temporary_lifecycle_opens_both_sides_concurrently() {
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            with_temporary_connections(
                config("source", DatabaseType::MySql, false),
                config("target", DatabaseType::MySql, false),
                "连接-source",
                "连接-target",
                {
                    let barrier = barrier.clone();
                    move |config| {
                        let barrier = barrier.clone();
                        async move {
                            barrier.wait().await;
                            Ok(fake_connection(
                                if config.id.as_deref() == Some("source") {
                                    "源端"
                                } else {
                                    "目标端"
                                },
                                None,
                            ))
                        }
                    }
                },
                |connection| connection.side,
                |_, _| async { Ok(11) },
                |_| async { Ok(()) },
            ),
        )
        .await
        .expect("双端建连应并行完成");

        assert_eq!(result, Ok(11));
    }

    #[tokio::test]
    async fn preview_fails_when_the_target_name_rule_cannot_be_read() {
        let error = build_preview_with_loaders(
            &MySqlSyncDialect,
            "连接-source",
            "连接-target",
            (),
            (),
            &request(vec!["users"], true),
            |()| async { Ok(vec!["app".to_string(), "app_copy".to_string()]) },
            |(), _database| async {
                Ok(SyncSchemaSnapshot {
                    tables: Vec::new(),
                    metadata: BTreeMap::new(),
                })
            },
            |(), names| async move {
                let options = mysql_async::OptsBuilder::default()
                    .ip_or_hostname("127.0.0.1")
                    .tcp_port(1);
                let pool = mysql_async::Pool::new(options);
                let target = Arc::new(MySqlDatabaseAdapter::new(pool));
                load_target_name_keys("连接-target", target, names).await
            },
        )
        .await
        .unwrap_err();
        assert!(
            error.starts_with("目标端连接「连接-target」读取名称比较规则失败: "),
            "{error}"
        );
    }

    #[tokio::test]
    async fn preview_loads_each_endpoint_once_and_runs_endpoint_io_concurrently() {
        let request = request(vec!["legacy"], false);
        let list_barrier = Arc::new(tokio::sync::Barrier::new(2));
        let snapshot_barrier = Arc::new(tokio::sync::Barrier::new(2));
        let calls = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            build_preview_with_loaders(
                &MySqlSyncDialect,
                "连接-source",
                "连接-target",
                "源端",
                "目标端",
                &request,
                {
                    let calls = calls.clone();
                    let list_barrier = list_barrier.clone();
                    move |side| {
                        let calls = calls.clone();
                        let list_barrier = list_barrier.clone();
                        async move {
                            *calls.lock().entry(format!("list-{side}")).or_default() += 1;
                            list_barrier.wait().await;
                            Ok(vec![if side == "源端" {
                                "app".to_string()
                            } else {
                                "app_copy".to_string()
                            }])
                        }
                    }
                },
                {
                    let calls = calls.clone();
                    let snapshot_barrier = snapshot_barrier.clone();
                    move |side, _database| {
                        let calls = calls.clone();
                        let snapshot_barrier = snapshot_barrier.clone();
                        async move {
                            *calls.lock().entry(format!("snapshot-{side}")).or_default() += 1;
                            snapshot_barrier.wait().await;
                            let tables = if side == "源端" {
                                Vec::new()
                            } else {
                                vec![TableSnapshot {
                                    name: "legacy".to_string(),
                                    columns: vec![(
                                        "id".to_string(),
                                        ColumnSnapshot {
                                            ordinal_position: 1,
                                            column_type: "bigint".to_string(),
                                            nullable: false,
                                            default_value: None,
                                            primary_key: true,
                                            primary_key_ordinal: None,
                                            extra: String::new(),
                                            generation_expression: None,
                                            comment: String::new(),
                                        },
                                    )],
                                }]
                            };
                            Ok(SyncSchemaSnapshot {
                                tables,
                                metadata: BTreeMap::new(),
                            })
                        }
                    }
                },
                |side, names| async move {
                    assert_eq!(side, "目标端");
                    assert_eq!(names.tables, ["legacy".to_string()].into());
                    assert_eq!(names.columns, ["id".to_string()].into());
                    Ok(mysql::CASE_SENSITIVE_NAME_KEYS)
                },
            ),
        )
        .await
        .expect("列库和快照应分别在两端并行完成")
        .unwrap();

        assert!(result.operations.is_empty());
        assert_eq!(result.skipped_items.len(), 1);
        assert!(!result.can_execute);
        assert_eq!(
            *calls.lock(),
            HashMap::from([
                ("list-源端".to_string(), 1),
                ("list-目标端".to_string(), 1),
                ("snapshot-源端".to_string(), 1),
                ("snapshot-目标端".to_string(), 1),
            ])
        );
    }
}
