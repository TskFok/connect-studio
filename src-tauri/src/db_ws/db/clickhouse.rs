use crate::db_ws::db::metadata_batch::{group_tables, normalize_databases};
use crate::db_ws::db::result_budget::{
    result_bytes_exceeded, ResultBudget, MAX_RESULT_BYTES, MAX_RESULT_ROWS,
};
use crate::db_ws::db::sql_execution::{
    run_registered, RunningQuery, ScriptOutcome, SqlExecution, SqlScript, TransactionEnd,
};
use crate::db_ws::db::sql_script::SqlImportDialect;
use crate::db_ws::db::sql_utils::{explain_statement, validate_sql_input, validate_where_clause};
use crate::db_ws::db::table_query::TableQueryCancellation;
use crate::db_ws::db::table_request::TableDataRequest;
use crate::db_ws::models::types::{
    ColumnInfo, ConnectionConfig, DatabaseTableList, QueryResult, SessionInfo, SqlCompletionColumn,
    SqlCompletionMetadata, SqlCompletionTable, SqlExecuteResult, TableInfo,
};
use clickhouse_rs::query::Query;
use clickhouse_rs::Client;
use serde::de::{DeserializeOwned, Error as DeError};
use serde::{Deserialize, Deserializer};
use serde_json::Value as JsonValue;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct ClickHousePoolHandle {
    pub client: Arc<Client>,
}

pub(crate) fn clickhouse_url(
    host: &str,
    port: u16,
    config: &ConnectionConfig,
) -> Result<String, String> {
    let mode = config
        .ssl_mode
        .as_deref()
        .unwrap_or("disabled")
        .trim()
        .to_lowercase();

    let scheme = match mode.as_str() {
        "" | "disabled" | "none" | "off" => "http",
        "required" => "https",
        "verify_ca" | "verify_identity" | "required_insecure" => {
            return Err(
                "ClickHouse 暂不支持自定义 CA、证书校验覆盖或跳过证书校验的 TLS 模式".to_string(),
            );
        }
        other => {
            return Err(format!(
                "未知的 ssl_mode: {}（ClickHouse 当前支持: disabled, required）",
                other
            ));
        }
    };

    if config
        .ssl_ca_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some()
        || config
            .ssl_pkcs12_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some()
        || config
            .ssl_tls_hostname
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some()
    {
        return Err(
            "ClickHouse 暂不支持自定义 CA、PKCS#12 客户端证书或 TLS 主机名覆盖".to_string(),
        );
    }

    Ok(format!("{}://{}:{}", scheme, host, port))
}

pub fn build_clickhouse_client(
    host: &str,
    port: u16,
    config: &ConnectionConfig,
) -> Result<ClickHousePoolHandle, String> {
    let url = clickhouse_url(host, port, config)?;
    let mut client = Client::default().with_url(url);

    if !config.username.is_empty() {
        client = client.with_user(config.username.clone());
    }
    if let Some(password) = config.password.as_deref().filter(|s| !s.is_empty()) {
        client = client.with_password(password.to_string());
    }
    if let Some(database) = config
        .database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        client = client.with_database(database.to_string());
    }

    Ok(ClickHousePoolHandle {
        client: Arc::new(client),
    })
}

pub async fn test_pool(client: &Client) -> Result<(), String> {
    client
        .query("SELECT 1")
        .execute()
        .await
        .map_err(|e| format!("查询测试失败: {}", e))
}

pub async fn ping_pool(client: &Client) -> bool {
    tokio::time::timeout(Duration::from_secs(3), test_pool(client))
        .await
        .is_ok_and(|r| r.is_ok())
}

#[derive(Debug, Deserialize, specta::Type)]
pub(crate) struct ClickHouseDatabaseRow {
    name: String,
}

#[derive(Debug, Deserialize, specta::Type)]
pub(crate) struct ClickHouseTableRow {
    name: String,
    table_type: String,
    engine: String,
    #[serde(deserialize_with = "deserialize_opt_u64")]
    total_rows: Option<u64>,
    #[serde(deserialize_with = "deserialize_opt_u64")]
    total_bytes: Option<u64>,
    comment: String,
}

#[derive(Debug, Deserialize, specta::Type)]
pub(crate) struct ClickHouseColumnRow {
    name: String,
    column_type: String,
    default_kind: String,
    default_expression: String,
    comment: String,
    is_in_primary_key: u8,
    is_in_sorting_key: u8,
}

#[derive(Debug, Deserialize, specta::Type)]
pub(crate) struct ClickHouseCompletionRow {
    table_name: String,
    column_name: Option<String>,
    column_type: Option<String>,
}

#[derive(Debug, Deserialize, specta::Type)]
struct ClickHousePrimaryKeyRow {
    name: String,
}

#[derive(Debug, Deserialize, specta::Type)]
struct ClickHouseJsonMeta {
    name: String,
}

#[derive(Debug, Deserialize, specta::Type)]
struct ClickHouseJsonResultBody {
    meta: Vec<ClickHouseJsonMeta>,
    #[serde(default)]
    data: Vec<serde_json::Map<String, JsonValue>>,
}

#[derive(Debug, Deserialize, specta::Type)]
struct ClickHouseSessionRow {
    version: String,
    hostname: String,
    database: Option<String>,
    time_zone: String,
}

#[derive(Debug, Deserialize, specta::Type)]
struct ClickHouseReadOnlySettingRow {
    readonly: u8,
}

fn parse_json_result_body(body: &str) -> Result<ClickHouseJsonResultBody, String> {
    serde_json::from_str(body).map_err(|e| format!("解析 ClickHouse JSON 结果失败: {}", e))
}

fn clickhouse_json_row_values(
    mut row: serde_json::Map<String, JsonValue>,
    columns: &[String],
    has_duplicate_columns: bool,
) -> Vec<JsonValue> {
    if has_duplicate_columns {
        return columns
            .iter()
            .map(|name| row.get(name).cloned().unwrap_or(JsonValue::Null))
            .collect();
    }

    columns
        .iter()
        .map(|name| row.remove(name).unwrap_or(JsonValue::Null))
        .collect()
}

fn deserialize_opt_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(n)) => n
            .as_u64()
            .ok_or_else(|| D::Error::custom("expected non-negative u64"))
            .map(Some),
        Some(serde_json::Value::String(s)) => s
            .parse::<u64>()
            .map(Some)
            .map_err(|e| D::Error::custom(format!("expected u64 string: {}", e))),
        Some(other) => Err(D::Error::custom(format!("expected u64, got {}", other))),
    }
}

pub(crate) fn deserialize_u64<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_opt_u64(deserializer)?.ok_or_else(|| D::Error::custom("expected u64"))
}

pub(crate) fn list_databases_sql() -> &'static str {
    "SELECT name \
     FROM system.databases \
     WHERE name NOT IN ('system', 'INFORMATION_SCHEMA', 'information_schema') \
     ORDER BY name"
}

pub(crate) fn list_tables_batch_sql() -> &'static str {
    "SELECT database, name, \
            CASE WHEN engine IN ('View', 'MaterializedView', 'LiveView') \
                 THEN 'VIEW' ELSE 'TABLE' END AS table_type, \
            engine, \
            total_rows, \
            total_bytes, \
            comment \
     FROM system.tables \
     WHERE database IN ? \
     ORDER BY database, name"
}

pub(crate) fn table_structure_sql() -> &'static str {
    "SELECT name, \
            type AS column_type, \
            default_kind, \
            default_expression, \
            comment, \
            is_in_primary_key, \
            is_in_sorting_key \
     FROM system.columns \
     WHERE database = ? AND table = ? \
     ORDER BY position"
}

pub(crate) fn sql_completion_metadata_sql() -> &'static str {
    "SELECT t.name AS table_name, \
            c.name AS column_name, \
            c.type AS column_type \
     FROM system.tables AS t \
     LEFT JOIN system.columns AS c \
       ON c.database = t.database AND c.table = t.name \
     WHERE t.database = ? \
     ORDER BY t.name, c.position"
}

pub(crate) fn fetch_primary_keys_sql() -> &'static str {
    "SELECT name \
     FROM system.columns \
     WHERE database = ? AND table = ? AND is_in_primary_key = 1 \
     ORDER BY position"
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ClickHouseDialect;

#[derive(Debug, Clone, Copy)]
pub(crate) struct ClickHouseSelectPage<'a> {
    pub(crate) columns_sql: &'a str,
    pub(crate) database: &'a str,
    pub(crate) table: &'a str,
    pub(crate) where_sql: &'a str,
    pub(crate) order_sql: &'a str,
    pub(crate) limit: u64,
    pub(crate) offset: u64,
}

impl ClickHouseDialect {
    pub(crate) fn identifier(&self, name: &str) -> String {
        format!("`{}`", name.replace('\\', "\\\\").replace('`', "``"))
    }

    pub(crate) fn string_literal(&self, value: &str) -> String {
        format!("'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
    }

    pub(crate) fn table_ref(&self, database: &str, table: &str) -> String {
        format!("{}.{}", self.identifier(database), self.identifier(table))
    }

    pub(crate) fn order_by(&self, fields: &[(&str, &str)]) -> String {
        let parts = fields
            .iter()
            .filter_map(|(column, order)| {
                let column = column.trim();
                if column.is_empty() {
                    return None;
                }
                let direction = if order.eq_ignore_ascii_case("DESC") {
                    "DESC"
                } else {
                    "ASC"
                };
                Some(format!("{} {}", self.identifier(column), direction))
            })
            .collect::<Vec<_>>();
        if parts.is_empty() {
            String::new()
        } else {
            format!(" ORDER BY {}", parts.join(", "))
        }
    }

    pub(crate) fn count_query(&self, database: &str, table: &str, where_sql: &str) -> String {
        format!(
            "SELECT count() FROM {}{}",
            self.table_ref(database, table),
            where_sql
        )
    }

    pub(crate) fn paginated_select(&self, page: ClickHouseSelectPage<'_>) -> String {
        format!(
            "SELECT {} FROM {}{}{} LIMIT {} OFFSET {}",
            page.columns_sql,
            self.table_ref(page.database, page.table),
            page.where_sql,
            page.order_sql,
            page.limit,
            page.offset
        )
    }
}

pub(crate) fn clickhouse_id(name: &str) -> String {
    ClickHouseDialect.identifier(name)
}

pub(crate) fn clickhouse_str(value: &str) -> String {
    ClickHouseDialect.string_literal(value)
}

pub(crate) fn clickhouse_table_ref(database: &str, table: &str) -> String {
    ClickHouseDialect.table_ref(database, table)
}

pub(crate) fn clickhouse_order_by(fields: &[(&str, &str)]) -> String {
    ClickHouseDialect.order_by(fields)
}

pub(crate) fn clickhouse_count_query(database: &str, table: &str, where_sql: &str) -> String {
    ClickHouseDialect.count_query(database, table, where_sql)
}

pub(crate) fn clickhouse_paginated_json_sql(page: ClickHouseSelectPage<'_>) -> String {
    format!("{} FORMAT JSON", ClickHouseDialect.paginated_select(page))
}

pub(crate) fn session_info_sql() -> &'static str {
    "SELECT version() AS version, \
            hostName() AS hostname, \
            currentDatabase() AS database, \
            timezone() AS time_zone"
}

fn readonly_setting_sql() -> &'static str {
    "SELECT toUInt8(value != '0') AS readonly \
     FROM system.settings \
     WHERE name = 'readonly'"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClickHouseTokenKind {
    /// 未加引号的标识符、关键字或数字。
    Word,
    /// 字符串或带引号的标识符。
    Quoted,
    /// 其他单个字符。
    Symbol,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ClickHouseToken<'a> {
    pub(super) kind: ClickHouseTokenKind,
    text: &'a str,
    /// 在原文中的字节位置。
    start: usize,
}

impl ClickHouseToken<'_> {
    pub(super) fn is_word(&self, word: &str) -> bool {
        self.kind == ClickHouseTokenKind::Word && self.text.eq_ignore_ascii_case(word)
    }

    pub(super) fn is_symbol(&self, symbols: &str) -> bool {
        self.kind == ClickHouseTokenKind::Symbol && symbols.contains(self.text)
    }
}

/// 按 ClickHouse 的词法逐个返回 `sql` 中的词，跳过空白与注释。
///
/// 只读判断依赖它：引号或注释的边界若与服务器不一致，写语句可能被当成字符串内容而放行，
/// 因此也要识别弯引号、heredoc（`$tag$…$tag$`）、嵌套注释和零宽空格。
pub(super) fn clickhouse_tokens(sql: &str) -> impl Iterator<Item = ClickHouseToken<'_>> {
    let mut position = 0;
    std::iter::from_fn(move || loop {
        let rest = &sql[position..];
        let first = rest.chars().next()?;
        let start = position;
        let line_comment = ["--", "//", "# ", "#!"].iter().any(|p| rest.starts_with(p));
        // 服务器还把以下零宽字符当作空白，从网页复制的 SQL 可能带有它们。
        let zero_width = matches!(
            first,
            '\u{180E}' | '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}'
        );
        let (kind, length) = if first.is_whitespace() || zero_width {
            (None, first.len_utf8())
        } else if line_comment {
            (None, rest.find('\n').unwrap_or(rest.len()))
        } else if rest.starts_with("/*") {
            (None, clickhouse_block_comment_len(rest))
        } else if let Some(length) = clickhouse_quoted_len(rest, first) {
            (Some(ClickHouseTokenKind::Quoted), length)
        } else if first.is_ascii_alphanumeric() || first == '_' {
            let length = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '$')))
                .unwrap_or(rest.len());
            (Some(ClickHouseTokenKind::Word), length)
        } else {
            (Some(ClickHouseTokenKind::Symbol), first.len_utf8())
        };
        position += length;
        if let Some(kind) = kind {
            return Some(ClickHouseToken {
                kind,
                text: &sql[start..position],
                start,
            });
        }
    })
}

/// 块注释的长度；ClickHouse 的块注释可以嵌套。
fn clickhouse_block_comment_len(sql: &str) -> usize {
    let bytes = sql.as_bytes();
    let mut depth = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"/*") {
            depth += 1;
            i += 2;
        } else if bytes[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    bytes.len()
}

/// `sql` 以引号或 heredoc 开头时返回其长度，未闭合则到结尾。
fn clickhouse_quoted_len(sql: &str, first: char) -> Option<usize> {
    match first {
        '\'' | '"' | '`' => {
            let bytes = sql.as_bytes();
            let quote = first as u8;
            let mut i = 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                } else if bytes[i] != quote {
                    i += 1;
                } else if bytes.get(i + 1) == Some(&quote) {
                    i += 2;
                } else {
                    return Some(i + 1);
                }
            }
            Some(bytes.len())
        }
        '‘' | '“' => {
            let close = if first == '‘' { '’' } else { '”' };
            Some(sql.find(close).map_or(sql.len(), |i| i + close.len_utf8()))
        }
        '$' => {
            let tag_len = 2 + sql[1..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?;
            let tag = sql.get(..tag_len).filter(|tag| tag.ends_with('$'))?;
            Some(2 * tag_len + sql[tag_len..].find(tag)?)
        }
        _ => None,
    }
}

/// 从语句的第一个关键字开始的词；`(SELECT 1)` 这样的查询先跳过左括号。
fn clickhouse_statement_tokens(sql: &str) -> impl Iterator<Item = ClickHouseToken<'_>> {
    clickhouse_tokens(sql).skip_while(|token| token.is_symbol("("))
}

/// `WITH` 之后的主语句只能是查询或 `INSERT INTO`，两个关键字相邻即为写语句。
/// 单独出现的 `insert` 等单词是列名或别名。
fn clickhouse_with_statement_writes(sql: &str) -> bool {
    clickhouse_tokens(sql)
        .zip(clickhouse_tokens(sql).skip(1))
        .any(|(token, next)| token.is_word("INSERT") && next.is_word("INTO"))
}

/// SQL 编辑器中 ClickHouse 返回结果集的语句类型。
pub(crate) fn clickhouse_sql_editor_returns_result_set(sql: &str) -> bool {
    const RESULT_KEYWORDS: &[&str] = &[
        "SELECT", "FROM", "SHOW", "DESCRIBE", "DESC", "EXPLAIN", "EXISTS", "CHECK",
    ];

    clickhouse_statement_tokens(sql)
        .next()
        .is_some_and(|first| {
            RESULT_KEYWORDS.iter().any(|word| first.is_word(word))
                || (first.is_word("WITH") && !clickhouse_with_statement_writes(sql))
        })
}

/// 只读连接上允许返回结果集的语句，`CHECK TABLE` 除外：它会补写缺失的 checksums.txt，
/// 复制表还会重新拉取损坏的分片，而服务器的 readonly 设置不阻止这些写入。
pub(crate) fn clickhouse_sql_editor_allowed_on_read_only_connection(sql: &str) -> bool {
    let mut words = clickhouse_statement_tokens(sql);
    if words.next().is_some_and(|token| token.is_word("CHECK")) {
        return words.next().is_some_and(|token| token.is_word("GRANT"));
    }
    clickhouse_sql_editor_returns_result_set(sql)
}

/// 语句末尾 `FORMAT 名称` 中的名称；其后只能是分号或 `SETTINGS`。
fn clickhouse_output_format(sql: &str) -> Option<ClickHouseToken<'_>> {
    // 这些词之后的 format 是列名、表名或别名，如 `ORDER BY format DESC`。
    const NAME_FOLLOWS: &[&str] = &["SELECT", "DISTINCT", "FROM", "JOIN", "BY", "AS"];

    let mut depth = 0usize;
    let mut found = None;
    let mut before_previous: Option<ClickHouseToken<'_>> = None;
    let mut previous: Option<ClickHouseToken<'_>> = None;
    let mut tokens = clickhouse_tokens(sql).peekable();
    while let Some(token) = tokens.next() {
        if token.is_symbol("([{") {
            depth += 1;
        } else if token.is_symbol(")]}") {
            depth = depth.saturating_sub(1);
        } else if depth == 0
            && token.kind != ClickHouseTokenKind::Symbol
            && previous.is_some_and(|previous| previous.is_word("FORMAT"))
        {
            let after_expression = before_previous.is_some_and(|before| match before.kind {
                ClickHouseTokenKind::Symbol => before.is_symbol(")]}*"),
                ClickHouseTokenKind::Word => !NAME_FOLLOWS.iter().any(|word| before.is_word(word)),
                ClickHouseTokenKind::Quoted => true,
            });
            let at_end = tokens
                .peek()
                .is_none_or(|next| next.is_symbol(";") || next.is_word("SETTINGS"));
            if after_expression && at_end {
                found = Some(token);
            }
        }
        before_previous = previous.replace(token);
    }
    found
}

pub(crate) fn parse_json_each_rows<T>(body: &str) -> Result<Vec<T>, String>
where
    T: DeserializeOwned,
{
    let mut rows = Vec::new();
    for (idx, line) in body.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        rows.push(
            serde_json::from_str(line)
                .map_err(|e| format!("解析 ClickHouse JSONEachRow 第 {} 行失败: {}", idx + 1, e))?,
        );
    }
    Ok(rows)
}

pub(crate) fn clickhouse_json_to_sql_execute_result(
    body: &str,
    elapsed: u64,
) -> Result<SqlExecuteResult, String> {
    let parsed = parse_json_result_body(body)?;

    let columns: Vec<String> = parsed.meta.into_iter().map(|m| m.name).collect();
    let has_duplicate_columns = columns.iter().collect::<BTreeSet<_>>().len() != columns.len();
    let mut budget = ResultBudget::default();
    budget.add_columns(&columns)?;
    let mut rows = Vec::with_capacity(parsed.data.len().min(MAX_RESULT_ROWS));
    for row in parsed.data {
        let values = clickhouse_json_row_values(row, &columns, has_duplicate_columns);
        budget.add_row(&values)?;
        rows.push(values);
    }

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

pub(crate) fn clickhouse_json_to_query_result(
    body: &str,
    total: u64,
    elapsed: u64,
) -> Result<QueryResult, String> {
    let parsed = parse_json_result_body(body)?;

    let columns: Vec<String> = parsed.meta.into_iter().map(|m| m.name).collect();
    let has_duplicate_columns = columns.iter().collect::<BTreeSet<_>>().len() != columns.len();
    let mut budget = ResultBudget::default();
    budget.add_columns(&columns)?;
    let mut rows = Vec::with_capacity(parsed.data.len().min(MAX_RESULT_ROWS));
    for row in parsed.data {
        let values = clickhouse_json_row_values(row, &columns, has_duplicate_columns);
        budget.add_row(&values)?;
        rows.push(values);
    }

    Ok(QueryResult {
        columns,
        rows,
        total,
        execution_time_ms: elapsed,
    })
}

fn clickhouse_json_literal(value: &JsonValue) -> Result<String, String> {
    match value {
        JsonValue::Null => Ok("NULL".to_string()),
        JsonValue::Bool(v) => Ok(if *v { "true" } else { "false" }.to_string()),
        JsonValue::Number(n) => Ok(n.to_string()),
        JsonValue::String(s) => Ok(clickhouse_str(s)),
        JsonValue::Array(_) | JsonValue::Object(_) => {
            Err("ClickHouse 行定位暂不支持 Array/Object 类型值".to_string())
        }
    }
}

pub(crate) fn build_insert_json_each_row(
    database: &str,
    table: &str,
    values: &HashMap<String, JsonValue>,
) -> Result<(String, String), String> {
    let mut columns = values.keys().cloned().collect::<Vec<_>>();
    columns.sort();

    // 列名列表不能为空；省略后空对象 `{}` 的各列都取默认值。
    let column_list = if columns.is_empty() {
        String::new()
    } else {
        let ids: Vec<_> = columns.iter().map(|column| clickhouse_id(column)).collect();
        format!(" ({})", ids.join(", "))
    };
    let sql = format!(
        "INSERT INTO {}{column_list} FORMAT JSONEachRow",
        clickhouse_table_ref(database, table)
    );

    let mut row = serde_json::Map::new();
    for column in columns {
        row.insert(
            column.clone(),
            values.get(&column).cloned().unwrap_or(JsonValue::Null),
        );
    }
    let payload = format!(
        "{}\n",
        serde_json::to_string(&row)
            .map_err(|e| format!("序列化 ClickHouse 插入数据失败: {}", e))?
    );

    Ok((sql, payload))
}

fn build_full_rows_where_from_primary_key_maps(
    primary_keys: Vec<HashMap<String, JsonValue>>,
) -> Result<String, String> {
    if primary_keys.is_empty() {
        return Err("缺少可安全定位列，无法查询完整行数据".to_string());
    }

    let mut columns = primary_keys[0].keys().cloned().collect::<Vec<_>>();
    columns.sort();
    if columns.is_empty() {
        return Err("缺少可安全定位列，无法查询完整行数据".to_string());
    }

    for row in &primary_keys {
        if row.len() != columns.len() || columns.iter().any(|column| !row.contains_key(column)) {
            return Err("存在不完整的 ClickHouse 行定位值".to_string());
        }
    }

    let clauses = primary_keys
        .iter()
        .map(|row| {
            columns
                .iter()
                .map(|column| {
                    let value = row
                        .get(column)
                        .ok_or_else(|| "存在不完整的 ClickHouse 行定位值".to_string())?;
                    Ok(format!(
                        "{} = {}",
                        clickhouse_id(column),
                        clickhouse_json_literal(value)?
                    ))
                })
                .collect::<Result<Vec<_>, String>>()
                .map(|parts| format!("({})", parts.join(" AND ")))
        })
        .collect::<Result<Vec<_>, String>>()?;

    Ok(clauses.join(" OR "))
}

pub(crate) fn build_full_rows_sql(
    database: &str,
    table: &str,
    primary_key_column: Option<&str>,
    primary_key_values: Vec<JsonValue>,
) -> Result<String, String> {
    let column = primary_key_column
        .map(str::trim)
        .filter(|column| !column.is_empty())
        .ok_or_else(|| "缺少可安全定位列，无法查询完整行数据".to_string())?;
    if primary_key_values.is_empty() {
        return Err("缺少可安全定位列，无法查询完整行数据".to_string());
    }
    let values = primary_key_values
        .iter()
        .map(clickhouse_json_literal)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(format!(
        "SELECT * FROM {} WHERE {} IN ({}) FORMAT JSON",
        clickhouse_table_ref(database, table),
        clickhouse_id(column),
        values.join(", ")
    ))
}

pub(crate) fn build_full_rows_sql_by_primary_keys(
    database: &str,
    table: &str,
    primary_keys: Vec<HashMap<String, JsonValue>>,
) -> Result<String, String> {
    let where_sql = build_full_rows_where_from_primary_key_maps(primary_keys)?;
    Ok(format!(
        "SELECT * FROM {} WHERE {} FORMAT JSON",
        clickhouse_table_ref(database, table),
        where_sql
    ))
}

/// 旧版本不认识该设置，或当前账号不能修改它。服务器在执行语句之前就会拒绝。
fn setting_rejected(error: &str, setting: &str) -> bool {
    error.contains(setting)
        && [
            // 21.x 及更早版本的报错没有末尾的错误名。
            "Unknown setting",
            "UNKNOWN_SETTING",
            "READONLY",
            "SETTING_CONSTRAINT_VIOLATION",
            "CANNOT_SET",
        ]
        .iter()
        .any(|kind| error.contains(kind))
}

/// Decimal 默认写成 JSON 数字，解析为 f64 会丢失精度，因此与 64 位整数一样要求加引号。
/// 22.9 之前的版本没有这个设置，去掉后重试，保证仍能查出数据。
const QUOTE_DECIMALS_SETTING: &str = "output_format_json_quote_decimals";

async fn fetch_json_result(client: &Client, sql: &str, context: &str) -> Result<String, String> {
    let quoting = client.clone().with_setting(QUOTE_DECIMALS_SETTING, "1");
    match request_json_result(&quoting, sql, context).await {
        Err(error) if setting_rejected(&error, QUOTE_DECIMALS_SETTING) => {
            request_json_result(client, sql, context).await
        }
        result => result,
    }
}

/// `sql` 是已拼好的完整语句，其中的 `?` 不是占位符，因此用 `query_raw` 原样发送；
/// `query` 会对 `?` 报错，并把 `??` 静默改写成 `?`。
async fn request_json_result(client: &Client, sql: &str, context: &str) -> Result<String, String> {
    let mut cursor = client
        .query_raw(sql)
        .with_setting("wait_end_of_query", "1")
        .with_setting("max_result_rows", MAX_RESULT_ROWS.to_string())
        .with_setting("max_result_bytes", MAX_RESULT_BYTES.to_string())
        .with_setting("result_overflow_mode", "throw")
        .with_setting("output_format_json_quote_64bit_integers", "1")
        // 默认把浮点数 nan 和 inf 写成 null，与真正的 NULL 无法区分。
        .with_setting("output_format_json_quote_denormals", "1")
        .fetch_bytes("JSON")
        .map_err(|e| format!("{}: {}", context, e))?;
    let mut bytes = Vec::new();
    while let Some(chunk) = cursor
        .next()
        .await
        .map_err(|e| format!("{}: {}", context, e))?
    {
        extend_clickhouse_response(&mut bytes, &chunk, MAX_RESULT_BYTES)?;
    }
    String::from_utf8(bytes)
        .map_err(|e| format!("{}: ClickHouse 返回了非 UTF-8 JSON: {}", context, e))
}

fn extend_clickhouse_response(
    response: &mut Vec<u8>,
    chunk: &[u8],
    max_bytes: usize,
) -> Result<(), String> {
    if response.len().saturating_add(chunk.len()) > max_bytes {
        return Err(result_bytes_exceeded());
    }
    response.extend_from_slice(chunk);
    Ok(())
}

pub(crate) async fn fetch_json_each_rows<T>(query: Query, context: &str) -> Result<Vec<T>, String>
where
    T: DeserializeOwned,
{
    let mut cursor = query
        .fetch_bytes("JSONEachRow")
        .map_err(|e| format!("{}: {}", context, e))?;
    let bytes = cursor
        .collect()
        .await
        .map_err(|e| format!("{}: {}", context, e))?;
    let text = std::str::from_utf8(bytes.as_ref())
        .map_err(|e| format!("{}: ClickHouse 返回了非 UTF-8 JSONEachRow: {}", context, e))?;
    parse_json_each_rows(text).map_err(|e| format!("{}: {}", context, e))
}

pub(crate) fn map_clickhouse_table_row(row: ClickHouseTableRow) -> TableInfo {
    let table_type = if row.table_type == "VIEW" {
        "VIEW".to_string()
    } else {
        "TABLE".to_string()
    };

    TableInfo {
        name: row.name,
        table_type,
        engine: if row.engine.is_empty() {
            None
        } else {
            Some(row.engine)
        },
        rows: row.total_rows,
        data_length: row.total_bytes,
        index_length: None,
        comment: row.comment,
    }
}

fn clickhouse_type_is_nullable(column_type: &str) -> bool {
    let compact: String = column_type.chars().filter(|c| !c.is_whitespace()).collect();
    compact.starts_with("Nullable(") || compact.starts_with("LowCardinality(Nullable(")
}

fn format_clickhouse_default_value(kind: &str, expression: &str) -> Option<String> {
    let kind = kind.trim();
    let expression = expression.trim();
    match (kind.is_empty(), expression.is_empty()) {
        (true, true) => None,
        (true, false) => Some(expression.to_string()),
        (false, true) => Some(kind.to_string()),
        (false, false) => Some(format!("{} {}", kind, expression)),
    }
}

pub(crate) fn map_clickhouse_column_row(row: ClickHouseColumnRow) -> ColumnInfo {
    let key = if row.is_in_primary_key == 1 {
        "PRI".to_string()
    } else {
        String::new()
    };
    let extra = if row.is_in_primary_key == 0 && row.is_in_sorting_key == 1 {
        "sorting key".to_string()
    } else {
        String::new()
    };

    ColumnInfo {
        name: row.name,
        nullable: clickhouse_type_is_nullable(&row.column_type),
        column_type: row.column_type,
        key,
        default_value: format_clickhouse_default_value(&row.default_kind, &row.default_expression),
        extra,
        comment: row.comment,
    }
}

pub(crate) fn map_clickhouse_completion_rows(
    rows: Vec<ClickHouseCompletionRow>,
) -> (Vec<SqlCompletionTable>, Vec<SqlCompletionColumn>) {
    let mut seen_tables = BTreeSet::new();
    let mut tables = Vec::new();
    let mut columns = Vec::new();

    for row in rows {
        if seen_tables.insert(row.table_name.clone()) {
            tables.push(SqlCompletionTable {
                name: row.table_name.clone(),
            });
        }
        if let Some(name) = row.column_name {
            columns.push(SqlCompletionColumn {
                table: row.table_name,
                name,
                data_type: row.column_type,
            });
        }
    }

    (tables, columns)
}

pub async fn list_databases(client: &Client) -> Result<Vec<String>, String> {
    let rows: Vec<ClickHouseDatabaseRow> =
        fetch_json_each_rows(client.query(list_databases_sql()), "查询数据库列表失败").await?;
    Ok(rows.into_iter().map(|row| row.name).collect())
}

#[derive(Deserialize, specta::Type)]
pub(crate) struct ClickHouseBatchTableRow {
    database: String,
    #[serde(flatten)]
    table: ClickHouseTableRow,
}

pub async fn list_tables_batch(
    client: &Client,
    databases: &[String],
) -> Result<Vec<DatabaseTableList>, String> {
    let databases = normalize_databases(databases)?;
    if databases.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<ClickHouseBatchTableRow> = fetch_json_each_rows(
        client.query(list_tables_batch_sql()).bind(&databases),
        "查询表列表失败",
    )
    .await?;
    group_tables(
        &databases,
        rows.into_iter()
            .map(|row| (row.database, map_clickhouse_table_row(row.table))),
    )
}

pub async fn get_table_structure(
    client: &Client,
    database: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>, String> {
    let rows: Vec<ClickHouseColumnRow> = fetch_json_each_rows(
        client
            .query(table_structure_sql())
            .bind(database)
            .bind(table),
        "查询表结构失败",
    )
    .await?;
    Ok(rows.into_iter().map(map_clickhouse_column_row).collect())
}

pub async fn get_sql_completion_metadata(
    client: &Client,
    database: Option<String>,
) -> Result<SqlCompletionMetadata, String> {
    let databases = list_databases(client).await?;
    let Some(db) = database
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

    let rows: Vec<ClickHouseCompletionRow> = fetch_json_each_rows(
        client.query(sql_completion_metadata_sql()).bind(&db),
        "查询 SQL 补全元数据失败",
    )
    .await?;
    let (tables, columns) = map_clickhouse_completion_rows(rows);

    Ok(SqlCompletionMetadata {
        databases,
        tables,
        columns,
    })
}

pub async fn fetch_primary_keys(
    client: &Client,
    database: &str,
    table: &str,
) -> Result<Vec<String>, String> {
    let rows: Vec<ClickHousePrimaryKeyRow> = fetch_json_each_rows(
        client
            .query(fetch_primary_keys_sql())
            .bind(database)
            .bind(table),
        "查询主键信息失败",
    )
    .await?;
    Ok(rows.into_iter().map(|row| row.name).collect())
}

fn where_sql_from_clause(where_clause: Option<&str>) -> Result<String, String> {
    match where_clause {
        Some(w) if !w.trim().is_empty() => {
            validate_where_clause(w)?;
            Ok(format!(" WHERE {}", w))
        }
        _ => Ok(String::new()),
    }
}

fn clickhouse_count_from_json(body: &str) -> Result<u64, String> {
    let parsed = parse_json_result_body(body)?;
    let first_name = parsed
        .meta
        .first()
        .map(|meta| meta.name.as_str())
        .ok_or_else(|| "ClickHouse count 查询未返回列信息".to_string())?;
    let value = parsed
        .data
        .first()
        .and_then(|row| row.get(first_name))
        .ok_or_else(|| "ClickHouse count 查询未返回数据".to_string())?;
    match value {
        JsonValue::Number(n) => n
            .as_u64()
            .ok_or_else(|| "ClickHouse count 返回了非法数值".to_string()),
        JsonValue::String(s) => s
            .parse::<u64>()
            .map_err(|e| format!("解析 ClickHouse count 失败: {}", e)),
        _ => Err("ClickHouse count 返回了非数字结果".to_string()),
    }
}

pub async fn query_table_count_cancellable(
    client: &Client,
    database: &str,
    table: &str,
    where_clause: Option<&str>,
    cancellation: &TableQueryCancellation,
) -> Result<u64, String> {
    run_cancellable_table_query(client, cancellation, |query_client| async move {
        query_table_count(&query_client, database, table, where_clause).await
    })
    .await
}

pub async fn query_table_data_cancellable(
    client: &Client,
    request: &TableDataRequest,
    cancellation: &TableQueryCancellation,
) -> Result<QueryResult, String> {
    run_cancellable_table_query(client, cancellation, |query_client| async move {
        query_table_data(&query_client, request).await
    })
    .await
}

async fn run_cancellable_table_query<T, F, Q>(
    client: &Client,
    cancellation: &TableQueryCancellation,
    query: F,
) -> Result<T, String>
where
    F: Fn(Client) -> Q,
    Q: std::future::Future<Output = Result<T, String>>,
{
    // 使用后端生成的 UUID，取消 SQL 无需拼接任何前端标识。
    let query_id = format!("table-{}", uuid::Uuid::new_v4());
    let query_client = client.clone().with_setting("query_id", query_id.clone());
    const CLOSE_SETTING: &str = "cancel_http_readonly_queries_on_client_close";
    let mut result = cancellation
        .run(query(query_client.clone().with_setting(CLOSE_SETTING, "1")))
        .await;
    if matches!(&result, Err(error) if setting_rejected(error, CLOSE_SETTING)) {
        // 旧版本/受限账号可能禁止此设置，仅重试本次只读请求；仍使用原 query_id 主动 KILL。
        // 其他 SQL 错误不重试，取消后的请求也由 run 在执行前拒绝。
        result = cancellation.run(query(query_client)).await;
    }
    finish_table_query(client, &query_id, result, cancellation).await
}

async fn finish_table_query<T>(
    client: &Client,
    query_id: &str,
    result: Result<T, String>,
    cancellation: &TableQueryCancellation,
) -> Result<T, String> {
    if cancellation.is_cancelled() {
        let kill = format!("KILL QUERY WHERE query_id = '{}' SYNC", query_id);
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.query(&kill).execute(),
        )
        .await;
    }
    result
}

pub async fn query_table_count(
    client: &Client,
    database: &str,
    table: &str,
    where_clause: Option<&str>,
) -> Result<u64, String> {
    let where_sql = where_sql_from_clause(where_clause)?;
    let sql = clickhouse_count_query(database, table, &where_sql);
    let body = fetch_json_result(client, &sql, "查询总数失败").await?;
    clickhouse_count_from_json(&body)
}

pub async fn query_table_data(
    client: &Client,
    request: &TableDataRequest,
) -> Result<QueryResult, String> {
    let start = Instant::now();
    let (database, table) = (request.database.as_str(), request.table.as_str());
    let where_sql = where_sql_from_clause(request.where_clause.as_deref())?;

    let total = if request.skip_count == Some(true) {
        0
    } else {
        let sql = clickhouse_count_query(database, table, &where_sql);
        let body = fetch_json_result(client, &sql, "查询总数失败").await?;
        clickhouse_count_from_json(&body)?
    };

    let select_part = match &request.select_columns {
        Some(cols) if !cols.is_empty() => {
            let pk_cols = fetch_primary_keys(client, database, table).await?;
            let mut merged = cols.clone();
            for pk in pk_cols {
                if !merged.iter().any(|column| column == &pk) {
                    merged.push(pk);
                }
            }
            merged
                .iter()
                .map(|column| clickhouse_id(column))
                .collect::<Vec<_>>()
                .join(", ")
        }
        _ => "*".to_string(),
    };

    let order_sql = clickhouse_order_by(&request.sort_pairs());
    let offset = request.page.saturating_sub(1) as u64 * request.page_size as u64;
    let sql = clickhouse_paginated_json_sql(ClickHouseSelectPage {
        columns_sql: &select_part,
        database,
        table,
        where_sql: &where_sql,
        order_sql: &order_sql,
        limit: request.page_size as u64,
        offset,
    });
    let body = fetch_json_result(client, &sql, "查询数据失败").await?;
    clickhouse_json_to_query_result(&body, total, start.elapsed().as_millis() as u64)
}

pub async fn insert_row(
    client: &Client,
    database: &str,
    table: &str,
    values: HashMap<String, JsonValue>,
) -> Result<u64, String> {
    let (sql, payload) = build_insert_json_each_row(database, table, &values)?;
    let query = format!("{}\n{}", sql, payload);
    client
        .query_raw(&query)
        .execute()
        .await
        .map_err(|e| format!("插入数据失败: {}", e))?;
    Ok(1)
}

pub async fn query_full_rows(
    client: &Client,
    database: &str,
    table: &str,
    primary_key_column: &str,
    primary_key_values: Vec<JsonValue>,
    primary_keys: Option<Vec<HashMap<String, JsonValue>>>,
) -> Result<QueryResult, String> {
    let start = Instant::now();
    let sql = match primary_keys {
        Some(rows) if !rows.is_empty() => {
            build_full_rows_sql_by_primary_keys(database, table, rows)?
        }
        _ => build_full_rows_sql(
            database,
            table,
            Some(primary_key_column),
            primary_key_values,
        )?,
    };
    let body = fetch_json_result(client, &sql, "查询完整行数据失败").await?;
    let mut result = clickhouse_json_to_query_result(&body, 0, start.elapsed().as_millis() as u64)?;
    result.total = result.rows.len() as u64;
    Ok(result)
}

fn clickhouse_grant_privileges(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let upper = trimmed.to_uppercase();
    if !upper.starts_with("GRANT ") {
        return None;
    }
    let rest = trimmed.get(6..)?;
    let rest_upper = upper.get(6..)?;
    let on_pos = rest_upper.find(" ON ")?;
    Some(rest[..on_pos].trim())
}

fn clickhouse_grant_line_implies_write(line: &str) -> bool {
    let Some(privileges) = clickhouse_grant_privileges(line) else {
        return true;
    };
    let upper = privileges.to_uppercase();
    if upper.contains("ALL") {
        return true;
    }

    for part in privileges.split(',') {
        let privilege = part.trim().to_uppercase();
        if privilege.is_empty() {
            continue;
        }
        match privilege.as_str() {
            "SELECT" | "SHOW" | "EXISTS" | "INTROSPECTION" => {}
            _ => return true,
        }
    }

    false
}

async fn fetch_readonly_setting(client: &Client) -> Result<bool, String> {
    let rows: Vec<ClickHouseReadOnlySettingRow> = fetch_json_each_rows(
        client.query(readonly_setting_sql()),
        "查询 ClickHouse readonly 设置失败",
    )
    .await?;

    Ok(rows.first().is_some_and(|row| row.readonly != 0))
}

async fn fetch_grant_write_capable(client: &Client) -> bool {
    let result = match fetch_json_result(client, "SHOW GRANTS", "查询 ClickHouse 权限失败").await
    {
        Ok(body) => clickhouse_json_to_sql_execute_result(&body, 0),
        Err(_) => return false,
    };
    let result = match result {
        Ok(result) => result,
        Err(_) => return false,
    };
    let Some(rows) = result.rows else {
        return false;
    };
    if rows.is_empty() {
        return false;
    }

    rows.iter().any(|row| {
        row.first()
            .and_then(JsonValue::as_str)
            .is_some_and(clickhouse_grant_line_implies_write)
    })
}

/// 指定了非空库名时返回以它为默认库的客户端。
fn client_for_database(client: &Client, database: Option<&str>) -> Client {
    match database.map(str::trim).filter(|db| !db.is_empty()) {
        Some(db) => client.clone().with_database(db.to_string()),
        None => client.clone(),
    }
}

/// 执行前登记，使执行中的取消得到明确的不支持提示。
pub async fn execute_script(
    client: &Client,
    script: &SqlScript,
    execution: Option<SqlExecution<'_>>,
) -> Result<ScriptOutcome, String> {
    let client = client_for_database(client, script.database.as_deref());
    let run = async {
        for sql in &script.statements {
            script.stop.check()?;
            let result = run_sql_on_client(&client, sql, script.read_only, Instant::now()).await?;
            (script.on_result)(result);
        }
        Ok::<_, String>(())
    };
    let result = run_registered(
        execution,
        RunningQuery::Unsupported("ClickHouse 暂不支持主动取消查询"),
        run,
    )
    .await;
    Ok(ScriptOutcome {
        error: result.err(),
        transaction: TransactionEnd::Closed,
    })
}

pub async fn explain_sql(
    client: &Client,
    database: Option<&str>,
    sql: &str,
) -> Result<SqlExecuteResult, String> {
    let explain_stmt = explain_statement(SqlImportDialect::ClickHouse, sql, false);
    validate_sql_input(&explain_stmt)?;
    let client = client_for_database(client, database);
    run_sql_on_client(&client, &explain_stmt, false, Instant::now()).await
}

pub async fn run_sql_on_client(
    client: &Client,
    sql: &str,
    read_only: bool,
    start: Instant,
) -> Result<SqlExecuteResult, String> {
    if read_only && !clickhouse_sql_editor_allowed_on_read_only_connection(sql) {
        return Err(
            "当前连接为只读模式，仅允许 SELECT/SHOW/DESCRIBE/EXPLAIN/WITH 等读操作".to_string(),
        );
    }

    let returns_result_set = clickhouse_sql_editor_returns_result_set(sql);
    let format = returns_result_set
        .then(|| clickhouse_output_format(sql))
        .flatten();
    // FORMAT Null 表示只执行、不要结果。
    let discards_result = format.is_some_and(|name| {
        name.text
            .trim_matches(['`', '"'])
            .eq_ignore_ascii_case("Null")
    });
    if returns_result_set && !discards_result {
        // 结果以表格展示，语句自带的输出格式统一换成可解析的 JSON。
        let sql = match format {
            Some(name) => Cow::Owned(format!(
                "{}JSON{}",
                &sql[..name.start],
                &sql[name.start + name.text.len()..]
            )),
            None => Cow::Borrowed(sql),
        };
        let body = fetch_json_result(client, &sql, "执行 ClickHouse 查询失败").await?;
        let elapsed = start.elapsed().as_millis() as u64;
        return clickhouse_json_to_sql_execute_result(&body, elapsed);
    }

    client
        .query_raw(sql)
        .execute()
        .await
        .map_err(|e| format!("执行 ClickHouse SQL 失败: {}", e))?;

    let elapsed = start.elapsed().as_millis() as u64;
    Ok(SqlExecuteResult {
        result_type: "modify".to_string(),
        columns: None,
        rows: None,
        affected_rows: Some(0),
        message: format!("执行成功 (耗时 {}ms)", elapsed),
        execution_time_ms: elapsed,
        has_more: false,
    })
}

pub async fn get_session_info(
    client: &Client,
    database: Option<&str>,
    read_only: bool,
) -> Result<SessionInfo, String> {
    let client = &client_for_database(client, database);
    let rows: Vec<ClickHouseSessionRow> = fetch_json_each_rows(
        client.query(session_info_sql()),
        "读取 ClickHouse 会话信息失败",
    )
    .await?;
    let row = rows
        .into_iter()
        .next()
        .ok_or_else(|| "无法读取 ClickHouse 会话信息".to_string())?;

    let server_read_only = fetch_readonly_setting(client).await.unwrap_or(false);
    let grant_write_capable =
        !read_only && !server_read_only && fetch_grant_write_capable(client).await;

    Ok(SessionInfo {
        version: row.version,
        hostname: row.hostname,
        server_read_only,
        max_execution_time_ms: 0,
        time_zone: row.time_zone,
        database: row.database,
        default_schema: None,
        connection_id: 0,
        grant_write_capable,
    })
}

#[cfg(test)]
mod tests {
    use crate::db_ws::db::connection::ConnectionManager;
    use crate::db_ws::models::types::{ConnectionConfig, DatabaseType};
    use reqwest::Url;

    fn sample_config() -> ConnectionConfig {
        ConnectionConfig {
            id: None,
            database_type: DatabaseType::ClickHouse,
            name: "ClickHouse".to_string(),
            host: "ch.example.com".to_string(),
            port: 8123,
            username: "default".to_string(),
            password: None,
            database: Some("analytics".to_string()),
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
    fn table_result_budget_rejects_rows_beyond_limit() {
        let body = format!(
            r#"{{"meta":[{{"name":"n","type":"UInt8"}}],"data":[{}]}}"#,
            std::iter::repeat_n(r#"{"n":1}"#, super::MAX_RESULT_ROWS + 1)
                .collect::<Vec<_>>()
                .join(",")
        );
        let result = super::clickhouse_json_to_query_result(&body, 0, 0);
        assert!(result.is_err(), "表读取必须检查行预算");
        assert!(result.unwrap_err().contains("最大行数"));
    }

    #[test]
    fn clickhouse_url_defaults_to_http() {
        let config = sample_config();

        let url = super::clickhouse_url("ch.example.com", 8123, &config).unwrap();

        assert_eq!(url, "http://ch.example.com:8123");
    }

    #[test]
    fn clickhouse_url_required_ssl_uses_https() {
        let mut config = sample_config();
        config.ssl_mode = Some("required".to_string());

        let url = super::clickhouse_url("127.0.0.1", 18123, &config).unwrap();

        assert_eq!(url, "https://127.0.0.1:18123");
    }

    #[test]
    fn clickhouse_url_rejects_custom_tls_modes_for_now() {
        for mode in ["verify_ca", "verify_identity", "required_insecure"] {
            let mut config = sample_config();
            config.ssl_mode = Some(mode.to_string());

            let err = super::clickhouse_url("ch.example.com", 8123, &config).unwrap_err();

            assert!(err.contains("ClickHouse 暂不支持"));
        }
    }

    #[test]
    fn clickhouse_metadata_sql_uses_system_tables_and_bound_filters() {
        let databases_sql = super::list_databases_sql();
        assert!(databases_sql.contains("FROM system.databases"));
        assert!(databases_sql.contains("WHERE name NOT IN"));
        assert!(databases_sql.contains("'system'"));
        assert!(databases_sql.contains("'INFORMATION_SCHEMA'"));

        let tables_sql = super::list_tables_batch_sql();
        assert!(tables_sql.contains("FROM system.tables"));
        assert!(tables_sql.contains("WHERE database IN ?"));
        assert!(tables_sql.contains("engine IN ('View', 'MaterializedView', 'LiveView')"));

        let structure_sql = super::table_structure_sql();
        assert!(structure_sql.contains("FROM system.columns"));
        assert!(structure_sql.contains("WHERE database = ? AND table = ?"));
        assert!(structure_sql.contains("ORDER BY position"));

        let completion_sql = super::sql_completion_metadata_sql();
        assert!(completion_sql.contains("FROM system.tables AS t"));
        assert!(completion_sql.contains("LEFT JOIN system.columns AS c"));
        assert!(completion_sql.contains("WHERE t.database = ?"));
    }

    #[test]
    fn clickhouse_table_rows_map_views_and_nullable_sizes() {
        let json = r#"
{"name":"events","table_type":"TABLE","engine":"MergeTree","total_rows":"42","total_bytes":"4096","comment":"fact table"}
{"name":"daily_mv","table_type":"VIEW","engine":"MaterializedView","total_rows":null,"total_bytes":null,"comment":""}
"#;

        let rows: Vec<super::ClickHouseTableRow> =
            super::parse_json_each_rows(json).expect("valid JSONEachRow");
        let mapped = rows
            .into_iter()
            .map(super::map_clickhouse_table_row)
            .collect::<Vec<_>>();

        assert_eq!(mapped[0].name, "events");
        assert_eq!(mapped[0].table_type, "TABLE");
        assert_eq!(mapped[0].engine.as_deref(), Some("MergeTree"));
        assert_eq!(mapped[0].rows, Some(42));
        assert_eq!(mapped[0].data_length, Some(4096));
        assert_eq!(mapped[0].index_length, None);
        assert_eq!(mapped[0].comment, "fact table");

        assert_eq!(mapped[1].name, "daily_mv");
        assert_eq!(mapped[1].table_type, "VIEW");
        assert_eq!(mapped[1].engine.as_deref(), Some("MaterializedView"));
        assert_eq!(mapped[1].rows, None);
        assert_eq!(mapped[1].data_length, None);
    }

    #[test]
    fn clickhouse_column_rows_map_primary_sorting_and_defaults() {
        let json = r#"
{"name":"id","column_type":"UInt64","default_kind":"","default_expression":"","comment":"identifier","is_in_primary_key":1,"is_in_sorting_key":1}
{"name":"name","column_type":"LowCardinality(Nullable(String))","default_kind":"DEFAULT","default_expression":"'anonymous'","comment":"","is_in_primary_key":0,"is_in_sorting_key":0}
{"name":"created_at","column_type":"DateTime","default_kind":"MATERIALIZED","default_expression":"now()","comment":"created","is_in_primary_key":0,"is_in_sorting_key":1}
"#;

        let rows: Vec<super::ClickHouseColumnRow> =
            super::parse_json_each_rows(json).expect("valid JSONEachRow");
        let mapped = rows
            .into_iter()
            .map(super::map_clickhouse_column_row)
            .collect::<Vec<_>>();

        assert_eq!(mapped[0].name, "id");
        assert!(!mapped[0].nullable);
        assert_eq!(mapped[0].key, "PRI");
        assert_eq!(mapped[0].default_value, None);
        assert_eq!(mapped[0].extra, "");
        assert_eq!(mapped[0].comment, "identifier");

        assert_eq!(mapped[1].name, "name");
        assert!(mapped[1].nullable);
        assert_eq!(mapped[1].key, "");
        assert_eq!(
            mapped[1].default_value.as_deref(),
            Some("DEFAULT 'anonymous'")
        );

        assert_eq!(mapped[2].name, "created_at");
        assert_eq!(mapped[2].key, "");
        assert_eq!(mapped[2].extra, "sorting key");
        assert_eq!(
            mapped[2].default_value.as_deref(),
            Some("MATERIALIZED now()")
        );
    }

    #[test]
    fn clickhouse_completion_rows_deduplicate_tables_without_per_table_queries() {
        let json = r#"
{"table_name":"events","column_name":"id","column_type":"UInt64"}
{"table_name":"events","column_name":"payload","column_type":"String"}
{"table_name":"empty_table","column_name":null,"column_type":null}
"#;

        let rows: Vec<super::ClickHouseCompletionRow> =
            super::parse_json_each_rows(json).expect("valid JSONEachRow");
        let (tables, columns) = super::map_clickhouse_completion_rows(rows);

        assert_eq!(
            tables.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            vec!["events", "empty_table"]
        );
        assert_eq!(columns.len(), 2);
        assert_eq!(columns[0].table, "events");
        assert_eq!(columns[0].name, "id");
        assert_eq!(columns[0].data_type.as_deref(), Some("UInt64"));
    }

    #[test]
    fn clickhouse_primary_key_sql_reads_system_columns_once() {
        let sql = super::fetch_primary_keys_sql();

        assert!(sql.contains("FROM system.columns"));
        assert!(sql.contains("WHERE database = ? AND table = ?"));
        assert!(sql.contains("is_in_primary_key = 1"));
        assert!(sql.contains("ORDER BY position"));
    }

    #[test]
    fn clickhouse_sql_editor_classifies_result_set_statements() {
        for sql in [
            "SELECT 1",
            " show tables",
            "DESCRIBE events",
            "desc events",
            "EXPLAIN SELECT * FROM events",
            "WITH latest AS (SELECT 1) SELECT * FROM latest",
            "FROM events SELECT id",
            "EXISTS TABLE events",
            "CHECK TABLE events",
            "CHECK GRANT SELECT ON events",
            "(SELECT 1)",
            "((SELECT 1) UNION ALL (SELECT 2))",
            "\u{feff}SELECT 1",
            "( /* c */ WITH 1 AS x SELECT x)",
            "/* a /* 嵌套 */ b */ SELECT 1",
            "// c\nSELECT 1",
            "# c\nSELECT 1",
            "#!c\n-- d\nSELECT 1",
        ] {
            assert!(
                super::clickhouse_sql_editor_returns_result_set(sql),
                "{sql} should return a result set"
            );
        }

        for sql in [
            "INSERT INTO events VALUES (1)",
            "CREATE TABLE events (id UInt64) ENGINE = MergeTree ORDER BY id",
            "DROP TABLE events",
            "WITH x AS (SELECT 1) INSERT INTO events SELECT * FROM x",
            "(INSERT INTO events VALUES (1))",
            "SYSTEM FLUSH LOGS",
            "/* a /* SELECT */ b */ DROP TABLE events",
            "`SELECT` 1",
            "",
        ] {
            assert!(
                !super::clickhouse_sql_editor_returns_result_set(sql),
                "{sql} should not be treated as a read-only result set"
            );
        }
    }

    #[test]
    fn clickhouse_read_only_connections_allow_only_result_sets() {
        assert!(
            super::clickhouse_sql_editor_allowed_on_read_only_connection(
                "SELECT count() FROM events"
            )
        );
        assert!(
            super::clickhouse_sql_editor_allowed_on_read_only_connection(
                "WITH x AS (SELECT 1) SELECT * FROM x"
            )
        );
        assert!(!super::clickhouse_sql_editor_allowed_on_read_only_connection("USE analytics"));
        assert!(
            !super::clickhouse_sql_editor_allowed_on_read_only_connection(
                "ALTER TABLE events DELETE WHERE id = 1"
            )
        );
    }

    #[test]
    fn clickhouse_with_queries_ignore_keywords_used_as_names_or_text() {
        for sql in [
            "WITH x AS (SELECT name FROM system.tables) SELECT * FROM x",
            "WITH x AS (SELECT update, delete FROM t) SELECT x.update, insert FROM x",
            "WITH 1 AS insert SELECT insert",
            "WITH 1 SELECT 2",
            "WITH 'INSERT INTO t' AS x SELECT x",
            "WITH 'it\\'s INSERT INTO t' AS x SELECT x",
            "WITH ‘INSERT INTO t’ AS x SELECT x",
            "WITH $a$ ' INSERT INTO t $a$ AS x SELECT x",
            "WITH 1 AS `INSERT INTO t` SELECT `INSERT INTO t`",
            "WITH 1 AS x -- INSERT INTO t\nSELECT x",
            "WITH 1 AS x /* /* */ INSERT INTO t */ SELECT x",
            "WITH x AS (SELECT 1) FROM x SELECT *",
        ] {
            assert!(
                super::clickhouse_sql_editor_allowed_on_read_only_connection(sql),
                "应视为查询：{sql}"
            );
        }
    }

    #[test]
    fn clickhouse_with_insert_is_rejected_whatever_precedes_it() {
        for prefix in [
            "WITH x AS (SELECT 1)",
            "WITH 1",
            "WITH 1 AS select",
            "with 'a\\\\' AS x",
            "WITH 'it''s' AS x",
            "WITH ‘it's’ AS x",
            "WITH “it's” AS x",
            "WITH $$it's$$ AS x",
            "WITH $a$ $$ ' $a$ AS x",
            "WITH 1 AS x /* ' */",
            "WITH 1 AS x -- '\n",
            "WITH 1 AS x // '\n",
            "WITH 1 AS x # '\n",
            "/* ' */ ( WITH 1 AS x",
        ] {
            for insert in [
                "INSERT INTO t SELECT 'a'",
                "insert /* c */ into t SELECT 'a'",
                "INSERT\u{200B}INTO t SELECT 'a'",
                "INSERT\u{a0}\u{feff}INTO t SELECT 'a'",
            ] {
                let sql = format!("{prefix} {insert}");
                assert!(
                    !super::clickhouse_sql_editor_allowed_on_read_only_connection(&sql),
                    "只读连接应拒绝：{sql}"
                );
                assert!(!super::clickhouse_sql_editor_returns_result_set(&sql));
            }
        }
    }

    #[test]
    fn clickhouse_read_only_connections_reject_check_table() {
        for (sql, allowed) in [
            ("CHECK TABLE events", false),
            ("check all tables", false),
            ("/* c */ CHECK TABLE events PARTITION 1", false),
            ("CHECK GRANT SELECT ON events", true),
            ("EXISTS TABLE events", true),
            ("(SELECT 1)", true),
        ] {
            assert_eq!(
                super::clickhouse_sql_editor_allowed_on_read_only_connection(sql),
                allowed,
                "{sql}"
            );
        }
    }

    #[test]
    fn clickhouse_output_format_finds_only_the_format_clause() {
        for (sql, expected) in [
            ("SELECT 1 FORMAT JSONEachRow", Some("JSONEachRow")),
            ("SELECT 1 format `TSV` ; ", Some("`TSV`")),
            ("SELECT * FORMAT TSV", Some("TSV")),
            ("(SELECT 1) FORMAT TSV -- c", Some("TSV")),
            ("SELECT 'a' FORMAT Null", Some("Null")),
            ("SELECT 1 FORMAT CSV SETTINGS max_threads = 1", Some("CSV")),
            ("SELECT 1 SETTINGS max_threads = 1 FORMAT CSV", Some("CSV")),
            ("SELECT a FROM t ORDER BY a DESC FORMAT CSV", Some("CSV")),
            ("SELECT 1 AS format FORMAT CSV", Some("CSV")),
            (
                "SELECT format FROM t GROUP BY format FORMAT CSV",
                Some("CSV"),
            ),
            ("SHOW TABLES FORMAT TSV", Some("TSV")),
            ("SELECT format FROM t", None),
            ("SELECT format, 1 AS format", None),
            ("SELECT * FROM t ORDER BY format DESC", None),
            ("SELECT * FROM t ORDER BY a, format DESC", None),
            ("SELECT * FROM t ORDER BY t.format DESC", None),
            ("SELECT * FROM format FINAL", None),
            (
                "SELECT * FROM t WHERE format SETTINGS max_threads = 1",
                None,
            ),
            ("SELECT ' FORMAT CSV'", None),
            ("SELECT 1 -- FORMAT CSV", None),
            ("SELECT 1", None),
        ] {
            assert_eq!(
                super::clickhouse_output_format(sql).map(|token| token.text),
                expected,
                "{sql}"
            );
        }
    }

    /// 从 CLICKHOUSE_URL 读取地址；凭据可写在 URL 中，也可用环境变量提供。
    fn live_client() -> clickhouse_rs::Client {
        let mut url = Url::parse(&std::env::var("CLICKHOUSE_URL").expect("CLICKHOUSE_URL"))
            .expect("CLICKHOUSE_URL must be a valid URL");
        let credential = |from_url: &str, name: &str| {
            std::env::var(name).unwrap_or_else(|_| from_url.to_string())
        };
        let user = credential(url.username(), "CLICKHOUSE_USER");
        let password = credential(url.password().unwrap_or(""), "CLICKHOUSE_PASSWORD");
        url.set_username("").unwrap();
        url.set_password(None).unwrap();
        url.set_path("");
        clickhouse_rs::Client::default()
            .with_url(url.as_str())
            .with_user(user)
            .with_password(password)
    }

    #[tokio::test]
    #[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
    async fn clickhouse_live_editor_statements_return_rows() {
        let database = format!("editor_{}", uuid::Uuid::new_v4().simple());
        let admin = live_client();
        let create_database = format!("CREATE DATABASE {database}");
        admin.query(&create_database).execute().await.unwrap();
        let client = admin.clone().with_database(&database);
        let run = |sql: &'static str, read_only: bool| {
            let client = client.clone();
            async move {
                super::run_sql_on_client(&client, sql, read_only, std::time::Instant::now()).await
            }
        };
        run(
            "CREATE TABLE t (id UInt64, format String, update UInt8) ENGINE = MergeTree ORDER BY id",
            false,
        )
        .await
        .unwrap();
        run("INSERT INTO t VALUES (1, 'a', 1), (2, 'b', 2)", false)
            .await
            .unwrap();

        // (语句, 行数, 只读连接是否允许)
        for (sql, rows, read_only_allowed) in [
            ("EXISTS TABLE t", 1, true),
            ("CHECK TABLE t", 1, false),
            ("CHECK GRANT SELECT ON t", 1, true),
            ("(SELECT 1)", 1, true),
            ("((SELECT 1) UNION ALL (SELECT 2))", 2, true),
            ("FROM t SELECT id", 2, true),
            (
                "WITH x AS (SELECT name FROM system.tables WHERE name = 'tables' AND database = 'system') SELECT * FROM x",
                1,
                true,
            ),
            ("WITH x AS (SELECT update FROM t) SELECT update FROM x", 2, true),
            ("WITH $$it's$$ AS x SELECT x", 1, true),
            ("SELECT id FROM t FORMAT JSONEachRow", 2, true),
            ("SELECT id FROM t FORMAT TSV SETTINGS max_threads = 1;", 2, true),
            ("SELECT id FROM t SETTINGS max_threads = 1 FORMAT `CSV`", 2, true),
            ("SELECT id, format FROM t ORDER BY format DESC", 2, true),
            ("SELECT format FROM t GROUP BY format FORMAT Vertical", 2, true),
            ("SHOW TABLES FORMAT TSV", 1, true),
            ("EXISTS TABLE t FORMAT TSV", 1, true),
        ] {
            let result = run(sql, false)
                .await
                .unwrap_or_else(|error| panic!("{sql}: {error}"));
            assert_eq!(result.result_type, "select", "{sql}");
            assert_eq!(result.rows.map(|rows| rows.len()), Some(rows), "{sql}");
            assert_eq!(run(sql, true).await.is_ok(), read_only_allowed, "{sql}");
        }

        let discarded = run("SELECT id FROM t FORMAT Null", true).await.unwrap();
        assert_eq!(discarded.result_type, "modify");

        for sql in [
            "WITH x AS (SELECT 3 AS id) INSERT INTO t (id) SELECT id FROM x",
            "WITH ‘it's’ AS x INSERT INTO t (id) SELECT length('a')",
            "WITH $$it's$$ AS x INSERT INTO t (id) SELECT length('a')",
            "WITH 1 AS x INSERT\u{200B}INTO t (id) SELECT 1",
        ] {
            let error = run(sql, true).await.unwrap_err();
            assert!(error.contains("只读"), "{sql}: {error}");
        }
        let count = run("SELECT count() FROM t", true).await.unwrap();
        assert_eq!(count.rows, Some(vec![vec![serde_json::json!("2")]]));
        // 上面被拒绝的都是服务器会真正执行的写语句。
        run(
            "WITH ‘it's’ AS x INSERT INTO t (id) SELECT length('a')",
            false,
        )
        .await
        .unwrap();
        let count = run("SELECT count() FROM t", true).await.unwrap();
        assert_eq!(count.rows, Some(vec![vec![serde_json::json!("3")]]));

        let drop_database = format!("DROP DATABASE {database}");
        admin.query(&drop_database).execute().await.unwrap();
    }

    /// 离线检查：完整 SQL 中的 `?` 不是占位符，必须能走到发送请求这一步。
    #[tokio::test]
    async fn clickhouse_complete_sql_with_question_marks_reaches_the_server() {
        let client = clickhouse_rs::Client::default().with_url("http://127.0.0.1:1");
        let start = std::time::Instant::now;
        let row = std::collections::HashMap::from([("v".to_string(), serde_json::json!("a?"))]);
        let table = question_mark_table();
        let errors = [
            super::run_sql_on_client(&client, "SELECT 'a?'", true, start())
                .await
                .unwrap_err(),
            super::run_sql_on_client(&client, "DROP TABLE `a?`", false, start())
                .await
                .unwrap_err(),
            super::query_table_count(&client, "d", "t", Some("`v` = 'a?'"))
                .await
                .unwrap_err(),
            super::insert_row(&client, "d", "t", row).await.unwrap_err(),
            crate::db_ws::db::clickhouse_ddl::create_table(&client, "d", &table)
                .await
                .unwrap_err(),
            crate::db_ws::db::schema_sync::clickhouse::execute_statement(
                &client,
                "ALTER TABLE t COMMENT COLUMN v 'a?'",
            )
            .await
            .unwrap_err(),
        ];
        for error in errors {
            assert!(!error.contains("unbound query argument"), "{error}");
        }
    }

    fn question_mark_table() -> crate::db_ws::models::types::CreateTableRequest {
        serde_json::from_value(serde_json::json!({
            "table_name": "t?",
            "columns": [{
                "name": "v",
                "column_type": "String",
                "nullable": false,
                "default_value": null,
                "extra": "",
                "comment": "列??注释?"
            }],
            "primary_keys": [],
            "engine": "MergeTree",
            "comment": "表?fields"
        }))
        .unwrap()
    }

    /// `??` 曾被静默改写成 `?`，因此逐一核对写入和读出的内容。
    #[tokio::test]
    #[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
    async fn clickhouse_live_question_marks_are_kept_verbatim() {
        use crate::db_ws::db::{clickhouse_ddl, schema_sync};

        let database = format!("marks_{}", uuid::Uuid::new_v4().simple());
        let client = live_client();
        clickhouse_ddl::create_database(&client, &database)
            .await
            .unwrap();
        clickhouse_ddl::create_table(&client, &database, &question_mark_table())
            .await
            .unwrap();
        let columns = super::get_table_structure(&client, &database, "t?")
            .await
            .unwrap();
        assert_eq!(columns[0].comment, "列??注释?");

        let run = |sql: String| {
            let client = client.clone().with_database(&database);
            async move {
                super::run_sql_on_client(&client, &sql, false, std::time::Instant::now())
                    .await
                    .unwrap_or_else(|error| panic!("{sql}: {error}"))
                    .rows
            }
        };
        for value in ["a?", "a??b", "?fields"] {
            let row =
                std::collections::HashMap::from([("v".to_string(), serde_json::json!(value))]);
            super::insert_row(&client, &database, "t?", row)
                .await
                .unwrap();
            let filter = format!("`v` = '{value}'");
            let count = super::query_table_count(&client, &database, "t?", Some(&filter)).await;
            assert_eq!(count, Ok(1), "{value}");
            assert_eq!(
                run(format!("SELECT '{value}'")).await,
                Some(vec![vec![serde_json::json!(value)]])
            );
        }
        assert_eq!(
            run("SELECT 1 ? 'x' : 'y'".into()).await,
            Some(vec![vec![serde_json::json!("x")]])
        );
        run("INSERT INTO `t?` VALUES ('编辑器??')".into()).await;
        assert_eq!(
            super::query_table_count(&client, &database, "t?", Some("`v` = '编辑器??'")).await,
            Ok(1)
        );

        schema_sync::clickhouse::execute_statement(
            &client,
            &format!("ALTER TABLE `{database}`.`t?` COMMENT COLUMN v '同步??'"),
        )
        .await
        .unwrap();
        let columns = super::get_table_structure(&client, &database, "t?")
            .await
            .unwrap();
        assert_eq!(columns[0].comment, "同步??");
        clickhouse_ddl::drop_database(&client, &database)
            .await
            .unwrap();
    }

    /// 读出的 Decimal 是字符串，用它定位行、写回和放进数组都必须保持原值。
    #[tokio::test]
    #[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
    async fn clickhouse_live_decimals_round_trip_exactly() {
        const DECIMAL: &str = "12345678901234567.123456789";
        let database = format!("decimals_{}", uuid::Uuid::new_v4().simple());
        let client = live_client();
        let run = |sql: String| {
            let client = client.clone();
            async move {
                super::run_sql_on_client(&client, &sql, false, std::time::Instant::now())
                    .await
                    .unwrap_or_else(|error| panic!("{sql}: {error}"))
                    .rows
            }
        };
        run(format!("CREATE DATABASE {database}")).await;
        run(format!(
            "CREATE TABLE {database}.t (d Decimal(38, 10), a Array(Decimal(38, 10))) ENGINE = MergeTree ORDER BY d"
        ))
        .await;
        let row = std::collections::HashMap::from([
            ("d".to_string(), serde_json::json!(DECIMAL)),
            ("a".to_string(), serde_json::json!([DECIMAL])),
        ]);
        super::insert_row(&client, &database, "t", row)
            .await
            .unwrap();

        let expected = vec![vec![
            serde_json::json!(DECIMAL),
            serde_json::json!([DECIMAL]),
        ]];
        let key = serde_json::json!(DECIMAL);
        let by_value =
            super::query_full_rows(&client, &database, "t", "d", vec![key.clone()], None)
                .await
                .unwrap();
        assert_eq!(by_value.rows, expected);
        let keys = vec![std::collections::HashMap::from([("d".to_string(), key)])];
        let by_keys = super::query_full_rows(&client, &database, "t", "d", vec![], Some(keys))
            .await
            .unwrap();
        assert_eq!(by_keys.rows, expected);
        run(format!("DROP DATABASE {database}")).await;
    }

    /// nan 与 inf 必须和 NULL 区分开；末尾的 INSERT 是前端复制时生成的写法。
    #[tokio::test]
    #[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
    async fn clickhouse_live_non_finite_floats_round_trip() {
        let database = format!("floats_{}", uuid::Uuid::new_v4().simple());
        let client = live_client();
        let run = |sql: String| {
            let client = client.clone();
            async move {
                super::run_sql_on_client(&client, &sql, false, std::time::Instant::now())
                    .await
                    .unwrap_or_else(|error| panic!("{sql}: {error}"))
                    .rows
            }
        };
        run(format!("CREATE DATABASE {database}")).await;
        run(format!(
            "CREATE TABLE {database}.t (f Nullable(Float64), a Array(Float32), m Map(String, Float64), t Tuple(Float64)) ENGINE = Memory"
        ))
        .await;
        for values in [
            "nan, [nan, -nan, 1.5], map('a', inf), tuple(-inf)",
            "-inf, [], map(), tuple(1)",
            "NULL, [], map(), tuple(1)",
        ] {
            run(format!("INSERT INTO {database}.t VALUES ({values})")).await;
        }
        let rows = run(format!(
            "SELECT * FROM {database}.t ORDER BY isNull(f), isNaN(f) DESC"
        ))
        .await;
        run(format!("DROP DATABASE {database}")).await;
        assert_eq!(
            serde_json::json!(rows),
            serde_json::json!([
                ["nan", ["nan", "-nan", 1.5], {"a": "inf"}, ["-inf"]],
                ["-inf", [], {}, [1]],
                [null, [], {}, [1]],
            ])
        );
    }

    #[test]
    fn clickhouse_json_result_preserves_meta_order_and_complex_values() {
        let body = serde_json::json!({
            "meta": [
                { "name": "big_id", "type": "UInt64" },
                { "name": "maybe_name", "type": "Nullable(String)" },
                { "name": "created_at", "type": "DateTime" },
                { "name": "tags", "type": "Array(String)" },
                { "name": "props", "type": "Map(String, String)" }
            ],
            "data": [
                {
                    "props": { "source": "web" },
                    "tags": ["a", "b"],
                    "created_at": "2026-07-06 10:11:12",
                    "maybe_name": null,
                    "big_id": "3258946454736595494"
                }
            ],
            "rows": 1
        })
        .to_string();

        let result = super::clickhouse_json_to_sql_execute_result(&body, 12)
            .expect("valid ClickHouse JSON result");

        assert_eq!(result.result_type, "select");
        assert_eq!(
            result.columns.as_deref(),
            Some(
                &[
                    "big_id".to_string(),
                    "maybe_name".to_string(),
                    "created_at".to_string(),
                    "tags".to_string(),
                    "props".to_string(),
                ][..]
            )
        );
        assert_eq!(
            result.rows.as_deref(),
            Some(
                &[vec![
                    serde_json::json!("3258946454736595494"),
                    serde_json::Value::Null,
                    serde_json::json!("2026-07-06 10:11:12"),
                    serde_json::json!(["a", "b"]),
                    serde_json::json!({ "source": "web" }),
                ]][..]
            )
        );
        assert_eq!(result.message, "返回 1 行 (耗时 12ms)");
        assert_eq!(result.execution_time_ms, 12);
    }

    #[test]
    fn clickhouse_sql_editor_result_rejects_values_over_byte_limit() {
        let oversized = "x".repeat(crate::db_ws::db::result_budget::MAX_RESULT_BYTES);
        let body = serde_json::json!({
            "meta": [{ "name": "payload", "type": "String" }],
            "data": [{ "payload": oversized }],
            "rows": 1
        })
        .to_string();

        let err = super::clickhouse_json_to_sql_execute_result(&body, 0)
            .expect_err("byte limit exceeded");

        assert_eq!(
            err,
            crate::db_ws::db::result_budget::result_bytes_exceeded()
        );
    }

    #[test]
    fn clickhouse_json_result_preserves_duplicate_alias_values() {
        let body = r#"{
            "meta": [
                { "name": "x", "type": "UInt8" },
                { "name": "x", "type": "UInt8" }
            ],
            "data": [{ "x": 1 }],
            "rows": 1
        }"#;

        let result = super::clickhouse_json_to_sql_execute_result(body, 0)
            .expect("duplicate aliases remain readable");

        assert_eq!(
            result.rows,
            Some(vec![vec![serde_json::json!(1), serde_json::json!(1)]])
        );
    }

    #[test]
    fn clickhouse_response_chunks_enforce_limit_without_mutating_on_failure() {
        let mut response = Vec::new();
        super::extend_clickhouse_response(&mut response, b"123", 5).unwrap();
        super::extend_clickhouse_response(&mut response, b"45", 5).unwrap();
        let err = super::extend_clickhouse_response(&mut response, b"6", 5)
            .expect_err("chunk crosses byte limit");

        assert_eq!(response, b"12345");
        assert_eq!(
            err,
            crate::db_ws::db::result_budget::result_bytes_exceeded()
        );
    }

    #[test]
    fn clickhouse_dialect_builds_table_read_sql() {
        let dialect = super::ClickHouseDialect;
        assert_eq!(dialect.identifier("we`ird"), "`we``ird`");
        assert_eq!(dialect.identifier("db\\`name"), "`db\\\\``name`");
        assert_eq!(dialect.string_literal("Bob's"), "'Bob''s'");
        assert_eq!(
            dialect.string_literal("C:\\new\\' , DROP COLUMN secret -- "),
            "'C:\\\\new\\\\'' , DROP COLUMN secret -- '"
        );
        assert_eq!(
            dialect.table_ref("analytics", "events"),
            "`analytics`.`events`"
        );
        assert_eq!(
            dialect.order_by(&[("created_at", "desc"), ("id", "ASC"), ("", "DESC")]),
            " ORDER BY `created_at` DESC, `id` ASC"
        );
        assert_eq!(
            dialect.count_query("analytics", "events", " WHERE `kind` = 'login'"),
            "SELECT count() FROM `analytics`.`events` WHERE `kind` = 'login'"
        );
        assert_eq!(
            dialect.paginated_select(super::ClickHouseSelectPage {
                columns_sql: "`id`, `created_at`",
                database: "analytics",
                table: "events",
                where_sql: " WHERE `kind` = 'login'",
                order_sql: " ORDER BY `created_at` DESC",
                limit: 50,
                offset: 100,
            }),
            "SELECT `id`, `created_at` FROM `analytics`.`events` WHERE `kind` = 'login' ORDER BY `created_at` DESC LIMIT 50 OFFSET 100"
        );
    }

    #[test]
    fn clickhouse_select_sql_ends_with_json_format() {
        let sql = super::clickhouse_paginated_json_sql(super::ClickHouseSelectPage {
            columns_sql: "`id`, `name`",
            database: "analytics",
            table: "events",
            where_sql: " WHERE `id` > 10",
            order_sql: " ORDER BY `id` DESC",
            limit: 25,
            offset: 50,
        });
        assert_eq!(
            sql,
            "SELECT `id`, `name` FROM `analytics`.`events` WHERE `id` > 10 ORDER BY `id` DESC LIMIT 25 OFFSET 50 FORMAT JSON"
        );
    }

    #[test]
    fn clickhouse_json_query_result_maps_query_result() {
        let body = serde_json::json!({
            "meta": [
                { "name": "id", "type": "UInt64" },
                { "name": "name", "type": "String" }
            ],
            "data": [
                { "id": "3258946454736595494", "name": "Alice" },
                { "id": "2", "name": "Bob" }
            ],
            "rows": 2
        })
        .to_string();

        let result = super::clickhouse_json_to_query_result(&body, 42, 7)
            .expect("valid ClickHouse JSON result");

        assert_eq!(result.columns, vec!["id", "name"]);
        assert_eq!(
            result.rows,
            vec![
                vec![
                    serde_json::json!("3258946454736595494"),
                    serde_json::json!("Alice")
                ],
                vec![serde_json::json!("2"), serde_json::json!("Bob")],
            ]
        );
        assert_eq!(result.total, 42);
        assert_eq!(result.execution_time_ms, 7);
    }

    #[test]
    fn clickhouse_insert_json_each_row_sql_and_payload_are_deterministic() {
        let mut values = std::collections::HashMap::new();
        values.insert("name".to_string(), serde_json::json!("Alice"));
        values.insert("id".to_string(), serde_json::json!("3258946454736595494"));
        values.insert("active".to_string(), serde_json::json!(true));

        let (sql, payload) =
            super::build_insert_json_each_row("analytics", "events", &values).unwrap();

        assert_eq!(
            sql,
            "INSERT INTO `analytics`.`events` (`active`, `id`, `name`) FORMAT JSONEachRow"
        );
        assert_eq!(
            payload,
            "{\"active\":true,\"id\":\"3258946454736595494\",\"name\":\"Alice\"}\n"
        );
    }

    #[test]
    fn clickhouse_full_rows_requires_safe_locator() {
        let err = super::build_full_rows_sql("analytics", "events", None, vec![]).unwrap_err();
        assert!(err.contains("缺少可安全定位列"));

        let mut pk = std::collections::HashMap::new();
        pk.insert("id".to_string(), serde_json::json!(1));
        pk.insert("tenant_id".to_string(), serde_json::json!("acme"));
        let sql =
            super::build_full_rows_sql_by_primary_keys("analytics", "events", vec![pk]).unwrap();
        assert!(sql.contains("SELECT * FROM `analytics`.`events` WHERE"));
        assert!(sql.contains("(`id` = 1 AND `tenant_id` = 'acme')"));
        assert!(sql.ends_with("FORMAT JSON"));
    }

    #[tokio::test]
    #[ignore = "requires a local ClickHouse instance, e.g. CLICKHOUSE_URL=http://default:dbconnect@localhost:8123"]
    async fn clickhouse_connection_manager_connects_to_local_instance() {
        let url = std::env::var("CLICKHOUSE_URL")
            .expect("set CLICKHOUSE_URL, e.g. http://default:dbconnect@localhost:8123");
        let url = Url::parse(&url).expect("CLICKHOUSE_URL must be a valid URL");
        let scheme = url.scheme();
        let host = url
            .host_str()
            .expect("CLICKHOUSE_URL must include a host")
            .to_string();
        let port =
            url.port_or_known_default()
                .unwrap_or(if scheme == "https" { 443 } else { 8123 });
        let username = if url.username().is_empty() {
            std::env::var("CLICKHOUSE_USER").unwrap_or_else(|_| "default".to_string())
        } else {
            url.username().to_string()
        };
        let password = url
            .password()
            .map(str::to_string)
            .or_else(|| std::env::var("CLICKHOUSE_PASSWORD").ok());
        let database = url
            .path_segments()
            .and_then(|mut segments| segments.next())
            .filter(|segment| !segment.is_empty())
            .map(str::to_string);

        let config = ConnectionConfig {
            database_type: DatabaseType::ClickHouse,
            name: "Local ClickHouse".to_string(),
            host,
            port,
            username,
            password,
            database,
            sqlite_path: None,
            ssh: None,
            ssl_mode: Some(if scheme == "https" {
                "required".to_string()
            } else {
                "disabled".to_string()
            }),
            ssl_ca_path: None,
            ssl_pkcs12_path: None,
            ssl_pkcs12_password: None,
            ssl_tls_hostname: None,
            client_charset: None,
            session_init_commands: None,
            read_only: None,
            skip_dangerous_sql_confirm: None,
            group_id: None,
            id: None,
        };

        let latency = ConnectionManager::test_connection(&config)
            .await
            .expect("ClickHouse test_connection should run SELECT 1");
        assert!(latency < 30_000);

        let (conn_id, active) = ConnectionManager::prepare_connection(config)
            .await
            .expect("ClickHouse prepare_connection should build and test the client");
        let mut manager = ConnectionManager::new();
        manager.register(conn_id.clone(), active);

        assert!(manager.active_connection_ids().contains(&conn_id));
        assert!(manager.ping(&conn_id).await);
        manager
            .disconnect(&conn_id)
            .await
            .expect("ClickHouse disconnect should close active resources");
        assert!(!manager.has_connection(&conn_id));
    }
}

#[cfg(test)]
mod table_cancellation_compatibility_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn readonly_setting_rejection_retries_without_changing_normal_table_loading() {
        let attempts = AtomicUsize::new(0);
        let result = run_cancellable_table_query(
            &Client::default(), &TableQueryCancellation::default(), |client| {
                attempts.fetch_add(1, Ordering::SeqCst);
                std::future::ready(if client.get_setting("cancel_http_readonly_queries_on_client_close").is_some() {
                    Err("Cannot modify 'cancel_http_readonly_queries_on_client_close' setting in readonly mode. (READONLY)".into())
                } else { Ok(42) })
            },
        ).await;
        assert_eq!(result, Ok(42));
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn unknown_close_setting_retries_once_with_the_same_query_id() {
        let ids = parking_lot::Mutex::new(Vec::new());
        let result = run_cancellable_table_query(
            &Client::default(), &TableQueryCancellation::default(), |client| {
                ids.lock().push(client.get_setting("query_id").unwrap().to_string());
                std::future::ready(if client.get_setting("cancel_http_readonly_queries_on_client_close").is_some() {
                    Err("Unknown setting cancel_http_readonly_queries_on_client_close. (UNKNOWN_SETTING)".into())
                } else { Ok(42) })
            },
        ).await;
        assert_eq!(result, Ok(42));
        let ids = ids.into_inner();
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], ids[1]);
    }

    #[tokio::test]
    async fn ordinary_query_errors_are_not_retried() {
        let attempts = AtomicUsize::new(0);
        let result = run_cancellable_table_query(
            &Client::default(),
            &TableQueryCancellation::default(),
            |_| {
                attempts.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Err::<u64, String>(
                    "Unknown setting another_setting. (UNKNOWN_SETTING)".into(),
                ))
            },
        )
        .await;
        assert!(result.is_err());
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }
}

#[cfg(test)]
mod metadata_batch_tests {
    #[test]
    fn metadata_batch_clickhouse_groups_database_and_binds_names() {
        let names = vec!["O'Reilly`\"[x];--".to_string(), "normal".to_string()];
        let query = super::Client::default()
            .query(super::list_tables_batch_sql())
            .bind(&names);
        let rendered = query.sql_display().to_string();
        assert!(rendered.contains("WHERE database IN ["));
        assert!(rendered.contains("O\\'Reilly"));
        let rows: Vec<super::ClickHouseBatchTableRow> = super::parse_json_each_rows(
            r#"{"database":"one","name":"same","table_type":"VIEW","engine":"View","total_rows":null,"total_bytes":null,"comment":"注释"}
{"database":"two","name":"same","table_type":"TABLE","engine":"MergeTree","total_rows":"7","total_bytes":"32","comment":""}"#
        ).unwrap();
        let mapped = crate::db_ws::db::metadata_batch::group_tables(
            &["two".into(), "empty".into(), "one".into()],
            rows.into_iter()
                .map(|r| (r.database, super::map_clickhouse_table_row(r.table))),
        )
        .unwrap();
        assert_eq!(mapped[0].tables[0].rows, Some(7));
        assert!(mapped[1].tables.is_empty());
        assert_eq!(mapped[2].tables[0].table_type, "VIEW");
        assert_eq!(mapped[2].tables[0].rows, None);
        assert_eq!(mapped[2].tables[0].comment, "注释");
    }
}

#[cfg(test)]
mod decimal_precision_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const DECIMAL: &str = "12345678901234567.123456789";

    /// 模拟服务器：请求带加引号设置时按 `rejection` 拒绝，否则照设置决定 Decimal 是否加引号。
    async fn decimal_server(rejection: Option<&'static str>) -> (Client, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(AtomicUsize::new(0));
        let seen = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                seen.fetch_add(1, Ordering::SeqCst);
                let mut buffer = vec![0; 8192];
                let read = stream.read(&mut buffer).await.unwrap();
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                let quoted = request
                    .lines()
                    .next()
                    .unwrap()
                    .contains("output_format_json_quote_decimals=1");
                let (status, body) = match rejection.filter(|_| quoted) {
                    Some(error) => ("500 X", error.to_string()),
                    None => {
                        let value = if quoted {
                            format!("\"{DECIMAL}\"")
                        } else {
                            DECIMAL.to_string()
                        };
                        let body = format!(
                            r#"{{"meta":[{{"name":"d","type":"Decimal(38, 10)"}}],"data":[{{"d":{value}}}]}}"#
                        );
                        ("200 OK", body)
                    }
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let client = Client::default()
            .with_url(url)
            .with_compression(clickhouse_rs::Compression::None);
        (client, requests)
    }

    #[tokio::test]
    async fn decimals_are_read_without_losing_digits() {
        let (client, requests) = decimal_server(None).await;
        let body = fetch_json_result(&client, "SELECT d FROM t", "查询失败")
            .await
            .unwrap();
        let result = clickhouse_json_to_query_result(&body, 0, 0).unwrap();
        assert_eq!(result.rows, vec![vec![serde_json::json!(DECIMAL)]]);
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }

    /// 22.9 之前没有这个设置，受限账号也可能禁止修改它；此时仍须能查出数据。
    #[tokio::test]
    async fn servers_rejecting_the_decimal_setting_still_return_rows() {
        for error in [
            "Code: 115, e.displayText() = DB::Exception: Unknown setting output_format_json_quote_decimals (version 21.8.15.7 (official build))",
            "Code: 115. DB::Exception: Unknown setting output_format_json_quote_decimals. (UNKNOWN_SETTING) (version 22.8.1.2097)",
            "Code: 452. DB::Exception: Setting output_format_json_quote_decimals should not be changed. (SETTING_CONSTRAINT_VIOLATION)",
        ] {
            let (client, requests) = decimal_server(Some(error)).await;
            let body = fetch_json_result(&client, "SELECT d FROM t", "查询失败").await;
            let result = clickhouse_json_to_query_result(&body.expect(error), 0, 0).unwrap();
            assert_eq!(result.rows.len(), 1);
            assert_eq!(requests.load(Ordering::SeqCst), 2);
        }
    }

    #[tokio::test]
    async fn ordinary_errors_are_not_retried_without_the_decimal_setting() {
        let (client, requests) = decimal_server(Some(
            "Code: 60. DB::Exception: Table d.t does not exist. (UNKNOWN_TABLE)",
        ))
        .await;
        let error = fetch_json_result(&client, "SELECT d FROM t", "查询失败")
            .await
            .unwrap_err();
        assert!(error.contains("UNKNOWN_TABLE"), "{error}");
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }
}
