//! 终端工作台的整体备份接口。

use super::{
    db::{connection, group, Database},
    models::{ConnectionGroup, ConnectionInfo},
};
use crate::shared::backup::{id_map, invalid, map_optional_ref, IdMap, Mode};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime};

#[derive(Serialize, Deserialize, specta::Type)]
pub(crate) struct TerminalBackup {
    pub groups: Vec<ConnectionGroup>,
    pub connections: Vec<ConnectionInfo>,
}

impl TerminalBackup {
    /// 分组数、连接数。
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.groups.len(), self.connections.len())
    }

    /// 可供其他工作台引用的 SSH 主机。
    pub(crate) fn host_ids(&self) -> impl Iterator<Item = &str> {
        self.connections
            .iter()
            .map(|connection| connection.id.as_str())
    }

    pub(crate) fn group_ids(&self, mode: Mode) -> Result<IdMap, String> {
        id_map(self.groups.iter().map(|g| g.id.as_str()), mode, "终端分组")
    }

    /// `hosts` 必须包含 `host_ids` 的全部 ID。
    pub(crate) fn remap(&mut self, groups: &IdMap, hosts: &IdMap) -> Result<(), String> {
        for group in &mut self.groups {
            group.id = groups[&group.id].clone();
        }
        for connection in &mut self.connections {
            map_optional_ref(&mut connection.group_id, groups, "终端连接分组")?;
            connection.id = hosts[&connection.id].clone();
        }
        Ok(())
    }
}

/// 持有终端库的锁执行 `operation`。读写都使用传入的连接，以便与其他工作台共用一个事务。
pub(crate) fn with_connection<R: Runtime, T>(
    app: &AppHandle<R>,
    operation: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<T, String> {
    let state = app.state::<Database>();
    let mut conn = state.0.lock();
    operation(&mut conn)
}

fn terminal_error(error: rusqlite::Error) -> String {
    format!("终端数据库操作失败：{error}")
}

pub(crate) fn read(conn: &Connection) -> Result<TerminalBackup, String> {
    Ok(TerminalBackup {
        groups: group::list_all(conn).map_err(terminal_error)?,
        connections: connection::list_all(conn).map_err(terminal_error)?,
    })
}

pub(crate) fn write(conn: &Connection, backup: &TerminalBackup, mode: Mode) -> Result<(), String> {
    if mode == Mode::Replace {
        conn.execute_batch("DELETE FROM connections; DELETE FROM connection_groups;")
            .map_err(terminal_error)?;
    }
    let groups = serde_json::to_string(&backup.groups).map_err(|_| invalid("终端分组编码"))?;
    let connections =
        serde_json::to_string(&backup.connections).map_err(|_| invalid("终端连接编码"))?;
    conn.execute(
        "INSERT INTO connection_groups (id, name, color, created_at, sort_order)
         SELECT value->>'id', value->>'name', value->>'color', value->>'createdAt',
            CASE WHEN ?2 THEN row_number() OVER (ORDER BY key) +
                COALESCE((SELECT MAX(sort_order) FROM connection_groups), -1)
            ELSE value->>'sortOrder' END
         FROM json_each(?1)",
        rusqlite::params![groups, mode == Mode::Merge],
    )
    .map_err(terminal_error)?;
    conn.execute(
        "INSERT INTO connections (id, name, host, port, username, auth_type, password,
            private_key, private_key_passphrase, group_id, keepalive_interval_secs, keepalive_max,
            is_important, created_at, updated_at, sort_order)
         SELECT value->>'id', value->>'name', value->>'host', value->>'port',
            value->>'username', value->>'authType',
            sshx_encrypt(value->>'password', value->>'id', 'password'),
            sshx_encrypt(value->>'privateKey', value->>'id', 'private_key'),
            sshx_encrypt(value->>'privateKeyPassphrase', value->>'id', 'private_key_passphrase'),
            value->>'groupId', value->>'keepaliveIntervalSecs', value->>'keepaliveMax',
            value->>'isImportant', value->>'createdAt', value->>'updatedAt',
            CASE WHEN ?2 THEN row_number() OVER (ORDER BY key) +
                COALESCE((SELECT MAX(sort_order) FROM connections), -1)
            ELSE value->>'sortOrder' END
         FROM json_each(?1)",
        rusqlite::params![connections, mode == Mode::Merge],
    )
    .map_err(terminal_error)?;
    Ok(())
}
