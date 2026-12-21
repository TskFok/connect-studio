use crate::terminal::{
    db::{connection, group},
    models::{ConnectionGroup, ConnectionInfo},
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::Mode;

#[derive(Serialize, Deserialize, specta::Type)]
pub(super) struct TerminalBackup {
    pub groups: Vec<ConnectionGroup>,
    pub connections: Vec<ConnectionInfo>,
}

fn terminal_error(error: rusqlite::Error) -> String {
    format!("终端数据库操作失败：{error}")
}

pub(super) fn read(conn: &Connection) -> Result<TerminalBackup, String> {
    Ok(TerminalBackup {
        groups: group::list_all(conn).map_err(terminal_error)?,
        connections: connection::list_all(conn).map_err(terminal_error)?,
    })
}

pub(super) fn write(conn: &Connection, backup: &TerminalBackup, mode: Mode) -> Result<(), String> {
    if mode == Mode::Replace {
        conn.execute_batch("DELETE FROM connections; DELETE FROM connection_groups;")
            .map_err(terminal_error)?;
    }
    let groups =
        serde_json::to_string(&backup.groups).map_err(|_| super::invalid("终端分组编码"))?;
    let connections =
        serde_json::to_string(&backup.connections).map_err(|_| super::invalid("终端连接编码"))?;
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
