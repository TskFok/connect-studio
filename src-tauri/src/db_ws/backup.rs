//! 数据库工作台的整体备份接口。

use super::{
    commands::connection::{
        load_connection_storage_internal, lock_connection_storage, save_connection_storage_to_file,
        ConnectionStorageData,
    },
    db::connection::{ConnectionManager, DisconnectMode},
    models::types::{ConnectionConfig, ConnectionGroup},
    DbAppState,
};
use crate::shared::backup::{id_map, map_optional_ref, IdMap, Mode};
use parking_lot::MutexGuard;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime};

#[derive(Clone, Serialize, Deserialize, specta::Type)]
pub(crate) struct DatabaseBackup {
    pub connections: Vec<ConnectionConfig>,
    pub groups: Vec<ConnectionGroup>,
}

impl DatabaseBackup {
    /// 分组数、连接数。
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.groups.len(), self.connections.len())
    }

    /// 引用的终端 SSH 主机。
    pub(crate) fn terminal_references(&self) -> impl Iterator<Item = &str> {
        self.connections
            .iter()
            .filter_map(|c| c.ssh.as_ref()?.terminal_ssh_connection_id.as_deref())
    }

    /// 校验并替换全部 ID 与引用。
    pub(crate) fn remap(&mut self, terminal_ids: &IdMap, mode: Mode) -> Result<(), String> {
        let groups = id_map(
            self.groups.iter().map(|g| g.id.as_str()),
            mode,
            "数据库分组",
        )?;
        let connections = id_map(
            self.connections
                .iter()
                .map(|c| c.id.as_deref().unwrap_or_default()),
            mode,
            "数据库连接",
        )?;
        for group in &mut self.groups {
            group.id = groups[&group.id].clone();
        }
        for connection in &mut self.connections {
            map_optional_ref(&mut connection.id, &connections, "数据库连接")?;
            map_optional_ref(&mut connection.group_id, &groups, "数据库连接分组")?;
            if let Some(ssh) = &mut connection.ssh {
                map_optional_ref(
                    &mut ssh.terminal_ssh_connection_id,
                    terminal_ids,
                    "数据库终端 SSH 主机",
                )?;
            }
        }
        Ok(())
    }

    /// 保留本机已有的记录，备份内容追加在其后。
    pub(crate) fn append(&mut self, existing: &Self) {
        let mut merged = existing.clone();
        merged.connections.append(&mut self.connections);
        merged.groups.append(&mut self.groups);
        *self = merged;
    }
}

/// 持有连接文件的锁，直到释放。
pub(crate) struct Storage<'a, R: Runtime> {
    app: &'a AppHandle<R>,
    _lock: MutexGuard<'static, ()>,
}

impl<'a, R: Runtime> Storage<'a, R> {
    pub(crate) fn lock(app: &'a AppHandle<R>) -> Self {
        Self {
            app,
            _lock: lock_connection_storage(),
        }
    }

    pub(crate) fn read(&self) -> Result<DatabaseBackup, String> {
        let ConnectionStorageData {
            connections,
            groups,
        } = load_connection_storage_internal(self.app)?;
        Ok(DatabaseBackup {
            connections,
            groups,
        })
    }

    fn save(&self, backup: DatabaseBackup) -> Result<(), String> {
        let DatabaseBackup {
            connections,
            groups,
        } = backup;
        save_connection_storage_to_file(
            self.app,
            &ConnectionStorageData {
                connections,
                groups,
            },
        )
    }

    /// 读取现有数据，供合并和回滚使用。
    pub(crate) fn begin_restore(self) -> Result<Restore<'a, R>, String> {
        Ok(Restore {
            previous: self.read()?,
            storage: self,
            written: false,
        })
    }
}

pub(crate) struct Restore<'a, R: Runtime> {
    storage: Storage<'a, R>,
    previous: DatabaseBackup,
    written: bool,
}

impl<R: Runtime> Restore<'_, R> {
    pub(crate) fn write(&mut self, mut backup: DatabaseBackup, mode: Mode) -> Result<(), String> {
        if mode == Mode::Merge {
            backup.append(&self.previous);
        }
        // 文件整体替换，失败时仍是原内容，不需要回滚。
        self.storage.save(backup)?;
        self.written = true;
        Ok(())
    }

    /// 恢复写入前的数据；尚未写入时不做任何事。
    pub(crate) fn rollback(&self) -> Result<(), String> {
        if !self.written {
            return Ok(());
        }
        self.storage.save(self.previous.clone())
    }
}

/// 断开全部连接。覆盖还原后，相同的 ID 可能代表不同的服务器。
pub(crate) async fn disconnect_all(app: &AppHandle) -> Result<(), String> {
    let db = app.state::<DbAppState>();
    let active_ids = db.connection_manager.lock().await.active_connection_ids();
    for id in active_ids {
        ConnectionManager::disconnect_managed(&db.connection_manager, &id, DisconnectMode::Force)
            .await?;
    }
    Ok(())
}
