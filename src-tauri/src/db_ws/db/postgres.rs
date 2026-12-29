use crate::db_ws::db::batch_update::{build_batch_update_statements, BatchDialect};
use crate::db_ws::db::connect_error::describe_postgres_connect_error;
use crate::db_ws::db::exact_decimal::exact_decimal_to_json;
use crate::db_ws::db::metadata_batch::{group_tables, normalize_databases};
use crate::db_ws::db::postgres_error::format_pg_error;
use crate::db_ws::db::result_budget::ResultBudget;
use crate::db_ws::db::row_locator::{primary_key_entries, primary_key_rows};
use crate::db_ws::db::sql_execution::{
    run_registered, RunningQuery, ScriptOutcome, SqlExecution, SqlScript, TransactionEnd,
    TRANSACTION_CHECK_BUDGET,
};
use crate::db_ws::db::sql_script::{split_sql_statements_for_dialect, SqlImportDialect};
use crate::db_ws::db::sql_utils::{
    explain_statement, pg_id, pg_str, postgres_count_query,
    postgres_sql_editor_allowed_on_read_only_connection, single_explain_statement,
    validate_sql_input, validate_where_clause,
};
use crate::db_ws::db::table_query::TableQueryCancellation;

/// 对外暴露 PostgreSQL 字符串字面值转义，供 `postgres_ddl` 等同模块复用。
/// 避免外部直接依赖 `sql_utils::pg_str` 路径，便于未来加上 PG 专属规则（如 E 字符串）。
pub fn esc_pg_str_external(value: &str) -> String {
    pg_str(value)
}
use crate::db_ws::db::table_pagination::{
    load_table_metadata, ColumnMetadata, Engine, IntegerKind, IntegerValue, PagePlan, TableMetadata,
};
use crate::db_ws::db::table_request::TableDataRequest;
use crate::db_ws::db::tls::{self, DbTlsMode};
use crate::db_ws::models::types::{
    ColumnInfo, ConnectionConfig, DatabaseTableList, QueryResult, SessionInfo, SqlCompletionColumn,
    SqlCompletionMetadata, SqlCompletionTable, SqlExecuteResult, TableInfo, TablePageResult,
};
use bytes::BytesMut;
use deadpool_postgres::{Config as PgPoolConfig, Pool as PgPool, PoolConfig, Runtime, SslMode};
use futures_util::TryStreamExt;
use serde_json::Value as JsonValue;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::IpAddr;
use std::time::{Duration, Instant};
use tokio_postgres::error::SqlState;
use tokio_postgres::types::{Format, IsNull, ToSql, Type};
use tokio_postgres::{CancelToken, NoTls, SimpleQueryMessage};
use tokio_postgres_rustls::MakeRustlsConnect;

#[cfg(test)]
#[path = "postgres_query_tests.rs"]
mod query_tests;

#[cfg(test)]
#[path = "postgres_batch_tests.rs"]
mod batch_tests;

#[cfg(test)]
#[path = "postgres_session_tests.rs"]
mod session_tests;

#[cfg(test)]
mod metadata_batch_tests {
    #[test]
    fn metadata_batch_postgres_uses_bound_schema_array() {
        let sql = super::list_tables_batch_sql();
        assert!(sql.contains("n.nspname = ANY($1::text[])"));
        assert!(sql.contains("n.nspname AS database_name"));
        assert!(sql.contains("c.relkind IN ('r', 'p', 'v', 'm')"));
        assert!(sql.contains("pg_catalog.pg_relation_size(c.oid)"));
    }
}

#[derive(Clone)]
pub enum PostgresCancelTls {
    NoTls,
    Rustls(MakeRustlsConnect),
}

#[derive(Clone)]
pub struct PostgresCancelHandle {
    token: CancelToken,
    tls: PostgresCancelTls,
    status: tokio::sync::watch::Sender<QueryStatus>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QueryStatus {
    Running,
    CancelRequested,
    Finished,
}

impl PostgresCancelHandle {
    pub fn new(token: CancelToken, tls: PostgresCancelTls) -> Self {
        Self {
            token,
            tls,
            status: tokio::sync::watch::channel(QueryStatus::Running).0,
        }
    }

    pub async fn cancel(self) -> Result<(), String> {
        // 唤醒读取端，即使服务器尚未返回下一行也能停止。
        if !self.transition_running_to(QueryStatus::CancelRequested) {
            return Ok(());
        }
        match self.tls {
            PostgresCancelTls::NoTls => self
                .token
                .cancel_query(NoTls)
                .await
                .map_err(|e| format!("取消查询失败: {}", e)),
            PostgresCancelTls::Rustls(connector) => self
                .token
                .cancel_query(connector)
                .await
                .map_err(|e| format!("取消查询失败: {}", e)),
        }
    }

    fn transition_running_to(&self, next: QueryStatus) -> bool {
        self.status.send_if_modified(|status| {
            if *status == QueryStatus::Running {
                *status = next;
                true
            } else {
                false
            }
        })
    }
}

#[derive(Clone)]
pub struct PostgresPoolHandle {
    pub pool: PgPool,
    pub cancel_tls: PostgresCancelTls,
}

pub fn build_postgres_pool(
    host: &str,
    port: u16,
    config: &ConnectionConfig,
) -> Result<PostgresPoolHandle, String> {
    let mut pg = PgPoolConfig::new();
    pg.host = Some(host.to_string());
    pg.port = Some(port);
    pg.user = Some(config.username.clone());
    pg.password = config.password.clone();
    pg.dbname = Some(
        config
            .database
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(config.username.as_str())
            .to_string(),
    );
    pg.connect_timeout = Some(Duration::from_secs(10));
    pg.keepalives = Some(true);
    pg.keepalives_idle = Some(Duration::from_secs(30));
    pg.pool = Some(PoolConfig::new(5));

    let pool = match DbTlsMode::from_config(config)? {
        None => {
            pg.ssl_mode = Some(SslMode::Disable);
            let pool = pg
                .create_pool(Some(Runtime::Tokio1), NoTls)
                .map_err(|e| format!("构造 PostgreSQL 连接池失败: {}", e))?;
            PostgresPoolHandle {
                pool,
                cancel_tls: PostgresCancelTls::NoTls,
            }
        }
        Some(mode) => {
            pg.ssl_mode = Some(SslMode::Require);
            apply_tls_hostname_override(&mut pg, host, config);
            let connector = MakeRustlsConnect::new(tls::build_client_config(mode, config)?);
            let cancel_tls = PostgresCancelTls::Rustls(connector.clone());
            let pool = pg
                .create_pool(Some(Runtime::Tokio1), connector)
                .map_err(|e| format!("构造 PostgreSQL TLS 连接池失败: {}", e))?;
            PostgresPoolHandle { pool, cancel_tls }
        }
    };

    Ok(pool)
}

fn apply_tls_hostname_override(
    pg: &mut PgPoolConfig,
    connect_host: &str,
    config: &ConnectionConfig,
) {
    let Some(tls_host) = config
        .ssl_tls_hostname
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    if let Ok(addr) = connect_host.parse::<IpAddr>() {
        pg.host = Some(tls_host.to_string());
        pg.hostaddr = Some(addr);
    }
}

pub async fn get_client_with_retry(pool: &PgPool) -> Result<deadpool_postgres::Client, String> {
    pool.get()
        .await
        .map_err(|e| format!("获取 PostgreSQL 连接失败: {}", e))
}

pub async fn ping_pool(pool: &PgPool) -> bool {
    let probe = async {
        let client = get_client_with_retry(pool).await?;
        client
            .simple_query("SELECT 1")
            .await
            .map_err(|e| e.to_string())?;
        Ok::<(), String>(())
    };

    matches!(
        tokio::time::timeout(Duration::from_secs(3), probe).await,
        Ok(Ok(()))
    )
}

/// 验证新建的连接池可用；建连错误不带前缀，由调用方说明是哪个连接失败。
pub async fn test_pool(pool: &PgPool) -> Result<(), String> {
    let client = pool
        .get()
        .await
        .map_err(|e| describe_postgres_connect_error(&e))?;
    client
        .simple_query("SELECT 1")
        .await
        .map_err(|e| format!("查询测试失败: {}", e))?;
    Ok(())
}

pub async fn list_schemas(pool: &PgPool) -> Result<Vec<String>, String> {
    let client = get_client_with_retry(pool).await?;
    let rows = client
        .query(
            "SELECT nspname \
             FROM pg_catalog.pg_namespace \
             WHERE nspname <> 'information_schema' \
               AND nspname !~ '^pg_' \
             ORDER BY nspname",
            &[],
        )
        .await
        .map_err(|e| format!("查询 schema 列表失败: {}", e))?;
    Ok(rows.iter().map(|r| r.get::<_, String>(0)).collect())
}

pub(crate) fn list_tables_batch_sql() -> &'static str {
    "SELECT n.nspname AS database_name, c.relname AS name, \
                    CASE WHEN c.relkind IN ('v', 'm') THEN 'VIEW' ELSE 'TABLE' END AS table_type, \
                    CASE WHEN c.relkind IN ('r', 'p') THEN 'PostgreSQL' ELSE NULL END AS engine, \
                    CASE WHEN c.relkind IN ('r', 'p') THEN GREATEST(c.reltuples::bigint, 0) ELSE NULL END AS rows_est, \
                    CASE WHEN c.relkind IN ('r', 'p') THEN pg_catalog.pg_relation_size(c.oid)::bigint ELSE NULL END AS data_length, \
                    CASE WHEN c.relkind IN ('r', 'p') THEN (pg_catalog.pg_total_relation_size(c.oid) - pg_catalog.pg_relation_size(c.oid))::bigint ELSE NULL END AS index_length, \
                    COALESCE(pg_catalog.obj_description(c.oid, 'pg_class'), '') AS comment \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = ANY($1::text[]) \
               AND c.relkind IN ('r', 'p', 'v', 'm') \
             ORDER BY n.nspname, c.relname"
}

pub async fn list_tables_batch(
    pool: &PgPool,
    databases: &[String],
) -> Result<Vec<DatabaseTableList>, String> {
    let databases = normalize_databases(databases)?;
    if databases.is_empty() {
        return Ok(Vec::new());
    }
    let client = get_client_with_retry(pool).await?;
    let rows = client
        .query(list_tables_batch_sql(), &[&databases])
        .await
        .map_err(|e| format!("查询表列表失败: {}", e))?;
    group_tables(
        &databases,
        rows.iter().map(|row| {
            (
                row.get::<_, String>("database_name"),
                TableInfo {
                    name: row.get::<_, String>("name"),
                    table_type: row.get::<_, String>("table_type"),
                    engine: row.get::<_, Option<String>>("engine"),
                    rows: i64_to_u64(row.get::<_, Option<i64>>("rows_est")),
                    data_length: i64_to_u64(row.get::<_, Option<i64>>("data_length")),
                    index_length: i64_to_u64(row.get::<_, Option<i64>>("index_length")),
                    comment: row.get::<_, String>("comment"),
                },
            )
        }),
    )
}

pub async fn get_table_structure(
    pool: &PgPool,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>, String> {
    let client = get_client_with_retry(pool).await?;
    let rows = client
        .query(
            // 以 pg_attribute 为准：information_schema 不含物化视图，数组等类型的写法也不能用于 DDL。
            "SELECT a.attname AS column_name, \
                    pg_catalog.format_type(a.atttypid, a.atttypmod) AS column_type, \
                    COALESCE(c.is_nullable = 'YES', NOT a.attnotnull) AS nullable, \
                    CASE WHEN EXISTS ( \
                      SELECT 1 FROM pg_catalog.pg_constraint pk \
                      WHERE pk.conrelid = cls.oid AND pk.contype = 'p' AND a.attnum = ANY(pk.conkey) \
                    ) THEN 'PRI' ELSE '' END AS key, \
                    c.column_default, \
                    trim(concat_ws(' ', \
                      CASE WHEN c.is_identity = 'YES' THEN 'identity' END, \
                      CASE WHEN c.is_generated <> 'NEVER' THEN lower(c.is_generated) || ' generated' END \
                    )) AS extra, \
                    COALESCE(pg_catalog.col_description(cls.oid, a.attnum), '') AS comment \
             FROM pg_catalog.pg_class cls \
             JOIN pg_catalog.pg_namespace n ON n.oid = cls.relnamespace \
             JOIN pg_catalog.pg_attribute a ON a.attrelid = cls.oid AND a.attnum > 0 AND NOT a.attisdropped \
             LEFT JOIN information_schema.columns c ON c.table_schema = n.nspname \
                  AND c.table_name = cls.relname AND c.column_name = a.attname \
             WHERE n.nspname = $1 AND cls.relname = $2 \
             ORDER BY a.attnum",
            &[&schema, &table],
        )
        .await
        .map_err(|e| format!("查询表结构失败: {}", e))?;

    Ok(rows
        .iter()
        .map(|row| ColumnInfo {
            name: row.get::<_, String>("column_name"),
            column_type: row.get::<_, String>("column_type"),
            nullable: row.get::<_, bool>("nullable"),
            key: row.get::<_, String>("key"),
            default_value: row.get::<_, Option<String>>("column_default"),
            extra: row.get::<_, String>("extra"),
            comment: row.get::<_, String>("comment"),
        })
        .collect())
}

pub(crate) async fn finish_table_query<T>(
    client: deadpool_postgres::Client,
    result: Result<T, String>,
    handle: &PostgresPoolHandle,
) -> Result<T, String> {
    if result.is_err() {
        let cancel = PostgresCancelHandle::new(client.cancel_token(), handle.cancel_tls.clone());
        // 在取消完成前继续持有原连接，保证取消请求不会命中下一条查询。
        let _ = tokio::time::timeout(Duration::from_secs(2), cancel.cancel()).await;
        drop(deadpool_postgres::Client::take(client));
    }
    result
}

pub async fn query_table_count(
    handle: &PostgresPoolHandle,
    schema: &str,
    table: &str,
    where_clause: Option<String>,
    cancellation: &TableQueryCancellation,
) -> Result<u64, String> {
    let where_sql = build_where_sql(&where_clause)?;
    let count_sql = postgres_count_query(schema, table, &where_sql);
    let client = cancellation
        .run(get_client_with_retry(&handle.pool))
        .await?;
    let result = cancellation
        .run(async {
            let row = client
                .query_one(&count_sql, &[])
                .await
                .map_err(|e| format!("查询总数失败: {}", e))?;
            Ok(i64_to_u64(Some(row.get::<_, i64>(0))).unwrap_or(0))
        })
        .await;
    finish_table_query(client, result, handle).await
}

/// 从系统目录读取真实约束，而不是列展示标记；普通继承父表的子表可能重复主键，禁用游标。
async fn fetch_table_page_metadata(
    client: &deadpool_postgres::Client,
    schema: &str,
    table: &str,
) -> Result<TableMetadata, String> {
    let rows = client.query(
        "SELECT a.attname, ty.typname, tn.nspname AS type_schema, \
         CASE WHEN ix.indisvalid AND ix.indisready THEN array_position(pk.conkey, a.attnum) ELSE NULL END AS primary_position, \
         c.relkind IN ('r', 'p') AND (c.relkind = 'p' OR NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits inh WHERE inh.inhparent = c.oid)) AS trusted \
         FROM pg_catalog.pg_class c \
         JOIN pg_catalog.pg_namespace ns ON ns.oid = c.relnamespace \
         JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
         JOIN pg_catalog.pg_type ty ON ty.oid = a.atttypid \
         JOIN pg_catalog.pg_namespace tn ON tn.oid = ty.typnamespace \
         LEFT JOIN pg_catalog.pg_constraint pk ON pk.conrelid = c.oid AND pk.contype = 'p' AND pk.convalidated \
         LEFT JOIN pg_catalog.pg_index ix ON ix.indexrelid = pk.conindid \
         WHERE ns.nspname = $1 AND c.relname = $2 ORDER BY a.attnum",
        &[&schema, &table],
    ).await.map_err(|e| format!("查询表分页元数据失败: {}", e))?;
    let trusted = rows.first().is_some_and(|r| r.get::<_, bool>("trusted"));
    let columns = rows
        .iter()
        .map(|row| {
            let type_name: String = row.get("typname");
            let type_schema: String = row.get("type_schema");
            ColumnMetadata {
                name: row.get("attname"),
                primary_position: row.get("primary_position"),
                integer_kind: (type_schema == "pg_catalog"
                    && matches!(type_name.as_str(), "int2" | "int4" | "int8"))
                .then_some(IntegerKind::Signed),
            }
        })
        .collect();
    Ok(TableMetadata::new(columns, trusted))
}

pub async fn query_table_data(
    handle: &PostgresPoolHandle,
    request: &TableDataRequest,
    cancellation: &TableQueryCancellation,
) -> Result<TablePageResult, String> {
    let start = Instant::now();
    let mut client = cancellation
        .run(get_client_with_retry(&handle.pool))
        .await?;
    let result = cancellation
        .run(async {
            let where_sql = build_where_sql(&request.where_clause)?;
            let context = request.page_context(Engine::Postgres);
            let metadata = load_table_metadata(&context, &mut client, |client, context| {
                Box::pin(fetch_table_page_metadata(
                    client,
                    &context.database,
                    &context.table,
                ))
            })
            .await?;
            let total = if request.skip_count == Some(true) {
                0
            } else {
                let count_sql = postgres_count_query(&request.database, &request.table, &where_sql);
                let row = client
                    .query_one(&count_sql, &[])
                    .await
                    .map_err(|e| format!("查询总数失败: {}", e))?;
                i64_to_u64(Some(row.get::<_, i64>(0))).unwrap_or(0)
            };
            let selected_columns = metadata.selected_columns(&request.select_columns);
            let select_part = selected_columns
                .as_ref()
                .map(|cols| cols.iter().map(|c| pg_id(c)).collect::<Vec<_>>().join(", "))
                .unwrap_or_else(|| "*".into());
            let plan = PagePlan::new(
                context,
                metadata.clone(),
                request.page,
                request.navigation.as_ref(),
            );
            let quoted_key = plan.key_column.as_deref().map(pg_id).unwrap_or_default();
            let data_sql = plan.sql(
                &select_part,
                &format!("{}.{}", pg_id(&request.database), pg_id(&request.table)),
                &quoted_key,
                &build_order_by_sql(&request.stable_sort_pairs(&metadata.primary_keys)),
            );
            // 保留 simple_query 的任意 PostgreSQL 类型文本展示；边界只能来自严格解析后的 i64，
            // 再输出标准十进制整数，绝不将客户端游标或未经校验的文本拼入 SQL。
            let types = describe_column_types(&client, &data_sql)
                .await
                .unwrap_or_default();
            let stream = client
                .simple_query_raw(&data_sql)
                .await
                .map_err(|e| format_pg_error("查询数据", e))?;
            futures_util::pin_mut!(stream);
            let mut budget = ResultBudget::default();
            let mut columns = Vec::new();
            let mut rows = Vec::new();
            let mut key_index = None;
            let (mut first, mut last) = (None, None);
            while let Some(message) = stream
                .try_next()
                .await
                .map_err(|e| format_pg_error("查询数据", e))?
            {
                match message {
                    SimpleQueryMessage::RowDescription(cols) => {
                        columns = cols.iter().map(|c| c.name().to_string()).collect();
                        budget.add_columns(&columns)?;
                        key_index = plan
                            .key_column
                            .as_ref()
                            .and_then(|key| columns.iter().position(|column| column == key));
                    }
                    SimpleQueryMessage::Row(row) => {
                        let boundary = key_index
                            .and_then(|i| row.get(i))
                            .and_then(IntegerValue::from_postgres);
                        if rows.is_empty() {
                            first = boundary;
                        }
                        last = boundary;
                        let values = (0..row.len())
                            .map(|i| pg_text_to_json(row.get(i), types.get(i)))
                            .collect::<Vec<_>>();
                        budget.add_row(&values)?;
                        rows.push(values);
                        if rows.len() % 256 == 0 {
                            tokio::task::yield_now().await;
                        }
                    }
                    _ => {}
                }
            }
            if plan.reverse {
                rows.reverse();
                std::mem::swap(&mut first, &mut last);
            }
            let pagination = plan.pagination(first, last, rows.len());
            if columns.is_empty() && rows.is_empty() {
                columns = selected_columns.unwrap_or(metadata.columns);
                budget.add_columns(&columns)?;
            }
            Ok(TablePageResult {
                result: QueryResult {
                    columns,
                    rows,
                    total,
                    execution_time_ms: start.elapsed().as_millis() as u64,
                },
                pagination,
                executed_sql: Some(data_sql),
            })
        })
        .await;
    finish_table_query(client, result, handle).await
}

/// 在整个会话中生效，归还连接前须用 [`return_with_default_search_path`] 恢复，或者关闭连接。
pub async fn set_search_path_if_set(
    client: &deadpool_postgres::Client,
    schema: Option<&str>,
) -> Result<(), String> {
    if let Some(sql) = set_search_path_sql("SET", schema) {
        client
            .simple_query(&sql)
            .await
            .map_err(|e| format!("切换 schema 失败: {}", e))?;
    }
    Ok(())
}

/// 只在事务内生效，事务结束后自动恢复。
async fn set_local_search_path_if_set(
    tx: &deadpool_postgres::Transaction<'_>,
    schema: Option<&str>,
) -> Result<(), String> {
    if let Some(sql) = set_search_path_sql("SET LOCAL", schema) {
        tx.simple_query(&sql)
            .await
            .map_err(|e| format!("切换 schema 失败: {}", e))?;
    }
    Ok(())
}

fn set_search_path_sql(set: &str, schema: Option<&str>) -> Option<String> {
    let schema = schema.map(str::trim).filter(|s| !s.is_empty())?;
    Some(format!("{set} search_path TO {}", pg_id(schema)))
}

/// 恢复连接原本的 `search_path`（含角色、数据库和连接参数中的设置）后归还连接池；无法恢复时关闭连接。
async fn return_with_default_search_path(client: deadpool_postgres::Client) {
    let reset = client.batch_execute("RESET search_path");
    let restored = tokio::time::timeout(Duration::from_secs(2), reset).await;
    if !matches!(restored, Ok(Ok(()))) {
        drop(deadpool_postgres::Client::take(client));
    }
}

pub fn sql_editor_allowed_on_read_only_connection(sql: &str) -> bool {
    postgres_sql_editor_allowed_on_read_only_connection(sql)
}

pub fn sql_editor_returns_result_set(sql: &str) -> bool {
    sql_editor_allowed_on_read_only_connection(sql)
}

pub(crate) const POSTGRES_READ_ONLY_ERROR: &str =
    "当前连接为只读模式，仅允许 SELECT/SHOW/EXPLAIN/WITH/TABLE/VALUES 等读操作";

/// 取得连接后才有取消句柄，因此登记晚于建立连接和切换 schema。
pub async fn execute_script(
    handle: &PostgresPoolHandle,
    script: &SqlScript,
    execution: Option<SqlExecution<'_>>,
) -> Result<ScriptOutcome, String> {
    if let Some(rejected) = script.reject_first(
        sql_editor_allowed_on_read_only_connection,
        POSTGRES_READ_ONLY_ERROR,
    ) {
        return Ok(rejected);
    }
    let client = get_client_with_retry(&handle.pool).await?;
    set_search_path_if_set(&client, script.database.as_deref()).await?;

    let cancel = PostgresCancelHandle::new(client.cancel_token(), handle.cancel_tls.clone());
    let outcome = run_registered(
        execution,
        RunningQuery::Postgres(Box::new(cancel.clone())),
        run_script_on_client(client, script, &cancel),
    )
    .await;
    Ok(outcome)
}

/// `EXPLAIN ANALYZE` 会真正执行语句，因此只读检查针对拼好的 EXPLAIN 语句，并始终在事务中执行后回滚。
pub async fn explain_sql(
    handle: &PostgresPoolHandle,
    schema: Option<&str>,
    sql: &str,
    analyze: bool,
    read_only: bool,
) -> Result<SqlExecuteResult, String> {
    let explain_stmt = explain_statement(SqlImportDialect::Postgres, sql, analyze);
    validate_sql_input(&explain_stmt)?;
    let writes = !sql_editor_allowed_on_read_only_connection(&explain_stmt);
    if read_only && writes {
        return Err(POSTGRES_READ_ONLY_ERROR.to_string());
    }
    let explain_stmt = single_explain_statement(SqlImportDialect::Postgres, &explain_stmt)?;

    let mut client = get_client_with_retry(&handle.pool).await?;
    let cancel = PostgresCancelHandle::new(client.cancel_token(), handle.cancel_tls.clone());
    let result = explain_and_roll_back(&mut client, schema, &explain_stmt, &cancel).await;
    let mut result = finish_table_query(client, result, handle).await?;
    if writes {
        result
            .message
            .push_str("；语句已实际执行，数据改动已回滚（序列等副作用不会撤销）");
    }
    Ok(result)
}

async fn explain_and_roll_back(
    client: &mut deadpool_postgres::Client,
    schema: Option<&str>,
    explain_stmt: &str,
    cancel: &PostgresCancelHandle,
) -> Result<SqlExecuteResult, String> {
    let start = Instant::now();
    let tx = client
        .transaction()
        .await
        .map_err(|e| format!("开启事务失败: {}", e))?;
    set_local_search_path_if_set(&tx, schema).await?;
    // 切分规则与服务器不一致时（如 standard_conforming_strings=off）由服务器兜底：
    // 预编译只接受一条语句，多条会在执行前报错。
    tx.prepare(explain_stmt)
        .await
        .map_err(|e| format_pg_error("执行 SQL", e))?;
    let result = read_sql_result(tx.client(), explain_stmt, start, cancel).await?;
    tx.rollback()
        .await
        .map_err(|e| format!("回滚执行计划事务失败: {}", e))?;
    Ok(result)
}

pub async fn get_session_info(pool: &PgPool, schema: Option<&str>) -> Result<SessionInfo, String> {
    let mut client = get_client_with_retry(pool).await?;
    // 中途返回时事务随 `tx` 一起回滚。
    let tx = client
        .transaction()
        .await
        .map_err(|e| format!("读取会话信息失败: {}", e))?;
    set_local_search_path_if_set(&tx, schema).await?;
    let row = tx
        .query_one(
            "SELECT version(), \
                    COALESCE(inet_server_addr()::text, '') AS host, \
                    current_setting('transaction_read_only') = 'on' AS ro, \
                    current_setting('TimeZone') AS tz, \
                    current_schema() AS schema_name, \
                    pg_backend_pid() AS pid",
            &[],
        )
        .await
        .map_err(|e| format!("读取会话信息失败: {}", e))?;
    let server_read_only: bool = row.get(2);
    let pid: i32 = row.get(5);
    let grant_write_capable = if server_read_only {
        false
    } else {
        fetch_grant_write_capable(tx.client()).await
    };
    tx.rollback()
        .await
        .map_err(|e| format!("读取会话信息失败: {}", e))?;
    Ok(SessionInfo {
        version: row.get::<_, String>(0),
        hostname: row.get::<_, String>(1),
        server_read_only,
        max_execution_time_ms: 0,
        time_zone: row.get::<_, String>(3),
        database: row.get::<_, Option<String>>(4),
        default_schema: None,
        connection_id: if pid >= 0 { pid as u64 } else { 0 },
        grant_write_capable,
    })
}

async fn run_script_on_client(
    client: deadpool_postgres::Client,
    script: &SqlScript,
    cancel: &PostgresCancelHandle,
) -> ScriptOutcome {
    let mut error = None;
    for sql in &script.statements {
        let result = if let Err(stopped) = script.stop.check() {
            Err(stopped)
        } else if script.read_only && !sql_editor_allowed_on_read_only_connection(sql) {
            Err(POSTGRES_READ_ONLY_ERROR.to_string())
        } else {
            read_sql_result(&client, sql, Instant::now(), cancel).await
        };
        match result {
            Ok(result) => (script.on_result)(result),
            Err(e) => {
                error = Some(e);
                break;
            }
        }
    }

    // 查询语句不会开启事务，连接可以继续使用；`set_config` 可能改动 `search_path`，因此总是恢复。
    let queries_only = script
        .statements
        .iter()
        .all(|sql| sql_editor_allowed_on_read_only_connection(sql));
    // 完成与取消必须互斥：过期取消句柄不得取消此连接上的下一条查询。
    let finished = error.is_none() && cancel.transition_running_to(QueryStatus::Finished);
    if finished && queries_only {
        return_with_default_search_path(client).await;
        return ScriptOutcome {
            error,
            transaction: TransactionEnd::Closed,
        };
    }

    if !finished {
        // 错误/取消时可能仍有未读结果。取消请求有时间界限，
        // 失败时关闭连接也能终止后端会话，避免为清理而继续排空无限结果。
        let _ = tokio::time::timeout(Duration::from_secs(2), cancel.clone().cancel()).await;
    }
    let transaction = if queries_only {
        TransactionEnd::Closed
    } else {
        tokio::time::timeout(
            TRANSACTION_CHECK_BUDGET,
            roll_back_open_transaction(&client),
        )
        .await
        .unwrap_or(TransactionEnd::Unknown)
    };
    // 关闭连接，使 SET、临时表、预编译语句等会话状态随之消失。
    drop(deadpool_postgres::Client::take(client));
    ScriptOutcome { error, transaction }
}

/// tokio-postgres 不提供事务状态，借助 SAVEPOINT 判断：它在事务之外会报 25P01，
/// 在已中止的事务中报 25P02。
async fn roll_back_open_transaction(client: &tokio_postgres::Client) -> TransactionEnd {
    const PROBE: &str = "SAVEPOINT connect_studio_probe";
    let mut probe = client.simple_query(PROBE).await;
    // 迟到的取消请求可能作用在探测语句上，此时再探测一次。
    if matches!(&probe, Err(e) if e.code() == Some(&SqlState::QUERY_CANCELED)) {
        probe = client.simple_query(PROBE).await;
    }
    match probe {
        Err(e) if e.code() == Some(&SqlState::NO_ACTIVE_SQL_TRANSACTION) => TransactionEnd::Closed,
        Err(e) if e.code() != Some(&SqlState::IN_FAILED_SQL_TRANSACTION) => TransactionEnd::Unknown,
        _ => {
            // 回滚失败时随后关闭连接，服务器同样会回滚。
            let _ = client.simple_query("ROLLBACK").await;
            TransactionEnd::RolledBack
        }
    }
}

/// simple_query 的结果只有文本，不带列类型，因此先预编译同一条语句取得类型（域类型已解析为基础类型）。
/// 预编译只接受一条语句；多条语句时返回空，由调用方把值全部按文本返回。
/// 预编译失败后仍应执行语句，由执行阶段报告错误；但在打开的事务里，预编译失败已使事务中止，
/// 执行只会得到 25P02，此时应报告这里返回的错误。
async fn describe_column_types(
    client: &tokio_postgres::Client,
    sql: &str,
) -> Result<Vec<Type>, tokio_postgres::Error> {
    if split_sql_statements_for_dialect(SqlImportDialect::Postgres, sql).len() != 1 {
        return Ok(Vec::new());
    }
    let statement = client.prepare(sql).await?;
    let columns = statement.columns().iter();
    Ok(columns.map(|column| column.type_().clone()).collect())
}

async fn read_sql_result(
    client: &tokio_postgres::Client,
    sql: &str,
    start: Instant,
    cancel: &PostgresCancelHandle,
) -> Result<SqlExecuteResult, String> {
    let mut requested = cancel.status.subscribe();
    if *requested.borrow() != QueryStatus::Running {
        return Err("查询已取消".to_string());
    }
    let described = tokio::select! {
        biased;
        _ = requested.changed() => return Err("查询已取消".to_string()),
        described = describe_column_types(client, sql) => described,
    };
    let (types, mut describe_error) = match described {
        Ok(types) => (types, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let mut execution_error = |e: tokio_postgres::Error| {
        let aborted = e.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION);
        let cause = describe_error.take().filter(|_| aborted).unwrap_or(e);
        format_pg_error("执行 SQL", cause)
    };
    let stream = client
        .simple_query_raw(sql)
        .await
        .map_err(&mut execution_error)?;
    futures_util::pin_mut!(stream);
    let mut columns = Vec::new();
    let mut rows = Vec::new();
    let mut affected = 0;
    let mut budget = ResultBudget::default();
    loop {
        let msg = tokio::select! {
            biased;
            _ = requested.changed() => return Err("查询已取消".to_string()),
            msg = stream.try_next() => msg.map_err(&mut execution_error)?,
        };
        match msg {
            Some(SimpleQueryMessage::RowDescription(cols)) if columns.is_empty() => {
                columns = cols.iter().map(|c| c.name().to_string()).collect();
                budget.add_columns(&columns)?;
            }
            Some(SimpleQueryMessage::Row(row)) => {
                let values = (0..row.len())
                    .map(|i| pg_text_to_json(row.get(i), types.get(i)))
                    .collect::<Vec<_>>();
                budget.add_row(&values)?;
                rows.push(values);
            }
            Some(SimpleQueryMessage::CommandComplete(count)) => affected = count,
            None => break,
            _ => {}
        }
        // 缓冲中持续有数据时也给取消命令调度机会。
        if !rows.is_empty() && rows.len() % 256 == 0 {
            tokio::task::yield_now().await;
        }
    }
    let elapsed = start.elapsed().as_millis() as u64;

    if sql_editor_returns_result_set(sql) || !columns.is_empty() {
        let row_count = rows.len();
        return Ok(SqlExecuteResult {
            result_type: "select".to_string(),
            columns: Some(columns),
            rows: Some(rows),
            affected_rows: None,
            message: format!("返回 {} 行 (耗时 {}ms)", row_count, elapsed),
            execution_time_ms: elapsed,
            has_more: false,
        });
    }

    Ok(SqlExecuteResult {
        result_type: "modify".to_string(),
        columns: None,
        rows: None,
        affected_rows: Some(affected),
        message: format!("执行成功, 影响 {} 行 (耗时 {}ms)", affected, elapsed),
        execution_time_ms: elapsed,
        has_more: false,
    })
}

pub fn build_order_by_sql(fields: &[(&str, &str)]) -> String {
    if fields.is_empty() {
        return String::new();
    }
    let mut parts = Vec::new();
    for (column, order) in fields {
        let col = column.trim();
        if col.is_empty() {
            continue;
        }
        let safe_order = if order.to_uppercase() == "DESC" {
            "DESC"
        } else {
            "ASC"
        };
        parts.push(format!("{} {}", pg_id(col), safe_order));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ORDER BY {}", parts.join(", "))
    }
}

async fn fetch_primary_keys_on_client(
    client: &deadpool_postgres::Client,
    schema: &str,
    table: &str,
) -> Result<Vec<String>, String> {
    let rows = client
        .query(
            // information_schema 不显示当前角色只有 SELECT 权限的表的约束。
            "SELECT a.attname \
             FROM pg_catalog.pg_constraint con \
             JOIN pg_catalog.pg_class c ON c.oid = con.conrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             CROSS JOIN LATERAL unnest(con.conkey) WITH ORDINALITY AS key (attnum, position) \
             JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum = key.attnum \
             WHERE con.contype = 'p' AND n.nspname = $1 AND c.relname = $2 \
             ORDER BY key.position",
            &[&schema, &table],
        )
        .await
        .map_err(|e| format!("查询主键信息失败: {}", e))?;
    Ok(rows.iter().map(|r| r.get::<_, String>(0)).collect())
}

/// 获取 SQL 补全元数据：schema、表、列。
pub async fn get_sql_completion_metadata(
    pool: &PgPool,
    database: Option<String>,
) -> Result<SqlCompletionMetadata, String> {
    let databases = list_schemas(pool).await?;
    let Some(schema) = database else {
        return Ok(SqlCompletionMetadata {
            databases,
            tables: Vec::new(),
            columns: Vec::new(),
        });
    };

    let client = get_client_with_retry(pool).await?;
    let rows = client
        .query(
            "SELECT c.relname AS table_name, \
                            a.attname AS column_name, \
                            pg_catalog.format_type(a.atttypid, a.atttypmod) AS column_type \
                     FROM pg_catalog.pg_class c \
                     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                     LEFT JOIN pg_catalog.pg_attribute a \
                            ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
                     WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
                     ORDER BY c.relname, a.attnum",
            &[&schema],
        )
        .await
        .map_err(|e| format!("查询 SQL 补全元数据失败: {}", e))?;

    let mut seen_tables = BTreeSet::new();
    let mut tables = Vec::new();
    let mut columns = Vec::new();

    for row in rows {
        let table_name: String = row.get("table_name");
        if seen_tables.insert(table_name.clone()) {
            tables.push(SqlCompletionTable {
                name: table_name.clone(),
            });
        }
        let column_name: Option<String> = row.get("column_name");
        if let Some(name) = column_name {
            columns.push(SqlCompletionColumn {
                table: table_name,
                name,
                data_type: row.get("column_type"),
            });
        }
    }

    Ok(SqlCompletionMetadata {
        databases,
        tables,
        columns,
    })
}

pub async fn fetch_primary_keys(
    pool: &PgPool,
    schema: &str,
    table: &str,
) -> Result<Vec<String>, String> {
    let client = get_client_with_retry(pool).await?;
    fetch_primary_keys_on_client(&client, schema, table).await
}

pub fn postgres_grant_write_capable_sql() -> &'static str {
    "SELECT \
        EXISTS ( \
          SELECT 1 \
          FROM pg_catalog.pg_class c \
          JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
          WHERE c.relkind IN ('r', 'p') \
            AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
            AND n.nspname !~ '^pg_toast' \
            AND ( \
              has_table_privilege(c.oid, 'INSERT') \
              OR has_table_privilege(c.oid, 'UPDATE') \
              OR has_table_privilege(c.oid, 'DELETE') \
            ) \
        ) \
        OR EXISTS ( \
          SELECT 1 \
          FROM pg_catalog.pg_namespace n \
          WHERE n.nspname NOT IN ('pg_catalog', 'information_schema') \
            AND n.nspname !~ '^pg_toast' \
            AND has_schema_privilege(n.oid, 'CREATE') \
        )"
}

/// 粗粒度写权限探测。失败时返回 true，避免权限元数据查询异常导致误灰显。
async fn fetch_grant_write_capable(client: &tokio_postgres::Client) -> bool {
    match client
        .query_one(postgres_grant_write_capable_sql(), &[])
        .await
    {
        Ok(row) => row.get::<_, bool>(0),
        Err(_) => true,
    }
}

pub use crate::db_ws::db::batch_update::RowUpdate as PgRowUpdate;

/// 写操作参数：要么是 SQL NULL，要么是 UTF-8 文本。
///
/// 与服务端的绑定策略：通过 `prepare_typed(sql, &[Type::UNKNOWN; N])` 让 PostgreSQL
/// 在解析 SQL 时从上下文（赋值列、比较列）推断每个 `$i` 的真实类型，再以文本格式
/// 提交参数值。这样无需在 Rust 端为 INT/BOOL/DATE/JSONB 等列各自实现 ToSql，
/// 由数据库的赋值转换 / 输入函数完成类型转换，整型字段输入 `"42"`、布尔输入
/// `"true"`、JSONB 输入对象的字符串形式等都能正确写入；同时保持参数化，避免拼接
/// SQL 注入风险。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PgInputValue {
    Null,
    Text(String),
}

impl PgInputValue {
    pub fn from_json(v: &JsonValue) -> Self {
        match v {
            JsonValue::Null => PgInputValue::Null,
            // PostgreSQL 接受 't'/'f'/'true'/'false'/'1'/'0'/'yes'/'no' 等多种 bool 文本，
            // 显式选用最常见且大小写无关的 'true'/'false'，与 INSERT/UPDATE 的赋值转换一致。
            JsonValue::Bool(true) => PgInputValue::Text("true".to_string()),
            JsonValue::Bool(false) => PgInputValue::Text("false".to_string()),
            JsonValue::Number(n) => PgInputValue::Text(n.to_string()),
            JsonValue::String(s) => PgInputValue::Text(s.clone()),
            // 复合类型（数组/对象）直接序列化为 JSON 文本；写入 JSON/JSONB 列时由
            // PostgreSQL 的 jsonb_in 解析；写入 TEXT 列时按字面值保留。
            other => PgInputValue::Text(other.to_string()),
        }
    }
}

impl ToSql for PgInputValue {
    fn to_sql(
        &self,
        _ty: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        match self {
            PgInputValue::Null => Ok(IsNull::Yes),
            PgInputValue::Text(value) => {
                out.extend_from_slice(value.as_bytes());
                Ok(IsNull::No)
            }
        }
    }

    fn accepts(_ty: &Type) -> bool {
        // 参数的实际类型由预编译推断，文本内容交给该类型的服务端输入函数校验。
        true
    }

    fn encode_format(&self, _ty: &Type) -> Format {
        // UNKNOWN 只负责类型推断；必须显式声明 Text，才能提交非文本列的文本表示。
        Format::Text
    }

    tokio_postgres::types::to_sql_checked!();
}

/// 以 UNKNOWN 类型预编译 SQL，再绑定显式使用文本传输格式的参数。
async fn execute_with_text_params(
    client: &deadpool_postgres::Client,
    sql: &str,
    values: &[PgInputValue],
) -> Result<u64, String> {
    let param_types: Vec<Type> = vec![Type::UNKNOWN; values.len()];
    let stmt = client
        .prepare_typed(sql, &param_types)
        .await
        .map_err(|e| format_pg_error("准备 SQL", e))?;
    let params: Vec<&(dyn ToSql + Sync)> = values
        .iter()
        .map(|value| value as &(dyn ToSql + Sync))
        .collect();
    client
        .execute(&stmt, &params)
        .await
        .map_err(|e| format_pg_error("执行写操作", e))
}

/// 在事务中执行带 UNKNOWN 参数的 SQL，与 [`execute_with_text_params`] 一样每次重新预编译。
///
/// 不能缓存预编译语句：参数类型在预编译时就已固定，其他客户端修改列类型后，
/// 缓存的语句仍按旧类型解析参数，会一直报错，或悄悄丢失数据（`date` 改为 `timestamp` 后丢掉时间）。
async fn execute_with_text_params_in_tx(
    tx: &deadpool_postgres::Transaction<'_>,
    sql: &str,
    values: &[PgInputValue],
) -> Result<u64, String> {
    let param_types: Vec<Type> = vec![Type::UNKNOWN; values.len()];
    let stmt = tx
        .prepare_typed(sql, &param_types)
        .await
        .map_err(|e| format_pg_error("准备 SQL", e))?;
    let params: Vec<&(dyn ToSql + Sync)> = values
        .iter()
        .map(|value| value as &(dyn ToSql + Sync))
        .collect();
    tx.execute(&stmt, &params)
        .await
        .map_err(|e| format_pg_error("执行写操作", e))
}

async fn validate_batch_targets_in_tx(
    tx: &deadpool_postgres::Transaction<'_>,
    sql: &str,
    values: &[PgInputValue],
    seen: &mut HashSet<String>,
) -> Result<usize, String> {
    let stmt = tx
        .prepare_typed(sql, &vec![Type::UNKNOWN; values.len()])
        .await
        .map_err(|e| format_pg_error("准备批量更新校验", e))?;
    let params: Vec<&(dyn ToSql + Sync)> = values
        .iter()
        .map(|value| value as &(dyn ToSql + Sync))
        .collect();
    let rows = tx
        .query(&stmt, &params)
        .await
        .map_err(|e| format_pg_error("校验批量更新目标", e))?;
    let matched_rows = rows.len();
    for row in rows {
        let identity: String = row.get(0);
        let matches: i32 = row.get(1);
        if matches > 1 || !seen.insert(identity) {
            return Err("批量更新存在重复目标行".to_string());
        }
    }
    Ok(matched_rows)
}

/// 构建 PostgreSQL 单行 INSERT 语句与参数。
///
/// `entries` 的顺序决定 SQL 列序与参数顺序，调用方负责确保两者一致。
pub fn build_insert_statement(
    schema: &str,
    table: &str,
    entries: &[(String, PgInputValue)],
) -> (String, Vec<PgInputValue>) {
    if entries.is_empty() {
        let sql = format!(
            "INSERT INTO {}.{} DEFAULT VALUES",
            pg_id(schema),
            pg_id(table)
        );
        return (sql, Vec::new());
    }
    let cols_sql = entries
        .iter()
        .map(|(c, _)| pg_id(c))
        .collect::<Vec<_>>()
        .join(", ");
    let placeholders = (1..=entries.len())
        .map(|i| format!("${}", i))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "INSERT INTO {}.{} ({}) VALUES ({})",
        pg_id(schema),
        pg_id(table),
        cols_sql,
        placeholders
    );
    let params = entries.iter().map(|(_, v)| v.clone()).collect();
    (sql, params)
}

/// 构建 PostgreSQL 按主键定位的 UPDATE 语句与位置参数（参数顺序：SET 值 + 主键值）。
pub fn build_update_statement(
    schema: &str,
    table: &str,
    primary_keys: &[(String, PgInputValue)],
    updates: &[(String, PgInputValue)],
) -> (String, Vec<PgInputValue>) {
    let mut idx = 1usize;
    let mut params: Vec<PgInputValue> = Vec::with_capacity(updates.len() + primary_keys.len());

    let set_parts: Vec<String> = updates
        .iter()
        .map(|(c, v)| {
            let p = format!("{} = ${}", pg_id(c), idx);
            idx += 1;
            params.push(v.clone());
            p
        })
        .collect();

    let where_parts: Vec<String> = primary_keys
        .iter()
        .map(|(c, v)| {
            let p = format!("{} = ${}", pg_id(c), idx);
            idx += 1;
            params.push(v.clone());
            p
        })
        .collect();

    let sql = format!(
        "UPDATE {}.{} SET {} WHERE {}",
        pg_id(schema),
        pg_id(table),
        set_parts.join(", "),
        where_parts.join(" AND ")
    );
    (sql, params)
}

/// 构建按主键批量删除的 SQL。
///
/// 单列主键保留紧凑的 `IN ($1, $2, ...)`；复合主键按行构造
/// `("a" = $1 AND "b" = $2) OR ("a" = $3 AND "b" = $4)`，确保每个删除条件
/// 都使用完整主键。
pub fn build_delete_statement(
    schema: &str,
    table: &str,
    rows: &[Vec<(String, PgInputValue)>],
) -> (String, Vec<PgInputValue>) {
    let first_row = rows.first().expect("primary key rows must not be empty");
    let mut idx = 1usize;
    let mut params = Vec::new();

    let where_sql = if first_row.len() == 1 {
        let primary_key_column = &first_row[0].0;
        let placeholders = rows
            .iter()
            .map(|row| {
                let placeholder = format!("${}", idx);
                idx += 1;
                params.push(row[0].1.clone());
                placeholder
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!("{} IN ({})", pg_id(primary_key_column), placeholders)
    } else {
        rows.iter()
            .map(|row| {
                let parts = row
                    .iter()
                    .map(|(column, value)| {
                        let part = format!("{} = ${}", pg_id(column), idx);
                        idx += 1;
                        params.push(value.clone());
                        part
                    })
                    .collect::<Vec<_>>()
                    .join(" AND ");
                format!("({})", parts)
            })
            .collect::<Vec<_>>()
            .join(" OR ")
    };

    let sql = format!(
        "DELETE FROM {}.{} WHERE {}",
        pg_id(schema),
        pg_id(table),
        where_sql
    );
    (sql, params)
}

fn map_entries(values: &HashMap<String, JsonValue>) -> Vec<(String, PgInputValue)> {
    values
        .iter()
        .map(|(k, v)| (k.clone(), PgInputValue::from_json(v)))
        .collect()
}

pub async fn insert_row(
    pool: &PgPool,
    schema: &str,
    table: &str,
    values: HashMap<String, JsonValue>,
) -> Result<u64, String> {
    let entries = map_entries(&values);
    let (sql, params) = build_insert_statement(schema, table, &entries);
    let client = get_client_with_retry(pool).await?;
    execute_with_text_params(&client, &sql, &params).await
}

pub async fn update_row(
    pool: &PgPool,
    schema: &str,
    table: &str,
    primary_keys: HashMap<String, JsonValue>,
    updates: HashMap<String, JsonValue>,
) -> Result<u64, String> {
    if updates.is_empty() {
        return Err("没有提供要更新的数据".to_string());
    }
    if primary_keys.is_empty() {
        return Err("没有提供主键信息".to_string());
    }
    let client = get_client_with_retry(pool).await?;
    let primary_key_columns = fetch_primary_keys_on_client(&client, schema, table).await?;
    let pk_entries = primary_key_entries(
        &primary_key_columns,
        &primary_keys,
        "存在缺少主键信息的行",
        PgInputValue::from_json,
    )?;
    let upd_entries = map_entries(&updates);
    let (sql, params) = build_update_statement(schema, table, &pk_entries, &upd_entries);
    execute_with_text_params(&client, &sql, &params).await
}

pub async fn batch_update_rows(
    pool: &PgPool,
    schema: &str,
    table: &str,
    rows: Vec<PgRowUpdate>,
) -> Result<u64, String> {
    if rows.is_empty() {
        return Err("没有提供要更新的数据".to_string());
    }
    for r in &rows {
        if r.updates.is_empty() {
            return Err("存在没有更新内容的行".to_string());
        }
        if r.primary_keys.is_empty() {
            return Err("存在缺少主键信息的行".to_string());
        }
    }

    let mut client = get_client_with_retry(pool).await?;
    let primary_key_columns = fetch_primary_keys_on_client(&client, schema, table).await?;
    let statements = build_batch_update_statements(
        BatchDialect::Postgres,
        schema,
        table,
        &primary_key_columns,
        &rows,
    )?;
    // 固定预校验与 UPDATE 的可见行，避免校验后插入的新行被后续块误更新。
    let tx = client
        .build_transaction()
        .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
        .start()
        .await
        .map_err(|e| format!("开启事务失败: {}", e))?;

    let result: Result<u64, String> = async {
        let mut seen = HashSet::new();
        // 按字段组和参数上限分块校验，所有块通过后才开始写入。
        for statement in &statements {
            let values: Vec<_> = statement
                .validation_params
                .iter()
                .map(PgInputValue::from_json)
                .collect();
            let matched_rows =
                validate_batch_targets_in_tx(&tx, &statement.validation_sql, &values, &mut seen)
                    .await?;
            if statement
                .expected_matches
                .is_some_and(|expected| expected != matched_rows)
            {
                return Err("待更新行已变更，请刷新数据后重试".to_string());
            }
        }
        let mut total = 0;
        for statement in &statements {
            let values: Vec<_> = statement
                .params
                .iter()
                .map(PgInputValue::from_json)
                .collect();
            total += execute_with_text_params_in_tx(&tx, &statement.sql, &values).await?;
        }
        Ok(total)
    }
    .await;

    let total = match result {
        Ok(total) => total,
        Err(error) => {
            let _ = tx.rollback().await;
            return Err(format!("批量更新失败，已回滚（未提交任何修改）: {}", error));
        }
    };

    tx.commit()
        .await
        .map_err(|e| format!("提交事务失败: {}", e))?;

    Ok(total)
}

pub async fn delete_rows(
    pool: &PgPool,
    schema: &str,
    table: &str,
    primary_keys: Vec<HashMap<String, JsonValue>>,
) -> Result<u64, String> {
    if primary_keys.is_empty() {
        return Err("没有提供要删除的行".to_string());
    }
    let client = get_client_with_retry(pool).await?;
    let primary_key_columns = fetch_primary_keys_on_client(&client, schema, table).await?;
    let rows = primary_key_rows(&primary_key_columns, &primary_keys, PgInputValue::from_json)?;
    let (sql, params) = build_delete_statement(schema, table, &rows);
    execute_with_text_params(&client, &sql, &params).await
}

/// 按单列主键回查整行，用于「复制为 INSERT」等需要当前页之外的列的场景。
pub async fn query_full_rows(
    pool: &PgPool,
    schema: &str,
    table: &str,
    primary_key_column: &str,
    primary_key_values: Vec<JsonValue>,
) -> Result<QueryResult, String> {
    if primary_key_values.is_empty() {
        return Err("没有提供主键值".to_string());
    }
    let primary_keys = primary_key_values
        .into_iter()
        .map(|value| HashMap::from([(primary_key_column.to_string(), value)]))
        .collect();
    query_full_rows_by_primary_keys(pool, schema, table, primary_keys).await
}

/// 按完整主键（单列或复合）回查整行。
///
/// 与表浏览一样使用 simple_query：扩展协议在 tokio-postgres 中只返回二进制结果，
/// 无法覆盖任意类型；同时调用方要用返回的主键值匹配当前页的行，两处的取值格式必须一致。
pub async fn query_full_rows_by_primary_keys(
    pool: &PgPool,
    schema: &str,
    table: &str,
    primary_keys: Vec<HashMap<String, JsonValue>>,
) -> Result<QueryResult, String> {
    if primary_keys.is_empty() {
        return Err("没有提供主键信息".to_string());
    }
    let start = Instant::now();
    let client = get_client_with_retry(pool).await?;
    let primary_key_columns = fetch_primary_keys_on_client(&client, schema, table).await?;
    let keys = primary_key_rows(&primary_key_columns, &primary_keys, PgInputValue::from_json)?;
    let result = read_full_rows(&client, schema, table, &keys, start).await;
    if result.is_err() {
        // 不复用仍可能有未读结果的池连接；关闭连接会结束原会话。
        drop(deadpool_postgres::Client::take(client));
    }
    result
}

async fn read_full_rows(
    client: &tokio_postgres::Client,
    schema: &str,
    table: &str,
    keys: &[Vec<(String, PgInputValue)>],
    start: Instant,
) -> Result<QueryResult, String> {
    let select = format!("SELECT * FROM {}.{}", pg_id(schema), pg_id(table));
    let types = describe_column_types(client, &select)
        .await
        .unwrap_or_default();
    let stream = client
        .simple_query_raw(&format!("{select} WHERE {}", full_rows_condition(keys)))
        .await
        .map_err(|e| format_pg_error("查询完整行数据", e))?;
    futures_util::pin_mut!(stream);
    let mut budget = ResultBudget::default();
    let mut columns = Vec::new();
    let mut rows = Vec::new();
    while let Some(message) = stream
        .try_next()
        .await
        .map_err(|e| format_pg_error("查询完整行数据", e))?
    {
        match message {
            SimpleQueryMessage::RowDescription(cols) => {
                columns = cols.iter().map(|c| c.name().to_string()).collect();
                budget.add_columns(&columns)?;
            }
            SimpleQueryMessage::Row(row) => {
                let values = (0..row.len())
                    .map(|i| pg_text_to_json(row.get(i), types.get(i)))
                    .collect::<Vec<_>>();
                budget.add_row(&values)?;
                rows.push(values);
                if rows.len() % 256 == 0 {
                    tokio::task::yield_now().await;
                }
            }
            _ => {}
        }
    }
    Ok(QueryResult {
        total: rows.len() as u64,
        columns,
        rows,
        execution_time_ms: start.elapsed().as_millis() as u64,
    })
}

/// simple_query 不支持绑定参数，主键值以字面量写入；字面量类型由服务器按比较的列推断。
fn full_rows_condition(keys: &[Vec<(String, PgInputValue)>]) -> String {
    let conditions = keys.iter().map(|key| {
        let parts = key
            .iter()
            .map(|(column, value)| format!("{} = {}", pg_id(column), pg_input_literal(value)))
            .collect::<Vec<_>>();
        format!("({})", parts.join(" AND "))
    });
    conditions.collect::<Vec<_>>().join(" OR ")
}

/// 含反斜杠时使用 E 字符串，使结果不受 `standard_conforming_strings` 影响。
fn pg_input_literal(value: &PgInputValue) -> String {
    match value {
        PgInputValue::Null => "NULL".to_string(),
        PgInputValue::Text(text) if text.contains('\\') => {
            format!("E{}", pg_str(&text.replace('\\', "\\\\")))
        }
        PgInputValue::Text(text) => pg_str(text),
    }
}

fn build_where_sql(where_clause: &Option<String>) -> Result<String, String> {
    match where_clause {
        Some(w) if !w.trim().is_empty() => {
            validate_where_clause(w)?;
            Ok(format!(" WHERE {}", w))
        }
        _ => Ok(String::new()),
    }
}

/// 只有数字类型的列才转为 JSON 数字，且转换必须无损；其余一律保留服务器给出的原文，
/// 否则文本主键 `1.10` 会变成 1.1 并定位到另一行。
fn pg_text_to_json(value: Option<&str>, column_type: Option<&Type>) -> JsonValue {
    let Some(text) = value else {
        return JsonValue::Null;
    };
    let number = match column_type {
        Some(&Type::INT2 | &Type::INT4 | &Type::INT8 | &Type::OID | &Type::NUMERIC) => {
            exact_decimal_to_json(text)
        }
        // 服务器输出能还原同一浮点数的最短文本；NaN 和 Infinity 不是合法 JSON 数字。
        Some(&Type::FLOAT4 | &Type::FLOAT8) => text
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(JsonValue::Number),
        _ => None,
    };
    number.unwrap_or_else(|| JsonValue::String(text.to_string()))
}

fn i64_to_u64(value: Option<i64>) -> Option<u64> {
    value.and_then(|v| if v >= 0 { Some(v as u64) } else { None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_order_by_quotes_identifiers() {
        assert_eq!(
            build_order_by_sql(&[("created_at", "desc"), ("id", "ASC")]),
            " ORDER BY \"created_at\" DESC, \"id\" ASC"
        );
    }

    #[test]
    fn postgres_only_numeric_columns_become_json_numbers() {
        fn text(ty: Option<&Type>, value: &str) -> JsonValue {
            pg_text_to_json(Some(value), ty)
        }
        for value in [
            "1.10", "1.1", "42", "+86", "1e3", "007", "1e999", "NaN", " 1",
        ] {
            for ty in [None, Some(&Type::TEXT), Some(&Type::VARCHAR)] {
                assert_eq!(text(ty, value), serde_json::json!(value), "{value} {ty:?}");
            }
        }
        for (ty, value, expected) in [
            (Type::INT4, "-42", serde_json::json!(-42)),
            (
                Type::INT8,
                "9007199254740991",
                serde_json::json!(9007199254740991i64),
            ),
            (
                Type::INT8,
                "3258946454736595494",
                serde_json::json!("3258946454736595494"),
            ),
            (Type::NUMERIC, "7", serde_json::json!(7)),
            (Type::NUMERIC, "-3.250", serde_json::json!(-3.25)),
            (Type::NUMERIC, "0.00", serde_json::json!(0.0)),
            (
                Type::NUMERIC,
                "99999999.9999999",
                serde_json::json!(99999999.9999999),
            ),
            (
                Type::NUMERIC,
                "0.1234567890123456",
                serde_json::json!("0.1234567890123456"),
            ),
            (
                Type::NUMERIC,
                "12345678901234567890.0000000001",
                serde_json::json!("12345678901234567890.0000000001"),
            ),
            (
                Type::NUMERIC,
                "100000000000000000000.0",
                serde_json::json!("100000000000000000000.0"),
            ),
            (Type::NUMERIC, "NaN", serde_json::json!("NaN")),
            (Type::FLOAT8, "1e+20", serde_json::json!(1e20)),
            (
                Type::FLOAT8,
                "0.30000000000000004",
                serde_json::json!(0.30000000000000004),
            ),
            (Type::FLOAT4, "0.1", serde_json::json!(0.1)),
            (Type::FLOAT8, "-Infinity", serde_json::json!("-Infinity")),
        ] {
            assert_eq!(text(Some(&ty), value), expected, "{value} {ty}");
        }
        let tiny = format!("0.{}1", "0".repeat(400));
        assert_eq!(text(Some(&Type::NUMERIC), &tiny), serde_json::json!(tiny));
        assert_eq!(pg_text_to_json(None, Some(&Type::INT4)), JsonValue::Null);
    }

    #[test]
    fn full_rows_condition_matches_complete_keys_with_escaped_literals() {
        let key = |entries: &[(&str, JsonValue)]| -> Vec<(String, PgInputValue)> {
            entries
                .iter()
                .map(|(column, value)| (column.to_string(), PgInputValue::from_json(value)))
                .collect()
        };
        let keys = [
            key(&[
                ("ten\"ant", serde_json::json!("o'k")),
                ("id", serde_json::json!(1)),
            ]),
            key(&[
                ("ten\"ant", serde_json::json!(r"a\' OR 1=1 --")),
                ("id", JsonValue::Null),
            ]),
        ];
        assert_eq!(
            full_rows_condition(&keys),
            r#"("ten""ant" = 'o''k' AND "id" = '1') OR ("ten""ant" = E'a\\'' OR 1=1 --' AND "id" = NULL)"#
        );
    }

    #[test]
    fn pg_input_value_maps_json_kinds() {
        assert_eq!(
            PgInputValue::from_json(&JsonValue::Null),
            PgInputValue::Null
        );
        assert_eq!(
            PgInputValue::from_json(&serde_json::json!(true)),
            PgInputValue::Text("true".into())
        );
        assert_eq!(
            PgInputValue::from_json(&serde_json::json!(false)),
            PgInputValue::Text("false".into())
        );
        assert_eq!(
            PgInputValue::from_json(&serde_json::json!(42)),
            PgInputValue::Text("42".into())
        );
        assert_eq!(
            PgInputValue::from_json(&serde_json::json!(1.5)),
            PgInputValue::Text("1.5".into())
        );
        assert_eq!(
            PgInputValue::from_json(&serde_json::json!("hi")),
            PgInputValue::Text("hi".into())
        );
        // 数字字符串保留原始字符（避免大整数与前导 0 损失精度）
        assert_eq!(
            PgInputValue::from_json(&serde_json::json!("3258946454736595494")),
            PgInputValue::Text("3258946454736595494".into())
        );
        // 复合类型按 JSON 文本序列化，便于写入 JSON/JSONB
        assert_eq!(
            PgInputValue::from_json(&serde_json::json!({"k":"v"})),
            PgInputValue::Text("{\"k\":\"v\"}".into())
        );
    }

    #[test]
    fn pg_input_value_serializes_inferred_types_as_text() {
        let cases = [
            (Type::INT2, serde_json::json!(42), "42"),
            (Type::INT4, serde_json::json!(42), "42"),
            (
                Type::INT8,
                serde_json::json!("3258946454736595494"),
                "3258946454736595494",
            ),
            (Type::BOOL, serde_json::json!(true), "true"),
            (Type::BOOL, serde_json::json!(false), "false"),
            (
                Type::NUMERIC,
                serde_json::json!("1234567890.123456789"),
                "1234567890.123456789",
            ),
            (Type::FLOAT8, serde_json::json!(1.5), "1.5"),
            (Type::DATE, serde_json::json!("2026-09-14"), "2026-09-14"),
            (
                Type::TIMESTAMP,
                serde_json::json!("2026-09-14 10:20:30"),
                "2026-09-14 10:20:30",
            ),
            (
                Type::TIMESTAMPTZ,
                serde_json::json!("2026-09-14 10:20:30+08"),
                "2026-09-14 10:20:30+08",
            ),
            (
                Type::UUID,
                serde_json::json!("00000000-0000-0000-0000-000000000001"),
                "00000000-0000-0000-0000-000000000001",
            ),
            (Type::JSON, serde_json::json!({"k": 1}), "{\"k\":1}"),
            (Type::JSONB, serde_json::json!({"k": 1}), "{\"k\":1}"),
            (Type::INT4_ARRAY, serde_json::json!("{1,2,3}"), "{1,2,3}"),
            (Type::BYTEA, serde_json::json!("\\x00ff"), "\\x00ff"),
            (
                Type::TEXT,
                serde_json::json!("中文 ' $1 \\"),
                "中文 ' $1 \\",
            ),
            (Type::VARCHAR, serde_json::json!(""), ""),
        ];

        for (ty, value, expected) in cases {
            let param = PgInputValue::from_json(&value);
            let mut bytes = BytesMut::new();
            let result = param
                .to_sql_checked(&ty, &mut bytes)
                .unwrap_or_else(|error| panic!("{ty}: {error}"));
            assert!(matches!(result, IsNull::No), "{ty}");
            assert!(matches!(param.encode_format(&ty), Format::Text), "{ty}");
            assert_eq!(&bytes[..], expected.as_bytes(), "{ty}");
        }
    }

    #[test]
    fn pg_input_value_serializes_typed_null_without_writing_bytes() {
        for ty in [
            Type::INT4,
            Type::BOOL,
            Type::TIMESTAMP,
            Type::JSONB,
            Type::UUID,
            Type::TEXT,
        ] {
            let param = PgInputValue::Null;
            let mut bytes = BytesMut::from(&b"prefix"[..]);
            let result = param
                .to_sql_checked(&ty, &mut bytes)
                .unwrap_or_else(|error| panic!("{ty}: {error}"));
            assert!(matches!(result, IsNull::Yes), "{ty}");
            assert!(matches!(param.encode_format(&ty), Format::Text), "{ty}");
            assert_eq!(&bytes[..], b"prefix");
        }
    }

    #[test]
    fn build_insert_statement_uses_dollar_placeholders() {
        let entries = vec![
            ("name".to_string(), PgInputValue::Text("alice".into())),
            ("age".to_string(), PgInputValue::Text("30".into())),
        ];
        let (sql, params) = build_insert_statement("public", "users", &entries);
        assert_eq!(
            sql,
            "INSERT INTO \"public\".\"users\" (\"name\", \"age\") VALUES ($1, $2)"
        );
        assert_eq!(params.len(), 2);
        assert_eq!(params[0], PgInputValue::Text("alice".into()));
        assert_eq!(params[1], PgInputValue::Text("30".into()));
    }

    #[test]
    fn build_insert_statement_escapes_identifiers() {
        let entries = vec![("we\"ird".to_string(), PgInputValue::Text("v".into()))];
        let (sql, _) = build_insert_statement("sch\"e", "tb\"l", &entries);
        // 内嵌双引号需被加倍
        assert!(sql.starts_with("INSERT INTO \"sch\"\"e\".\"tb\"\"l\" (\"we\"\"ird\") VALUES ($1)"));
    }

    #[test]
    fn build_update_statement_orders_set_then_where_params() {
        let pk = vec![("id".to_string(), PgInputValue::Text("7".into()))];
        let upd = vec![
            ("name".to_string(), PgInputValue::Text("alice".into())),
            ("age".to_string(), PgInputValue::Text("30".into())),
        ];
        let (sql, params) = build_update_statement("public", "users", &pk, &upd);
        assert_eq!(
            sql,
            "UPDATE \"public\".\"users\" SET \"name\" = $1, \"age\" = $2 WHERE \"id\" = $3"
        );
        assert_eq!(params.len(), 3);
        assert_eq!(params[0], PgInputValue::Text("alice".into()));
        assert_eq!(params[1], PgInputValue::Text("30".into()));
        assert_eq!(params[2], PgInputValue::Text("7".into()));
    }

    #[test]
    fn build_update_statement_supports_composite_primary_key() {
        let pk = vec![
            ("a".to_string(), PgInputValue::Text("1".into())),
            ("b".to_string(), PgInputValue::Text("2".into())),
        ];
        let upd = vec![("v".to_string(), PgInputValue::Text("x".into()))];
        let (sql, _) = build_update_statement("s", "t", &pk, &upd);
        assert_eq!(
            sql,
            "UPDATE \"s\".\"t\" SET \"v\" = $1 WHERE \"a\" = $2 AND \"b\" = $3"
        );
    }

    #[test]
    fn build_delete_statement_uses_in_with_dollar_placeholders_for_single_primary_key() {
        let rows = vec![
            vec![("id".to_string(), PgInputValue::Text("1".into()))],
            vec![("id".to_string(), PgInputValue::Text("2".into()))],
            vec![("id".to_string(), PgInputValue::Null)],
        ];
        let (sql, params) = build_delete_statement("public", "items", &rows);
        assert_eq!(
            sql,
            "DELETE FROM \"public\".\"items\" WHERE \"id\" IN ($1, $2, $3)"
        );
        assert_eq!(params.len(), 3);
        assert_eq!(params[2], PgInputValue::Null);
    }

    #[test]
    fn build_delete_statement_uses_all_columns_for_composite_primary_key() {
        let rows = vec![
            vec![
                ("order_id".to_string(), PgInputValue::Text("1".into())),
                ("product_id".to_string(), PgInputValue::Text("10".into())),
            ],
            vec![
                ("order_id".to_string(), PgInputValue::Text("1".into())),
                ("product_id".to_string(), PgInputValue::Text("11".into())),
            ],
        ];
        let (sql, params) = build_delete_statement("public", "order_items", &rows);
        assert_eq!(
            sql,
            "DELETE FROM \"public\".\"order_items\" WHERE (\"order_id\" = $1 AND \"product_id\" = $2) OR (\"order_id\" = $3 AND \"product_id\" = $4)"
        );
        assert_eq!(
            params,
            vec![
                PgInputValue::Text("1".into()),
                PgInputValue::Text("10".into()),
                PgInputValue::Text("1".into()),
                PgInputValue::Text("11".into()),
            ]
        );
    }

    #[test]
    fn postgres_grant_write_capable_sql_checks_dml_privileges() {
        let sql = postgres_grant_write_capable_sql();
        assert!(sql.contains("has_table_privilege"));
        assert!(sql.contains("'INSERT'"));
        assert!(sql.contains("'UPDATE'"));
        assert!(sql.contains("'DELETE'"));
    }
}
