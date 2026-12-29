pub use crate::db_ws::db::batch_update::RowUpdate as SqlServerRowUpdate;
use crate::db_ws::db::batch_update::{build_batch_update_statements, BatchDialect};
use crate::db_ws::db::connect_error::{
    certificate_problem, describe_network_error, split_certificate_error, CERTIFICATE_ADVICE,
};
use crate::db_ws::db::dialect::SQLSERVER_DIALECT;
use crate::db_ws::db::metadata_batch::{group_tables, normalize_databases};
use crate::db_ws::db::result_budget::{collect_rows, ResultBudget};
use crate::db_ws::db::sql_execution::{
    run_registered, RunningQuery, ScriptOutcome, SqlExecution, SqlScript, StatementResults,
    TransactionEnd, TRANSACTION_CHECK_BUDGET,
};
use crate::db_ws::db::sql_utils::{
    sqlserver_count_query, sqlserver_id, sqlserver_paginated_select,
    sqlserver_sql_editor_allowed_on_read_only_connection, sqlserver_str, validate_where_clause,
};
use crate::db_ws::db::table_query::TableQueryCancellation;
use crate::db_ws::db::table_request::TableDataRequest;
use crate::db_ws::db::tls::{self, DbTlsMode};
use crate::db_ws::models::types::{
    ColumnInfo, ConnectionConfig, DatabaseTableList, QueryResult, SessionInfo, SqlCompletionColumn,
    SqlCompletionMetadata, SqlCompletionTable, SqlExecuteResult, TableInfo,
};
use bb8::{ManageConnection, Pool, PooledConnection};
use bb8_tiberius::ConnectionManager as InnerSqlServerConnectionManager;
use futures_util::TryStreamExt;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tiberius::{AuthMethod, BatchItem, ColumnData, Config as TiberiusConfig, EncryptionLevel, Row};

pub type SqlServerPool = Pool<SqlServerConnectionManager>;
type SqlServerPooledConnection<'a> = PooledConnection<'a, SqlServerConnectionManager>;

/// 允许立即关闭未读完结果的连接，同时由 bb8 正常维护连接数上限。
pub struct SqlServerConnectionManager {
    inner: InnerSqlServerConnectionManager,
}

pub struct SqlServerConnection<
    C = <InnerSqlServerConnectionManager as ManageConnection>::Connection,
> {
    inner: Option<C>,
}

impl<C> SqlServerConnection<C> {
    pub(crate) fn discard_on_error<T, E>(&mut self, result: Result<T, E>) -> Result<T, E> {
        if result.is_err() {
            // Drop Tiberius client 会关闭 socket，不触发 flush_stream 排空剩余结果。
            drop(self.inner.take());
        }
        result
    }

    /// 取出底层连接；归还（`restore`）之前，连接池会把当前连接视为已损坏并丢弃。
    pub(crate) fn take(&mut self) -> C {
        self.inner.take().expect("SQL Server 连接已关闭")
    }

    pub(crate) fn restore(&mut self, client: C) {
        self.inner = Some(client);
    }
}

impl<C> Deref for SqlServerConnection<C> {
    type Target = C;

    fn deref(&self) -> &Self::Target {
        self.inner.as_ref().expect("SQL Server 连接已关闭")
    }
}

impl<C> DerefMut for SqlServerConnection<C> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.inner.as_mut().expect("SQL Server 连接已关闭")
    }
}

impl SqlServerConnectionManager {
    pub(super) fn new(config: TiberiusConfig) -> Self {
        Self {
            inner: InnerSqlServerConnectionManager::new(config),
        }
    }
}

impl ManageConnection for SqlServerConnectionManager {
    type Connection = SqlServerConnection;
    type Error = <InnerSqlServerConnectionManager as ManageConnection>::Error;

    async fn connect(&self) -> Result<Self::Connection, Self::Error> {
        Ok(SqlServerConnection {
            inner: Some(self.inner.connect().await?),
        })
    }

    async fn is_valid(&self, conn: &mut Self::Connection) -> Result<(), Self::Error> {
        match conn.inner.as_mut() {
            Some(client) => self.inner.is_valid(client).await,
            None => Err(std::io::Error::new(
                std::io::ErrorKind::NotConnected,
                "SQL Server 连接已关闭",
            )
            .into()),
        }
    }

    fn has_broken(&self, conn: &mut Self::Connection) -> bool {
        match conn.inner.as_mut() {
            Some(client) => self.inner.has_broken(client),
            None => true,
        }
    }
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const JS_MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
const JS_MIN_SAFE_INTEGER: i64 = -9_007_199_254_740_991;
const DAYS_0001_TO_1970: i64 = 719_162;

#[derive(Clone)]
pub struct SqlServerPoolHandle {
    pub pool: SqlServerPool,
}

pub(crate) fn normalize_sqlserver_error(context: &str, err: impl AsRef<str>) -> String {
    format!("SQL Server {}: {}", context, err.as_ref())
}

pub(crate) fn build_tiberius_config(
    host: &str,
    port: u16,
    config: &ConnectionConfig,
) -> Result<TiberiusConfig, String> {
    let mut tds = TiberiusConfig::new();
    tds.host(host);
    tds.port(port);
    tds.application_name("db-connect");
    tds.authentication(AuthMethod::sql_server(
        config.username.as_str(),
        config.password.as_deref().unwrap_or(""),
    ));
    if let Some(database) = config
        .database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        tds.database(database);
    }
    if config.read_only.unwrap_or(false) {
        tds.readonly(true);
    }

    if config
        .ssl_pkcs12_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some()
    {
        return Err("SQL Server 暂不支持 PKCS#12 客户端证书".to_string());
    }

    match DbTlsMode::from_config(config)? {
        // 未启用 TLS 时登录过程仍会加密，但用户没有要求校验服务器，
        // 否则使用自动生成证书的服务器无法连接。
        None => {
            tds.encryption(EncryptionLevel::Off);
            tds.trust_cert();
        }
        // tiberius 的 trust_cert 在 TLS 1.2 下不校验握手签名，可兼容旧版 SQL Server
        // 自动生成的弱密钥自签证书；该模式本就不认证服务端。
        Some(DbTlsMode::RequiredInsecure) => {
            tds.encryption(EncryptionLevel::Required);
            tds.trust_cert();
        }
        Some(mode) => {
            tds.encryption(EncryptionLevel::Required);
            tds.tls_client_config(Arc::new(tls::build_client_config(mode, config)?));
        }
    }

    Ok(tds)
}

pub fn build_sqlserver_pool(
    host: &str,
    port: u16,
    config: &ConnectionConfig,
) -> Result<SqlServerPoolHandle, String> {
    let tds = build_tiberius_config(host, port, config)?;
    let manager = SqlServerConnectionManager::new(tds);
    let pool = Pool::builder()
        .max_size(5)
        .connection_timeout(CONNECT_TIMEOUT)
        .build_unchecked(manager);
    Ok(SqlServerPoolHandle { pool })
}

/// 用简短中文说明建连失败的原因，驱动的原文只写日志；无法归类时保留原文。
fn describe_connect_error(error: &bb8_tiberius::Error) -> String {
    let original = error.to_string();
    log::warn!("SQL Server 建立连接失败: {original}");
    let kind = match error {
        bb8_tiberius::Error::Tiberius(tiberius::error::Error::Server(error)) => {
            return describe_login_error(error.code(), error.message());
        }
        bb8_tiberius::Error::Tiberius(tiberius::error::Error::Io { kind, .. }) => *kind,
        bb8_tiberius::Error::Io(error) => error.kind(),
        _ => return original,
    };
    if let Some(reason) = split_certificate_error(&original) {
        return describe_certificate_error(reason);
    }
    describe_network_error(kind, &original, "SQL Server").unwrap_or(original)
}

/// 服务器拒绝登录的原因；其他错误保留服务器给出的说明和错误号。
fn describe_login_error(code: u32, message: &str) -> String {
    match code {
        // 服务器有意不说明具体原因，账号不允许登录时也返回这个错误号。
        18456 => "用户名或密码不正确，或该账号不允许登录",
        18470 => "该账号已被禁用",
        18486 => "该账号已被锁定，请联系数据库管理员解锁",
        18487 => "密码已过期，请先修改密码",
        18488 => "该账号需要先修改密码才能登录",
        4060 => "无法打开指定的数据库：数据库不存在，或该账号没有访问权限",
        4064 => "无法打开该账号的默认数据库，请填写要连接的数据库",
        _ => return format!("{}（错误 {code}）", message.trim()),
    }
    .to_string()
}

/// 说明证书为何未通过校验以及如何处理。
fn describe_certificate_error(reason: &str) -> String {
    let problem = if reason.contains("UnsupportedCertVersion") {
        "证书是旧的 X.509 v1 格式，通常由 SQL Server 自动生成".to_string()
    } else {
        certificate_problem(reason)
    };
    format!("服务器证书未通过校验：{problem}。{CERTIFICATE_ADVICE}")
}

/// 直接建立首个连接并放入连接池。
///
/// `pool.get()` 会在后台反复重试，超时后只返回 "Timed out in bb8"，
/// 证书、登录或网络错误的原因都会丢失。建连错误不带前缀，由调用方说明是哪个连接失败。
pub async fn test_pool(pool: &SqlServerPool) -> Result<(), String> {
    let mut client = tokio::time::timeout(CONNECT_TIMEOUT, pool.dedicated_connection())
        .await
        .map_err(|_| format!("{} 秒内未能完成连接", CONNECT_TIMEOUT.as_secs()))?
        .map_err(|e| describe_connect_error(&e))?;
    client
        .simple_query("SELECT 1")
        .await
        .map_err(|e| normalize_sqlserver_error("查询测试失败", e.to_string()))?;
    // 连接池已满时丢弃该连接即可，不影响测试结果。
    let _ = pool.add(client);
    Ok(())
}

pub async fn ping_pool(pool: &SqlServerPool) -> bool {
    let probe = async {
        let mut client = pool.get().await.map_err(|e| e.to_string())?;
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

pub(crate) async fn get_client_with_retry(
    pool: &SqlServerPool,
) -> Result<SqlServerPooledConnection<'_>, String> {
    pool.get()
        .await
        .map_err(|e| normalize_sqlserver_error("获取连接失败", e.to_string()))
}

pub(crate) fn list_schemas_sql() -> &'static str {
    "SELECT name \
     FROM sys.schemas \
     WHERE name NOT IN ('sys', 'INFORMATION_SCHEMA') \
     ORDER BY name"
}

pub async fn list_schemas(pool: &SqlServerPool) -> Result<Vec<String>, String> {
    let mut client = get_client_with_retry(pool).await?;
    let rows = client
        .simple_query(list_schemas_sql())
        .await
        .map_err(|e| normalize_sqlserver_error("查询 schema 列表失败", e.to_string()))?
        .into_first_result()
        .await
        .map_err(|e| normalize_sqlserver_error("读取 schema 列表失败", e.to_string()))?;

    Ok(rows
        .iter()
        .filter_map(|row| row.get::<&str, _>("name").map(str::to_string))
        .collect())
}

/// 统计取自普通账号可读的目录视图，口径与 `sys.dm_db_partition_stats` 相同；
/// 该 DMV 需要 VIEW DATABASE STATE，只读账号会因此列不出任何表。
pub(crate) fn list_tables_batch_sql(request_count: usize) -> String {
    let requested = (0..request_count)
        .map(|index| {
            format!(
                "SELECT {} AS request_order, @P{} AS database_name",
                index,
                index + 1
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    // 内存优化的聚集列存储表在 sys.partitions 中主索引行数为 NULL，此时取其他索引的行数。
    // 目录视图的行数估计偏差很大，不指定哈希连接时，数千张表就会选中耗时数十秒的嵌套循环。
    let query = |internal_partitions: &str| {
        format!(
            "WITH requested AS ({requested}), objects AS ( \
               SELECT r.request_order, t.object_id, t.name, CAST('TABLE' AS varchar(5)) AS table_type \
               FROM sys.tables t \
               JOIN sys.schemas s ON s.schema_id = t.schema_id \
               JOIN requested r ON r.database_name = s.name \
               WHERE t.is_ms_shipped = 0 \
               UNION ALL \
               SELECT r.request_order, v.object_id, v.name, CAST('VIEW' AS varchar(5)) AS table_type \
               FROM sys.views v \
               JOIN sys.schemas s ON s.schema_id = v.schema_id \
               JOIN requested r ON r.database_name = s.name \
               WHERE v.is_ms_shipped = 0 \
             ), partitions AS ( \
               SELECT object_id, index_id, partition_id, rows FROM sys.partitions{internal_partitions} \
             ), pages AS ( \
               SELECT container_id, \
                      SUM(CASE WHEN type = 1 THEN data_pages ELSE used_pages END) AS data_pages, \
                      SUM(CASE WHEN type = 1 AND used_pages > data_pages THEN used_pages - data_pages ELSE 0 END) AS index_pages \
               FROM sys.allocation_units \
               WHERE type IN (1, 2, 3) \
               GROUP BY container_id \
             ), stats AS ( \
               SELECT p.object_id, \
                      COALESCE(SUM(CASE WHEN p.index_id IN (0, 1) THEN p.rows END), MAX(p.rows)) AS rows_est, \
                      SUM(COALESCE(a.data_pages, 0)) * 8192 AS data_length, \
                      SUM(COALESCE(a.index_pages, 0)) * 8192 AS index_length \
               FROM partitions p \
               LEFT HASH JOIN pages a ON a.container_id = p.partition_id \
               GROUP BY p.object_id \
             ) \
             SELECT o.request_order, o.name, o.table_type, \
                    CASE WHEN o.table_type = 'TABLE' THEN 'SQL Server' ELSE NULL END AS engine, \
                    CASE WHEN o.table_type = 'TABLE' THEN CAST(st.rows_est AS bigint) ELSE NULL END AS rows_est, \
                    CASE WHEN o.table_type = 'TABLE' THEN CAST(st.data_length AS bigint) ELSE NULL END AS data_length, \
                    CASE WHEN o.table_type = 'TABLE' THEN CAST(st.index_length AS bigint) ELSE NULL END AS index_length, \
                    COALESCE(CONVERT(nvarchar(4000), ep.value), N'') AS comment \
             FROM objects o \
             LEFT HASH JOIN stats st ON st.object_id = o.object_id \
             LEFT JOIN sys.extended_properties ep \
               ON ep.class = 1 AND ep.major_id = o.object_id AND ep.minor_id = 0 AND ep.name = N'MS_Description' \
             ORDER BY o.request_order, o.name"
        )
    };
    // 列存储的删除位图、增量存储与删除缓冲区单独列在 SQL Server 2016 新增的视图中。
    format!(
        "IF OBJECT_ID(N'sys.internal_partitions') IS NULL {} ELSE {}",
        query(""),
        query(
            " UNION ALL \
             SELECT object_id, NULL, partition_id, NULL FROM sys.internal_partitions \
             WHERE internal_object_type IN (2, 3, 4)"
        )
    )
}

pub async fn list_tables_batch(
    pool: &SqlServerPool,
    databases: &[String],
) -> Result<Vec<DatabaseTableList>, String> {
    let databases = normalize_databases(databases)?;
    if databases.is_empty() {
        return Ok(Vec::new());
    }
    let sql = list_tables_batch_sql(databases.len());
    let params: Vec<&dyn tiberius::ToSql> = databases
        .iter()
        .map(|database| database as &dyn tiberius::ToSql)
        .collect();
    let mut client = get_client_with_retry(pool).await?;
    let rows = client
        .query(sql, &params)
        .await
        .map_err(|e| normalize_sqlserver_error("查询表列表失败", e.to_string()))?
        .into_first_result()
        .await
        .map_err(|e| normalize_sqlserver_error("读取表列表失败", e.to_string()))?;
    let mapped = rows
        .iter()
        .map(|row| {
            let request_order = row.get::<i32, _>("request_order").unwrap_or(-1);
            let database = databases
                .get(request_order as usize)
                .ok_or_else(|| "目录查询返回了无效的请求序号".to_string())?;
            Ok((
                database.clone(),
                TableInfo {
                    name: row_string(row, "name"),
                    table_type: row_string(row, "table_type"),
                    engine: row.get::<&str, _>("engine").map(str::to_string),
                    rows: i64_to_u64(row.get::<i64, _>("rows_est")),
                    data_length: i64_to_u64(row.get::<i64, _>("data_length")),
                    index_length: i64_to_u64(row.get::<i64, _>("index_length")),
                    comment: row_string(row, "comment"),
                },
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    group_tables(&databases, mapped)
}

fn table_structure_sql(schema: &str, table: &str) -> String {
    format!(
        "WITH pk AS ( \
           SELECT ic.object_id, ic.column_id \
           FROM sys.indexes i \
           JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
           WHERE i.is_primary_key = 1 \
         ), pk_exists AS ( \
           SELECT DISTINCT object_id FROM pk \
         ), uq_candidate_keys AS ( \
           SELECT i.object_id, i.index_id, c.name AS first_key_name \
           FROM sys.indexes i \
           JOIN sys.index_columns first_ic \
             ON first_ic.object_id = i.object_id AND first_ic.index_id = i.index_id \
            AND first_ic.key_ordinal = 1 AND first_ic.is_included_column = 0 \
           JOIN sys.columns c ON c.object_id = first_ic.object_id AND c.column_id = first_ic.column_id \
           WHERE i.is_unique = 1 AND i.is_primary_key = 0 AND i.has_filter = 0 \
             AND i.is_disabled = 0 AND i.is_hypothetical = 0 \
             AND NOT EXISTS ( \
               SELECT 1 \
               FROM sys.index_columns ic2 \
               JOIN sys.columns c2 ON c2.object_id = ic2.object_id AND c2.column_id = ic2.column_id \
               WHERE ic2.object_id = i.object_id AND ic2.index_id = i.index_id \
                 AND ic2.is_included_column = 0 AND c2.is_computed = 1 \
             ) \
         ), uq_candidates AS ( \
           SELECT object_id, index_id, \
                  ROW_NUMBER() OVER (PARTITION BY object_id ORDER BY first_key_name, index_id) AS rank_no \
           FROM uq_candidate_keys \
         ), uq AS ( \
           SELECT ic.object_id, ic.column_id \
           FROM uq_candidates uq \
           JOIN sys.index_columns ic ON ic.object_id = uq.object_id AND ic.index_id = uq.index_id \
           WHERE uq.rank_no = 1 AND ic.is_included_column = 0 \
         ) \
         SELECT c.name AS column_name, \
                ty.name AS type_name, \
                CAST(c.max_length AS int) AS max_length, \
                CAST(c.precision AS int) AS precision_value, \
                CAST(c.scale AS int) AS scale_value, \
                c.is_nullable, \
                CASE WHEN pk.column_id IS NOT NULL THEN 'PRI' WHEN pk_exists.object_id IS NULL AND uq.column_id IS NOT NULL THEN 'UNI' ELSE '' END AS key_name, \
                dc.definition AS default_value, \
                CASE WHEN ident.column_id IS NULL THEN CAST(0 AS bit) ELSE CAST(1 AS bit) END AS is_identity, \
                comp.definition AS computed_definition, \
                CAST(ty.is_user_defined AS bit) AS is_user_defined, \
                COALESCE(CONVERT(nvarchar(4000), ep.value), N'') AS comment \
         FROM sys.columns c \
         JOIN sys.objects o ON o.object_id = c.object_id \
         JOIN sys.schemas s ON s.schema_id = o.schema_id \
         JOIN sys.types ty ON ty.user_type_id = c.user_type_id \
         LEFT JOIN sys.default_constraints dc \
           ON dc.parent_object_id = c.object_id AND dc.parent_column_id = c.column_id \
         LEFT JOIN sys.identity_columns ident \
           ON ident.object_id = c.object_id AND ident.column_id = c.column_id \
         LEFT JOIN sys.computed_columns comp \
           ON comp.object_id = c.object_id AND comp.column_id = c.column_id \
         LEFT JOIN pk ON pk.object_id = c.object_id AND pk.column_id = c.column_id \
         LEFT JOIN pk_exists ON pk_exists.object_id = c.object_id \
         LEFT JOIN uq ON uq.object_id = c.object_id AND uq.column_id = c.column_id \
         LEFT JOIN sys.extended_properties ep \
           ON ep.class = 1 AND ep.major_id = c.object_id AND ep.minor_id = c.column_id AND ep.name = N'MS_Description' \
         WHERE s.name = N{} AND o.name = N{} AND o.type IN ('U', 'V') \
         ORDER BY c.column_id",
        sqlserver_str(schema),
        sqlserver_str(table)
    )
}

pub async fn get_table_structure(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>, String> {
    let mut client = get_client_with_retry(pool).await?;
    let rows = client
        .simple_query(table_structure_sql(schema, table))
        .await
        .map_err(|e| normalize_sqlserver_error("查询表结构失败", e.to_string()))?
        .into_first_result()
        .await
        .map_err(|e| normalize_sqlserver_error("读取表结构失败", e.to_string()))?;

    Ok(rows
        .iter()
        .map(|row| {
            let type_name = row_string(row, "type_name");
            ColumnInfo {
                name: row_string(row, "column_name"),
                column_type: format_sqlserver_column_type(
                    &type_name,
                    row.get::<i32, _>("max_length"),
                    row.get::<i32, _>("precision_value"),
                    row.get::<i32, _>("scale_value"),
                    row.get::<bool, _>("is_user_defined").unwrap_or(false),
                ),
                nullable: row.get::<bool, _>("is_nullable").unwrap_or(false),
                key: row_string(row, "key_name"),
                default_value: row.get::<&str, _>("default_value").map(str::to_string),
                extra: build_sqlserver_column_extra(
                    row.get::<bool, _>("is_identity").unwrap_or(false),
                    row.get::<&str, _>("computed_definition")
                        .map(str::to_string),
                ),
                comment: row_string(row, "comment"),
            }
        })
        .collect())
}

pub(crate) fn format_sqlserver_column_type(
    type_name: &str,
    max_length: Option<i32>,
    precision: Option<i32>,
    scale: Option<i32>,
    _is_user_defined: bool,
) -> String {
    let lower = type_name.to_ascii_lowercase();
    match lower.as_str() {
        "nchar" | "nvarchar" => match max_length {
            Some(-1) => format!("{}(max)", type_name),
            Some(n) if n >= 0 => format!("{}({})", type_name, n / 2),
            _ => type_name.to_string(),
        },
        "char" | "varchar" | "binary" | "varbinary" => match max_length {
            Some(-1) => format!("{}(max)", type_name),
            Some(n) if n >= 0 => format!("{}({})", type_name, n),
            _ => type_name.to_string(),
        },
        "decimal" | "numeric" => match (precision, scale) {
            (Some(p), Some(s)) => format!("{}({},{})", type_name, p, s),
            _ => type_name.to_string(),
        },
        "float" => match precision {
            Some(p) => format!("{}({})", type_name, p),
            None => type_name.to_string(),
        },
        "datetime2" | "datetimeoffset" | "time" => match scale {
            Some(s) => format!("{}({})", type_name, s),
            _ => type_name.to_string(),
        },
        _ => type_name.to_string(),
    }
}

pub(crate) fn build_sqlserver_column_extra(
    is_identity: bool,
    computed_definition: Option<String>,
) -> String {
    let mut parts = Vec::new();
    if is_identity {
        parts.push("identity".to_string());
    }
    if let Some(definition) = computed_definition
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("computed AS {}", definition));
    }
    parts.join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SqlServerInputValue {
    Null,
    Text(String),
}

impl SqlServerInputValue {
    pub fn from_json(v: &JsonValue) -> Self {
        match v {
            JsonValue::Null => SqlServerInputValue::Null,
            JsonValue::Bool(true) => SqlServerInputValue::Text("1".to_string()),
            JsonValue::Bool(false) => SqlServerInputValue::Text("0".to_string()),
            JsonValue::Number(n) => SqlServerInputValue::Text(n.to_string()),
            JsonValue::String(s) => SqlServerInputValue::Text(s.clone()),
            other => SqlServerInputValue::Text(other.to_string()),
        }
    }

    fn as_owned_text(&self) -> Option<String> {
        match self {
            SqlServerInputValue::Null => None,
            SqlServerInputValue::Text(value) => Some(value.clone()),
        }
    }

    fn is_null(&self) -> bool {
        matches!(self, SqlServerInputValue::Null)
    }
}

#[derive(Debug, Clone)]
struct SqlServerEditTarget {
    locator_columns: Vec<String>,
    /// 类型为 `datetime` 或 `smalldatetime` 的列，包括以它们为基础的别名类型。
    datetime_columns: HashSet<String>,
}

impl SqlServerEditTarget {
    /// 值都以文本传入。转换为 `datetime` 和 `smalldatetime` 时，`2024-03-04` 的月日顺序取决于登录的语言，
    /// 因此改写成不受语言影响的写法；其他类型没有这种歧义，文本列中形似日期的内容也不能改动。
    fn fix_date_order(&self, values: &mut HashMap<String, JsonValue>) {
        for column in &self.datetime_columns {
            if let Some(JsonValue::String(text)) = values.get_mut(column) {
                if let Some(fixed) = unambiguous_datetime(text) {
                    *text = fixed;
                }
            }
        }
    }
}

/// 把年份在前的日期改写成 `YYYYMMDD`，时间部分保持不变；不是这种写法时返回 `None`。
/// 用 `T` 分隔日期和时间的写法本来就没有歧义，不需要改写。
fn unambiguous_datetime(text: &str) -> Option<String> {
    let text = text.trim();
    let (date, time) = text.split_once(' ').unwrap_or((text, ""));
    let separator = date.chars().find(|c| matches!(c, '-' | '/' | '.'))?;
    let parts: Vec<_> = date.split(separator).collect();
    let [year, month, day] = parts[..] else {
        return None;
    };
    let is_number = |part: &str, digits: std::ops::RangeInclusive<usize>| {
        digits.contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit())
    };
    if !is_number(year, 4..=4) || !is_number(month, 1..=2) || !is_number(day, 1..=2) {
        return None;
    }
    let date = format!("{year}{month:0>2}{day:0>2}");
    Some(if time.is_empty() {
        date
    } else {
        format!("{date} {time}")
    })
}

const SQLSERVER_NO_ROW_LOCATOR_EDIT_ERROR: &str =
    "SQL Server 表没有主键或非过滤唯一索引，无法安全定位要修改的行";
pub(crate) const CANCEL_UNSUPPORTED: &str = "SQL Server 暂不支持取消当前查询";
const SQLSERVER_READ_ONLY_ERROR: &str =
    "当前连接为只读模式，仅允许 SELECT/WITH SELECT/SHOWPLAN 等读操作";
const SQLSERVER_VIEW_EDIT_ERROR: &str = "SQL Server 视图暂不支持通过当前入口编辑";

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
        parts.push(format!("{} {}", sqlserver_id(col), safe_order));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ORDER BY {}", parts.join(", "))
    }
}

pub async fn query_table_count(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
    where_clause: Option<String>,
    cancellation: &TableQueryCancellation,
) -> Result<u64, String> {
    let where_sql = build_where_sql(&where_clause)?;
    let count_sql = sqlserver_count_query(schema, table, &where_sql);
    let mut client = cancellation.run(get_client_with_retry(pool)).await?;
    let result = cancellation
        .run(async {
            let row = client
                .simple_query(count_sql)
                .await
                .map_err(|e| normalize_sqlserver_error("查询总数失败", e.to_string()))?
                .into_row()
                .await
                .map_err(|e| normalize_sqlserver_error("读取总数失败", e.to_string()))?;

            Ok(row
                .and_then(|row| i64_to_u64(row.get::<i64, _>("cnt")))
                .unwrap_or(0))
        })
        .await;
    client.discard_on_error(result)
}

pub async fn query_table_data(
    pool: &SqlServerPool,
    request: &TableDataRequest,
    cancellation: &TableQueryCancellation,
) -> Result<QueryResult, String> {
    let start = Instant::now();
    let (schema, table) = (request.database.as_str(), request.table.as_str());
    let where_sql = build_where_sql(&request.where_clause)?;
    let mut client = cancellation.run(get_client_with_retry(pool)).await?;
    let result = cancellation
        .run(async {
            let total = if request.skip_count == Some(true) {
                0
            } else {
                let count_sql = sqlserver_count_query(schema, table, &where_sql);
                let row = client
                    .simple_query(count_sql)
                    .await
                    .map_err(|e| normalize_sqlserver_error("查询总数失败", e.to_string()))?
                    .into_row()
                    .await
                    .map_err(|e| normalize_sqlserver_error("读取总数失败", e.to_string()))?;
                row.and_then(|row| i64_to_u64(row.get::<i64, _>("cnt")))
                    .unwrap_or(0)
            };

            let pk_cols = fetch_row_locator_columns_on_client(&mut client, schema, table).await?;
            let mut selected_columns_for_empty_result: Option<Vec<String>> = None;
            let select_part = match &request.select_columns {
                Some(cols) if !cols.is_empty() => {
                    let mut merged = cols.clone();
                    for pk in &pk_cols {
                        if !merged.iter().any(|c| c == pk) {
                            merged.push(pk.clone());
                        }
                    }
                    selected_columns_for_empty_result = Some(merged.clone());
                    merged
                        .iter()
                        .map(|c| sqlserver_id(c))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
                _ => "*".to_string(),
            };

            let order_sql = build_order_by_sql(&request.stable_sort_pairs(&pk_cols));
            let order_sql = if order_sql.is_empty() {
                if !pk_cols.is_empty() {
                    format!(
                        " ORDER BY {}",
                        pk_cols
                            .iter()
                            .map(|c| format!("{} ASC", sqlserver_id(c)))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                } else {
                    let columns = fetch_column_names_on_client(
                        &mut client,
                        schema,
                        table,
                        SORTABLE_COLUMN_FILTER,
                    )
                    .await?;
                    if columns.is_empty() {
                        String::new()
                    } else {
                        format!(
                            " ORDER BY {}",
                            columns
                                .iter()
                                .map(|c| format!("{} ASC", sqlserver_id(c)))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    }
                }
            } else {
                order_sql
            };

            let offset = request.page.saturating_sub(1) as u64 * request.page_size as u64;
            let data_sql = sqlserver_paginated_select(
                &select_part,
                schema,
                table,
                &where_sql,
                &order_sql,
                request.page_size as u64,
                offset,
            );

            let stream = client
                .simple_query(data_sql)
                .await
                .map_err(|e| normalize_sqlserver_error("查询数据失败", e.to_string()))?;
            let (mut columns, rows) = collect_query_stream(stream).await?;

            if columns.is_empty() && rows.is_empty() {
                columns = match selected_columns_for_empty_result {
                    Some(cols) => cols,
                    None => fetch_column_names_on_client(&mut client, schema, table, "").await?,
                };
                ResultBudget::default().add_columns(&columns)?;
            }

            Ok(QueryResult {
                columns,
                rows,
                total,
                execution_time_ms: start.elapsed().as_millis() as u64,
            })
        })
        .await;
    client.discard_on_error(result)
}

/// 执行前登记，使执行中的取消得到明确的不支持提示。
pub async fn execute_script(
    pool: &SqlServerPool,
    script: &SqlScript,
    execution: Option<SqlExecution<'_>>,
) -> Result<ScriptOutcome, String> {
    if let Some(rejected) = script.reject_first(
        sqlserver_sql_editor_allowed_on_read_only_connection,
        SQLSERVER_READ_ONLY_ERROR,
    ) {
        return Ok(rejected);
    }
    run_registered(
        execution,
        RunningQuery::Unsupported(CANCEL_UNSUPPORTED),
        run_script(pool, script),
    )
    .await
}

async fn run_script(pool: &SqlServerPool, script: &SqlScript) -> Result<ScriptOutcome, String> {
    // 除了只有查询的脚本，结束后都关闭连接，使 USE、SET、临时表等会话状态随之消失。
    let queries_only = script
        .statements
        .iter()
        .all(|sql| SQLSERVER_DIALECT.leaves_session_unchanged(sql));
    let mut client = get_client_with_retry(pool).await?;
    let mut error = None;
    if !queries_only {
        // 默认情况下，约束冲突等错误只终止当前语句，服务器会继续执行批次中的后续语句，
        // 例如归档失败后仍然删除原数据。开启后与其他引擎一样，遇到错误即停止。
        error = drain_simple_query(&mut client, "SET XACT_ABORT ON", "设置会话选项失败")
            .await
            .err();
    }
    let mut in_transaction = false;
    if error.is_none() {
        for sql in &script.statements {
            let result = match script.stop.check() {
                Ok(()) => run_batch(&mut client, sql, script, &mut in_transaction).await,
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                error = Some(e);
                break;
            }
        }
    }

    if in_transaction {
        // 超时或失败时随后关闭连接，服务器同样会回滚。
        let _ = tokio::time::timeout(
            TRANSACTION_CHECK_BUDGET,
            drain_simple_query(
                &mut client,
                "IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION",
                "回滚事务失败",
            ),
        )
        .await;
    }
    if error.is_some() || !queries_only {
        drop(client.take());
    }
    Ok(ScriptOutcome {
        error,
        transaction: if in_transaction {
            TransactionEnd::RolledBack
        } else {
            TransactionEnd::Closed
        },
    })
}

/// 执行一个批次并回传其中的每个结果集；相邻的写语句合并为一个结果，影响行数相加。
/// `in_transaction` 随批次中事务的开始和结束更新，被服务器因出错而回滚的事务仍算作遗留。
///
/// 以批处理而非 sp_executesql 执行：后者结束时会删除临时表、还原 USE 和 SET，
/// 并在事务数变化时报错误 266。
async fn run_batch(
    client: &mut SqlServerPooledConnection<'_>,
    sql: &str,
    script: &SqlScript,
    in_transaction: &mut bool,
) -> Result<(), String> {
    if script.read_only && !sqlserver_sql_editor_allowed_on_read_only_connection(sql) {
        return Err(SQLSERVER_READ_ONLY_ERROR.to_string());
    }
    let mut results = StatementResults::new(&script.on_result);
    let result = read_batch(client, sql, &mut results, in_transaction).await;
    // 出错的语句没有结果，此前的结果后面仍有内容。
    results.send_pending(result.is_err());
    result
}

async fn read_batch(
    client: &mut SqlServerPooledConnection<'_>,
    sql: &str,
    results: &mut StatementResults<'_>,
    in_transaction: &mut bool,
) -> Result<(), String> {
    let failed =
        |e: tiberius::error::Error| normalize_sqlserver_error("执行 SQL 失败", e.to_string());
    let writes = SQLSERVER_DIALECT.batch_contains_write(sql);
    let mut stream = client.batch(sql).await.map_err(failed)?;
    let mut query: Option<(Vec<String>, Vec<Vec<JsonValue>>, ResultBudget)> = None;
    let mut affected: Option<u64> = None;
    let mut reported_write = false;
    let mut errored = false;
    // 出错前执行完的非查询语句，如 DDL。
    let mut completed = false;
    let end = loop {
        let item = match stream.try_next().await {
            Ok(Some(item)) => item,
            Ok(None) => break Ok(()),
            Err(e) => break Err(failed(e)),
        };
        match item {
            BatchItem::Columns(columns) => {
                if let Some(affected) = affected.take() {
                    reported_write = true;
                    results.push_affected(affected)?;
                }
                let columns: Vec<_> = columns.iter().map(|c| c.name().to_string()).collect();
                let mut budget = ResultBudget::default();
                budget.add_columns(&columns)?;
                query = Some((columns, Vec::new(), budget));
            }
            BatchItem::Row(row) => {
                if let Some((_, rows, budget)) = &mut query {
                    let values = row_to_json(&row);
                    budget.add_row(&values)?;
                    rows.push(values);
                }
            }
            BatchItem::Done { rows, select } => {
                if let Some((columns, rows, _)) = query.take() {
                    results.push_rows(columns, rows)?;
                }
                // `SELECT @x = ...` 也报告行数，但没有写入。
                if !select {
                    completed |= !errored;
                    if let Some(rows) = rows {
                        affected = Some(affected.unwrap_or(0) + rows);
                    }
                }
            }
            BatchItem::Error => {
                query = None;
                errored = true;
            }
            BatchItem::BeginTransaction => *in_transaction = true,
            BatchItem::CommitTransaction => *in_transaction = false,
            BatchItem::RollbackTransaction => *in_transaction &= errored,
        }
    };
    // DDL、存储过程等写入不报告行数，也要回传结果，使元数据缓存失效。
    let unreported_write = writes && !reported_write && (end.is_ok() || completed);
    if affected.is_some() || unreported_write || (end.is_ok() && results.is_empty()) {
        results.push_affected(affected.unwrap_or(0))?;
    }
    end
}

async fn materialize_limited_sql(
    client: &mut SqlServerPooledConnection<'_>,
    sql: &str,
    start: Instant,
) -> Result<SqlExecuteResult, String> {
    let mut stream = client
        .simple_query(sql)
        .await
        .map_err(|e| normalize_sqlserver_error("执行查询失败", e.to_string()))?;

    let columns = stream
        .columns()
        .await
        .map_err(|e| normalize_sqlserver_error("读取查询列失败", e.to_string()))?
        .map(|columns| {
            columns
                .iter()
                .map(|column| column.name().to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut budget = ResultBudget::default();
    budget.add_columns(&columns)?;

    let mut rows = Vec::new();
    let mut row_stream = stream.into_row_stream();
    while let Some(row) = row_stream
        .try_next()
        .await
        .map_err(|e| normalize_sqlserver_error("读取查询结果失败", e.to_string()))?
    {
        let values = row_to_json(&row);
        budget.add_row(&values)?;
        rows.push(values);
    }

    let elapsed = start.elapsed().as_millis() as u64;
    let row_count = rows.len();
    Ok(SqlExecuteResult {
        result_type: "select".to_string(),
        columns: Some(columns),
        rows: Some(rows),
        affected_rows: None,
        message: format!("返回 {} 行 (耗时 {}ms)", row_count, elapsed),
        execution_time_ms: elapsed,
        has_more: false,
    })
}

fn row_to_json(row: &Row) -> Vec<JsonValue> {
    row.cells()
        .map(|(_, value)| sqlserver_column_data_to_json(value))
        .collect()
}

pub(crate) fn sql_completion_metadata_sql(schema: &str) -> String {
    format!(
        "SELECT o.name AS table_name, \
                c.name AS column_name, \
                ty.name AS type_name, \
                CAST(c.max_length AS int) AS max_length, \
                CAST(c.precision AS int) AS precision_value, \
                CAST(c.scale AS int) AS scale_value, \
                CAST(COALESCE(ty.is_user_defined, 0) AS bit) AS is_user_defined \
         FROM sys.objects o \
         JOIN sys.schemas s ON s.schema_id = o.schema_id \
         LEFT JOIN sys.columns c ON c.object_id = o.object_id \
         LEFT JOIN sys.types ty ON ty.user_type_id = c.user_type_id \
         WHERE s.name = N{} \
           AND o.type IN ('U', 'V') \
           AND o.is_ms_shipped = 0 \
         ORDER BY o.name, c.column_id",
        sqlserver_str(schema)
    )
}

pub async fn get_sql_completion_metadata(
    pool: &SqlServerPool,
    database: Option<String>,
) -> Result<SqlCompletionMetadata, String> {
    let databases = list_schemas(pool).await?;
    let Some(schema) = database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return Ok(SqlCompletionMetadata {
            databases,
            tables: Vec::new(),
            columns: Vec::new(),
        });
    };

    let mut client = get_client_with_retry(pool).await?;
    let rows = client
        .simple_query(sql_completion_metadata_sql(&schema))
        .await
        .map_err(|e| normalize_sqlserver_error("查询 SQL 补全元数据失败", e.to_string()))?
        .into_first_result()
        .await
        .map_err(|e| normalize_sqlserver_error("读取 SQL 补全元数据失败", e.to_string()))?;

    let mut seen_tables = BTreeSet::new();
    let mut tables = Vec::new();
    let mut columns = Vec::new();

    for row in rows {
        let table_name = row_string(&row, "table_name");
        if table_name.is_empty() {
            continue;
        }
        if seen_tables.insert(table_name.clone()) {
            tables.push(SqlCompletionTable {
                name: table_name.clone(),
            });
        }
        let Some(column_name) = row.get::<&str, _>("column_name").map(str::to_string) else {
            continue;
        };
        let data_type = row.get::<&str, _>("type_name").map(|type_name| {
            format_sqlserver_column_type(
                type_name,
                row.get::<i32, _>("max_length"),
                row.get::<i32, _>("precision_value"),
                row.get::<i32, _>("scale_value"),
                row.get::<bool, _>("is_user_defined").unwrap_or(false),
            )
        });
        columns.push(SqlCompletionColumn {
            table: table_name,
            name: column_name,
            data_type,
        });
    }

    Ok(SqlCompletionMetadata {
        databases,
        tables,
        columns,
    })
}

pub(crate) fn session_info_sql() -> &'static str {
    "SELECT CONVERT(nvarchar(max), @@VERSION) AS version, \
            CONVERT(nvarchar(256), @@SERVERNAME) AS hostname, \
            DB_NAME() AS database_name, \
            SCHEMA_NAME() AS default_schema, \
            CAST(@@SPID AS bigint) AS connection_id, \
            CAST(CASE WHEN DATABASEPROPERTYEX(DB_NAME(), 'Updateability') = 'READ_ONLY' THEN 1 ELSE 0 END AS bit) AS server_read_only, \
            CONVERT(nvarchar(16), DATENAME(TzOffset, SYSDATETIMEOFFSET())) AS time_zone"
}

pub(crate) fn grant_write_capable_sql() -> &'static str {
    "SELECT CAST(CASE WHEN EXISTS ( \
                SELECT 1 \
                FROM fn_my_permissions(NULL, 'DATABASE') \
                WHERE permission_name IN ( \
                    'ALTER', 'CONTROL', 'CREATE TABLE', 'CREATE VIEW', 'CREATE PROCEDURE', \
                    'DELETE', 'EXECUTE', 'INSERT', 'REFERENCES', 'TAKE OWNERSHIP', 'UPDATE' \
                ) \
            ) THEN 1 ELSE 0 END AS bit) AS grant_write_capable"
}

pub async fn get_session_info(
    pool: &SqlServerPool,
    _database: Option<String>,
    read_only: bool,
) -> Result<SessionInfo, String> {
    let mut client = get_client_with_retry(pool).await?;
    let row = client
        .simple_query(session_info_sql())
        .await
        .map_err(|e| normalize_sqlserver_error("读取会话信息失败", e.to_string()))?
        .into_row()
        .await
        .map_err(|e| normalize_sqlserver_error("解析会话信息失败", e.to_string()))?
        .ok_or_else(|| "无法读取 SQL Server 会话信息".to_string())?;

    let server_read_only = read_only || row.get::<bool, _>("server_read_only").unwrap_or(false);
    let grant_write_capable = if server_read_only {
        false
    } else {
        fetch_grant_write_capable(&mut client).await
    };

    Ok(SessionInfo {
        version: row_string(&row, "version"),
        hostname: row_string(&row, "hostname"),
        server_read_only,
        max_execution_time_ms: 0,
        time_zone: row_string(&row, "time_zone"),
        database: row
            .get::<&str, _>("database_name")
            .map(str::to_string)
            .filter(|s| !s.is_empty()),
        default_schema: row
            .get::<&str, _>("default_schema")
            .map(str::to_string)
            .filter(|s| !s.is_empty()),
        connection_id: row
            .get::<i64, _>("connection_id")
            .and_then(|v| u64::try_from(v).ok())
            .unwrap_or(0),
        grant_write_capable,
    })
}

async fn fetch_grant_write_capable(client: &mut SqlServerPooledConnection<'_>) -> bool {
    let row = match client.simple_query(grant_write_capable_sql()).await {
        Ok(stream) => match stream.into_row().await {
            Ok(row) => row,
            Err(_) => return true,
        },
        Err(_) => return true,
    };
    row.and_then(|row| row.get::<bool, _>("grant_write_capable"))
        .unwrap_or(true)
}

#[cfg(test)]
pub(crate) fn build_showplan_text_sql(sql: &str) -> String {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    format!(
        "SET SHOWPLAN_TEXT ON;\n{};\nSET SHOWPLAN_TEXT OFF;",
        trimmed
    )
}

pub async fn explain_sql_on_pool(
    pool: &SqlServerPool,
    sql: &str,
    analyze: bool,
    start: Instant,
) -> Result<SqlExecuteResult, String> {
    if analyze {
        return Err("SQL Server 暂不支持 EXPLAIN ANALYZE".to_string());
    }

    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Err("SQL 语句不能为空".to_string());
    }

    let mut client = get_client_with_retry(pool).await?;
    let open_result =
        drain_simple_query(&mut client, "SET SHOWPLAN_TEXT ON", "开启执行计划失败").await;
    client.discard_on_error(open_result)?;
    let result = materialize_limited_sql(&mut client, trimmed, start).await;
    // 结果读取失败时立即关闭连接；发送 OFF 会先排空超限查询的剩余结果。
    let result = client.discard_on_error(result)?;
    let close_result =
        drain_simple_query(&mut client, "SET SHOWPLAN_TEXT OFF", "关闭执行计划失败").await;
    client.discard_on_error(close_result)?;
    Ok(result)
}

async fn drain_simple_query(
    client: &mut SqlServerPooledConnection<'_>,
    sql: &str,
    context: &str,
) -> Result<(), String> {
    client
        .simple_query(sql)
        .await
        .map_err(|e| normalize_sqlserver_error(context, e.to_string()))?
        .into_results()
        .await
        .map_err(|e| normalize_sqlserver_error(context, e.to_string()))?;
    Ok(())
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

/// 只保留可以用于 ORDER BY 的列。别名类型按其基础类型判断；CLR 类型只有按字节有序的才能排序，
/// 例如 hierarchyid 可以，geography 和 geometry 不行。json 与 vector 从 SQL Server 2025 开始提供。
const SORTABLE_COLUMN_FILTER: &str = " AND COALESCE(TYPE_NAME(c.system_type_id), N'') NOT IN \
        (N'text', N'ntext', N'image', N'xml', N'json') \
      AND COALESCE(TYPE_NAME(c.user_type_id), N'') <> N'vector' \
      AND (c.system_type_id <> 240 OR EXISTS ( \
        SELECT 1 FROM sys.assembly_types at \
        WHERE at.user_type_id = c.user_type_id AND at.is_binary_ordered = 1))";

/// 别名类型按其基础类型判断。
const DATETIME_COLUMN_FILTER: &str =
    " AND TYPE_NAME(c.system_type_id) IN (N'datetime', N'smalldatetime')";

/// `filter` 是追加在 WHERE 后的条件，空字符串表示全部列。
async fn fetch_column_names_on_client(
    client: &mut SqlServerPooledConnection<'_>,
    schema: &str,
    table: &str,
    filter: &str,
) -> Result<Vec<String>, String> {
    let sql = format!(
        "SELECT c.name \
         FROM sys.columns c \
         JOIN sys.objects o ON o.object_id = c.object_id \
         JOIN sys.schemas s ON s.schema_id = o.schema_id \
         WHERE s.name = N{} AND o.name = N{} AND o.type IN ('U', 'V'){} \
         ORDER BY c.column_id",
        sqlserver_str(schema),
        sqlserver_str(table),
        filter
    );
    let rows = client
        .simple_query(sql)
        .await
        .map_err(|e| normalize_sqlserver_error("获取列信息失败", e.to_string()))?
        .into_first_result()
        .await
        .map_err(|e| normalize_sqlserver_error("读取列信息失败", e.to_string()))?;
    Ok(rows
        .iter()
        .filter_map(|row| row.get::<&str, _>("name").map(str::to_string))
        .collect())
}

async fn ensure_editable_table_on_client(
    client: &mut SqlServerPooledConnection<'_>,
    schema: &str,
    table: &str,
) -> Result<SqlServerEditTarget, String> {
    // type 是 char(2)，不去掉补齐的空格会得到 "U "。
    let object_sql = format!(
        "SELECT RTRIM(o.type) AS type \
         FROM sys.objects o \
         JOIN sys.schemas s ON s.schema_id = o.schema_id \
         WHERE s.name = N{} AND o.name = N{} AND o.type IN ('U', 'V')",
        sqlserver_str(schema),
        sqlserver_str(table)
    );
    let object_row = client
        .simple_query(object_sql)
        .await
        .map_err(|e| normalize_sqlserver_error("查询表类型失败", e.to_string()))?
        .into_row()
        .await
        .map_err(|e| normalize_sqlserver_error("读取表类型失败", e.to_string()))?;
    let object_type = object_row
        .as_ref()
        .and_then(|row| row.get::<&str, _>("type"))
        .unwrap_or("");
    if object_type == "V" {
        return Err(SQLSERVER_VIEW_EDIT_ERROR.to_string());
    }
    if object_type != "U" {
        return Err(format!("SQL Server 表 `{}`.`{}` 不存在", schema, table));
    }

    let rows = client
        .simple_query(row_locator_sql(schema, table))
        .await
        .map_err(|e| normalize_sqlserver_error("查询行定位键信息失败", e.to_string()))?
        .into_first_result()
        .await
        .map_err(|e| normalize_sqlserver_error("读取行定位键信息失败", e.to_string()))?;

    let mut grouped: BTreeMap<i32, (bool, Vec<(i32, String)>)> = BTreeMap::new();
    for row in rows {
        let Some(index_id) = row.get::<i32, _>("index_id") else {
            continue;
        };
        let is_primary = row.get::<bool, _>("is_primary_key").unwrap_or(false);
        let key_ordinal = row.get::<i32, _>("key_ordinal").unwrap_or(0);
        let column = row_string(&row, "name");
        if column.is_empty() || key_ordinal <= 0 {
            continue;
        }
        let entry = grouped.entry(index_id).or_insert((is_primary, Vec::new()));
        entry.0 = entry.0 || is_primary;
        entry.1.push((key_ordinal, column));
    }

    let mut candidates = grouped
        .into_values()
        .map(|(is_primary, mut cols)| {
            cols.sort_by_key(|(ordinal, _)| *ordinal);
            (
                is_primary,
                cols.into_iter()
                    .map(|(_, column)| column)
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, cols)| !cols.is_empty())
        .collect::<Vec<_>>();
    candidates.sort_by_key(|(is_primary, cols)| {
        (
            if *is_primary { 0 } else { 1 },
            cols.first().cloned().unwrap_or_default(),
        )
    });

    let Some((_, locator_columns)) = candidates.into_iter().next() else {
        return Err(SQLSERVER_NO_ROW_LOCATOR_EDIT_ERROR.to_string());
    };
    let datetime_columns =
        fetch_column_names_on_client(client, schema, table, DATETIME_COLUMN_FILTER)
            .await?
            .into_iter()
            .collect();

    Ok(SqlServerEditTarget {
        locator_columns,
        datetime_columns,
    })
}

async fn fetch_row_locator_columns_on_client(
    client: &mut SqlServerPooledConnection<'_>,
    schema: &str,
    table: &str,
) -> Result<Vec<String>, String> {
    let rows = client
        .simple_query(row_locator_sql(schema, table))
        .await
        .map_err(|e| normalize_sqlserver_error("查询行定位键信息失败", e.to_string()))?
        .into_first_result()
        .await
        .map_err(|e| normalize_sqlserver_error("读取行定位键信息失败", e.to_string()))?;

    let mut grouped: BTreeMap<i32, (bool, Vec<(i32, String)>)> = BTreeMap::new();
    for row in rows {
        let Some(index_id) = row.get::<i32, _>("index_id") else {
            continue;
        };
        let is_primary = row.get::<bool, _>("is_primary_key").unwrap_or(false);
        let key_ordinal = row.get::<i32, _>("key_ordinal").unwrap_or(0);
        let column = row_string(&row, "name");
        if column.is_empty() || key_ordinal <= 0 {
            continue;
        }
        let entry = grouped.entry(index_id).or_insert((is_primary, Vec::new()));
        entry.0 = entry.0 || is_primary;
        entry.1.push((key_ordinal, column));
    }
    let mut candidates = grouped
        .into_values()
        .map(|(is_primary, mut cols)| {
            cols.sort_by_key(|(ordinal, _)| *ordinal);
            (
                is_primary,
                cols.into_iter()
                    .map(|(_, column)| column)
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, cols)| !cols.is_empty())
        .collect::<Vec<_>>();
    candidates.sort_by_key(|(is_primary, cols)| {
        (
            if *is_primary { 0 } else { 1 },
            cols.first().cloned().unwrap_or_default(),
        )
    });
    Ok(candidates
        .into_iter()
        .next()
        .map(|(_, cols)| cols)
        .unwrap_or_default())
}

fn row_locator_sql(schema: &str, table: &str) -> String {
    format!(
        "SELECT CAST(i.index_id AS int) AS index_id, \
                CAST(i.is_primary_key AS bit) AS is_primary_key, \
                CAST(ic.key_ordinal AS int) AS key_ordinal, \
                c.name \
         FROM sys.indexes i \
         JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
         JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
         JOIN sys.objects o ON o.object_id = i.object_id \
         JOIN sys.schemas s ON s.schema_id = o.schema_id \
         WHERE s.name = N{} AND o.name = N{} AND o.type = 'U' \
           AND ic.is_included_column = 0 \
           AND NOT EXISTS ( \
             SELECT 1 \
             FROM sys.index_columns ic2 \
             JOIN sys.columns c2 ON c2.object_id = ic2.object_id AND c2.column_id = ic2.column_id \
             WHERE ic2.object_id = i.object_id AND ic2.index_id = i.index_id \
               AND ic2.is_included_column = 0 AND c2.is_computed = 1 \
           ) \
           AND (i.is_primary_key = 1 OR (i.is_unique = 1 AND i.has_filter = 0 AND i.is_disabled = 0 AND i.is_hypothetical = 0)) \
         ORDER BY CASE WHEN i.is_primary_key = 1 THEN 0 ELSE 1 END, i.index_id, ic.key_ordinal",
        sqlserver_str(schema),
        sqlserver_str(table)
    )
}

pub async fn fetch_edit_locator(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
) -> Result<Vec<String>, String> {
    let mut client = get_client_with_retry(pool).await?;
    Ok(ensure_editable_table_on_client(&mut client, schema, table)
        .await?
        .locator_columns)
}

fn map_entries(values: &HashMap<String, JsonValue>) -> Vec<(String, SqlServerInputValue)> {
    values
        .iter()
        .map(|(k, v)| (k.clone(), SqlServerInputValue::from_json(v)))
        .collect()
}

fn ordered_locator_entries(
    locator_columns: &[String],
    values: &HashMap<String, JsonValue>,
    missing_message: &str,
) -> Result<Vec<(String, SqlServerInputValue)>, String> {
    if locator_columns.is_empty() {
        return Err(SQLSERVER_NO_ROW_LOCATOR_EDIT_ERROR.to_string());
    }
    if locator_columns
        .iter()
        .any(|column| !values.contains_key(column))
    {
        return Err(missing_message.to_string());
    }
    Ok(locator_columns
        .iter()
        .map(|column| {
            (
                column.clone(),
                SqlServerInputValue::from_json(values.get(column).expect("locator checked")),
            )
        })
        .collect())
}

fn map_locator_rows(
    locator_columns: &[String],
    rows: &[HashMap<String, JsonValue>],
) -> Result<Vec<Vec<(String, SqlServerInputValue)>>, String> {
    if rows.is_empty() {
        return Err("没有提供要删除的行".to_string());
    }
    rows.iter()
        .map(|row| ordered_locator_entries(locator_columns, row, "存在主键信息不完整的行"))
        .collect()
}

/// 一条语句最多 2100 个参数，其中两个由 sp_executesql 自身占用。
const MAX_STATEMENT_PARAMS: usize = 2098;

/// 按参数上限把定位行分批；NULL 不占参数，这里仍按占用计算。
fn locator_batches<'a>(
    locator_columns: &[String],
    rows: &'a [Vec<(String, SqlServerInputValue)>],
) -> std::slice::Chunks<'a, Vec<(String, SqlServerInputValue)>> {
    rows.chunks(MAX_STATEMENT_PARAMS / locator_columns.len())
}

pub fn build_insert_statement(
    schema: &str,
    table: &str,
    entries: &[(String, SqlServerInputValue)],
) -> (String, Vec<SqlServerInputValue>) {
    if entries.is_empty() {
        let sql = format!(
            "INSERT INTO {}.{} DEFAULT VALUES",
            sqlserver_id(schema),
            sqlserver_id(table)
        );
        return (sql, Vec::new());
    }
    let cols_sql = entries
        .iter()
        .map(|(column, _)| sqlserver_id(column))
        .collect::<Vec<_>>()
        .join(", ");
    let placeholders = (1..=entries.len())
        .map(|idx| format!("@P{}", idx))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "INSERT INTO {}.{} ({}) VALUES ({})",
        sqlserver_id(schema),
        sqlserver_id(table),
        cols_sql,
        placeholders
    );
    let params = entries.iter().map(|(_, v)| v.clone()).collect();
    (sql, params)
}

pub fn build_update_statement(
    schema: &str,
    table: &str,
    primary_keys: &[(String, SqlServerInputValue)],
    updates: &[(String, SqlServerInputValue)],
) -> (String, Vec<SqlServerInputValue>) {
    let mut idx = 1usize;
    let mut params = Vec::with_capacity(updates.len() + primary_keys.len());

    let set_parts = updates
        .iter()
        .map(|(column, value)| {
            let part = format!("{} = @P{}", sqlserver_id(column), idx);
            idx += 1;
            params.push(value.clone());
            part
        })
        .collect::<Vec<_>>();
    let where_parts = primary_keys
        .iter()
        .map(|(column, value)| {
            if value.is_null() {
                format!("{} IS NULL", sqlserver_id(column))
            } else {
                let part = format!("{} = @P{}", sqlserver_id(column), idx);
                idx += 1;
                params.push(value.clone());
                part
            }
        })
        .collect::<Vec<_>>();

    (
        format!(
            "UPDATE {}.{} SET {} WHERE {}",
            sqlserver_id(schema),
            sqlserver_id(table),
            set_parts.join(", "),
            where_parts.join(" AND ")
        ),
        params,
    )
}

pub fn build_delete_statement(
    schema: &str,
    table: &str,
    rows: &[Vec<(String, SqlServerInputValue)>],
) -> (String, Vec<SqlServerInputValue>) {
    let first_row = rows.first().expect("primary key rows must not be empty");
    let mut idx = 1usize;
    let mut params = Vec::new();

    let where_sql = if first_row.len() == 1 && rows.iter().all(|row| !row[0].1.is_null()) {
        let primary_key_column = &first_row[0].0;
        let placeholders = rows
            .iter()
            .map(|row| {
                let placeholder = format!("@P{}", idx);
                idx += 1;
                params.push(row[0].1.clone());
                placeholder
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!("{} IN ({})", sqlserver_id(primary_key_column), placeholders)
    } else {
        build_or_locator_predicate(rows, &mut idx, &mut params)
    };

    (
        format!(
            "DELETE FROM {}.{} WHERE {}",
            sqlserver_id(schema),
            sqlserver_id(table),
            where_sql
        ),
        params,
    )
}

fn build_or_locator_predicate(
    rows: &[Vec<(String, SqlServerInputValue)>],
    idx: &mut usize,
    params: &mut Vec<SqlServerInputValue>,
) -> String {
    rows.iter()
        .map(|row| {
            let parts = row
                .iter()
                .map(|(column, value)| {
                    if value.is_null() {
                        format!("{} IS NULL", sqlserver_id(column))
                    } else {
                        let part = format!("{} = @P{}", sqlserver_id(column), *idx);
                        *idx += 1;
                        params.push(value.clone());
                        part
                    }
                })
                .collect::<Vec<_>>()
                .join(" AND ");
            format!("({})", parts)
        })
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// 执行单条语句并返回它自己的影响行数。触发器内语句的计数先于语句本身返回，不能累加，
/// 否则会掩盖被跳过的目标行。
async fn execute_with_text_params(
    client: &mut SqlServerPooledConnection<'_>,
    sql: &str,
    values: &[SqlServerInputValue],
) -> Result<u64, String> {
    let owned: Vec<Option<String>> = values.iter().map(|v| v.as_owned_text()).collect();
    let params: Vec<&dyn tiberius::ToSql> = owned
        .iter()
        .map(|opt| opt as &dyn tiberius::ToSql)
        .collect();
    client
        .execute(sql, &params)
        .await
        .map(|result| result.rows_affected().last().copied().unwrap_or(0))
        .map_err(|e| normalize_sqlserver_error("执行写操作失败", e.to_string()))
}

pub async fn insert_row(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
    mut values: HashMap<String, JsonValue>,
) -> Result<u64, String> {
    let mut client = get_client_with_retry(pool).await?;
    let target = ensure_editable_table_on_client(&mut client, schema, table).await?;
    target.fix_date_order(&mut values);
    let entries = map_entries(&values);
    let (sql, params) = build_insert_statement(schema, table, &entries);
    execute_with_text_params(&mut client, &sql, &params).await
}

pub async fn update_row(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
    mut primary_keys: HashMap<String, JsonValue>,
    mut updates: HashMap<String, JsonValue>,
) -> Result<u64, String> {
    if updates.is_empty() {
        return Err("没有提供要更新的数据".to_string());
    }
    if primary_keys.is_empty() {
        return Err("没有提供主键信息".to_string());
    }
    let mut client = get_client_with_retry(pool).await?;
    let target = ensure_editable_table_on_client(&mut client, schema, table).await?;
    target.fix_date_order(&mut primary_keys);
    target.fix_date_order(&mut updates);
    let pk_entries = ordered_locator_entries(
        &target.locator_columns,
        &primary_keys,
        "存在缺少主键信息的行",
    )?;
    let upd_entries = map_entries(&updates);
    let (sql, params) = build_update_statement(schema, table, &pk_entries, &upd_entries);
    execute_with_text_params(&mut client, &sql, &params).await
}

#[derive(Debug)]
struct SqlServerBatchUpdateStatement {
    sql: String,
    params: Vec<SqlServerInputValue>,
    validation_sql: String,
    validation_params: Vec<SqlServerInputValue>,
    expected_matches: Option<usize>,
}

fn prepare_batch_update_statements(
    schema: &str,
    table: &str,
    locator_columns: &[String],
    rows: &[SqlServerRowUpdate],
) -> Result<Vec<SqlServerBatchUpdateStatement>, String> {
    if locator_columns.is_empty() {
        return Err(SQLSERVER_NO_ROW_LOCATOR_EDIT_ERROR.to_string());
    }
    Ok(build_batch_update_statements(
        BatchDialect::SqlServer,
        schema,
        table,
        locator_columns,
        rows,
    )?
    .into_iter()
    .map(|statement| SqlServerBatchUpdateStatement {
        sql: statement.sql,
        params: statement
            .params
            .iter()
            .map(SqlServerInputValue::from_json)
            .collect(),
        expected_matches: statement.expected_matches,
        validation_sql: statement.validation_sql,
        validation_params: statement
            .validation_params
            .iter()
            .map(SqlServerInputValue::from_json)
            .collect(),
    })
    .collect())
}

fn register_batch_update_target(
    seen: &mut HashSet<String>,
    identity: String,
    matches: i32,
) -> Result<(), String> {
    if matches > 1 || !seen.insert(identity) {
        return Err("批量更新存在重复目标行".to_string());
    }
    Ok(())
}

fn validate_batch_update_target_count(
    expected: Option<usize>,
    actual: usize,
) -> Result<(), String> {
    if expected.is_some_and(|expected| expected != actual) {
        return Err("待更新行已变更，请刷新数据后重试".to_string());
    }
    Ok(())
}

async fn validate_batch_update_targets(
    client: &mut SqlServerPooledConnection<'_>,
    statement: &SqlServerBatchUpdateStatement,
    seen: &mut HashSet<String>,
) -> Result<u64, String> {
    let owned: Vec<Option<String>> = statement
        .validation_params
        .iter()
        .map(SqlServerInputValue::as_owned_text)
        .collect();
    let params: Vec<&dyn tiberius::ToSql> = owned
        .iter()
        .map(|value| value as &dyn tiberius::ToSql)
        .collect();
    let targets = client
        .query(&statement.validation_sql, &params)
        .await
        .map_err(|err| normalize_sqlserver_error("校验批量更新目标失败", err.to_string()))?
        .into_first_result()
        .await
        .map_err(|err| normalize_sqlserver_error("读取批量更新目标失败", err.to_string()))?;
    let matched = targets.len();
    validate_batch_update_target_count(statement.expected_matches, matched)?;
    for row in targets {
        let identity = row
            .try_get::<&str, _>(0)
            .map_err(|err| normalize_sqlserver_error("读取批量更新定位键失败", err.to_string()))?
            .ok_or("批量更新目标缺少定位键")?;
        let matches = row
            .try_get::<i32, _>(1)
            .map_err(|err| normalize_sqlserver_error("读取批量更新匹配数失败", err.to_string()))?
            .ok_or("批量更新目标缺少匹配数")?;
        register_batch_update_target(seen, identity.to_string(), matches)?;
    }
    Ok(matched as u64)
}

pub async fn batch_update_rows(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
    mut rows: Vec<SqlServerRowUpdate>,
) -> Result<u64, String> {
    if rows.is_empty() {
        return Err("没有提供要更新的数据".to_string());
    }
    for row in &rows {
        if row.updates.is_empty() {
            return Err("存在没有更新内容的行".to_string());
        }
        if row.primary_keys.is_empty() {
            return Err("存在缺少主键信息的行".to_string());
        }
    }

    let mut client = get_client_with_retry(pool).await?;
    let target = ensure_editable_table_on_client(&mut client, schema, table).await?;
    for row in &mut rows {
        target.fix_date_order(&mut row.primary_keys);
        target.fix_date_order(&mut row.updates);
    }
    let statements =
        prepare_batch_update_statements(schema, table, &target.locator_columns, &rows)?;
    drain_simple_query(&mut client, "BEGIN TRANSACTION", "开启事务失败").await?;

    let result = async {
        let mut seen = HashSet::new();
        let mut matched = 0;
        // 分块完成所有目标校验后才开始写入，避免后续分组才发现重复目标。
        for statement in &statements {
            matched += validate_batch_update_targets(&mut client, statement, &mut seen).await?;
        }

        for statement in &statements {
            execute_with_text_params(&mut client, &statement.sql, &statement.params).await?;
        }
        // 语句报告的影响行数会混入触发器内的语句，因此返回校验时锁定的目标行数。
        Ok::<u64, String>(matched)
    }
    .await;

    finish_transaction(&mut client, result, "批量更新").await
}

/// 成功时提交，失败时回滚；无法确认事务已结束时关闭连接。`action` 用于错误提示。
async fn finish_transaction(
    client: &mut SqlServerPooledConnection<'_>,
    result: Result<u64, String>,
    action: &str,
) -> Result<u64, String> {
    match result {
        Ok(affected) => {
            if let Err(err) = drain_simple_query(client, "COMMIT TRANSACTION", "提交事务失败").await
            {
                let _ = drain_simple_query(
                    client,
                    "IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION",
                    "回滚事务失败",
                )
                .await;
                // 连接中断可能发生在服务端提交之后，不能声称没有提交。
                drop(client.inner.take());
                return Err(format!("{action}提交失败，请刷新数据确认提交结果: {err}"));
            }
            Ok(affected)
        }
        Err(err) => {
            if let Err(rollback_err) = drain_simple_query(
                client,
                "IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION",
                "回滚事务失败",
            )
            .await
            {
                drop(client.inner.take());
                return Err(format!(
                    "{action}失败，回滚失败后已关闭连接: {err}; {rollback_err}"
                ));
            }
            Err(format!("{action}失败，已回滚（未提交任何修改）: {err}"))
        }
    }
}

/// 行数超过参数上限时分批删除，各批在同一事务中，要么全部删除，要么全部保留。
pub async fn delete_rows(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
    mut primary_keys: Vec<HashMap<String, JsonValue>>,
) -> Result<u64, String> {
    let mut client = get_client_with_retry(pool).await?;
    let target = ensure_editable_table_on_client(&mut client, schema, table).await?;
    for keys in &mut primary_keys {
        target.fix_date_order(keys);
    }
    let rows = map_locator_rows(&target.locator_columns, &primary_keys)?;
    drain_simple_query(&mut client, "BEGIN TRANSACTION", "开启事务失败").await?;

    let result = async {
        let mut deleted = 0;
        for batch in locator_batches(&target.locator_columns, &rows) {
            let (sql, params) = build_delete_statement(schema, table, batch);
            deleted += execute_with_text_params(&mut client, &sql, &params).await?;
        }
        Ok(deleted)
    }
    .await;
    finish_transaction(&mut client, result, "删除").await
}

pub async fn query_full_rows(
    pool: &SqlServerPool,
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

/// 行数超过参数上限时分批读取并合并，所有批次共用一份结果预算。
pub async fn query_full_rows_by_primary_keys(
    pool: &SqlServerPool,
    schema: &str,
    table: &str,
    mut primary_keys: Vec<HashMap<String, JsonValue>>,
) -> Result<QueryResult, String> {
    let start = Instant::now();
    let mut client = get_client_with_retry(pool).await?;
    let target = ensure_editable_table_on_client(&mut client, schema, table).await?;
    for keys in &mut primary_keys {
        target.fix_date_order(keys);
    }
    let mut locators = map_locator_rows(&target.locator_columns, &primary_keys)?;
    // 重复的主键落在不同批次时会重复返回同一行。
    let mut seen = HashSet::new();
    locators.retain(|row| seen.insert(row.clone()));

    let result = async {
        let mut budget = ResultBudget::default();
        let mut columns = Vec::new();
        let mut rows = Vec::new();
        for batch in locator_batches(&target.locator_columns, &locators) {
            let mut params = Vec::new();
            let where_sql = build_or_locator_predicate(batch, &mut 1, &mut params);
            let sql = format!(
                "SELECT * FROM {}.{} WHERE {}",
                sqlserver_id(schema),
                sqlserver_id(table),
                where_sql
            );
            let owned: Vec<Option<String>> = params.iter().map(|v| v.as_owned_text()).collect();
            let bound: Vec<&dyn tiberius::ToSql> = owned
                .iter()
                .map(|opt| opt as &dyn tiberius::ToSql)
                .collect();
            let mut stream = client
                .query(sql, &bound)
                .await
                .map_err(|e| normalize_sqlserver_error("查询完整行数据失败", e.to_string()))?;
            let batch_columns = read_stream_columns(&mut stream).await?;
            if columns.is_empty() {
                budget.add_columns(&batch_columns)?;
                columns = batch_columns;
            } else if columns != batch_columns {
                return Err("读取期间表结构已变化，请刷新后重试".to_string());
            }
            rows.extend(collect_stream_rows(stream, &mut budget).await?);
        }
        Ok(QueryResult {
            total: rows.len() as u64,
            columns,
            rows,
            execution_time_ms: start.elapsed().as_millis() as u64,
        })
    }
    .await;
    client.discard_on_error(result)
}

async fn collect_query_stream(
    mut stream: tiberius::QueryStream<'_>,
) -> Result<(Vec<String>, Vec<Vec<JsonValue>>), String> {
    let columns = read_stream_columns(&mut stream).await?;
    let mut budget = ResultBudget::default();
    budget.add_columns(&columns)?;
    let rows = collect_stream_rows(stream, &mut budget).await?;
    Ok((columns, rows))
}

async fn read_stream_columns(
    stream: &mut tiberius::QueryStream<'_>,
) -> Result<Vec<String>, String> {
    Ok(stream
        .columns()
        .await
        .map_err(|e| normalize_sqlserver_error("读取查询列失败", e.to_string()))?
        .map(|columns| {
            columns
                .iter()
                .map(|c| c.name().to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default())
}

async fn collect_stream_rows(
    stream: tiberius::QueryStream<'_>,
    budget: &mut ResultBudget,
) -> Result<Vec<Vec<JsonValue>>, String> {
    collect_rows(
        stream
            .into_row_stream()
            .map_ok(|row| row_to_json(&row))
            .map_err(|e| normalize_sqlserver_error("读取查询结果失败", e.to_string())),
        budget,
    )
    .await
}

pub(crate) fn sqlserver_column_data_to_json(value: &ColumnData<'static>) -> JsonValue {
    match value {
        ColumnData::U8(Some(v)) => serde_json::json!(*v),
        ColumnData::U8(None)
        | ColumnData::I16(None)
        | ColumnData::I32(None)
        | ColumnData::I64(None)
        | ColumnData::F32(None)
        | ColumnData::F64(None)
        | ColumnData::Bit(None)
        | ColumnData::String(None)
        | ColumnData::Guid(None)
        | ColumnData::Binary(None)
        | ColumnData::Numeric(None)
        | ColumnData::Xml(None)
        | ColumnData::DateTime(None)
        | ColumnData::SmallDateTime(None)
        | ColumnData::Time(None)
        | ColumnData::Date(None)
        | ColumnData::DateTime2(None)
        | ColumnData::DateTimeOffset(None) => JsonValue::Null,
        ColumnData::I16(Some(v)) => serde_json::json!(*v),
        ColumnData::I32(Some(v)) => serde_json::json!(*v),
        ColumnData::I64(Some(v)) => i64_to_json(*v),
        // 直接转为 f64 会带出 1.1 -> 1.100000023841858 这样的误差，按最短的十进制文本转换。
        ColumnData::F32(Some(v)) => {
            serde_json::json!(v.to_string().parse::<f64>().unwrap_or(f64::from(*v)))
        }
        ColumnData::F64(Some(v)) => serde_json::json!(*v),
        ColumnData::Bit(Some(v)) => serde_json::json!(*v),
        ColumnData::String(Some(v)) => JsonValue::String(v.to_string()),
        ColumnData::Guid(Some(v)) => JsonValue::String(v.to_string()),
        ColumnData::Binary(Some(v)) => JsonValue::String(format!("[binary {} bytes]", v.len())),
        ColumnData::Numeric(Some(v)) => JsonValue::String(sqlserver_numeric_to_string(*v)),
        ColumnData::Xml(Some(v)) => JsonValue::String(v.as_ref().as_ref().to_string()),
        ColumnData::DateTime(Some(v)) => JsonValue::String(format_sqlserver_datetime(*v)),
        ColumnData::SmallDateTime(Some(v)) => {
            JsonValue::String(format_sqlserver_small_datetime(*v))
        }
        ColumnData::Time(Some(v)) => JsonValue::String(format_sqlserver_time(*v)),
        ColumnData::Date(Some(v)) => JsonValue::String(format_sqlserver_date(*v)),
        ColumnData::DateTime2(Some(v)) => JsonValue::String(format_sqlserver_datetime2(*v)),
        ColumnData::DateTimeOffset(Some(v)) => {
            JsonValue::String(format_sqlserver_datetimeoffset(*v))
        }
    }
}

fn row_string(row: &Row, column: &str) -> String {
    row.get::<&str, _>(column)
        .map(str::to_string)
        .unwrap_or_default()
}

fn i64_to_u64(value: Option<i64>) -> Option<u64> {
    value.and_then(|v| u64::try_from(v).ok())
}

fn i64_to_json(value: i64) -> JsonValue {
    if (JS_MIN_SAFE_INTEGER..=JS_MAX_SAFE_INTEGER).contains(&value) {
        serde_json::json!(value)
    } else {
        JsonValue::String(value.to_string())
    }
}

fn sqlserver_numeric_to_string(value: tiberius::numeric::Numeric) -> String {
    let scale = value.scale() as u32;
    let raw = value.value();
    if scale == 0 {
        return raw.to_string();
    }
    let sign = if raw < 0 { "-" } else { "" };
    let abs = if raw < 0 { -raw } else { raw };
    let pow = 10i128.pow(scale);
    let int_part = abs / pow;
    let dec_part = abs % pow;
    format!(
        "{}{}.{:0width$}",
        sign,
        int_part,
        dec_part,
        width = scale as usize
    )
}

fn format_sqlserver_date(value: tiberius::time::Date) -> String {
    format_days_since_year1(i64::from(value.days()))
}

fn format_days_since_year1(days: i64) -> String {
    let (year, month, day) = civil_from_days(days - DAYS_0001_TO_1970);
    format!("{:04}-{:02}-{:02}", year, month, day)
}

fn format_sqlserver_time(value: tiberius::time::Time) -> String {
    let scale = value.scale();
    let pow = 10u64.pow(scale as u32);
    let increments = value.increments();
    let total_seconds = increments / pow;
    let frac = increments % pow;
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;
    if scale == 0 {
        format!("{:02}:{:02}:{:02}", hours, minutes, seconds)
    } else {
        format!(
            "{:02}:{:02}:{:02}.{:0width$}",
            hours,
            minutes,
            seconds,
            frac,
            width = scale as usize
        )
    }
}

fn format_sqlserver_datetime2(value: tiberius::time::DateTime2) -> String {
    format!(
        "{} {}",
        format_sqlserver_date(value.date()),
        format_sqlserver_time(value.time())
    )
}

/// TDS 传来的日期和时间是 UTC，换算成偏移所在的当地时间后显示。
fn format_sqlserver_datetimeoffset(value: tiberius::time::DateTimeOffset) -> String {
    let offset = value.offset();
    let utc = value.datetime2();
    let scale = utc.time().scale();
    let minute = 60 * 10i64.pow(u32::from(scale));
    let day = 24 * 60 * minute;
    let local = utc.time().increments() as i64 + i64::from(offset) * minute;
    let days = i64::from(utc.date().days()) + local.div_euclid(day);
    let time = tiberius::time::Time::new(local.rem_euclid(day) as u64, scale);
    let sign = if offset < 0 { '-' } else { '+' };
    let abs = offset.abs();
    format!(
        "{} {} {}{:02}:{:02}",
        format_days_since_year1(days),
        format_sqlserver_time(time),
        sign,
        abs / 60,
        abs % 60
    )
}

fn format_sqlserver_datetime(value: tiberius::time::DateTime) -> String {
    let base_days = days_since_year1(1900, 1, 1);
    let (year, month, day) = civil_from_days(base_days + value.days() as i64 - DAYS_0001_TO_1970);
    // 每个单位为 1/300 秒，与服务器一样四舍五入到毫秒，例如 2 个单位显示为 .007。
    let total_millis = (value.seconds_fragments() as u64 * 10 + 1) / 3;
    let total_seconds = total_millis / 1000;
    let millis = total_millis % 1000;
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;
    if millis == 0 {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            year, month, day, hours, minutes, seconds
        )
    } else {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            year, month, day, hours, minutes, seconds, millis
        )
    }
}

fn format_sqlserver_small_datetime(value: tiberius::time::SmallDateTime) -> String {
    let base_days = days_since_year1(1900, 1, 1);
    let (year, month, day) = civil_from_days(base_days + value.days() as i64 - DAYS_0001_TO_1970);
    let total_seconds = value.seconds_fragments() as u64 * 60;
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:00",
        year, month, day, hours, minutes
    )
}

fn days_since_year1(year: i32, month: u32, day: u32) -> i64 {
    days_from_civil(year, month, day) + DAYS_0001_TO_1970
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = year as i64 - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = month as i64 + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days_since_1970: i64) -> (i32, u32, u32) {
    let z = days_since_1970 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(month <= 2);
    (year as i32, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::models::types::{ConnectionConfig, DatabaseType};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn failed_query_closes_transport_without_draining_unread_results() {
        let (transport, mut server) = tokio::io::duplex(64);
        let mut connection = SqlServerConnection {
            inner: Some(transport),
        };

        // 成功路径保持连接可用；模拟服务端随后仍有未消费的结果。
        assert_eq!(connection.discard_on_error(Ok::<_, &str>(42)), Ok(42));
        server.write_all(b"ok").await.unwrap();
        let mut received = [0; 2];
        connection.read_exact(&mut received).await.unwrap();
        assert_eq!(&received, b"ok");
        server.write_all(b"unread result rows").await.unwrap();

        assert_eq!(
            connection.discard_on_error(Err::<(), _>("查询结果超限")),
            Err("查询结果超限")
        );
        // 外层连接仍存活，但对端已收到 EOF，无需继续发送/排空查询结果。
        let mut byte = [0];
        let read = tokio::time::timeout(Duration::from_secs(1), server.read(&mut byte))
            .await
            .expect("超限后应立即关闭底层传输")
            .unwrap();
        assert_eq!(read, 0);
    }

    #[tokio::test]
    async fn discarded_connection_is_rejected_by_pool_checks() {
        let manager = SqlServerConnectionManager::new(TiberiusConfig::new());
        let mut connection = SqlServerConnection { inner: None };

        assert!(manager.has_broken(&mut connection));
        assert!(manager.is_valid(&mut connection).await.is_err());
    }
    fn sample_config() -> ConnectionConfig {
        ConnectionConfig {
            id: None,
            database_type: DatabaseType::SqlServer,
            name: "SQL Server".to_string(),
            host: "sql.example.com".to_string(),
            port: 1433,
            username: "sa".to_string(),
            password: Some("secret".to_string()),
            database: Some("appdb".to_string()),
            sqlite_path: None,
            ssh: None,
            ssl_mode: None,
            ssl_ca_path: None,
            ssl_pkcs12_path: None,
            ssl_pkcs12_password: None,
            ssl_tls_hostname: None,
            client_charset: None,
            session_init_commands: None,
            read_only: None,
            skip_dangerous_sql_confirm: None,
            group_id: None,
        }
    }

    #[test]
    fn build_tiberius_config_sets_addr_database_and_auth_without_leaking_password() {
        let config = sample_config();

        let tds = build_tiberius_config("127.0.0.1", 14330, &config).unwrap();
        let debug = format!("{:?}", tds);

        assert_eq!(tds.get_addr(), "127.0.0.1:14330");
        assert!(debug.contains("database: Some(\"appdb\")"));
        assert!(debug.contains("SqlServerAuth"));
        assert!(!debug.contains("secret"));
    }

    #[test]
    fn build_tiberius_config_rejects_verify_ca_without_ca_path() {
        let mut config = sample_config();
        config.ssl_mode = Some("verify_ca".to_string());

        let err = build_tiberius_config("127.0.0.1", 1433, &config)
            .expect_err("verify_ca should require a CA path");

        assert!(err.contains("VERIFY_CA 模式需要填写 CA 证书路径"));
    }

    #[test]
    fn unrecognized_certificate_errors_keep_the_original_reason() {
        let error = describe_connect_error(
            &std::io::Error::other("invalid peer certificate: Revoked").into(),
        );

        assert!(
            error.starts_with("服务器证书未通过校验：证书无效（Revoked）。"),
            "{error}"
        );
    }

    #[test]
    fn unrecognized_network_errors_keep_the_original_reason() {
        let error = std::io::Error::other("unexpected failure");

        assert_eq!(describe_connect_error(&error.into()), "unexpected failure");
    }

    #[test]
    fn normalize_error_adds_sqlserver_context() {
        let msg = normalize_sqlserver_error("连接测试失败", "Login failed");

        assert_eq!(msg, "SQL Server 连接测试失败: Login failed");
    }

    #[test]
    fn list_schemas_sql_filters_system_schemas_and_orders_by_name() {
        let sql = list_schemas_sql();

        assert!(sql.contains("FROM sys.schemas"));
        assert!(sql.contains("name NOT IN ('sys', 'INFORMATION_SCHEMA')"));
        assert!(sql.contains("ORDER BY name"));
    }

    #[test]
    fn format_sqlserver_column_type_includes_lengths_precision_and_max() {
        assert_eq!(
            format_sqlserver_column_type("nvarchar", Some(200), None, None, false),
            "nvarchar(100)"
        );
        assert_eq!(
            format_sqlserver_column_type("varchar", Some(-1), None, None, false),
            "varchar(max)"
        );
        assert_eq!(
            format_sqlserver_column_type("decimal", Some(9), Some(18), Some(4), false),
            "decimal(18,4)"
        );
    }

    #[test]
    fn build_sqlserver_column_extra_combines_identity_and_computed() {
        assert_eq!(
            build_sqlserver_column_extra(true, Some("[price] * [qty]".to_string())),
            "identity computed AS [price] * [qty]"
        );
    }

    #[test]
    fn sqlserver_value_to_json_preserves_large_int_decimal_and_binary() {
        assert_eq!(
            sqlserver_column_data_to_json(&tiberius::ColumnData::I64(Some(42))),
            serde_json::json!(42)
        );
        assert_eq!(
            sqlserver_column_data_to_json(&tiberius::ColumnData::I64(Some(9_007_199_254_740_992))),
            serde_json::json!("9007199254740992")
        );
        assert_eq!(
            sqlserver_column_data_to_json(&tiberius::ColumnData::Numeric(Some(
                tiberius::numeric::Numeric::new_with_scale(12345, 2),
            ))),
            serde_json::json!("123.45")
        );
        assert_eq!(
            sqlserver_column_data_to_json(&tiberius::ColumnData::Binary(Some(
                std::borrow::Cow::Borrowed(&[1, 2, 3]),
            ))),
            serde_json::json!("[binary 3 bytes]")
        );
    }

    #[test]
    fn sqlserver_datetimeoffset_shows_local_time() {
        use tiberius::time::{Date, DateTime2, DateTimeOffset, Time};
        // TDS 传来的是 UTC 时间：(年月日, 当天秒数, 小数位, 小数精度, 偏移分钟)。
        for (date, seconds, fraction, scale, offset, expected) in [
            (
                (2024, 1, 1),
                4 * 3600,
                0,
                7,
                480,
                "2024-01-01 12:00:00.0000000 +08:00",
            ),
            (
                (2024, 1, 1),
                7 * 3600,
                0,
                0,
                -300,
                "2024-01-01 02:00:00 -05:00",
            ),
            (
                (2023, 12, 31),
                20 * 3600,
                123,
                3,
                330,
                "2024-01-01 01:30:00.123 +05:30",
            ),
            (
                (2024, 1, 1),
                3600,
                1,
                7,
                -210,
                "2023-12-31 21:30:00.0000001 -03:30",
            ),
            (
                (2024, 2, 29),
                86_399,
                9_999_999,
                7,
                1,
                "2024-03-01 00:00:59.9999999 +00:01",
            ),
            (
                (1, 1, 1),
                840 * 60,
                0,
                0,
                -840,
                "0001-01-01 00:00:00 -14:00",
            ),
            ((9999, 12, 31), 0, 0, 0, 0, "9999-12-31 00:00:00 +00:00"),
        ] {
            let days = days_since_year1(date.0, date.1, date.2) as u32;
            let increments = seconds * 10u64.pow(u32::from(scale)) + fraction;
            let utc = DateTime2::new(Date::new(days), Time::new(increments, scale));
            assert_eq!(
                sqlserver_column_data_to_json(&ColumnData::DateTimeOffset(Some(
                    DateTimeOffset::new(utc, offset)
                ))),
                serde_json::json!(expected)
            );
        }
    }

    #[test]
    fn sqlserver_datetime_rounds_ticks_like_the_server() {
        // datetime 以 1/300 秒计数，服务器显示为 .000/.003/.007 结尾。
        for (ticks, expected) in [
            (0, "1900-01-01 00:00:00"),
            (1, "1900-01-01 00:00:00.003"),
            (2, "1900-01-01 00:00:00.007"),
            (3, "1900-01-01 00:00:00.010"),
            (299, "1900-01-01 00:00:00.997"),
            (300, "1900-01-01 00:00:01"),
            (25_919_999, "1900-01-01 23:59:59.997"),
        ] {
            assert_eq!(
                sqlserver_column_data_to_json(&ColumnData::DateTime(Some(
                    tiberius::time::DateTime::new(0, ticks)
                ))),
                serde_json::json!(expected)
            );
        }
    }

    #[test]
    fn sqlserver_datetime_values_do_not_depend_on_the_login_language() {
        for (input, expected) in [
            ("2024-03-04 05:06:07.123", Some("20240304 05:06:07.123")),
            ("2024-03-04", Some("20240304")),
            (" 2024/3/4 5:06 PM ", Some("20240304 5:06 PM")),
            ("2024.12.31", Some("20241231")),
            ("2024-03-04T05:06:07", None),
            ("20240304 05:06", None),
            ("04-03-2024", None),
            ("2024-03", None),
            ("2024-03/04", None),
            ("05:06:07.123", None),
            ("Mar 4 2024", None),
            ("", None),
        ] {
            assert_eq!(unambiguous_datetime(input).as_deref(), expected, "{input}");
        }
    }

    #[test]
    fn sqlserver_only_datetime_columns_are_rewritten() {
        let target = SqlServerEditTarget {
            locator_columns: vec!["at".to_string()],
            datetime_columns: HashSet::from(["at".to_string(), "missing".to_string()]),
        };
        let mut values = HashMap::from([
            ("at".to_string(), serde_json::json!("2024-03-04 05:06:07")),
            ("note".to_string(), serde_json::json!("2024-03-04 05:06:07")),
        ]);
        target.fix_date_order(&mut values);
        assert_eq!(values["at"], serde_json::json!("20240304 05:06:07"));
        assert_eq!(values["note"], serde_json::json!("2024-03-04 05:06:07"));
        assert_eq!(values.len(), 2);

        values.insert("at".to_string(), JsonValue::Null);
        target.fix_date_order(&mut values);
        assert_eq!(values["at"], JsonValue::Null);
    }

    #[test]
    fn sqlserver_real_uses_shortest_decimal() {
        for (value, expected) in [
            (1.1f32, 1.1f64),
            (-0.3, -0.3),
            (2.0, 2.0),
            (f32::MAX, 3.4028235e38),
            (1e-10, 1e-10),
        ] {
            assert_eq!(
                sqlserver_column_data_to_json(&ColumnData::F32(Some(value))),
                serde_json::json!(expected)
            );
        }
    }

    #[test]
    fn completion_metadata_sql_uses_single_catalog_query() {
        let sql = sql_completion_metadata_sql("dbo");

        assert!(sql.contains("FROM sys.objects o"));
        assert!(sql.contains("JOIN sys.schemas s"));
        assert!(sql.contains("LEFT JOIN sys.columns c"));
        assert!(sql.contains("LEFT JOIN sys.types ty"));
        assert!(sql.contains("WHERE s.name = N'dbo'"));
        assert!(sql.contains("o.type IN ('U', 'V')"));
        assert!(sql.contains("ORDER BY o.name, c.column_id"));
    }

    #[test]
    fn session_info_sql_reads_sqlserver_metadata() {
        let sql = session_info_sql();

        assert!(sql.contains("@@VERSION"));
        assert!(sql.contains("@@SERVERNAME"));
        assert!(sql.contains("DB_NAME()"));
        assert!(sql.contains("SCHEMA_NAME() AS default_schema"));
        assert!(sql.contains("@@SPID"));
        assert!(sql.contains("DATABASEPROPERTYEX(DB_NAME(), 'Updateability')"));
    }

    #[test]
    fn grant_write_capable_sql_uses_fn_my_permissions_once() {
        let sql = grant_write_capable_sql();

        assert!(sql.contains("fn_my_permissions"));
        assert!(sql.contains("INSERT"));
        assert!(sql.contains("UPDATE"));
        assert!(sql.contains("DELETE"));
    }

    #[test]
    fn explain_sql_wraps_statement_with_showplan_text_without_analyze() {
        let sql = build_showplan_text_sql("SELECT * FROM dbo.users");

        assert!(sql.starts_with("SET SHOWPLAN_TEXT ON;"));
        assert!(sql.contains("SELECT * FROM dbo.users"));
        assert!(sql.ends_with("SET SHOWPLAN_TEXT OFF;"));
        assert!(!sql.contains("ANALYZE"));
    }

    #[test]
    fn sqlserver_dml_builders_use_at_params_and_bracket_identifiers() {
        let entries = vec![
            (
                "name".to_string(),
                SqlServerInputValue::from_json(&serde_json::json!("Ada")),
            ),
            (
                "age".to_string(),
                SqlServerInputValue::from_json(&serde_json::json!(42)),
            ),
        ];
        let (insert_sql, insert_params) = build_insert_statement("dbo", "users", &entries);
        assert_eq!(
            insert_sql,
            "INSERT INTO [dbo].[users] ([name], [age]) VALUES (@P1, @P2)"
        );
        assert_eq!(insert_params.len(), 2);

        let primary_keys = vec![(
            "id".to_string(),
            SqlServerInputValue::from_json(&serde_json::json!(1)),
        )];
        let updates = vec![(
            "name".to_string(),
            SqlServerInputValue::from_json(&serde_json::json!("Grace")),
        )];
        let (update_sql, update_params) =
            build_update_statement("dbo", "users", &primary_keys, &updates);
        assert_eq!(
            update_sql,
            "UPDATE [dbo].[users] SET [name] = @P1 WHERE [id] = @P2"
        );
        assert_eq!(update_params.len(), 2);
    }

    #[test]
    fn sqlserver_delete_builder_supports_composite_row_locators() {
        let rows = vec![
            vec![
                (
                    "tenant_id".to_string(),
                    SqlServerInputValue::from_json(&serde_json::json!(1)),
                ),
                (
                    "code".to_string(),
                    SqlServerInputValue::from_json(&serde_json::json!("A")),
                ),
            ],
            vec![
                (
                    "tenant_id".to_string(),
                    SqlServerInputValue::from_json(&serde_json::json!(1)),
                ),
                (
                    "code".to_string(),
                    SqlServerInputValue::from_json(&serde_json::json!("B")),
                ),
            ],
        ];

        let (sql, params) = build_delete_statement("dbo", "items", &rows);

        assert_eq!(
            sql,
            "DELETE FROM [dbo].[items] WHERE ([tenant_id] = @P1 AND [code] = @P2) OR ([tenant_id] = @P3 AND [code] = @P4)"
        );
        assert_eq!(params.len(), 4);
    }

    #[test]
    fn sqlserver_locator_batches_stay_within_the_parameter_limit() {
        for (column_count, sizes) in [
            (1, vec![2098, 2098, 804]),
            (3, vec![699, 699, 699, 699, 699, 699, 699, 107]),
        ] {
            let columns: Vec<_> = (0..column_count).map(|n| format!("k{n}")).collect();
            let rows: Vec<Vec<_>> = (0..5000)
                .map(|row| {
                    let value = SqlServerInputValue::Text(row.to_string());
                    columns.iter().map(|c| (c.clone(), value.clone())).collect()
                })
                .collect();
            let batches: Vec<_> = locator_batches(&columns, &rows).collect();
            assert_eq!(batches.iter().map(|b| b.len()).collect::<Vec<_>>(), sizes);
            assert_eq!(batches.concat(), rows);
            for batch in batches {
                assert!(build_delete_statement("dbo", "t", batch).1.len() <= MAX_STATEMENT_PARAMS);
            }
        }
    }

    #[test]
    fn sqlserver_row_locator_excludes_indexes_with_computed_key_columns() {
        let sql = row_locator_sql("dbo", "items");

        assert!(sql.contains("NOT EXISTS"));
        assert!(sql.contains("c2.is_computed = 1"));
    }

    #[test]
    fn sqlserver_table_structure_excludes_computed_unique_key_markers() {
        let sql = table_structure_sql("dbo", "items");

        assert!(sql.contains("c2.is_computed = 1"));
    }

    #[test]
    fn sqlserver_table_structure_marks_only_backend_chosen_unique_locator() {
        let sql = table_structure_sql("dbo", "items");

        assert!(sql.contains("uq_candidates"));
        assert!(sql.contains("ROW_NUMBER() OVER"));
        assert!(sql.contains("uq.rank_no = 1"));
        assert!(sql.contains("pk_exists"));
        assert!(sql.contains("pk_exists.object_id IS NULL"));
    }

    #[test]
    fn sqlserver_batch_update_requires_all_targets_before_changing_a_locator() {
        let rows = vec![
            SqlServerRowUpdate {
                primary_keys: HashMap::from([("id".to_string(), serde_json::json!(1))]),
                updates: HashMap::from([("id".to_string(), serde_json::json!(3))]),
            },
            SqlServerRowUpdate {
                primary_keys: HashMap::from([("id".to_string(), serde_json::json!(2))]),
                updates: HashMap::from([("name".to_string(), serde_json::json!("Ada"))]),
            },
        ];
        let statements =
            prepare_batch_update_statements("dbo", "items", &["id".to_string()], &rows).unwrap();

        assert_eq!(statements.len(), 2);
        assert!(statements
            .iter()
            .all(|statement| statement.expected_matches == Some(1)));
    }

    #[test]
    fn sqlserver_batch_update_rejects_missing_targets_when_changing_a_locator() {
        assert_eq!(validate_batch_update_target_count(None, 0), Ok(()));
        assert_eq!(validate_batch_update_target_count(Some(1), 1), Ok(()));
        assert_eq!(
            validate_batch_update_target_count(Some(1), 0),
            Err("待更新行已变更，请刷新数据后重试".to_string())
        );
    }

    #[test]
    fn sqlserver_batch_update_rejects_database_equivalent_targets_in_one_chunk() {
        let mut seen = HashSet::new();

        assert_eq!(
            register_batch_update_target(&mut seen, "target-1".to_string(), 2),
            Err("批量更新存在重复目标行".to_string())
        );
    }

    #[test]
    fn sqlserver_batch_update_rejects_database_equivalent_targets_across_chunks() {
        let mut seen = HashSet::new();
        register_batch_update_target(&mut seen, "target-1".to_string(), 1).unwrap();
        register_batch_update_target(&mut seen, "target-2".to_string(), 1).unwrap();

        assert_eq!(
            register_batch_update_target(&mut seen, "target-1".to_string(), 1),
            Err("批量更新存在重复目标行".to_string())
        );
    }

    #[test]
    fn sqlserver_batch_update_combines_rows_with_the_same_columns() {
        let rows = vec![
            SqlServerRowUpdate {
                primary_keys: HashMap::from([("id".to_string(), serde_json::json!(1))]),
                updates: HashMap::from([("name".to_string(), serde_json::json!("Ada"))]),
            },
            SqlServerRowUpdate {
                primary_keys: HashMap::from([("id".to_string(), serde_json::json!(2))]),
                updates: HashMap::from([("name".to_string(), serde_json::json!("Grace"))]),
            },
        ];

        let statements =
            prepare_batch_update_statements("dbo", "items", &["id".to_string()], &rows).unwrap();

        assert_eq!(statements.len(), 1, "相同更新字段的行应合并为集合更新");
        assert_eq!(statements[0].expected_matches, None);
        assert!(statements[0].sql.contains("CASE"));
        assert!(!statements[0].sql.contains("ELSE [name]"));
    }

    #[test]
    fn sqlserver_batch_update_groups_different_update_columns() {
        let rows = vec![
            SqlServerRowUpdate {
                primary_keys: HashMap::from([("id".to_string(), serde_json::json!(1))]),
                updates: HashMap::from([("name".to_string(), serde_json::json!("Ada"))]),
            },
            SqlServerRowUpdate {
                primary_keys: HashMap::from([("id".to_string(), serde_json::json!(2))]),
                updates: HashMap::from([("active".to_string(), serde_json::json!(true))]),
            },
            SqlServerRowUpdate {
                primary_keys: HashMap::from([("id".to_string(), serde_json::json!(3))]),
                updates: HashMap::from([("name".to_string(), serde_json::json!("Grace"))]),
            },
        ];

        let statements =
            prepare_batch_update_statements("dbo", "items", &["id".to_string()], &rows).unwrap();

        assert_eq!(statements.len(), 2);
        let names = statements
            .iter()
            .find(|statement| statement.sql.contains("[name] ="))
            .unwrap();
        assert!(!names.sql.contains("[active] ="));
        assert_eq!(names.params.len(), 6);
        let active = statements
            .iter()
            .find(|statement| statement.sql.contains("[active] ="))
            .unwrap();
        assert!(!active.sql.contains("[name] ="));
        assert_eq!(active.params.len(), 3);
    }

    #[test]
    fn sqlserver_batch_update_preserves_composite_null_locators_and_text_parameter_order() {
        let rows = vec![
            SqlServerRowUpdate {
                primary_keys: HashMap::from([
                    ("tenant_id".to_string(), serde_json::json!(4)),
                    ("code".to_string(), JsonValue::Null),
                ]),
                updates: HashMap::from([
                    ("active".to_string(), serde_json::json!(true)),
                    ("label".to_string(), JsonValue::Null),
                ]),
            },
            SqlServerRowUpdate {
                primary_keys: HashMap::from([
                    ("tenant_id".to_string(), serde_json::json!(4)),
                    ("code".to_string(), serde_json::json!("A")),
                ]),
                updates: HashMap::from([
                    ("active".to_string(), serde_json::json!(false)),
                    ("label".to_string(), serde_json::json!({"nested": 2})),
                ]),
            },
        ];

        let statements = prepare_batch_update_statements(
            "db]o",
            "items]",
            &["tenant_id".to_string(), "code".to_string()],
            &rows,
        )
        .unwrap();

        assert_eq!(statements.len(), 1);
        let sql = &statements[0].sql;
        let params = &statements[0].params;
        assert!(sql.starts_with("UPDATE [db]]o].[items]]] SET "));
        assert!(sql.contains("[tenant_id] = @P1 AND [code] IS NULL"));
        assert!(sql.contains("[tenant_id] = @P3 AND [code] = @P4"));
        assert!(!sql.contains("[code] = NULL"));
        assert_eq!(
            statements[0].validation_params,
            vec![
                SqlServerInputValue::Text("4".to_string()),
                SqlServerInputValue::Text("4".to_string()),
                SqlServerInputValue::Text("A".to_string()),
                SqlServerInputValue::Text("4".to_string()),
                SqlServerInputValue::Text("4".to_string()),
                SqlServerInputValue::Text("A".to_string()),
            ]
        );
        assert_eq!(
            params,
            &vec![
                SqlServerInputValue::Text("4".to_string()),
                SqlServerInputValue::Text("1".to_string()),
                SqlServerInputValue::Text("4".to_string()),
                SqlServerInputValue::Text("A".to_string()),
                SqlServerInputValue::Text("0".to_string()),
                SqlServerInputValue::Text("4".to_string()),
                SqlServerInputValue::Null,
                SqlServerInputValue::Text("4".to_string()),
                SqlServerInputValue::Text("A".to_string()),
                SqlServerInputValue::Text("{\"nested\":2}".to_string()),
                SqlServerInputValue::Text("4".to_string()),
                SqlServerInputValue::Text("4".to_string()),
                SqlServerInputValue::Text("A".to_string()),
            ]
        );
    }

    #[test]
    fn sqlserver_batch_update_splits_before_the_parameter_limit() {
        let rows = (1..=100)
            .map(|id| SqlServerRowUpdate {
                primary_keys: HashMap::from([("id".to_string(), serde_json::json!(id))]),
                updates: (0..20)
                    .map(|column| (format!("field_{column:02}"), serde_json::json!(id)))
                    .collect(),
            })
            .collect::<Vec<_>>();

        let statements =
            prepare_batch_update_statements("dbo", "items", &["id".to_string()], &rows).unwrap();

        assert_eq!(statements.len(), 3);
        assert_eq!(
            statements
                .iter()
                .map(|statement| statement.params.len())
                .collect::<Vec<_>>(),
            vec![1968, 1968, 164]
        );
        for statement in &statements {
            let sql = &statement.sql;
            let params = &statement.params;
            assert!(params.len() <= 2000);
            assert!(statement.validation_params.len() <= 2000);
            assert!(sql.contains("[id] = @P1"));
            assert!(sql.contains(&format!("@P{}", params.len())));
            assert!(!sql.contains(&format!("@P{}", params.len() + 1)));
        }
    }

    #[test]
    fn sqlserver_batch_update_splits_large_batches_by_row_count() {
        let rows = (1..=129)
            .map(|id| SqlServerRowUpdate {
                primary_keys: HashMap::from([("id".to_string(), serde_json::json!(id))]),
                updates: HashMap::from([("name".to_string(), serde_json::json!("Ada"))]),
            })
            .collect::<Vec<_>>();

        let statements =
            prepare_batch_update_statements("dbo", "items", &["id".to_string()], &rows).unwrap();

        assert_eq!(statements.len(), 2);
        assert_eq!(statements[0].params.len(), 384);
        assert_eq!(
            statements[1].params,
            vec![
                SqlServerInputValue::Text("129".to_string()),
                SqlServerInputValue::Text("Ada".to_string()),
                SqlServerInputValue::Text("129".to_string()),
            ]
        );
    }

    #[test]
    fn sqlserver_batch_update_statements_validate_all_locators_before_transaction() {
        let rows = vec![
            SqlServerRowUpdate {
                primary_keys: HashMap::from([("id".to_string(), serde_json::json!(1))]),
                updates: HashMap::from([("name".to_string(), serde_json::json!("ok"))]),
            },
            SqlServerRowUpdate {
                primary_keys: HashMap::new(),
                updates: HashMap::from([("name".to_string(), serde_json::json!("bad"))]),
            },
        ];

        let err = prepare_batch_update_statements("dbo", "items", &["id".to_string()], &rows)
            .expect_err("missing locator should be rejected before BEGIN TRANSACTION");

        assert_eq!(err, "存在缺少主键信息的行");
    }
}

#[cfg(test)]
mod metadata_batch_tests {
    #[test]
    fn metadata_batch_sqlserver_uses_one_parameterized_schema_set() {
        let sql = super::list_tables_batch_sql(2);
        assert!(sql.contains("@P1"));
        assert!(sql.contains("@P2"));
        assert!(!sql.contains("@P3"));
        assert!(sql.contains("FROM sys.tables"));
        assert!(sql.contains("FROM sys.views"));
        assert!(sql.contains("o.request_order"));
        assert!(!sql.contains("sys.dm_"), "统计不能依赖额外授权");
    }
}
