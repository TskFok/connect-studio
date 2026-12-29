//! Redis 工作台的整体备份接口。

use super::{
    commands::local_products::{tags_store, CONNECTION_TAGS_LOCK},
    domain::{
        local_products::{normalize_connection_tags, ConnectionTags, ConnectionTagsDocument},
        ConnectionProfile,
    },
    persistence::ConnectionSecrets,
    redis::RedisOperations,
    RedisAppState,
};
use crate::shared::backup::{id_map, invalid, map_entries, map_optional_ref, IdMap, Mode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tauri::{AppHandle, Manager, Runtime};

#[derive(Clone, Serialize, Deserialize, specta::Type)]
pub(crate) struct RedisBackup {
    pub profiles: Vec<ConnectionProfile>,
    pub connection_tags: ConnectionTags,
    pub secrets: BTreeMap<String, ConnectionSecrets>,
}

fn redis_error(error: impl std::fmt::Display) -> String {
    format!("Redis 配置或凭据操作失败：{error}")
}

impl RedisBackup {
    /// 连接数、标签数。
    pub(crate) fn counts(&self) -> (usize, usize) {
        (
            self.profiles.len(),
            self.connection_tags.values().map(Vec::len).sum(),
        )
    }

    /// 引用的终端 SSH 主机。
    pub(crate) fn terminal_references(&self) -> impl Iterator<Item = &str> {
        self.profiles
            .iter()
            .filter_map(|p| p.ssh.as_ref()?.terminal_ssh_connection_id.as_deref())
    }

    fn ids(&self) -> Vec<String> {
        self.profiles
            .iter()
            .map(|profile| profile.id.clone())
            .collect()
    }

    pub(crate) fn read(
        state: &RedisAppState,
        include_unassigned_secrets: bool,
    ) -> Result<Self, String> {
        let profiles = state.profiles.load().map_err(redis_error)?;
        let ids: Vec<_> = profiles.iter().map(|profile| profile.id.clone()).collect();
        let mut secrets = state
            .secrets
            .backup_snapshot(&ids, include_unassigned_secrets)
            .map_err(redis_error)?;
        // Older profiles could still have private key paths stored alongside
        // the public metadata. Restore those paths through the credential vault.
        for profile in &profiles {
            if let Some(ssh) = &profile.ssh {
                if ssh.legacy_identity_file.is_some() || ssh.legacy_known_hosts_file.is_some() {
                    let secret = secrets.entry(profile.id.clone()).or_default();
                    if secret.ssh_identity_file.is_none() {
                        secret
                            .ssh_identity_file
                            .clone_from(&ssh.legacy_identity_file);
                    }
                    if secret.ssh_known_hosts_file.is_none() {
                        secret
                            .ssh_known_hosts_file
                            .clone_from(&ssh.legacy_known_hosts_file);
                    }
                }
            }
        }
        let connection_tags = tags_store(state)
            .load::<ConnectionTagsDocument>()
            .map_err(redis_error)?
            .connections;
        Ok(Self {
            profiles,
            secrets,
            connection_tags,
        })
    }

    pub(crate) fn remap(&mut self, terminal_ids: &IdMap, mode: Mode) -> Result<(), String> {
        let ids = id_map(
            self.profiles.iter().map(|p| p.id.as_str()),
            mode,
            "Redis 连接",
        )?;
        for profile in &mut self.profiles {
            profile.validate().map_err(|_| invalid("Redis 连接配置"))?;
            if let Some(ssh) = &mut profile.ssh {
                map_optional_ref(
                    &mut ssh.terminal_ssh_connection_id,
                    terminal_ids,
                    "Redis 终端 SSH 主机",
                )?;
            }
            profile.id = ids[&profile.id].clone();
        }
        self.secrets = map_entries(std::mem::take(&mut self.secrets), &ids, "Redis 连接凭据")?;
        for tags in self.connection_tags.values_mut() {
            *tags = normalize_connection_tags(std::mem::take(tags))
                .map_err(|_| invalid("Redis 连接标签"))?;
        }
        self.connection_tags = map_entries(
            std::mem::take(&mut self.connection_tags),
            &ids,
            "Redis 连接标签",
        )?;
        Ok(())
    }

    pub(crate) fn write(
        &self,
        state: &RedisAppState,
        old_ids: &[String],
        replace: bool,
    ) -> Result<(), String> {
        state
            .secrets
            .apply_backup(old_ids, &self.secrets, replace)
            .map_err(redis_error)?;
        state.profiles.save(&self.profiles).map_err(redis_error)?;
        tags_store(state)
            .save(&ConnectionTagsDocument {
                connections: self.connection_tags.clone(),
                ..Default::default()
            })
            .map_err(redis_error)
    }

    /// 保留本机已有的记录，备份内容追加在其后。
    pub(crate) fn append(&mut self, existing: &Self) {
        let mut profiles = existing.profiles.clone();
        profiles.append(&mut self.profiles);
        self.profiles = profiles;
        self.connection_tags
            .extend(existing.connection_tags.clone());
    }
}

/// 持有连接标签的锁，直到释放。调用前须先取得 `lock_profiles` 或 `lock_connections`。
pub(crate) struct Storage<'a> {
    state: &'a RedisAppState,
    _tags: parking_lot::MutexGuard<'static, ()>,
}

impl<'a> Storage<'a> {
    pub(crate) fn lock<R: Runtime>(app: &'a AppHandle<R>) -> Self {
        Self {
            _tags: CONNECTION_TAGS_LOCK.lock(),
            state: app.state::<RedisAppState>().inner(),
        }
    }

    /// 导出用的内容，不含已删除连接遗留的标签。
    pub(crate) fn read(&self) -> Result<RedisBackup, String> {
        let mut backup = RedisBackup::read(self.state, false)?;
        backup
            .connection_tags
            .retain(|id, _| backup.profiles.iter().any(|profile| &profile.id == id));
        Ok(backup)
    }

    /// 读取现有数据，供合并和回滚使用。覆盖时包括没有对应连接的凭据。
    pub(crate) fn begin_restore(self, mode: Mode) -> Result<Restore<'a>, String> {
        Ok(Restore {
            previous: RedisBackup::read(self.state, mode == Mode::Replace)?,
            storage: self,
            mode,
            imported_ids: None,
        })
    }
}

pub(crate) struct Restore<'a> {
    storage: Storage<'a>,
    mode: Mode,
    previous: RedisBackup,
    /// 开始写入后才有值。
    imported_ids: Option<Vec<String>>,
}

impl Restore<'_> {
    pub(crate) fn previous_ids(&self) -> Vec<String> {
        self.previous.ids()
    }

    pub(crate) fn write(&mut self, mut backup: RedisBackup) -> Result<(), String> {
        // 凭据、连接和标签分别保存，中途失败也需要回滚。
        self.imported_ids = Some(backup.ids());
        match self.mode {
            Mode::Merge => {
                backup.append(&self.previous);
                backup.write(self.storage.state, &[], false)
            }
            Mode::Replace => backup.write(self.storage.state, &self.previous.ids(), true),
        }
    }

    /// 恢复写入前的数据；尚未写入时不做任何事。
    pub(crate) fn rollback(&self) -> Result<(), String> {
        match &self.imported_ids {
            Some(ids) => self.previous.write(self.storage.state, ids, false),
            None => Ok(()),
        }
    }
}

/// 导出期间禁止修改连接配置。
pub(crate) async fn lock_profiles(app: &AppHandle) -> tokio::sync::MutexGuard<'_, ()> {
    let state = app.state::<RedisAppState>().inner();
    state.redis.profile_transaction().await
}

/// 还原期间禁止打开 CLI 会话和修改连接配置。字段按声明顺序释放，与加锁顺序相反。
pub(crate) struct ConnectionLock<'a> {
    _profiles: tokio::sync::MutexGuard<'a, ()>,
    _cli: tokio::sync::MutexGuard<'a, ()>,
}

pub(crate) async fn lock_connections(app: &AppHandle) -> ConnectionLock<'_> {
    let state = app.state::<RedisAppState>().inner();
    let cli = state.cli.lifecycle_guard().await;
    ConnectionLock {
        _profiles: state.redis.profile_transaction().await,
        _cli: cli,
    }
}

/// 关闭指定连接。覆盖还原后，相同的 ID 可能代表不同的服务器。
pub(crate) async fn close_connections(app: &AppHandle, ids: &[String]) -> Result<(), String> {
    let state = app.state::<RedisAppState>();
    for id in ids {
        state
            .redis
            .close_connection(id)
            .await
            .map_err(redis_error)?;
        state.cli.close_connection(id).await;
    }
    Ok(())
}
