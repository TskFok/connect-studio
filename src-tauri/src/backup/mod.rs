//! 整体备份：文件格式与加密、跨工作台的 ID 映射、执行顺序和失败恢复。
//!
//! 各工作台的数据只通过其 `backup` 模块读写，`module_dependencies` 测试会检查这一点。
//!
//! 加锁顺序固定为：整体备份操作 → Redis CLI（仅还原）→ Redis 连接配置 → 数据库连接文件
//! → Redis 连接标签 → ES 连接 → 终端库。

use aes_gcm::{
    aead::{Aead, KeyInit, Payload as AeadPayload},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use parking_lot::Mutex;
use rand_core::{OsRng, RngCore};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use tauri::{AppHandle, Manager, Runtime};
use uuid::Uuid;

use crate::{
    api_ws::backup as api,
    db_ws::backup as database,
    es::backup as es,
    redis_ws::backup as redis,
    shared::{
        backup::{id_map, invalid, sql_error, Mode},
        local_paths::LocalPathGrants,
        private_files::write_private_file,
    },
    startup::StartupReport,
    terminal::backup as terminal,
};

const FORMAT: &str = "connect-studio-backup";
const ENCRYPTED_FORMAT: &str = "connect-studio-backup-encrypted";
const VERSION: u32 = 1;
const SALT: usize = 16;
const NONCE: usize = 12;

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
    database: database::DatabaseBackup,
    redis: redis::RedisBackup,
    elasticsearch: es::EsBackup,
    api: api::ApiBackup,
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

impl Backup {
    fn counts(&self) -> BackupCounts {
        let (terminal_groups, terminal_connections) = self.terminal.counts();
        let (database_groups, database_connections) = self.database.counts();
        let (redis_profiles, redis_tags) = self.redis.counts();
        let (es_connections, es_ssh_profiles, es_requests) = self.elasticsearch.counts();
        let (api_projects, api_modules, api_endpoints, api_favorites) = self.api.counts();
        BackupCounts {
            terminal_groups,
            terminal_connections,
            database_groups,
            database_connections,
            redis_profiles,
            redis_tags,
            es_connections,
            es_ssh_profiles,
            es_requests,
            api_projects,
            api_modules,
            api_endpoints,
            api_favorites,
        }
    }

    fn terminal_references(&self) -> BTreeSet<&str> {
        self.database
            .terminal_references()
            .chain(self.redis.terminal_references())
            .chain(self.elasticsearch.terminal_references())
            .collect()
    }

    fn identify_missing_terminal_hosts(&mut self) {
        let ids: BTreeSet<_> = self.terminal.host_ids().collect();
        self.missing_terminal_hosts = self
            .terminal_references()
            .difference(&ids)
            .map(|id| (*id).to_owned())
            .collect();
    }

    fn remap(&mut self, mode: Mode) -> Result<(), String> {
        let groups = self.terminal.group_ids(mode)?;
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
                .host_ids()
                .chain(self.missing_terminal_hosts.iter().map(String::as_str)),
            mode,
            "终端连接",
        )?;
        for id in &mut self.missing_terminal_hosts {
            *id = terminals[id].clone();
        }
        self.terminal.remap(&groups, &terminals)?;
        self.database.remap(&terminals, mode)?;
        self.redis.remap(&terminals, mode)?;
        self.elasticsearch.remap(&terminals, mode)?;
        self.api.validate()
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

/// 终端库与附加的接口数据库共用一个连接，因此可以在同一个事务中读写。
fn with_databases<R: Runtime, T>(
    app: &AppHandle<R>,
    operation: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<T, String> {
    terminal::with_connection(app, |conn| api::with_attached(app, conn, operation))
}

fn snapshot<R: Runtime>(app: &AppHandle<R>) -> Result<Backup, String> {
    // 各存储的锁持有到函数结束，各部分内容来自同一时刻。
    let database = database::Storage::lock(app);
    let redis = redis::Storage::lock(app);
    let redis_backup = redis.read()?;
    let elasticsearch_storage = es::Storage::open(app)?;
    let elasticsearch = elasticsearch_storage.read()?;
    let database_backup = database.read()?;
    with_databases(app, |conn| {
        let transaction = conn.transaction().map_err(sql_error)?;
        let mut backup = Backup {
            format: FORMAT.into(),
            version: VERSION,
            exported_at: time::OffsetDateTime::now_utc().unix_timestamp(),
            terminal: terminal::read(&transaction)?,
            missing_terminal_hosts: Vec::new(),
            database: database_backup,
            redis: redis_backup,
            elasticsearch,
            api: api::export(app, &transaction)?,
        };
        transaction.commit().map_err(sql_error)?;
        backup.identify_missing_terminal_hosts();
        backup.remap(Mode::Replace)?;
        Ok(backup)
    })
}

fn restore<R: Runtime>(
    app: &AppHandle<R>,
    backup: Backup,
    mode: Mode,
) -> Result<Vec<String>, String> {
    let database = database::Storage::lock(app);
    let redis = redis::Storage::lock(app);
    let mut elasticsearch = es::Storage::open(app)?.begin_restore()?;
    let mut redis = redis.begin_restore(mode)?;
    let mut database = database.begin_restore()?;
    let old_redis_ids = redis.previous_ids();

    with_databases(app, |conn| {
        // Stage both SQLite databases in a single transaction. Apply the other
        // stores only after staging succeeds and restore their snapshots on error.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error)?;
        terminal::write(&tx, &backup.terminal, mode)?;
        api::import(app, &tx, backup.api, mode)?;
        let result = (|| {
            database.write(backup.database, mode)?;
            redis.write(backup.redis)?;
            elasticsearch.write(&backup.elasticsearch, mode)?;
            tx.commit().map_err(sql_error)
        })();
        if let Err(error) = result {
            let mut rollback_errors = Vec::new();
            for rollback in [
                elasticsearch.rollback(),
                redis.rollback(),
                database.rollback(),
            ] {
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
    let _profiles = redis::lock_profiles(&app).await;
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
    let _connections = redis::lock_connections(&app).await;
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
        redis::close_connections(&app, &old_redis_ids).await?;
        database::disconnect_all(&app).await?;
    }
    Ok(counts)
}

#[cfg(all(test, unix))]
mod restore_tests;
#[cfg(test)]
mod tests;
