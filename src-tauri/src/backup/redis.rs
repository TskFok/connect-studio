use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::redis_ws::{
    commands::local_products::tags_store,
    domain::{
        local_products::{normalize_connection_tags, ConnectionTags, ConnectionTagsDocument},
        ConnectionProfile,
    },
    persistence::ConnectionSecrets,
    RedisAppState,
};

use super::{id_map, invalid, map_entries, map_optional_ref, IdMap, Mode};

#[derive(Clone, Serialize, Deserialize, specta::Type)]
pub(super) struct RedisBackup {
    pub profiles: Vec<ConnectionProfile>,
    pub connection_tags: ConnectionTags,
    pub secrets: BTreeMap<String, ConnectionSecrets>,
}

pub(super) fn redis_error(error: impl std::fmt::Display) -> String {
    format!("Redis 配置或凭据操作失败：{error}")
}

impl RedisBackup {
    pub(super) fn read(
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

    pub(super) fn remap(&mut self, terminal_ids: &IdMap, mode: Mode) -> Result<(), String> {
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

    pub(super) fn write(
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

    pub(super) fn append(&mut self, existing: &Self) {
        let mut profiles = existing.profiles.clone();
        profiles.append(&mut self.profiles);
        self.profiles = profiles;
        self.connection_tags
            .extend(existing.connection_tags.clone());
    }
}
