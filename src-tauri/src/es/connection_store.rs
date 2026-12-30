//! Elasticsearch 连接与 SSH 通道的定义，保存在 `app_data_dir/es/connections.json`。
//!
//! 旧版由前端保存在 `cs-es-store.json` 中。首次启动时从该文件迁移；此后前端仍在其中保留一份
//! 副本，供降级后的旧版本读取。保存的请求按连接 ID 关联，旧版本找不到连接时会丢弃请求。
//!
//! 加锁顺序：先锁定此存储，再访问凭据金库。

use super::{ConnectionAuthType, ConnectionTlsMode, SshAuthMethod, SshHostKeyPolicy};
use crate::shared::private_files::{read_private_file, write_private_file};
use parking_lot::{MappedMutexGuard, Mutex, MutexGuard};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const VERSION: u32 = 1;
const COLD: &str = "app-state-v2";
const LEGACY: &str = "app-state";
/// 前端数据中的标记：其中的连接只是副本。旧版本保存时会去掉它，据此识别降级期间的修改。
pub(super) const MIRROR_MARK: &str = "connectionStore";
const DATE_FALLBACK: &str = "1970-01-01T00:00:00.000Z";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EsEnvironment {
    Dev,
    Test,
    Staging,
    Prod,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct EsConnectionAuth {
    pub(super) r#type: ConnectionAuthType,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EsConnectionTls {
    pub(super) mode: ConnectionTlsMode,
    pub(super) ca_path: Option<String>,
    pub(super) fingerprint: Option<String>,
}

/// 连接定义，不含凭据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EsConnection {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) base_url: String,
    pub(super) username: String,
    pub(super) auth: EsConnectionAuth,
    pub(super) tls: EsConnectionTls,
    pub(super) environment: EsEnvironment,
    pub(super) readonly: bool,
    /// 旧版本读取的字段，始终与 `tls.mode` 一致。
    pub(super) insecure_tls: bool,
    pub(super) ssh_profile_id: Option<String>,
    pub(super) created_at: String,
    pub(super) updated_at: String,
    pub(super) last_used_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EsSshTunnel {
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) username: String,
    pub(super) auth_method: SshAuthMethod,
    pub(super) private_key_path: String,
    /// 指向终端工作台的主机；设置后使用该主机的凭据与信任记录。
    pub(super) terminal_ssh_connection_id: Option<String>,
}

/// SSH 通道定义，不含凭据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EsSshProfile {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) tunnel: EsSshTunnel,
    pub(super) created_at: String,
    pub(super) updated_at: String,
    pub(super) last_verified_at: String,
    pub(super) host_key_policy: SshHostKeyPolicy,
    pub(super) trusted_host_key_sha256: Option<String>,
    /// 已信任密钥的算法；旧记录只有指纹。
    pub(super) trusted_host_key_algorithm: Option<String>,
}

/// 当前时间，格式与前端的 `toISOString` 相同，可直接按字符串比较先后。
pub(super) fn timestamp() -> String {
    let now = time::OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}

fn text(record: &Value, key: &str) -> Option<String> {
    record[key].as_str().map(str::to_owned)
}

fn non_blank(record: &Value, key: &str) -> Option<String> {
    let value = record[key].as_str()?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// 解析枚举字段；缺失或取值未知时返回 `None`。
fn choice<T: for<'de> Deserialize<'de>>(record: &Value, key: &str) -> Option<T> {
    T::deserialize(&record[key]).ok()
}

/// 去掉旧数据中网址内嵌的账号、查询串和片段：地址本来就不允许包含它们，其中可能有凭据。
fn strip_url_secrets(value: &str) -> String {
    let Some((scheme, rest)) = value.split_once("://").filter(|(scheme, _)| {
        matches!(
            scheme.trim_start().to_ascii_lowercase().as_str(),
            "http" | "https"
        )
    }) else {
        return value.to_owned();
    };
    let authority_end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let start = rest[..authority_end].rfind('@').map_or(0, |at| at + 1);
    let rest = &rest[start..];
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    format!("{scheme}://{}", &rest[..end])
}

fn record_id(record: &Value) -> Option<&str> {
    record["id"].as_str().filter(|id| !id.is_empty())
}

impl EsConnection {
    /// 补全旧记录缺少的字段；没有有效 ID 的记录返回 `None`。
    fn from_stored(record: &Value) -> Option<Self> {
        let id = record_id(record)?.to_owned();
        let created_at = text(record, "createdAt").unwrap_or_else(|| DATE_FALLBACK.into());
        let updated_at = text(record, "updatedAt").unwrap_or_else(|| created_at.clone());
        let mode = choice(&record["tls"], "mode");
        let tls = EsConnectionTls {
            mode: mode.unwrap_or(if record["insecureTls"] == true {
                ConnectionTlsMode::Insecure
            } else {
                ConnectionTlsMode::Default
            }),
            ca_path: mode.and_then(|_| non_blank(&record["tls"], "caPath")),
            fingerprint: mode.and_then(|_| non_blank(&record["tls"], "fingerprint")),
        };
        Some(Self {
            name: strip_url_secrets(&text(record, "name").unwrap_or_else(|| id.clone())),
            base_url: strip_url_secrets(&text(record, "baseUrl").unwrap_or_default()),
            username: text(record, "username").unwrap_or_default(),
            auth: EsConnectionAuth {
                r#type: choice(&record["auth"], "type").unwrap_or(ConnectionAuthType::Basic),
            },
            insecure_tls: tls.mode == ConnectionTlsMode::Insecure,
            tls,
            environment: choice(record, "environment").unwrap_or(EsEnvironment::Dev),
            readonly: record["readonly"] == true,
            // 更早的版本把通道直接写在连接中，对应的通道沿用连接的 ID。
            ssh_profile_id: text(record, "sshProfileId")
                .filter(|id| !id.is_empty())
                .or_else(|| (!is_empty(&record["sshTunnel"])).then(|| id.clone())),
            last_used_at: text(record, "lastUsedAt").unwrap_or_else(|| updated_at.clone()),
            created_at,
            updated_at,
            id,
        })
    }
}

/// 与前端的真值判断一致：无效但非空的通道仍表示连接需要经过 SSH。
fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::String(text) => text.is_empty(),
        Value::Number(number) => number.as_f64() == Some(0.0),
        _ => false,
    }
}

impl EsSshTunnel {
    fn from_stored(record: &Value) -> Option<Self> {
        Some(Self {
            host: text(record, "host")?,
            port: record["port"]
                .as_u64()
                .and_then(|port| u16::try_from(port).ok())
                .filter(|port| *port > 0)?,
            username: text(record, "username")?,
            auth_method: choice(record, "authMethod")?,
            private_key_path: text(record, "privateKeyPath").unwrap_or_default(),
            terminal_ssh_connection_id: non_blank(record, "terminalSshConnectionId"),
        })
    }
}

impl EsSshProfile {
    fn from_stored(record: &Value) -> Option<Self> {
        let tunnel = EsSshTunnel::from_stored(&record["tunnel"])?;
        let created_at = text(record, "createdAt").unwrap_or_else(|| DATE_FALLBACK.into());
        let updated_at = text(record, "updatedAt").unwrap_or_else(|| created_at.clone());
        Some(Self {
            id: record_id(record)?.to_owned(),
            name: non_blank(record, "name")
                .unwrap_or_else(|| format!("{}@{}", tunnel.username, tunnel.host)),
            tunnel,
            last_verified_at: text(record, "lastVerifiedAt").unwrap_or_else(|| updated_at.clone()),
            created_at,
            updated_at,
            host_key_policy: choice(record, "hostKeyPolicy")
                .unwrap_or(SshHostKeyPolicy::TrustOnFirstUse),
            trusted_host_key_sha256: non_blank(record, "trustedHostKeySha256"),
            trusted_host_key_algorithm: non_blank(record, "trustedHostKeyAlgorithm"),
        })
    }

    /// 由写在连接中的旧式通道得到对应的通道记录。
    fn from_inline_tunnel(record: &Value) -> Option<Self> {
        let connection = EsConnection::from_stored(record)?;
        Some(Self {
            id: connection.id,
            name: format!("{} SSH", connection.name),
            tunnel: EsSshTunnel::from_stored(&record["sshTunnel"])?,
            created_at: connection.created_at,
            last_verified_at: connection.updated_at.clone(),
            updated_at: connection.updated_at,
            host_key_policy: SshHostKeyPolicy::TrustOnFirstUse,
            trusted_host_key_sha256: None,
            trusted_host_key_algorithm: None,
        })
    }
}

/// 转为保存的 JSON；空的可选字段不写出，与旧版本的记录一致。
fn to_stored(record: &impl Serialize) -> Value {
    let mut value = json!(record);
    drop_nulls(&mut value);
    value
}

fn drop_nulls(value: &mut Value) {
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|_, field| !field.is_null());
        fields.values_mut().for_each(drop_nulls);
    }
}

/// 文件内容。记录保持写入时的原样，读取时才补全字段，整体备份因此可以原样导出。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Document {
    version: u32,
    pub(super) connections: Vec<Value>,
    pub(super) ssh_profiles: Vec<Value>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new(Vec::new(), Vec::new())
    }
}

fn put_first(records: &mut Vec<Value>, id: &str, record: Value) {
    records.retain(|entry| entry["id"] != id);
    records.insert(0, record);
}

impl Document {
    pub(super) fn new(connections: Vec<Value>, ssh_profiles: Vec<Value>) -> Self {
        Self {
            version: VERSION,
            connections,
            ssh_profiles,
        }
    }

    /// 最近使用的在前。
    pub(super) fn connections(&self) -> Vec<EsConnection> {
        let mut connections: Vec<_> = self
            .connections
            .iter()
            .filter_map(EsConnection::from_stored)
            .collect();
        connections.sort_by(|a, b| b.last_used_at.cmp(&a.last_used_at));
        let mut seen = HashSet::new();
        connections.retain(|entry| seen.insert(entry.id.clone()));
        connections
    }

    /// 包括仍写在连接中的旧式通道，最近修改的在前。
    pub(super) fn ssh_profiles(&self) -> Vec<EsSshProfile> {
        let mut profiles: Vec<_> = self
            .ssh_profiles
            .iter()
            .filter_map(EsSshProfile::from_stored)
            .collect();
        profiles.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let mut seen = HashSet::new();
        profiles.retain(|entry| seen.insert(entry.id.clone()));
        let inline = self
            .connections
            .iter()
            .filter_map(EsSshProfile::from_inline_tunnel)
            .filter(|profile| seen.insert(profile.id.clone()));
        profiles.extend(inline);
        profiles.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        profiles
    }

    pub(super) fn connection(&self, id: &str) -> Option<EsConnection> {
        self.connections().into_iter().find(|entry| entry.id == id)
    }

    pub(super) fn ssh_profile(&self, id: &str) -> Option<EsSshProfile> {
        self.ssh_profiles().into_iter().find(|entry| entry.id == id)
    }

    /// 全部改为补全后的记录，旧式通道改存为独立的通道。
    fn normalized(&self) -> Self {
        Self::new(
            self.connections().iter().map(to_stored).collect(),
            self.ssh_profiles().iter().map(to_stored).collect(),
        )
    }

    // 修改前先补全全部记录：旧式通道可能被其他连接引用，不能随所在的连接一起改写或删除。

    pub(super) fn put_connection(&mut self, connection: &EsConnection) {
        *self = self.normalized();
        put_first(&mut self.connections, &connection.id, to_stored(connection));
    }

    pub(super) fn remove_connection(&mut self, id: &str) {
        *self = self.normalized();
        self.connections.retain(|entry| entry["id"] != id);
    }

    pub(super) fn put_ssh_profile(&mut self, profile: &EsSshProfile) {
        *self = self.normalized();
        put_first(&mut self.ssh_profiles, &profile.id, to_stored(profile));
    }

    /// 删除通道，并解除各连接对它的引用。
    pub(super) fn remove_ssh_profile(&mut self, id: &str) {
        *self = self.normalized();
        self.ssh_profiles.retain(|entry| entry["id"] != id);
        for record in &mut self.connections {
            if record["sshProfileId"] == id {
                record["sshProfileId"] = Value::Null;
            }
        }
    }

    /// 并入降级期间由旧版本保存的记录。同一记录取较新的一份；只在一边存在的都保留，
    /// 因为无法区分是对方新增还是已被删除。
    fn absorb(&mut self, older: &Self) {
        let older = older.normalized();
        for (records, incoming) in [
            (&mut self.connections, older.connections),
            (&mut self.ssh_profiles, older.ssh_profiles),
        ] {
            for record in incoming {
                match records.iter_mut().find(|entry| entry["id"] == record["id"]) {
                    Some(current) => {
                        if record["updatedAt"].as_str() > current["updatedAt"].as_str() {
                            *current = record;
                        }
                    }
                    None => records.push(record),
                }
            }
        }
    }
}

fn damaged(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!("Elasticsearch 连接数据文件 {name} 已损坏，未作任何修改。请恢复该文件后重新启动。")
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, String> {
    match read_private_file(path) {
        Ok(raw) => serde_json::from_str(&raw)
            .map(Some)
            .map_err(|_| damaged(path)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("读取 Elasticsearch 连接数据失败：{error}")),
    }
}

fn read_document(path: &Path) -> Result<Option<Document>, String> {
    let Some(document) = read_json::<Document>(path)? else {
        return Ok(None);
    };
    if document.version != VERSION {
        return Err(format!(
            "不支持的 Elasticsearch 连接数据版本 {}，请使用更新版本的应用。",
            document.version
        ));
    }
    Ok(Some(document))
}

/// 前端数据文件中的连接。
struct FrontendRecords {
    document: Document,
    /// 由当前版本写入，只是此存储的副本。
    mirrored: bool,
}

fn read_frontend_records(path: &Path) -> Result<Option<FrontendRecords>, String> {
    // 直接读取文件：store 插件会忽略解析错误，把损坏的文件当作空数据。
    let Some(file) = read_json::<Value>(path)? else {
        return Ok(None);
    };
    if !file.is_object() {
        return Err(damaged(path));
    }
    let state = match (&file[COLD], &file[LEGACY]) {
        (Value::Null, Value::Null) => return Ok(None),
        (Value::Null, legacy) => legacy,
        (cold, _) if cold["version"] == 2 => cold,
        _ => return Err(damaged(path)),
    };
    if !state.is_object() {
        return Err(damaged(path));
    }
    let list = |key: &str| match &state[key] {
        Value::Null => Ok(Vec::new()),
        Value::Array(records) => Ok(records.clone()),
        _ => Err(damaged(path)),
    };
    Ok(Some(FrontendRecords {
        document: Document::new(list("connections")?, list("sshProfiles")?),
        mirrored: state[MIRROR_MARK] == VERSION,
    }))
}

fn encode(document: &Document) -> Result<Vec<u8>, String> {
    serde_json::to_vec_pretty(document)
        .map_err(|error| format!("编码 Elasticsearch 连接数据失败：{error}"))
}

/// 写入临时位置并读回比较，一致后才换为正式文件；正式文件存在即表示迁移完成。
fn write_verified(path: &Path, document: &Document) -> Result<(), String> {
    let staged = path.with_extension("migrating.json");
    let failed = |error: std::io::Error| format!("迁移 Elasticsearch 连接失败：{error}");
    write_private_file(&staged, &encode(document)?).map_err(failed)?;
    let result = match read_document(&staged) {
        Ok(Some(saved)) if saved == *document => std::fs::rename(&staged, path).map_err(failed),
        Ok(_) => Err("迁移 Elasticsearch 连接失败：读回的内容与原数据不一致。".into()),
        Err(error) => Err(error),
    };
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    result
}

pub struct EsConnectionStore {
    path: PathBuf,
    frontend_path: PathBuf,
    loaded: Mutex<Option<Document>>,
}

impl EsConnectionStore {
    /// 不读取文件；首次使用时才加载，需要时先迁移。
    pub(crate) fn new(app_data_dir: &Path) -> Self {
        Self {
            path: app_data_dir.join("es").join("connections.json"),
            frontend_path: app_data_dir.join("cs-es-store.json"),
            loaded: Mutex::new(None),
        }
    }

    /// 锁定存储直到返回值释放。加载或迁移失败时不改动任何文件，下次调用重试。
    pub(super) fn lock(&self) -> Result<StoreGuard<'_>, String> {
        let mut loaded = self.loaded.lock();
        if loaded.is_none() {
            *loaded = Some(self.load()?);
        }
        Ok(StoreGuard {
            path: &self.path,
            document: MutexGuard::map(loaded, |loaded| loaded.get_or_insert_default()),
        })
    }

    fn load(&self) -> Result<Document, String> {
        let saved = read_document(&self.path)?;
        let frontend = read_frontend_records(&self.frontend_path)?;
        let (saved, older) = match (saved, frontend) {
            (saved, None) => return Ok(saved.unwrap_or_default()),
            (Some(saved), Some(frontend)) if frontend.mirrored => return Ok(saved),
            (saved, Some(frontend)) => (saved, frontend.document),
        };
        let document = match &saved {
            None => older.normalized(),
            Some(saved) => {
                let mut merged = saved.clone();
                merged.absorb(&older);
                merged
            }
        };
        if saved.as_ref() != Some(&document) {
            write_verified(&self.path, &document)?;
        }
        Ok(document)
    }
}

pub(super) struct StoreGuard<'a> {
    path: &'a Path,
    document: MappedMutexGuard<'a, Document>,
}

impl std::ops::Deref for StoreGuard<'_> {
    type Target = Document;

    fn deref(&self) -> &Document {
        &self.document
    }
}

impl StoreGuard<'_> {
    /// 整体替换。写入失败时文件与内存都保持原样。
    pub(super) fn replace(&mut self, document: Document) -> Result<(), String> {
        write_private_file(self.path, &encode(&document)?)
            .map_err(|error| format!("保存 Elasticsearch 连接失败：{error}"))?;
        *self.document = document;
        Ok(())
    }
}

#[cfg(test)]
#[path = "connection_store_tests.rs"]
mod tests;
