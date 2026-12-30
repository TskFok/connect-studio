//! Elasticsearch 工作台的整体备份接口。
//!
//! 连接与 SSH 通道在 Rust 管理的连接存储中，凭据在金库中；保存的请求与 AI 设置由前端写入
//! store 插件的文件。该文件还保留一份连接的副本供旧版本读取，还原时一并更新。

use super::{
    connection_store::{Document, StoreGuard, MIRROR_MARK},
    EsConnectionStore, EsSecretsVault,
};
use crate::shared::{
    backup::{id_map, invalid, reference, IdMap, Mode},
    private_files::write_private_file,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_store::{resolve_store_path, Store, StoreExt};

const COLD: &str = "app-state-v2";
const HOT: &str = "app-state-hot-v2";
const LEGACY: &str = "app-state";
const AI_KEY: &str = "ai:api-key";
const AI_ORIGIN: &str = "ai:api-key-origin";

pub(crate) type Secrets = BTreeMap<String, String>;

#[derive(Default, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EsBackup {
    pub connections: Vec<Value>,
    pub ssh_profiles: Vec<Value>,
    pub requests: Vec<Value>,
    pub secrets: Secrets,
    pub ai_settings: Option<Value>,
}

fn id(record: &Value) -> &str {
    record["id"].as_str().unwrap_or_default()
}

fn check_strings(item: &Value, fields: &[&str], label: &str) -> Result<(), String> {
    if fields.iter().all(|field| item[*field].is_string()) {
        Ok(())
    } else {
        Err(invalid(label))
    }
}

fn optional_id(record: &Value, key: &str) -> Result<Option<String>, String> {
    match record.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) if !id.is_empty() => Ok(Some(id.clone())),
        _ => Err(invalid("Elasticsearch SSH 引用")),
    }
}

fn tunnel_reference(tunnel: &mut Value, terminal_ids: &IdMap) -> Result<(), String> {
    if tunnel.is_null() {
        return Ok(());
    }
    check_strings(
        tunnel,
        &["host", "username", "privateKeyPath"],
        "Elasticsearch SSH 通道",
    )?;
    if !matches!(
        tunnel["authMethod"].as_str(),
        Some("password" | "privateKey")
    ) || !tunnel["port"]
        .as_u64()
        .is_some_and(|port| (1..=65535).contains(&port))
    {
        return Err(invalid("Elasticsearch SSH 通道认证或端口"));
    }
    if let Some(old) = optional_id(tunnel, "terminalSshConnectionId")? {
        tunnel["terminalSshConnectionId"] = json!(reference(
            terminal_ids,
            &old,
            "Elasticsearch 终端 SSH 主机"
        )?);
    }
    Ok(())
}

fn remap_secret_key(key: &str, connections: &IdMap, ssh_profiles: &IdMap) -> Option<String> {
    if matches!(key, AI_KEY | AI_ORIGIN) {
        return Some(key.to_owned());
    }
    let (kind, rest) = key.split_once(':')?;
    if !matches!(kind, "sec" | "pwd") {
        return None;
    }
    let (id, account) = rest.split_once(':')?;
    let mapped = if kind == "sec" && account == "ssh-auth-secret" {
        // 老版本把内嵌 SSH 凭据存储在连接 ID 下。
        ssh_profiles.get(id).or_else(|| connections.get(id))
    } else {
        connections.get(id)
    }?;
    Some(format!("{kind}:{mapped}:{account}"))
}

impl EsBackup {
    /// 连接数、SSH 通道数、请求数。
    pub(crate) fn counts(&self) -> (usize, usize, usize) {
        (
            self.connections.len(),
            self.ssh_profiles.len(),
            self.requests.len(),
        )
    }

    pub(crate) fn remap(&mut self, terminal_ids: &IdMap, mode: Mode) -> Result<(), String> {
        let connections = id_map(self.connections.iter().map(id), mode, "Elasticsearch 连接")?;
        let mut profiles = id_map(
            self.ssh_profiles.iter().map(id),
            mode,
            "Elasticsearch SSH 通道",
        )?;
        let requests = id_map(self.requests.iter().map(id), mode, "Elasticsearch 保存请求")?;
        for connection in &self.connections {
            let connection_id = id(connection);
            if let Some(profile_id) = profiles.get_mut(connection_id) {
                // Older ES records derive an SSH profile from the connection ID.
                if connection["sshTunnel"].is_object() {
                    profile_id.clone_from(&connections[connection_id]);
                }
            }
        }
        for connection in &mut self.connections {
            check_strings(
                connection,
                &[
                    "name",
                    "baseUrl",
                    "username",
                    "environment",
                    "createdAt",
                    "updatedAt",
                    "lastUsedAt",
                ],
                "Elasticsearch 连接",
            )?;
            if !matches!(
                connection["auth"]["type"].as_str(),
                Some("basic" | "apiKey" | "bearer")
            ) || !matches!(
                connection["tls"]["mode"].as_str(),
                Some("default" | "insecure" | "caCertificate" | "certificateFingerprint")
            ) || !connection["readonly"].is_boolean()
                || !connection["insecureTls"].is_boolean()
            {
                return Err(invalid("Elasticsearch 连接认证或 TLS 配置"));
            }
            let tunnel_terminal = optional_id(&connection["sshTunnel"], "terminalSshConnectionId")?;
            if let Some(old) = optional_id(connection, "sshProfileId")? {
                let mapped = if terminal_ids.contains_key(&old)
                    || tunnel_terminal.as_deref() == Some(old.as_str())
                {
                    terminal_ids.get(&old)
                } else {
                    profiles.get(&old).or_else(|| {
                        (old == id(connection) && connection["sshTunnel"].is_object())
                            .then(|| &connections[&old])
                    })
                };
                connection["sshProfileId"] =
                    json!(mapped.ok_or_else(|| invalid("Elasticsearch SSH 通道引用"))?);
            }
            if let Some(tunnel) = connection.get_mut("sshTunnel") {
                tunnel_reference(tunnel, terminal_ids)?;
            }
            connection["id"] = json!(connections[id(connection)]);
        }
        for profile in &mut self.ssh_profiles {
            check_strings(
                profile,
                &[
                    "name",
                    "createdAt",
                    "updatedAt",
                    "lastVerifiedAt",
                    "hostKeyPolicy",
                ],
                "Elasticsearch SSH 通道",
            )?;
            if !profile["tunnel"].is_object() {
                return Err(invalid("Elasticsearch SSH 通道"));
            }
            tunnel_reference(&mut profile["tunnel"], terminal_ids)?;
            profile["id"] = json!(profiles[id(profile)]);
        }
        for request in &mut self.requests {
            check_strings(
                request,
                &[
                    "connectionId",
                    "name",
                    "method",
                    "path",
                    "body",
                    "updatedAt",
                ],
                "Elasticsearch 保存请求",
            )?;
            if !request["sortOrder"].is_number()
                || !request["tags"]
                    .as_array()
                    .is_some_and(|tags| tags.iter().all(Value::is_string))
                || (!request["lastResponse"].is_null() && !request["lastResponse"].is_object())
            {
                return Err(invalid("Elasticsearch 保存请求"));
            }
            request["connectionId"] = json!(reference(
                &connections,
                request["connectionId"].as_str().unwrap_or_default(),
                "Elasticsearch 请求关联连接"
            )?);
            request["id"] = json!(requests[id(request)]);
        }
        self.secrets = std::mem::take(&mut self.secrets)
            .into_iter()
            .map(|(key, value)| {
                remap_secret_key(&key, &connections, &profiles)
                    .map(|key| (key, value))
                    .ok_or_else(|| invalid("Elasticsearch 凭据引用"))
            })
            .collect::<Result<_, _>>()?;
        if self
            .ai_settings
            .as_ref()
            .is_some_and(|settings| !settings.is_object())
        {
            return Err(invalid("Elasticsearch AI 设置"));
        }
        Ok(())
    }

    pub(crate) fn terminal_references(&self) -> impl Iterator<Item = &str> {
        let legacy: HashSet<_> = self.ssh_profiles.iter().map(id).collect();
        self.connections
            .iter()
            .filter_map(move |entry| {
                let profile = entry["sshProfileId"].as_str()?;
                let inline_legacy = profile == id(entry) && entry["sshTunnel"].is_object();
                (!inline_legacy && !legacy.contains(profile)).then_some(profile)
            })
            .chain(
                self.connections
                    .iter()
                    .filter_map(|entry| entry["sshTunnel"]["terminalSshConnectionId"].as_str()),
            )
            .chain(
                self.ssh_profiles
                    .iter()
                    .filter_map(|entry| entry["tunnel"]["terminalSshConnectionId"].as_str()),
            )
    }

    fn capture_secrets(&mut self, secrets: Secrets) {
        let connections = self
            .connections
            .iter()
            .map(|entry| (id(entry).into(), id(entry).into()))
            .collect();
        let profiles = self
            .ssh_profiles
            .iter()
            .map(|entry| (id(entry).into(), id(entry).into()))
            .collect();
        self.secrets = secrets
            .into_iter()
            .filter(|(key, _)| remap_secret_key(key, &connections, &profiles).is_some())
            .collect();
    }
}

struct EsStore<'a, R: Runtime> {
    /// 持有到备份或还原结束，期间不能修改连接。
    connections: StoreGuard<'a>,
    previous_connections: Document,
    cold: Arc<Store<R>>,
    hot: Arc<Store<R>>,
    cold_path: PathBuf,
    hot_path: PathBuf,
    previous_cold: Option<Value>,
    previous_hot: Option<Value>,
    previous_legacy: Option<Value>,
}

fn save<R: Runtime>(store: &Store<R>, path: &Path) -> Result<(), String> {
    let entries: BTreeMap<_, _> = store.entries().into_iter().collect();
    let json = serde_json::to_vec_pretty(&entries).map_err(local_error)?;
    write_private_file(path, &json).map_err(local_error)
}

fn local_error(error: impl std::fmt::Display) -> String {
    format!("Elasticsearch 本地存储操作失败：{error}")
}

impl<'a, R: Runtime> EsStore<'a, R> {
    fn open(app: &'a AppHandle<R>) -> Result<Self, String> {
        // 尚未迁移时先完成迁移，此后连接只以该存储为准。
        let connections = app.state::<EsConnectionStore>().inner().lock()?;
        let cold_path = resolve_store_path(app, "cs-es-store.json").map_err(local_error)?;
        let hot_path = resolve_store_path(app, "cs-es-hot.json").map_err(local_error)?;
        let cold = app
            .store_builder(&cold_path)
            .disable_auto_save()
            .build()
            .map_err(local_error)?;
        let hot = app
            .store_builder(&hot_path)
            .disable_auto_save()
            .build()
            .map_err(local_error)?;
        let previous_cold = cold.get(COLD);
        let previous_hot = hot.get(HOT);
        let previous_legacy = cold.get(LEGACY);
        if previous_cold.is_some() && !previous_hot.as_ref().is_some_and(Value::is_object) {
            return Err(invalid("Elasticsearch 本地热数据"));
        }
        Ok(Self {
            previous_connections: (*connections).clone(),
            connections,
            cold,
            hot,
            cold_path,
            hot_path,
            previous_cold,
            previous_hot,
            previous_legacy,
        })
    }

    fn read(&self) -> Result<EsBackup, String> {
        let mut backup = EsBackup {
            connections: self.connections.connections.clone(),
            ssh_profiles: self.connections.ssh_profiles.clone(),
            ..EsBackup::default()
        };
        let Some(cold) = self
            .previous_cold
            .as_ref()
            .or(self.previous_legacy.as_ref())
        else {
            return Ok(backup);
        };
        if !cold.is_object() || (self.previous_cold.is_some() && cold["version"] != 2) {
            return Err(invalid("Elasticsearch 本地冷数据"));
        }
        backup.requests = cold["requests"]
            .as_array()
            .cloned()
            .ok_or_else(|| invalid("Elasticsearch 本地配置"))?;
        // 连接先于前端数据删除；前端尚未保存时，已删除连接的请求不再导出。
        let ids: HashSet<_> = backup.connections.iter().map(id).collect();
        backup.requests.retain(|request| {
            request["connectionId"]
                .as_str()
                .is_none_or(|id| ids.contains(id))
        });
        backup.ai_settings = cold.get("aiSettings").cloned();
        Ok(backup)
    }

    fn write(&mut self, backup: &EsBackup, mode: Mode) -> Result<(), String> {
        let mut current = self.read()?;
        let mut cold = self
            .previous_cold
            .clone()
            .or_else(|| self.previous_legacy.clone())
            .unwrap_or_else(|| json!({}));
        let mut hot = self.previous_hot.clone().unwrap_or_else(|| {
            json!({
                "currentConnectionId": cold["currentConnectionId"],
                "drafts": cold.get("drafts").cloned().unwrap_or_else(|| json!({})),
            })
        });
        if mode == Mode::Merge {
            current
                .connections
                .extend(backup.connections.iter().cloned());
            current
                .ssh_profiles
                .extend(backup.ssh_profiles.iter().cloned());
            current.requests.extend(backup.requests.iter().cloned());
        } else {
            current = backup.clone();
            for key in ["statusHistory", "searchMetadata"] {
                cold[key] = json!({});
            }
            // 替换时相同的 ID 也可能代表不同的服务器，旧草稿不能重新绑定。
            hot = json!({ "currentConnectionId": null, "drafts": {} });
        }
        let ids: HashSet<_> = current.connections.iter().map(id).collect();
        if !hot["currentConnectionId"]
            .as_str()
            .is_some_and(|id| ids.contains(id))
        {
            hot["currentConnectionId"] = json!(current.connections.first().map(id));
        }
        cold.as_object_mut()
            .ok_or_else(|| invalid("Elasticsearch 本地配置"))?
            .retain(|key, _| key != "drafts" && key != "currentConnectionId");
        cold["connections"] = json!(current.connections);
        cold["sshProfiles"] = json!(current.ssh_profiles);
        cold["requests"] = json!(current.requests);
        cold["version"] = json!(2);
        cold[MIRROR_MARK] = json!(1);
        if let Some(settings) = current.ai_settings {
            cold["aiSettings"] = settings;
        } else if mode == Mode::Replace {
            if let Some(cold) = cold.as_object_mut() {
                cold.remove("aiSettings");
            }
        }
        self.connections
            .replace(Document::new(current.connections, current.ssh_profiles))?;
        self.hot.set(HOT, hot);
        save(&self.hot, &self.hot_path)?;
        self.cold.set(COLD, cold);
        if mode == Mode::Replace {
            self.cold.delete(LEGACY);
        }
        save(&self.cold, &self.cold_path)
    }

    fn rollback(&mut self) -> Result<(), String> {
        fn restore<R: Runtime>(store: &Store<R>, key: &str, value: &Option<Value>) {
            match value {
                Some(value) => store.set(key, value.clone()),
                None => {
                    store.delete(key);
                }
            }
        }
        restore(&self.cold, COLD, &self.previous_cold);
        restore(&self.cold, LEGACY, &self.previous_legacy);
        restore(&self.hot, HOT, &self.previous_hot);
        let cold = save(&self.cold, &self.cold_path);
        let hot = save(&self.hot, &self.hot_path);
        let connections = self.connections.replace(self.previous_connections.clone());
        cold.and(hot).and(connections)
    }
}

pub(crate) fn import_secrets(current: &Secrets, incoming: &Secrets, mode: Mode) -> Secrets {
    if mode == Mode::Replace {
        return incoming.clone();
    }
    let mut merged = current.clone();
    merged.extend(
        incoming
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), AI_KEY | AI_ORIGIN))
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    merged
}

pub(crate) struct Storage<'a, R: Runtime> {
    store: EsStore<'a, R>,
    vault: &'a EsSecretsVault,
}

impl<'a, R: Runtime> Storage<'a, R> {
    pub(crate) fn open(app: &'a AppHandle<R>) -> Result<Self, String> {
        Ok(Self {
            store: EsStore::open(app)?,
            vault: app.state::<EsSecretsVault>().inner(),
        })
    }

    pub(crate) fn read(&self) -> Result<EsBackup, String> {
        let mut backup = self.store.read()?;
        backup.capture_secrets(self.vault.backup_values()?);
        Ok(backup)
    }

    /// 读取现有凭据，供合并和回滚使用；其余数据已在 `open` 时读取。
    pub(crate) fn begin_restore(self) -> Result<Restore<'a, R>, String> {
        Ok(Restore {
            previous_secrets: self.vault.backup_values()?,
            storage: self,
            secrets_written: false,
        })
    }
}

pub(crate) struct Restore<'a, R: Runtime> {
    storage: Storage<'a, R>,
    previous_secrets: Secrets,
    secrets_written: bool,
}

impl<R: Runtime> Restore<'_, R> {
    pub(crate) fn write(&mut self, backup: &EsBackup, mode: Mode) -> Result<(), String> {
        let secrets = import_secrets(&self.previous_secrets, &backup.secrets, mode);
        // 金库整体替换，失败时仍是原内容；此后的失败需要同时恢复金库、连接存储和两个 store 文件。
        self.storage.vault.restore_backup_values(&secrets)?;
        self.secrets_written = true;
        self.storage.store.write(backup, mode)
    }

    /// 恢复写入前的数据；尚未写入时不做任何事。其中一处失败时仍会恢复另一处。
    pub(crate) fn rollback(&mut self) -> Result<(), String> {
        if !self.secrets_written {
            return Ok(());
        }
        let errors: Vec<_> = [
            self.storage.store.rollback(),
            self.storage
                .vault
                .restore_backup_values(&self.previous_secrets),
        ]
        .into_iter()
        .filter_map(Result::err)
        .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("；"))
        }
    }
}
