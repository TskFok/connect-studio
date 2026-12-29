mod api;
mod es;
mod redis;
mod terminal;

use aes_gcm::{
    aead::{Aead, KeyInit, Payload as AeadPayload},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use parking_lot::Mutex;
use rand_core::{OsRng, RngCore};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tauri::{AppHandle, Manager, Runtime};
use uuid::Uuid;

use crate::{
    api_ws::vault::ApiVault,
    db_ws::{
        commands::connection::{
            load_connection_storage_internal, lock_connection_storage,
            save_connection_storage_to_file, ConnectionStorageData,
        },
        db::connection::{ConnectionManager, DisconnectMode},
        DbAppState,
    },
    es::EsSecretsVault,
    redis_ws::{
        commands::local_products::CONNECTION_TAGS_LOCK, redis::RedisOperations, RedisAppState,
    },
    shared::{local_paths::LocalPathGrants, private_files::write_private_file},
    startup::StartupReport,
    terminal::db::Database,
};

const FORMAT: &str = "connect-studio-backup";
const ENCRYPTED_FORMAT: &str = "connect-studio-backup-encrypted";
const VERSION: u32 = 1;
const SALT: usize = 16;
const NONCE: usize = 12;

type IdMap = HashMap<String, String>;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, specta::Type)]
#[serde(rename = "BackupMode")]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    Merge,
    Replace,
}

#[derive(Serialize, Deserialize, specta::Type)]
struct Envelope {
    format: String,
    version: u32,
    exported_at: i64,
    ciphertext: String,
}

#[derive(Serialize, Deserialize, specta::Type)]
struct Backup {
    format: String,
    version: u32,
    exported_at: i64,
    terminal: terminal::TerminalBackup,
    // Existing profiles may reference a host that was deleted before export.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    missing_terminal_hosts: Vec<String>,
    #[serde(deserialize_with = "read_database_backup")]
    database: ConnectionStorageData,
    redis: redis::RedisBackup,
    elasticsearch: es::EsBackup,
    api: api::ApiBackup,
}

fn read_database_backup<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<ConnectionStorageData, D::Error> {
    #[derive(Deserialize, specta::Type)]
    struct DatabaseBackup {
        connections: Vec<crate::db_ws::models::types::ConnectionConfig>,
        groups: Vec<crate::db_ws::models::types::ConnectionGroup>,
    }
    let backup = DatabaseBackup::deserialize(de)?;
    Ok(ConnectionStorageData {
        groups: backup.groups,
        connections: backup.connections,
    })
}

#[derive(Serialize, specta::Type)]
pub(crate) struct BackupCounts {
    terminal_groups: usize,
    terminal_connections: usize,
    database_groups: usize,
    database_connections: usize,
    redis_profiles: usize,
    redis_tags: usize,
    es_connections: usize,
    es_ssh_profiles: usize,
    es_requests: usize,
    api_projects: usize,
    api_modules: usize,
    api_endpoints: usize,
    api_favorites: usize,
}

#[derive(Default)]
pub(crate) struct BackupState {
    pending: Mutex<Option<(String, Backup)>>,
    operation: tokio::sync::Mutex<()>,
}

fn invalid(field: &str) -> String {
    format!("备份内容无效，请检查{field}。")
}

fn id_map<'a>(
    ids: impl Iterator<Item = &'a str>,
    mode: Mode,
    field: &str,
) -> Result<IdMap, String> {
    let mut map = IdMap::new();
    for id in ids {
        if id.trim().is_empty() || id.chars().any(char::is_control) || map.contains_key(id) {
            return Err(invalid(&format!("{field}的 ID 存在空值或重复")));
        }
        map.insert(
            id.to_owned(),
            match mode {
                Mode::Merge => Uuid::new_v4().to_string(),
                Mode::Replace => id.to_owned(),
            },
        );
    }
    Ok(map)
}

fn reference<'a>(ids: &'a IdMap, id: &str, field: &str) -> Result<&'a String, String> {
    ids.get(id)
        .ok_or_else(|| invalid(&format!("{field}关联的记录不存在")))
}

fn map_optional_ref(id: &mut Option<String>, ids: &IdMap, field: &str) -> Result<(), String> {
    if let Some(id) = id {
        *id = reference(ids, id, field)?.clone();
    }
    Ok(())
}

fn map_entries<T>(
    entries: BTreeMap<String, T>,
    ids: &IdMap,
    field: &str,
) -> Result<BTreeMap<String, T>, String> {
    entries
        .into_iter()
        .map(|(id, value)| Ok((reference(ids, &id, field)?.clone(), value)))
        .collect()
}

impl Backup {
    fn counts(&self) -> BackupCounts {
        let (api_projects, api_modules, api_endpoints, api_favorites) = self.api.counts();
        BackupCounts {
            terminal_groups: self.terminal.groups.len(),
            terminal_connections: self.terminal.connections.len(),
            database_groups: self.database.groups.len(),
            database_connections: self.database.connections.len(),
            redis_profiles: self.redis.profiles.len(),
            redis_tags: self.redis.connection_tags.values().map(Vec::len).sum(),
            es_connections: self.elasticsearch.connections.len(),
            es_ssh_profiles: self.elasticsearch.ssh_profiles.len(),
            es_requests: self.elasticsearch.requests.len(),
            api_projects,
            api_modules,
            api_endpoints,
            api_favorites,
        }
    }

    fn terminal_references(&self) -> BTreeSet<&str> {
        self.database
            .connections
            .iter()
            .filter_map(|c| c.ssh.as_ref()?.terminal_ssh_connection_id.as_deref())
            .chain(
                self.redis
                    .profiles
                    .iter()
                    .filter_map(|p| p.ssh.as_ref()?.terminal_ssh_connection_id.as_deref()),
            )
            .chain(self.elasticsearch.terminal_references())
            .collect()
    }

    fn identify_missing_terminal_hosts(&mut self) {
        let ids: BTreeSet<_> = self
            .terminal
            .connections
            .iter()
            .map(|connection| connection.id.as_str())
            .collect();
        self.missing_terminal_hosts = self
            .terminal_references()
            .difference(&ids)
            .map(|id| (*id).to_owned())
            .collect();
    }

    fn remap(&mut self, mode: Mode) -> Result<(), String> {
        let groups = id_map(
            self.terminal.groups.iter().map(|g| g.id.as_str()),
            mode,
            "终端分组",
        )?;
        let referenced_hosts = self.terminal_references();
        if self
            .missing_terminal_hosts
            .iter()
            .any(|id| !referenced_hosts.contains(id.as_str()))
        {
            return Err(invalid("已删除的终端 SSH 主机引用"));
        }
        let terminals = id_map(
            self.terminal
                .connections
                .iter()
                .map(|c| c.id.as_str())
                .chain(self.missing_terminal_hosts.iter().map(String::as_str)),
            mode,
            "终端连接",
        )?;
        for id in &mut self.missing_terminal_hosts {
            *id = terminals[id].clone();
        }
        for group in &mut self.terminal.groups {
            group.id = groups[&group.id].clone();
        }
        for connection in &mut self.terminal.connections {
            map_optional_ref(&mut connection.group_id, &groups, "终端连接分组")?;
            connection.id = terminals[&connection.id].clone();
        }

        let groups = id_map(
            self.database.groups.iter().map(|g| g.id.as_str()),
            mode,
            "数据库分组",
        )?;
        let connections = id_map(
            self.database
                .connections
                .iter()
                .map(|c| c.id.as_deref().unwrap_or_default()),
            mode,
            "数据库连接",
        )?;
        for group in &mut self.database.groups {
            group.id = groups[&group.id].clone();
        }
        for connection in &mut self.database.connections {
            map_optional_ref(&mut connection.id, &connections, "数据库连接")?;
            map_optional_ref(&mut connection.group_id, &groups, "数据库连接分组")?;
            if let Some(ssh) = &mut connection.ssh {
                map_optional_ref(
                    &mut ssh.terminal_ssh_connection_id,
                    &terminals,
                    "数据库终端 SSH 主机",
                )?;
            }
        }
        self.redis.remap(&terminals, mode)?;
        self.elasticsearch.remap(&terminals, mode)?;
        self.api.validate()
    }

    /// 合并还原时保留本机已有的数据库与 Redis 记录，备份内容追加在其后。
    fn append_existing(&mut self, database: &ConnectionStorageData, redis: &redis::RedisBackup) {
        let mut merged = database.clone();
        merged.connections.append(&mut self.database.connections);
        merged.groups.append(&mut self.database.groups);
        self.database = merged;
        self.redis.append(redis);
    }
}

fn check_format(format: &str, version: u32, expected: &str) -> Result<(), String> {
    if format != expected {
        return Err("备份文件格式不正确，请选择 Connect Studio 整体备份文件。".into());
    }
    if version != VERSION {
        return Err(format!("不支持整体备份文件版本 {version}。"));
    }
    Ok(())
}

fn key(password: &str, salt: &[u8]) -> Result<Aes256Gcm, String> {
    if password.trim().is_empty() {
        return Err("请输入备份密码。".into());
    }
    let mut key = [0u8; 32];
    argon2::Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|_| "派生备份加密密钥失败。".to_owned())?;
    Ok(Aes256Gcm::new((&key).into()))
}

fn aad(exported_at: i64) -> String {
    format!("{ENCRYPTED_FORMAT}:{VERSION}:{exported_at}")
}

fn encrypt(backup: &Backup, password: &str) -> Result<String, String> {
    let mut bytes = [0u8; SALT + NONCE];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| "生成备份加密随机数失败。")?;
    let cipher = key(password, &bytes[..SALT])?;
    let msg = serde_json::to_vec(backup).map_err(|_| invalid("备份编码"))?;
    let encrypted = cipher
        .encrypt(
            Nonce::from_slice(&bytes[SALT..]),
            AeadPayload {
                msg: &msg,
                aad: aad(backup.exported_at).as_bytes(),
            },
        )
        .map_err(|_| "加密备份失败。")?;
    serde_json::to_string_pretty(&Envelope {
        format: ENCRYPTED_FORMAT.into(),
        version: VERSION,
        exported_at: backup.exported_at,
        ciphertext: STANDARD.encode([bytes.as_slice(), &encrypted].concat()),
    })
    .map_err(|_| invalid("备份文件编码"))
}

fn decrypt(content: &str, password: &str) -> Result<Backup, String> {
    let envelope: Envelope =
        serde_json::from_str(content).map_err(|_| "备份文件格式不正确或文件已损坏。".to_owned())?;
    check_format(&envelope.format, envelope.version, ENCRYPTED_FORMAT)?;
    let auth_error = "备份密码错误，或文件已损坏、被篡改。";
    let ciphertext = STANDARD
        .decode(envelope.ciphertext)
        .map_err(|_| auth_error)?;
    if ciphertext.len() < SALT + NONCE + 16 {
        return Err(auth_error.into());
    }
    let (salt, tail) = ciphertext.split_at(SALT);
    let (nonce, encrypted) = tail.split_at(NONCE);
    let plain = key(password, salt)?
        .decrypt(
            Nonce::from_slice(nonce),
            AeadPayload {
                msg: encrypted,
                aad: aad(envelope.exported_at).as_bytes(),
            },
        )
        .map_err(|_| auth_error)?;
    let mut backup: Backup =
        serde_json::from_slice(&plain).map_err(|_| invalid("完整备份数据结构"))?;
    check_format(&backup.format, backup.version, FORMAT)?;
    if backup.exported_at != envelope.exported_at {
        return Err(invalid("导出时间"));
    }
    // The identity mapping validates every reference before the restore is allowed to start.
    backup.remap(Mode::Replace)?;
    Ok(backup)
}

fn sql_error(error: rusqlite::Error) -> String {
    format!("备份数据库操作失败：{error}")
}

fn with_databases<R: Runtime, T>(
    app: &AppHandle<R>,
    operation: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<T, String> {
    let state = app.state::<Database>();
    let mut conn = state.0.lock();
    let path = app
        .path()
        .app_config_dir()
        .map_err(|_| "无法定位接口项目数据库。")?
        .join("connect-studio.db");
    if !path.is_file() {
        return Err("接口项目数据库尚未初始化。".into());
    }
    conn.execute(
        "ATTACH DATABASE ?1 AS api_backup",
        [path.to_str().ok_or("接口数据库路径无效。")?],
    )
    .map_err(sql_error)?;
    let result = operation(&mut conn);
    let detached = conn
        .execute_batch("DETACH DATABASE api_backup")
        .map_err(sql_error);
    match result {
        Ok(value) => detached.map(|()| value),
        Err(error) => Err(error),
    }
}

fn snapshot<R: Runtime>(app: &AppHandle<R>) -> Result<Backup, String> {
    let _db_storage = lock_connection_storage();
    let _tags = CONNECTION_TAGS_LOCK.lock();
    let redis_state = app.state::<RedisAppState>();
    let mut redis = redis::RedisBackup::read(&redis_state, false)?;
    redis
        .connection_tags
        .retain(|id, _| redis.profiles.iter().any(|profile| &profile.id == id));
    let mut elasticsearch = es::EsStore::open(app)?.read()?;
    elasticsearch.capture_secrets(app.state::<EsSecretsVault>().backup_values()?);
    let database = load_connection_storage_internal(app)?;
    with_databases(app, |conn| {
        let transaction = conn.transaction().map_err(sql_error)?;
        let mut backup = Backup {
            format: FORMAT.into(),
            version: VERSION,
            exported_at: time::OffsetDateTime::now_utc().unix_timestamp(),
            terminal: terminal::read(&transaction)?,
            missing_terminal_hosts: Vec::new(),
            database,
            redis,
            elasticsearch,
            api: api::read(&transaction, &app.state::<ApiVault>())?,
        };
        transaction.commit().map_err(sql_error)?;
        backup.identify_missing_terminal_hosts();
        backup.remap(Mode::Replace)?;
        Ok(backup)
    })
}

fn restore<R: Runtime>(
    app: &AppHandle<R>,
    mut backup: Backup,
    mode: Mode,
) -> Result<Vec<String>, String> {
    let _db_storage = lock_connection_storage();
    let _tags = CONNECTION_TAGS_LOCK.lock();
    let redis_state = app.state::<RedisAppState>();
    let es_vault = app.state::<EsSecretsVault>();
    let es_store = es::EsStore::open(app)?;
    let old_es_secrets = es_vault.backup_values()?;
    let new_es_secrets = es::import_secrets(&old_es_secrets, &backup.elasticsearch.secrets, mode);
    let old_redis = redis::RedisBackup::read(&redis_state, mode == Mode::Replace)?;
    let old_redis_ids: Vec<_> = old_redis
        .profiles
        .iter()
        .map(|profile| profile.id.clone())
        .collect();
    let imported_redis_ids: Vec<_> = backup
        .redis
        .profiles
        .iter()
        .map(|profile| profile.id.clone())
        .collect();
    let old_database = load_connection_storage_internal(app)?;
    if mode == Mode::Merge {
        backup.append_existing(&old_database, &old_redis);
    }

    with_databases(app, |conn| {
        // Stage both SQLite databases in a single transaction. Apply the other
        // stores only after staging succeeds and restore their snapshots on error.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        terminal::write(&tx, &backup.terminal, mode)?;
        api::write(&tx, backup.api, mode, &app.state::<ApiVault>())?;
        let mut db_written = false;
        let mut redis_started = false;
        let mut es_vault_written = false;
        let mut es_store_started = false;
        let result = (|| {
            save_connection_storage_to_file(app, &backup.database)?;
            db_written = true;
            redis_started = true;
            backup.redis.write(
                &redis_state,
                if mode == Mode::Replace {
                    &old_redis_ids
                } else {
                    &[]
                },
                mode == Mode::Replace,
            )?;
            es_vault.restore_backup_values(&new_es_secrets)?;
            es_vault_written = true;
            es_store_started = true;
            es_store.write(&backup.elasticsearch, mode)?;
            tx.commit().map_err(sql_error)
        })();
        if let Err(error) = result {
            let mut rollback_errors = Vec::new();
            for rollback in [
                es_store_started.then(|| es_store.rollback()),
                es_vault_written.then(|| es_vault.restore_backup_values(&old_es_secrets)),
                redis_started.then(|| old_redis.write(&redis_state, &imported_redis_ids, false)),
                db_written.then(|| save_connection_storage_to_file(app, &old_database)),
            ]
            .into_iter()
            .flatten()
            {
                if let Err(error) = rollback {
                    rollback_errors.push(error);
                }
            }
            if !rollback_errors.is_empty() {
                return Err(format!(
                    "{error}。恢复原数据时出错：{}",
                    rollback_errors.join("；")
                ));
            }
            return Err(error);
        }
        Ok(())
    })?;
    Ok(old_redis_ids)
}

#[tauri::command]
pub(crate) async fn export_global_backup(
    app: AppHandle,
    path: String,
    password: String,
) -> Result<BackupCounts, String> {
    app.state::<StartupReport>().require_all_workspaces()?;
    // 只接受经 `local_pick_save_path` 选择的路径，且每次选择仅可写入一次。
    let path = app.state::<LocalPathGrants>().take_save_file(&path)?;
    let state = app.state::<BackupState>();
    let _operation = state.operation.lock().await;
    let redis = app.state::<RedisAppState>();
    let _profiles = redis.redis.profile_transaction().await;
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let backup = snapshot(&handle)?;
        let encrypted = encrypt(&backup, &password)?;
        write_private_file(&path, encrypted.as_bytes())
            .map_err(|error| format!("无法写入备份文件：{error}"))?;
        Ok(backup.counts())
    })
    .await
    .map_err(|_| "导出备份任务被中断。")?
}

#[tauri::command]
pub(crate) async fn prepare_global_backup(
    app: AppHandle,
    path: String,
    password: String,
) -> Result<String, String> {
    app.state::<StartupReport>().require_all_workspaces()?;
    let path = app.state::<LocalPathGrants>().require_read_file(&path)?;
    let backup = tauri::async_runtime::spawn_blocking(move || {
        let content =
            std::fs::read_to_string(path).map_err(|error| format!("无法读取备份文件：{error}"))?;
        decrypt(&content, &password)
    })
    .await
    .map_err(|_| "读取备份任务被中断。")??;
    let state = app.state::<BackupState>();
    let mut pending = state.pending.lock();
    let token = Uuid::new_v4().to_string();
    *pending = Some((token.clone(), backup));
    Ok(token)
}

#[tauri::command]
pub(crate) fn discard_global_backup(state: tauri::State<'_, BackupState>, token: String) {
    {
        let mut pending = state.pending.lock();
        if pending
            .as_ref()
            .is_some_and(|(current, _)| *current == token)
        {
            *pending = None;
        }
    }
}

#[tauri::command]
pub(crate) async fn apply_global_backup(
    app: AppHandle,
    token: String,
    mode: Mode,
) -> Result<BackupCounts, String> {
    app.state::<StartupReport>().require_all_workspaces()?;
    let state = app.state::<BackupState>();
    let _operation = state.operation.lock().await;
    let mut backup = {
        let mut pending = state.pending.lock();
        if !pending
            .as_ref()
            .is_some_and(|(current, _)| *current == token)
        {
            return Err("备份校验已失效，请重新选择文件并输入密码。".into());
        }
        pending.take().ok_or("备份校验已失效。")?.1
    };
    let counts = backup.counts();
    let redis = app.state::<RedisAppState>();
    let _cli = redis.cli.lifecycle_guard().await;
    let _profiles = redis.redis.profile_transaction().await;
    let handle = app.clone();
    let old_redis_ids = tauri::async_runtime::spawn_blocking(move || {
        if mode == Mode::Merge {
            backup.remap(mode)?;
        }
        restore(&handle, backup, mode)
    })
    .await
    .map_err(|_| "还原备份任务被中断。")??;
    if mode == Mode::Replace {
        for id in old_redis_ids {
            redis
                .redis
                .close_connection(&id)
                .await
                .map_err(redis::redis_error)?;
            redis.cli.close_connection(&id).await;
        }
        let db = app.state::<DbAppState>();
        let active_ids = db.connection_manager.lock().await.active_connection_ids();
        for id in active_ids {
            ConnectionManager::disconnect_managed(
                &db.connection_manager,
                &id,
                DisconnectMode::Force,
            )
            .await?;
        }
    }
    Ok(counts)
}

#[cfg(all(test, unix))]
mod restore_tests;
#[cfg(test)]
mod tests;
