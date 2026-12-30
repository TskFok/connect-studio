//! 接口工作台的本地数据层。前端只能调用这里的固定命令，不能直接对
//! `connect-studio.db` 执行 SQL；敏感字段的加解密也只在 Rust 内完成。
use crate::api_ws::vault::ApiVault;
use parking_lot::Mutex;
use rusqlite::{params, params_from_iter, types::ValueRef, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, State};

const SCHEMA_VERSION: i64 = 1;
const HISTORY_LIMIT: i64 = 100;
const DEFAULT_GLOBAL_CONFIG: &str = r#"{"headers":[],"variables":[]}"#;
const MAX_STORED_BODY_BYTES: usize = 1024 * 1024;
const TRUNCATED: &str = "\n[响应已截断，数据库仅保留前缀]";

/// 需要加密落盘的列。列名同时作为 AES-GCM 的附加数据，密文不能跨列挪用。
const PROTECTED: &[&str] = &[
    "global_config",
    "headers",
    "params",
    "body",
    "response_headers",
    "response_body",
];
const DEFINITION_COLUMNS: &[&str] = &[
    "name",
    "protocol",
    "method",
    "url",
    "headers",
    "params",
    "body",
    "sort_order",
];
const RESPONSE_COLUMNS: &[&str] = &[
    "response_status",
    "response_time_ms",
    "response_headers",
    "response_body",
];

pub(crate) fn database_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_config_dir()
        .map_err(|_| "无法定位接口数据库")?
        .join("connect-studio.db"))
}

#[derive(Clone)]
pub(crate) struct ApiStore(Arc<Inner>);

struct Inner {
    path: PathBuf,
    vault: ApiVault,
    conn: Mutex<Option<Connection>>,
}

/// 查询结果中的一行，仅在本模块内使用；命令返回下面的行结构。
type Row = Map<String, Value>;

/// 声明命令返回的行结构，字段名即列名。
///
/// SQLite 不强制列类型，旧数据库和导入的文件可能存有不符的值，例如整数列中的小数或文本。
/// 这些值须原样返回，否则一条异常记录会使整个列表无法读取，因此字段在 Rust 中保存 `Value`，
/// 右侧的类型只用于生成绑定，描述正常数据。
macro_rules! row {
    ($(#[$meta:meta])* $name:ident { $($field:ident: $type:ty),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Serialize, specta::Type)]
        pub(crate) struct $name {
            $(#[specta(type = $type)] $field: Value),+
        }

        impl From<Row> for $name {
            fn from(mut row: Row) -> Self {
                Self {
                    $($field: row.remove(stringify!($field)).unwrap_or_default()),+
                }
            }
        }
    };
}

/// 请求协议的取值，仅用于生成绑定。
#[derive(Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
enum ApiProtocol {
    Http,
    Ws,
    Sse,
}

/// 搜索结果的层级，仅用于生成绑定。
#[derive(Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
enum ApiSearchKind {
    Project,
    Module,
    Endpoint,
}

row!(ApiHistoryRow {
    id: i64,
    protocol: ApiProtocol,
    method: Option<String>,
    url: String,
    headers: Option<String>,
    params: Option<String>,
    body: Option<String>,
    created_at: i64,
    remark: Option<String>,
    response_status: Option<i64>,
    response_time_ms: Option<f64>,
    response_headers: Option<String>,
    response_body: Option<String>,
});
row!(ApiFavoriteRow {
    id: i64,
    name: String,
    protocol: ApiProtocol,
    method: Option<String>,
    url: String,
    headers: Option<String>,
    params: Option<String>,
    body: Option<String>,
    created_at: i64,
    updated_at: i64,
});
row!(ApiProjectRow {
    id: i64,
    name: String,
    sort_order: i64,
    global_config: String,
    created_at: i64,
    updated_at: i64,
});
row!(ApiModuleRow {
    id: i64,
    project_id: i64,
    name: String,
    sort_order: i64,
    created_at: i64,
    updated_at: i64,
});
row!(ApiEndpointRow {
    id: i64,
    module_id: i64,
    name: String,
    protocol: ApiProtocol,
    method: Option<String>,
    url: String,
    headers: Option<String>,
    params: Option<String>,
    body: Option<String>,
    response_status: Option<i64>,
    response_time_ms: Option<f64>,
    response_headers: Option<String>,
    response_body: Option<String>,
    sort_order: i64,
    created_at: i64,
    updated_at: i64,
});
row!(ApiProjectSearchRow {
    kind: ApiSearchKind,
    project_id: i64,
    project_name: String,
    module_id: Option<i64>,
    module_name: Option<String>,
    endpoint_id: Option<i64>,
    endpoint_name: Option<String>,
    protocol: Option<ApiProtocol>,
    method: Option<String>,
    url: Option<String>,
    match_text: String,
});

impl ApiStore {
    pub(crate) fn new(path: PathBuf, vault: ApiVault) -> Self {
        Self(Arc::new(Inner {
            path,
            vault,
            conn: Mutex::new(None),
        }))
    }

    /// 首次使用时打开并升级数据库；失败后保持未初始化，下次调用重试。
    fn with<T>(
        &self,
        op: impl FnOnce(&mut Connection, &ApiVault) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut guard = self.0.conn.lock();
        if guard.is_none() {
            *guard = Some(open(&self.0.path, &self.0.vault)?);
        }
        let conn = guard.as_mut().ok_or("接口数据库未初始化")?;
        op(conn, &self.0.vault)
    }

    async fn run<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut Connection, &ApiVault) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let store = self.clone();
        tauri::async_runtime::spawn_blocking(move || store.with(op))
            .await
            .map_err(|_| "接口数据库操作被中断".to_owned())?
    }
}

fn db_error(error: rusqlite::Error) -> String {
    format!("接口数据库操作失败：{error}")
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn open(path: &Path, vault: &ApiVault) -> Result<Connection, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建接口数据库目录失败：{e}"))?;
    }
    let mut conn = Connection::open(path).map_err(|e| format!("打开接口数据库失败：{e}"))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(db_error)?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(db_error)?;
    migrate(&mut conn)?;
    // 字段加密有独立事务，即使结构已升级也必须检查旧明文。
    vault
        .migrate(&mut conn)
        .map_err(|e| format!("升级 API 敏感字段失败：{e}"))?;
    Ok(conn)
}

fn migrate(conn: &mut Connection) -> Result<(), String> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(db_error)?;
    if !(0..=SCHEMA_VERSION).contains(&version) {
        return Err(format!("不支持的接口数据库版本：{version}"));
    }
    // 每一版使用独立的版本门槛，全部步骤成功后才标记完成，中断后可重试。
    if version < 1 {
        let tx = conn.transaction().map_err(db_error)?;
        migrate_to_v1(&tx).map_err(db_error)?;
        tx.pragma_update(None, "user_version", 1)
            .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
    }
    Ok(())
}

fn migrate_to_v1(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS request_history (
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           protocol TEXT NOT NULL, method TEXT, url TEXT NOT NULL,
           headers TEXT, params TEXT, body TEXT,
           created_at INTEGER NOT NULL, remark TEXT,
           response_status INTEGER, response_time_ms INTEGER,
           response_headers TEXT, response_body TEXT
         );
         CREATE TABLE IF NOT EXISTS favorites (
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           name TEXT NOT NULL, protocol TEXT NOT NULL, method TEXT, url TEXT NOT NULL,
           headers TEXT, params TEXT, body TEXT,
           created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS projects (
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           name TEXT NOT NULL, sort_order INTEGER NOT NULL DEFAULT 0,
           global_config TEXT NOT NULL,
           created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS modules (
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
           name TEXT NOT NULL, sort_order INTEGER NOT NULL DEFAULT 0,
           created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS api_endpoints (
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           module_id INTEGER NOT NULL REFERENCES modules(id) ON DELETE CASCADE,
           name TEXT NOT NULL, protocol TEXT NOT NULL, method TEXT, url TEXT NOT NULL,
           headers TEXT, params TEXT, body TEXT,
           response_status INTEGER, response_time_ms INTEGER,
           response_headers TEXT, response_body TEXT,
           sort_order INTEGER NOT NULL DEFAULT 0,
           created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );",
    )?;
    let add_missing = |table: &str, columns: &[(&str, &str)]| -> rusqlite::Result<()> {
        let existing = conn
            .prepare(&format!("PRAGMA table_info({table})"))?
            .query_map([], |row| row.get::<_, String>(1))?
            .map(|name| name.map(|n| n.to_lowercase()))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (name, kind) in columns {
            if !existing.iter().any(|c| c == name) {
                conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {name} {kind}"))?;
            }
        }
        Ok(())
    };
    let responses = [
        ("params", "TEXT"),
        ("response_status", "INTEGER"),
        ("response_time_ms", "INTEGER"),
        ("response_headers", "TEXT"),
        ("response_body", "TEXT"),
    ];
    add_missing("request_history", &responses)?;
    add_missing("request_history", &[("remark", "TEXT")])?;
    add_missing("favorites", &[("params", "TEXT")])?;
    add_missing("api_endpoints", &responses)?;
    conn.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS idx_modules_project ON modules(project_id);
         CREATE INDEX IF NOT EXISTS idx_endpoints_module ON api_endpoints(module_id);
         CREATE INDEX IF NOT EXISTS idx_history_protocol_recent
           ON request_history(protocol, created_at DESC, id DESC);
         DELETE FROM request_history WHERE id IN (
           SELECT id FROM (
             SELECT id, ROW_NUMBER() OVER (PARTITION BY protocol ORDER BY created_at DESC, id DESC) AS position
             FROM request_history
           ) WHERE position > {HISTORY_LIMIT}
         );"
    ))
}

/// 按 UTF-8 字节限制体积，不切开多字节字符。
pub(crate) fn limit_response_body(body: &str) -> String {
    if body.len() <= MAX_STORED_BODY_BYTES {
        return body.to_owned();
    }
    let mut end = MAX_STORED_BODY_BYTES - TRUNCATED.len();
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{TRUNCATED}", &body[..end])
}

fn protect(vault: &ApiVault, field: &str, value: Option<&str>) -> Result<Option<String>, String> {
    value
        .map(|v| {
            let v = if field == "response_body" {
                limit_response_body(v)
            } else {
                v.to_owned()
            };
            vault.encrypt(field, &v)
        })
        .transpose()
}

/// 把 JSON 值转换为待写入的 SQLite 值，受保护列在此加密。
fn bind_value(
    vault: &ApiVault,
    column: &str,
    value: &Value,
) -> Result<rusqlite::types::Value, String> {
    use rusqlite::types::Value as V;
    Ok(match value {
        Value::Null => V::Null,
        Value::Bool(b) => V::Integer(*b as i64),
        Value::Number(n) => n
            .as_i64()
            .map(V::Integer)
            .or_else(|| n.as_f64().map(V::Real))
            .ok_or("数值超出范围")?,
        Value::String(s) if PROTECTED.contains(&column) => {
            protect(vault, column, Some(s))?.map_or(V::Null, V::Text)
        }
        Value::String(s) => V::Text(s.clone()),
        _ => return Err(format!("字段 {column} 的类型无效")),
    })
}

fn query<T: From<Row>>(
    conn: &Connection,
    vault: &ApiVault,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<T>, String> {
    let mut stmt = conn.prepare_cached(sql).map_err(db_error)?;
    let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let mut rows = stmt.query(params).map_err(db_error)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(db_error)? {
        let mut map = Map::new();
        for (i, name) in names.iter().enumerate() {
            let value = match row.get_ref(i).map_err(db_error)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => Value::from(n),
                ValueRef::Real(f) => Number::from_f64(f).map_or(Value::Null, Value::Number),
                ValueRef::Text(t) => {
                    let text = String::from_utf8_lossy(t);
                    if PROTECTED.contains(&name.as_str()) {
                        Value::String(vault.decrypt(name, &text)?)
                    } else {
                        Value::String(text.into_owned())
                    }
                }
                ValueRef::Blob(_) => Value::Null,
            };
            map.insert(name.clone(), value);
        }
        out.push(T::from(map));
    }
    Ok(out)
}

fn first<T>(rows: Vec<T>) -> Option<T> {
    rows.into_iter().next()
}

fn trim_history(conn: &Connection, protocol: &str) -> rusqlite::Result<()> {
    conn.execute(
        &format!(
            "DELETE FROM request_history WHERE protocol = ?1 AND id NOT IN (
               SELECT id FROM request_history WHERE protocol = ?1
               ORDER BY created_at DESC, id DESC LIMIT {HISTORY_LIMIT})"
        ),
        [protocol],
    )?;
    Ok(())
}

fn next_sort_order(
    conn: &Connection,
    table: &str,
    parent: Option<(&str, i64)>,
) -> rusqlite::Result<i64> {
    let (filter, id) = parent.map_or((String::new(), 0), |(column, id)| {
        (format!(" WHERE {column} = ?1"), id)
    });
    let sql = format!("SELECT COALESCE(MAX(sort_order), -1) + 1 FROM {table}{filter}");
    if parent.is_some() {
        conn.query_row(&sql, [id], |row| row.get(0))
    } else {
        conn.query_row(&sql, [], |row| row.get(0))
    }
}

fn group_by<T>(rows: Vec<T>, parent_id: impl Fn(&T) -> &Value) -> BTreeMap<i64, Vec<T>> {
    let mut out = BTreeMap::<i64, Vec<T>>::new();
    for row in rows {
        if let Some(id) = parent_id(&row).as_i64() {
            out.entry(id).or_default().push(row);
        }
    }
    out
}

fn ids_json(ids: &[i64]) -> String {
    serde_json::to_string(ids).unwrap_or_else(|_| "[]".into())
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HistoryInput {
    protocol: String,
    method: Option<String>,
    url: String,
    headers: String,
    params: Option<String>,
    body: Option<String>,
    response_status: Option<i64>,
    response_time_ms: Option<f64>,
    response_headers: Option<String>,
    response_body: Option<String>,
    remark: Option<String>,
}

fn write_history(
    conn: &Connection,
    vault: &ApiVault,
    id: Option<i64>,
    h: HistoryInput,
) -> Result<(), String> {
    let method = h.method.filter(|m| !m.is_empty());
    let headers = protect(vault, "headers", Some(&h.headers))?;
    let params = protect(vault, "params", h.params.as_deref())?;
    let body = protect(vault, "body", h.body.as_deref())?;
    let response_headers = protect(vault, "response_headers", h.response_headers.as_deref())?;
    let response_body = protect(vault, "response_body", h.response_body.as_deref())?;
    let columns = "protocol, method, url, headers, params, body, remark, created_at,
                   response_status, response_time_ms, response_headers, response_body";
    let values = params![
        h.protocol,
        method,
        h.url,
        headers,
        params,
        body,
        h.remark,
        now(),
        h.response_status,
        h.response_time_ms,
        response_headers,
        response_body,
    ];
    let placeholders = "?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12";
    match id {
        Some(id) => conn.execute(
            &format!("UPDATE request_history SET ({columns}) = ({placeholders}) WHERE id = {id}"),
            values,
        ),
        None => conn.execute(
            &format!("INSERT INTO request_history ({columns}) VALUES ({placeholders})"),
            values,
        ),
    }
    .map_err(db_error)?;
    trim_history(conn, &h.protocol).map_err(db_error)
}

#[derive(Deserialize, specta::Type)]
pub(crate) struct FavoriteInput {
    name: String,
    protocol: String,
    method: Option<String>,
    url: String,
    headers: String,
    params: Option<String>,
    body: Option<String>,
}

#[derive(Deserialize, specta::Type)]
pub(crate) struct ProjectPatch {
    name: Option<String>,
    global_config: Option<String>,
    sort_order: Option<i64>,
}

#[derive(Deserialize, specta::Type)]
pub(crate) struct ModulePatch {
    name: Option<String>,
    sort_order: Option<i64>,
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EndpointInput {
    module_id: i64,
    name: String,
    protocol: String,
    method: Option<String>,
    url: String,
    headers: String,
    params: Option<String>,
    body: Option<String>,
    sort_order: Option<i64>,
}

/// 仅从固定白名单构造列名，显式 null 表示清空，缺省字段完全不写入。
fn write_endpoint_columns(
    conn: &Connection,
    vault: &ApiVault,
    id: i64,
    patch: Map<String, Value>,
    allowed: &[&str],
) -> Result<(), String> {
    let mut columns = Vec::new();
    let mut values = Vec::new();
    for column in allowed {
        if let Some(value) = patch.get(*column) {
            columns.push(format!("{column} = ?{}", columns.len() + 1));
            values.push(bind_value(vault, column, value)?);
        }
    }
    if columns.is_empty() {
        return Ok(());
    }
    let n = values.len();
    values.push(rusqlite::types::Value::Integer(now()));
    values.push(rusqlite::types::Value::Integer(id));
    conn.execute(
        &format!(
            "UPDATE api_endpoints SET {}, updated_at = ?{} WHERE id = ?{}",
            columns.join(", "),
            n + 1,
            n + 2
        ),
        params_from_iter(values),
    )
    .map_err(db_error)?;
    Ok(())
}

/// 批量读取多个项目的模块，以项目 ID 分组。
fn list_modules(
    conn: &Connection,
    vault: &ApiVault,
    project_ids: &[i64],
) -> Result<BTreeMap<i64, Vec<ApiModuleRow>>, String> {
    let rows = query(
        conn,
        vault,
        "SELECT * FROM modules WHERE project_id IN (SELECT value FROM json_each(?1))
         ORDER BY project_id ASC, sort_order ASC, id ASC",
        [ids_json(project_ids)],
    )?;
    Ok(group_by(rows, |row: &ApiModuleRow| &row.project_id))
}

/// 批量读取多个模块的接口，以模块 ID 分组。
fn list_endpoints(
    conn: &Connection,
    vault: &ApiVault,
    module_ids: &[i64],
) -> Result<BTreeMap<i64, Vec<ApiEndpointRow>>, String> {
    let rows = query(
        conn,
        vault,
        "SELECT * FROM api_endpoints WHERE module_id IN (SELECT value FROM json_each(?1))
         ORDER BY module_id ASC, sort_order ASC, id ASC",
        [ids_json(module_ids)],
    )?;
    Ok(group_by(rows, |row: &ApiEndpointRow| &row.module_id))
}

/// 密文按列名绑定，复制到同名列可直接沿用，不必解密再加密。源接口不存在时返回 0。
fn copy_endpoint(conn: &mut Connection, id: i64, target_module_id: i64) -> Result<i64, String> {
    let tx = conn.transaction().map_err(db_error)?;
    let sort_order = next_sort_order(&tx, "api_endpoints", Some(("module_id", target_module_id)))
        .map_err(db_error)?;
    let copied = tx
        .execute(
            "INSERT INTO api_endpoints (module_id, name, protocol, method, url, headers, params, body,
               sort_order, response_status, response_time_ms, response_headers, response_body,
               created_at, updated_at)
             SELECT ?1, name || ' 副本', protocol, method, url, headers, params, body, ?2,
               response_status, response_time_ms, response_headers, response_body, ?3, ?3
             FROM api_endpoints WHERE id = ?4",
            params![target_module_id, sort_order, now(), id],
        )
        .map_err(db_error)?;
    let new_id = if copied == 0 {
        0
    } else {
        tx.last_insert_rowid()
    };
    tx.commit().map_err(db_error)?;
    Ok(new_id)
}

fn move_endpoint(conn: &Connection, id: i64, target_module_id: i64) -> Result<(), String> {
    let sort_order = next_sort_order(conn, "api_endpoints", Some(("module_id", target_module_id)))
        .map_err(db_error)?;
    conn.execute(
        "UPDATE api_endpoints SET module_id = ?1, sort_order = ?2, updated_at = ?3 WHERE id = ?4",
        params![target_module_id, sort_order, now(), id],
    )
    .map(drop)
    .map_err(db_error)
}

/// 按 ID 列表顺序重写排序值，只影响同一父级下的行。
fn reorder(conn: &Connection, parent_id: i64, ids: &[i64], endpoints: bool) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    let (table, parent) = if endpoints {
        ("api_endpoints", "module_id")
    } else {
        ("modules", "project_id")
    };
    conn.execute(
        &format!(
            "UPDATE {table} SET sort_order = positions.key, updated_at = ?1
             FROM json_each(?2) AS positions WHERE {table}.id = positions.value AND {parent} = ?3"
        ),
        params![now(), ids_json(ids), parent_id],
    )
    .map(drop)
    .map_err(db_error)
}

fn search_tree(
    conn: &Connection,
    vault: &ApiVault,
    keyword: &str,
) -> Result<Vec<ApiProjectSearchRow>, String> {
    let keyword = keyword.trim();
    if keyword.is_empty() {
        return Ok(Vec::new());
    }
    query(
        conn,
        vault,
        "SELECT
           CASE
             WHEN e.id IS NOT NULL AND (
               e.name LIKE ?1 OR e.url LIKE ?1 OR COALESCE(e.method, '') LIKE ?1
             ) THEN 'endpoint'
             WHEN m.id IS NOT NULL AND m.name LIKE ?1 THEN 'module'
             ELSE 'project'
           END AS kind,
           p.id AS project_id, p.name AS project_name,
           m.id AS module_id, m.name AS module_name,
           e.id AS endpoint_id, e.name AS endpoint_name,
           e.protocol AS protocol, e.method AS method, e.url AS url,
           COALESCE(e.name, e.url, m.name, p.name) AS match_text
         FROM projects p
         LEFT JOIN modules m ON m.project_id = p.id
         LEFT JOIN api_endpoints e ON e.module_id = m.id
         WHERE p.name LIKE ?1 OR m.name LIKE ?1 OR e.name LIKE ?1 OR e.url LIKE ?1
            OR COALESCE(e.method, '') LIKE ?1
         ORDER BY p.sort_order ASC, p.id ASC, m.sort_order ASC, m.id ASC, e.sort_order ASC, e.id ASC
         LIMIT 100",
        [format!("%{keyword}%")],
    )
}

#[derive(Deserialize, specta::Type)]
pub(crate) struct ProjectImport {
    target: Option<i64>,
    name: String,
    global_config: String,
    modules: Vec<Value>,
}

pub(crate) fn import_project(
    conn: &mut Connection,
    vault: &ApiVault,
    data: ProjectImport,
) -> Result<i64, String> {
    let mut modules = data.modules;
    for endpoint in modules
        .iter_mut()
        .filter_map(|m| m.get_mut("endpoints").and_then(Value::as_array_mut))
        .flatten()
    {
        if let Some(Value::String(body)) = endpoint.get_mut("response_body") {
            *body = limit_response_body(body);
        }
    }
    crate::api_ws::import::insert_project(
        conn,
        vault.clone(),
        crate::api_ws::import::ProjectImport {
            target: data.target,
            name: data.name,
            global_config: data.global_config,
            modules,
            now: now(),
        },
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => "目标项目不存在".to_owned(),
        _ => format!("导入接口项目失败：{e}"),
    })
}

type Store<'a> = State<'a, ApiStore>;

#[tauri::command]
pub(crate) async fn api_init(store: Store<'_>) -> Result<(), String> {
    store.run(|_, _| Ok(())).await
}

#[tauri::command]
pub(crate) async fn api_add_history(store: Store<'_>, entry: HistoryInput) -> Result<(), String> {
    store
        .run(move |c, v| write_history(c, v, None, entry))
        .await
}

#[tauri::command]
pub(crate) async fn api_update_history(
    store: Store<'_>,
    id: i64,
    entry: HistoryInput,
) -> Result<(), String> {
    store
        .run(move |c, v| write_history(c, v, Some(id), entry))
        .await
}

#[tauri::command]
pub(crate) async fn api_get_history(
    store: Store<'_>,
    protocol: Option<String>,
) -> Result<Vec<ApiHistoryRow>, String> {
    store
        .run(move |c, v| match protocol {
            Some(p) => query(
                c,
                v,
                &format!("SELECT * FROM request_history WHERE protocol = ?1 ORDER BY created_at DESC, id DESC LIMIT {HISTORY_LIMIT}"),
                [p],
            ),
            None => query(
                c,
                v,
                &format!("SELECT * FROM request_history ORDER BY created_at DESC, id DESC LIMIT {}", HISTORY_LIMIT * 3),
                [],
            ),
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_get_history_item(
    store: Store<'_>,
    id: i64,
) -> Result<Option<ApiHistoryRow>, String> {
    store
        .run(move |c, v| {
            query(c, v, "SELECT * FROM request_history WHERE id = ?1", [id]).map(first)
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_delete_history(store: Store<'_>, id: Option<i64>) -> Result<(), String> {
    store
        .run(move |c, _| {
            match id {
                Some(id) => c.execute("DELETE FROM request_history WHERE id = ?1", [id]),
                None => c.execute("DELETE FROM request_history", []),
            }
            .map(drop)
            .map_err(db_error)
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_add_favorite(
    store: Store<'_>,
    favorite: FavoriteInput,
) -> Result<i64, String> {
    store
        .run(move |c, v| {
            let now = now();
            c.execute(
                "INSERT INTO favorites (name, protocol, method, url, headers, params, body, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                params![
                    favorite.name,
                    favorite.protocol,
                    favorite.method.filter(|m| !m.is_empty()),
                    favorite.url,
                    protect(v, "headers", Some(&favorite.headers))?,
                    protect(v, "params", favorite.params.as_deref())?,
                    protect(v, "body", favorite.body.as_deref())?,
                    now,
                ],
            )
            .map_err(db_error)?;
            Ok(c.last_insert_rowid())
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_update_favorite(
    store: Store<'_>,
    id: i64,
    favorite: FavoriteInput,
) -> Result<(), String> {
    store
        .run(move |c, v| {
            c.execute(
                "UPDATE favorites SET name = ?1, protocol = ?2, method = ?3, url = ?4, headers = ?5,
                   params = ?6, body = ?7, updated_at = ?8 WHERE id = ?9",
                params![
                    favorite.name,
                    favorite.protocol,
                    favorite.method.filter(|m| !m.is_empty()),
                    favorite.url,
                    protect(v, "headers", Some(&favorite.headers))?,
                    protect(v, "params", favorite.params.as_deref())?,
                    protect(v, "body", favorite.body.as_deref())?,
                    now(),
                    id,
                ],
            )
            .map(drop)
            .map_err(db_error)
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_get_favorites(
    store: Store<'_>,
    protocol: Option<String>,
) -> Result<Vec<ApiFavoriteRow>, String> {
    store
        .run(move |c, v| match protocol {
            Some(p) => query(
                c,
                v,
                "SELECT * FROM favorites WHERE protocol = ?1 ORDER BY updated_at DESC",
                [p],
            ),
            None => query(c, v, "SELECT * FROM favorites ORDER BY updated_at DESC", []),
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_get_favorite(
    store: Store<'_>,
    id: i64,
) -> Result<Option<ApiFavoriteRow>, String> {
    store
        .run(move |c, v| query(c, v, "SELECT * FROM favorites WHERE id = ?1", [id]).map(first))
        .await
}

#[tauri::command]
pub(crate) async fn api_delete_favorite(store: Store<'_>, id: i64) -> Result<(), String> {
    store
        .run(move |c, _| {
            c.execute("DELETE FROM favorites WHERE id = ?1", [id])
                .map(drop)
                .map_err(db_error)
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_list_projects(store: Store<'_>) -> Result<Vec<ApiProjectRow>, String> {
    store
        .run(|c, v| {
            query(
                c,
                v,
                "SELECT * FROM projects ORDER BY sort_order ASC, id ASC",
                [],
            )
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_get_project(
    store: Store<'_>,
    id: i64,
) -> Result<Option<ApiProjectRow>, String> {
    store
        .run(move |c, v| query(c, v, "SELECT * FROM projects WHERE id = ?1", [id]).map(first))
        .await
}

#[tauri::command]
pub(crate) async fn api_add_project(store: Store<'_>, name: String) -> Result<i64, String> {
    store
        .run(move |c, v| {
            let now = now();
            let name = match name.trim() {
                "" => "未命名项目",
                name => name,
            };
            let sort_order = next_sort_order(c, "projects", None).map_err(db_error)?;
            c.execute(
                "INSERT INTO projects (name, sort_order, global_config, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params![
                    name,
                    sort_order,
                    protect(v, "global_config", Some(DEFAULT_GLOBAL_CONFIG))?,
                    now
                ],
            )
            .map_err(db_error)?;
            Ok(c.last_insert_rowid())
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_update_project(
    store: Store<'_>,
    id: i64,
    patch: ProjectPatch,
) -> Result<(), String> {
    store
        .run(move |c, v| {
            let global_config = protect(v, "global_config", patch.global_config.as_deref())?;
            c.execute(
                "UPDATE projects SET name = COALESCE(?1, name), global_config = COALESCE(?2, global_config),
                   sort_order = COALESCE(?3, sort_order), updated_at = ?4 WHERE id = ?5",
                params![patch.name, global_config, patch.sort_order, now(), id],
            )
            .map(drop)
            .map_err(db_error)
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_delete_project(store: Store<'_>, id: i64) -> Result<(), String> {
    store
        .run(move |c, _| {
            c.execute("DELETE FROM projects WHERE id = ?1", [id])
                .map(drop)
                .map_err(db_error)
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_list_modules(
    store: Store<'_>,
    project_ids: Vec<i64>,
) -> Result<BTreeMap<i64, Vec<ApiModuleRow>>, String> {
    store
        .run(move |c, v| list_modules(c, v, &project_ids))
        .await
}

#[tauri::command]
pub(crate) async fn api_get_module(
    store: Store<'_>,
    id: i64,
) -> Result<Option<ApiModuleRow>, String> {
    store
        .run(move |c, v| query(c, v, "SELECT * FROM modules WHERE id = ?1", [id]).map(first))
        .await
}

#[tauri::command]
pub(crate) async fn api_add_module(
    store: Store<'_>,
    project_id: i64,
    name: String,
    sort_order: Option<i64>,
) -> Result<i64, String> {
    store
        .run(move |c, _| {
            let now = now();
            let sort_order = match sort_order {
                Some(order) => order,
                None => next_sort_order(c, "modules", Some(("project_id", project_id)))
                    .map_err(db_error)?,
            };
            let name = match name.trim() {
                "" => "未命名模块",
                name => name,
            };
            c.execute(
                "INSERT INTO modules (project_id, name, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params![project_id, name, sort_order, now],
            )
            .map_err(db_error)?;
            Ok(c.last_insert_rowid())
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_update_module(
    store: Store<'_>,
    id: i64,
    patch: ModulePatch,
) -> Result<(), String> {
    store
        .run(move |c, _| {
            c.execute(
                "UPDATE modules SET name = COALESCE(?1, name), sort_order = COALESCE(?2, sort_order),
                   updated_at = ?3 WHERE id = ?4",
                params![patch.name, patch.sort_order, now(), id],
            )
            .map(drop)
            .map_err(db_error)
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_delete_module(store: Store<'_>, id: i64) -> Result<(), String> {
    store
        .run(move |c, _| {
            c.execute("DELETE FROM modules WHERE id = ?1", [id])
                .map(drop)
                .map_err(db_error)
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_list_endpoints(
    store: Store<'_>,
    module_ids: Vec<i64>,
) -> Result<BTreeMap<i64, Vec<ApiEndpointRow>>, String> {
    store
        .run(move |c, v| list_endpoints(c, v, &module_ids))
        .await
}

/// 接口总数，供接口工作台打开前显示在顶栏，与项目树中的接口一一对应。
#[tauri::command]
pub(crate) async fn api_count_endpoints(store: Store<'_>) -> Result<i64, String> {
    store
        .run(|c, _| {
            c.query_row("SELECT COUNT(*) FROM api_endpoints", [], |row| row.get(0))
                .map_err(db_error)
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_get_endpoint(
    store: Store<'_>,
    id: i64,
) -> Result<Option<ApiEndpointRow>, String> {
    store
        .run(move |c, v| query(c, v, "SELECT * FROM api_endpoints WHERE id = ?1", [id]).map(first))
        .await
}

#[tauri::command]
pub(crate) async fn api_add_endpoint(
    store: Store<'_>,
    endpoint: EndpointInput,
) -> Result<i64, String> {
    store
        .run(move |c, v| {
            let now = now();
            let sort_order = match endpoint.sort_order {
                Some(order) => order,
                None => next_sort_order(c, "api_endpoints", Some(("module_id", endpoint.module_id)))
                    .map_err(db_error)?,
            };
            let name = match endpoint.name.trim() {
                "" => "未命名接口",
                name => name,
            };
            c.execute(
                "INSERT INTO api_endpoints (module_id, name, protocol, method, url, headers, params, body,
                   sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                params![
                    endpoint.module_id,
                    name,
                    endpoint.protocol,
                    endpoint.method,
                    endpoint.url,
                    protect(v, "headers", Some(&endpoint.headers))?,
                    protect(v, "params", endpoint.params.as_deref())?,
                    protect(v, "body", endpoint.body.as_deref())?,
                    sort_order,
                    now,
                ],
            )
            .map_err(db_error)?;
            Ok(c.last_insert_rowid())
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_update_endpoint(
    store: Store<'_>,
    id: i64,
    patch: Map<String, Value>,
    response: bool,
) -> Result<(), String> {
    let allowed = if response {
        RESPONSE_COLUMNS
    } else {
        DEFINITION_COLUMNS
    };
    store
        .run(move |c, v| write_endpoint_columns(c, v, id, patch, allowed))
        .await
}

#[tauri::command]
pub(crate) async fn api_delete_endpoint(store: Store<'_>, id: i64) -> Result<(), String> {
    store
        .run(move |c, _| {
            c.execute("DELETE FROM api_endpoints WHERE id = ?1", [id])
                .map(drop)
                .map_err(db_error)
        })
        .await
}

#[tauri::command]
pub(crate) async fn api_copy_endpoint(
    store: Store<'_>,
    id: i64,
    target_module_id: i64,
) -> Result<i64, String> {
    store
        .run(move |c, _| copy_endpoint(c, id, target_module_id))
        .await
}

#[tauri::command]
pub(crate) async fn api_move_endpoint(
    store: Store<'_>,
    id: i64,
    target_module_id: i64,
) -> Result<(), String> {
    store
        .run(move |c, _| move_endpoint(c, id, target_module_id))
        .await
}

#[tauri::command]
pub(crate) async fn api_reorder(
    store: Store<'_>,
    parent_id: i64,
    ids: Vec<i64>,
    endpoints: bool,
) -> Result<(), String> {
    store
        .run(move |c, _| reorder(c, parent_id, &ids, endpoints))
        .await
}

#[tauri::command]
pub(crate) async fn api_search_project_tree(
    store: Store<'_>,
    keyword: String,
) -> Result<Vec<ApiProjectSearchRow>, String> {
    store.run(move |c, v| search_tree(c, v, &keyword)).await
}

#[tauri::command]
pub(crate) async fn api_import_project(
    store: Store<'_>,
    payload: ProjectImport,
) -> Result<i64, String> {
    store.run(move |c, v| import_project(c, v, payload)).await
}

/// 请求体引用的本地文件需经用户授权，授权记录只有 Rust 能写入。
pub(crate) fn file_granted(store: &ApiStore, path: &str) -> Result<bool, String> {
    store.with(|c, _| {
        ensure_grants(c)?;
        c.query_row(
            "SELECT 1 FROM api_file_grants WHERE path = ?1",
            [path],
            |_| Ok(()),
        )
        .optional()
        .map(|row| row.is_some())
        .map_err(db_error)
    })
}

pub(crate) fn grant_files(store: &ApiStore, paths: &[String]) -> Result<(), String> {
    store.with(|c, _| {
        ensure_grants(c)?;
        let tx = c.transaction().map_err(db_error)?;
        for path in paths {
            tx.execute(
                "INSERT INTO api_file_grants (path, created_at) VALUES (?1, ?2)
                 ON CONFLICT(path) DO NOTHING",
                params![path, now()],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)
    })
}

fn ensure_grants(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS api_file_grants (
           path TEXT PRIMARY KEY, created_at INTEGER NOT NULL
         )",
    )
    .map_err(db_error)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::shared::master_key::{test_support::MemoryMasterKeyStore, MasterKeyProvider};

    pub(crate) fn vault() -> ApiVault {
        ApiVault::new(&MasterKeyProvider::new(Arc::new(
            MemoryMasterKeyStore::with_key(vec![7; 32]),
        )))
        .unwrap()
    }

    fn store() -> (tempfile::TempDir, ApiStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ApiStore::new(dir.path().join("connect-studio.db"), vault());
        (dir, store)
    }

    #[test]
    fn opens_new_database_at_current_schema() {
        let (_dir, store) = store();
        let version: i64 = store
            .with(|c, _| {
                c.query_row("PRAGMA user_version", [], |r| r.get(0))
                    .map_err(db_error)
            })
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn rejects_newer_schema_versions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connect-studio.db");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 2)
            .unwrap();
        let store = ApiStore::new(path, vault());
        assert_eq!(
            store.with(|_, _| Ok(())).unwrap_err(),
            "不支持的接口数据库版本：2"
        );
    }

    #[test]
    fn upgrades_legacy_columns_and_encrypts_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connect-studio.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE request_history (id INTEGER PRIMARY KEY AUTOINCREMENT, protocol TEXT NOT NULL,
                   method TEXT, url TEXT NOT NULL, headers TEXT, body TEXT, created_at INTEGER NOT NULL);
                 INSERT INTO request_history (protocol, url, headers, created_at) VALUES ('http', '/', 'legacy', 1);",
            )
            .unwrap();
        let store = ApiStore::new(path, vault());
        let raw: String = store
            .with(|c, _| {
                c.query_row("SELECT headers FROM request_history", [], |r| r.get(0))
                    .map_err(db_error)
            })
            .unwrap();
        assert!(raw.starts_with("cs-api-enc:v1:"));
        let rows = store
            .with(|c, v| query::<Row>(c, v, "SELECT * FROM request_history", []))
            .unwrap();
        assert_eq!(rows[0]["headers"], "legacy");
        assert_eq!(rows[0]["remark"], Value::Null);
    }

    fn history(protocol: &str, secret: &str) -> HistoryInput {
        HistoryInput {
            protocol: protocol.into(),
            method: Some(String::new()),
            url: "/".into(),
            headers: secret.into(),
            params: Some(secret.into()),
            body: None,
            response_status: Some(200),
            response_time_ms: Some(1.5),
            response_headers: Some(secret.into()),
            response_body: Some(secret.into()),
            remark: None,
        }
    }

    #[test]
    fn history_is_encrypted_at_rest_and_trimmed_per_protocol() {
        let (_dir, store) = store();
        store
            .with(|c, v| {
                for _ in 0..HISTORY_LIMIT + 5 {
                    write_history(c, v, None, history("http", "TOPSECRET"))?;
                }
                write_history(c, v, None, history("ws", "TOPSECRET"))
            })
            .unwrap();
        let (count, leaked): (i64, i64) = store
            .with(|c, _| {
                c.query_row(
                    "SELECT COUNT(*), SUM(instr(headers || params || response_headers || response_body, 'TOPSECRET'))
                     FROM request_history",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(db_error)
            })
            .unwrap();
        assert_eq!((count, leaked), (HISTORY_LIMIT + 1, 0));
        let rows = store
            .with(|c, v| {
                query::<Row>(
                    c,
                    v,
                    "SELECT * FROM request_history WHERE protocol = 'ws'",
                    [],
                )
            })
            .unwrap();
        assert_eq!(rows[0]["headers"], "TOPSECRET");
        assert_eq!(rows[0]["method"], Value::Null);
        assert_eq!(rows[0]["body"], Value::Null);
        assert_eq!(rows[0]["response_time_ms"], 1.5);
    }

    #[test]
    fn endpoint_patch_only_writes_whitelisted_present_columns() {
        let (_dir, store) = store();
        let id = store
            .with(|c, v| {
                c.execute(
                    "INSERT INTO projects (name, global_config, created_at, updated_at) VALUES ('p', '{}', 0, 0)",
                    [],
                )
                .map_err(db_error)?;
                c.execute(
                    "INSERT INTO modules (project_id, name, created_at, updated_at) VALUES (1, 'm', 0, 0)",
                    [],
                )
                .map_err(db_error)?;
                c.execute(
                    "INSERT INTO api_endpoints (module_id, name, protocol, url, body, response_status, created_at, updated_at)
                     VALUES (1, 'e', 'http', '/', ?1, 200, 0, 0)",
                    [v.encrypt("body", "keep")?],
                )
                .map_err(db_error)?;
                Ok(c.last_insert_rowid())
            })
            .unwrap();
        let patch = serde_json::json!({ "url": "/next", "params": null, "module_id": 9, "response_status": 500 });
        store
            .with(|c, v| {
                write_endpoint_columns(
                    c,
                    v,
                    id,
                    patch.as_object().unwrap().clone(),
                    DEFINITION_COLUMNS,
                )
            })
            .unwrap();
        let row = store
            .with(|c, v| query::<Row>(c, v, "SELECT * FROM api_endpoints", []))
            .unwrap()
            .remove(0);
        assert_eq!(row["url"], "/next");
        assert_eq!(row["body"], "keep");
        assert_eq!(row["module_id"], 1);
        assert_eq!(row["response_status"], 200);
    }

    #[test]
    fn tree_queries_copy_move_reorder_and_search() {
        let (_dir, store) = store();
        store
            .with(|c, v| {
                c.execute_batch(
                    "INSERT INTO projects (id, name, global_config, created_at, updated_at) VALUES (1, 'Shop', '{}', 0, 0);
                     INSERT INTO modules (id, project_id, name, sort_order, created_at, updated_at)
                       VALUES (1, 1, 'Users', 0, 0, 0), (2, 1, 'Orders', 1, 0, 0);",
                )
                .map_err(db_error)?;
                c.execute(
                    "INSERT INTO api_endpoints (id, module_id, name, protocol, url, headers, sort_order, created_at, updated_at)
                     VALUES (1, 1, 'Login', 'http', '/login', ?1, 0, 0, 0)",
                    [v.encrypt("headers", "secret")?],
                )
                .map_err(db_error)?;
                Ok(())
            })
            .unwrap();

        // 复制沿用同列密文；移动追加到目标模块末尾；不存在的源返回 0。
        let copied = store.with(|c, _| copy_endpoint(c, 1, 2)).unwrap();
        assert_eq!(store.with(|c, _| copy_endpoint(c, 99, 2)).unwrap(), 0);
        store.with(|c, _| move_endpoint(c, 1, 2)).unwrap();
        let endpoints = store.with(|c, v| list_endpoints(c, v, &[1, 2])).unwrap();
        assert!(!endpoints.contains_key(&1));
        let moved: Vec<_> = endpoints[&2]
            .iter()
            .map(|e| (e.id.clone(), e.sort_order.clone(), e.headers.clone()))
            .collect();
        assert_eq!(
            moved,
            [
                (Value::from(copied), Value::from(0), Value::from("secret")),
                (Value::from(1), Value::from(1), Value::from("secret")),
            ]
        );

        // 只重排同一父级下的行。
        store.with(|c, _| reorder(c, 1, &[2, 1], false)).unwrap();
        store.with(|c, _| reorder(c, 9, &[1], false)).unwrap();
        let modules = store.with(|c, v| list_modules(c, v, &[1])).unwrap();
        let names: Vec<_> = modules[&1].iter().map(|m| m.name.clone()).collect();
        assert_eq!(names, ["Orders", "Users"]);

        assert!(store
            .with(|c, v| search_tree(c, v, "  "))
            .unwrap()
            .is_empty());
        let hits = store.with(|c, v| search_tree(c, v, " login ")).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].kind, "endpoint");
        assert_eq!(hits[0].module_name, "Orders");
        let hits = store.with(|c, v| search_tree(c, v, "user")).unwrap();
        assert_eq!(hits[0].kind, "module");
    }

    /// 旧数据库可能存有与列类型不符的值，读取命令须原样返回，不能报错或丢弃整行。
    #[test]
    fn read_commands_return_stored_values_as_is() {
        let (_dir, store) = store();
        store
            .with(|c, _| {
                // 库打开时已完成加密迁移，此后写入的明文按原文读取，等同于旧版本留下的数据。
                c.execute_batch(
                    r#"INSERT INTO request_history VALUES
                         (1, 'http', NULL, '', NULL, NULL, NULL, 0, NULL, NULL, NULL, NULL, NULL),
                         (2, 'ws', 'GET', CAST(x'61ff62' AS TEXT), '{"a":', '[1', 'null',
                          9007199254740993, 'r', 'oops', 12, '', x'00ff'),
                         (3, 'other', 'M', '/', '{}', '', '{"n":1e400}', 1.5, '', true, 1.5, '[]', 'b'),
                         (4, 'sse', 'M', '/', '{}', '', '', 4, '', 200.0, 9e999, '[]', 'b');
                       INSERT INTO favorites VALUES
                         (1, 'f', 'http', NULL, '/', NULL, NULL, NULL, 1, 2),
                         (2, '', 'x', '', '', '{bad', '{}', 'b', 'then', 1.5);
                       INSERT INTO projects VALUES
                         (1, 'Shop', 0, '{bad', 1, 2), (2, 'Empty', 1.5, '', 'then', 2);
                       INSERT INTO modules VALUES (1, 1, 'Users', false, 1, 2);
                       INSERT INTO api_endpoints VALUES
                         (1, 1, 'Login', 'http', NULL, '/login', NULL, NULL, NULL,
                          NULL, NULL, NULL, NULL, 0, 1, 2),
                         (2, 1, 'Raw', 'x', 'POST', '/raw', '{bad', '{}', 'b',
                          'oops', 0.25, 'h', x'00', true, 1, 2);"#,
                )
                .map_err(db_error)
            })
            .unwrap();
        let app = tauri::test::mock_app();
        app.manage(store);
        // 比较序列化后的文本：整数与浮点数的写法、是否存在字段都不能变。
        fn json(value: impl serde::Serialize) -> Value {
            serde_json::from_str(&serde_json::to_string(&value).unwrap()).unwrap()
        }
        let state = || app.state::<ApiStore>();
        let (
            history,
            item,
            missing,
            favorites,
            projects,
            modules,
            endpoints,
            endpoint,
            hits,
            count,
        ) = tauri::async_runtime::block_on(async {
            (
                json(api_get_history(state(), None).await.unwrap()),
                json(api_get_history_item(state(), 2).await.unwrap()),
                json(api_get_history_item(state(), 99).await.unwrap()),
                json(api_get_favorites(state(), None).await.unwrap()),
                json(api_list_projects(state()).await.unwrap()),
                json(api_list_modules(state(), vec![1, 2]).await.unwrap()),
                json(api_list_endpoints(state(), vec![1]).await.unwrap()),
                json(api_get_endpoint(state(), 2).await.unwrap()),
                json(api_search_project_tree(state(), "o".into()).await.unwrap()),
                api_count_endpoints(state()).await.unwrap(),
            )
        });

        let history_rows = [
            serde_json::json!({
                "id": 2, "protocol": "ws", "method": "GET", "url": "a\u{fffd}b", "headers": "{\"a\":",
                "params": "[1", "body": "null", "created_at": 9007199254740993_i64, "remark": "r",
                "response_status": "oops", "response_time_ms": 12, "response_headers": "",
                "response_body": null,
            }),
            serde_json::json!({
                "id": 4, "protocol": "sse", "method": "M", "url": "/", "headers": "{}", "params": "",
                "body": "", "created_at": 4, "remark": "", "response_status": 200,
                "response_time_ms": null, "response_headers": "[]", "response_body": "b",
            }),
            serde_json::json!({
                "id": 3, "protocol": "other", "method": "M", "url": "/", "headers": "{}",
                "params": "", "body": "{\"n\":1e400}", "created_at": 1.5, "remark": "",
                "response_status": 1, "response_time_ms": 1.5, "response_headers": "[]",
                "response_body": "b",
            }),
            serde_json::json!({
                "id": 1, "protocol": "http", "method": null, "url": "", "headers": null,
                "params": null, "body": null, "created_at": 0, "remark": null,
                "response_status": null, "response_time_ms": null, "response_headers": null,
                "response_body": null,
            }),
        ];
        assert_eq!(item, history_rows[0]);
        assert_eq!(history, Value::from(history_rows.to_vec()));
        assert_eq!(missing, Value::Null);
        assert_eq!(
            favorites,
            serde_json::json!([
                { "id": 1, "name": "f", "protocol": "http", "method": null, "url": "/",
                  "headers": null, "params": null, "body": null, "created_at": 1, "updated_at": 2 },
                { "id": 2, "name": "", "protocol": "x", "method": "", "url": "",
                  "headers": "{bad", "params": "{}", "body": "b", "created_at": "then",
                  "updated_at": 1.5 },
            ])
        );
        assert_eq!(
            projects,
            serde_json::json!([
                { "id": 1, "name": "Shop", "sort_order": 0, "global_config": "{bad",
                  "created_at": 1, "updated_at": 2 },
                { "id": 2, "name": "Empty", "sort_order": 1.5, "global_config": "",
                  "created_at": "then", "updated_at": 2 },
            ])
        );
        assert_eq!(
            modules,
            serde_json::json!({ "1": [
                { "id": 1, "project_id": 1, "name": "Users", "sort_order": 0,
                  "created_at": 1, "updated_at": 2 },
            ] })
        );
        let endpoint_rows = [
            serde_json::json!({
                "id": 1, "module_id": 1, "name": "Login", "protocol": "http", "method": null,
                "url": "/login", "headers": null, "params": null, "body": null,
                "response_status": null, "response_time_ms": null, "response_headers": null,
                "response_body": null, "sort_order": 0, "created_at": 1, "updated_at": 2,
            }),
            serde_json::json!({
                "id": 2, "module_id": 1, "name": "Raw", "protocol": "x", "method": "POST",
                "url": "/raw", "headers": "{bad", "params": "{}", "body": "b",
                "response_status": "oops", "response_time_ms": 0.25, "response_headers": "h",
                "response_body": null, "sort_order": 1, "created_at": 1, "updated_at": 2,
            }),
        ];
        assert_eq!(endpoint, endpoint_rows[1]);
        assert_eq!(count, 2);
        assert_eq!(
            endpoints,
            serde_json::json!({ "1": endpoint_rows.to_vec() })
        );
        assert_eq!(
            hits,
            serde_json::json!([
                { "kind": "endpoint", "project_id": 1, "project_name": "Shop", "module_id": 1,
                  "module_name": "Users", "endpoint_id": 1, "endpoint_name": "Login",
                  "protocol": "http", "method": null, "url": "/login", "match_text": "Login" },
                { "kind": "endpoint", "project_id": 1, "project_name": "Shop", "module_id": 1,
                  "module_name": "Users", "endpoint_id": 2, "endpoint_name": "Raw",
                  "protocol": "x", "method": "POST", "url": "/raw", "match_text": "Raw" },
            ])
        );
    }

    #[test]
    fn limit_response_body_keeps_utf8_boundaries() {
        assert_eq!(limit_response_body("short"), "short");
        let exact = "a".repeat(MAX_STORED_BODY_BYTES);
        assert_eq!(limit_response_body(&exact), exact);
        let long = "中".repeat(MAX_STORED_BODY_BYTES);
        let limited = limit_response_body(&long);
        assert!(limited.len() <= MAX_STORED_BODY_BYTES);
        assert!(limited.ends_with(TRUNCATED));
    }

    #[test]
    fn file_grants_are_persisted() {
        let (_dir, store) = store();
        assert!(!file_granted(&store, "/a").unwrap());
        grant_files(&store, &["/a".into(), "/a".into()]).unwrap();
        assert!(file_granted(&store, "/a").unwrap());
    }
}
