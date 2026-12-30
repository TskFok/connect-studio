//! 比较已打开的连接与已保存的配置，决定是否需要重连。

use crate::db_ws::models::types::{ConnectionConfig, DatabaseType, SshConfig};
use serde::Serialize;
use serde_json::Value;

/// 两份配置的差异，影响依次增大。返回给前端时只有类别，不含配置内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename = "DbConnectionChange", rename_all = "snake_case")]
pub enum ConnectionChange {
    /// 建立的后端连接等价，不需要重连。
    None,
    /// 只有只读选项不同。
    ReadOnly,
    /// 连接设置不同（包括凭据），但仍指向同一份数据。
    Settings,
    /// 指向另一份数据。
    Target,
}

impl ConnectionChange {
    pub fn between(active: &ConnectionConfig, saved: &ConnectionConfig) -> Self {
        if target(active) != target(saved) {
            return Self::Target;
        }
        if connection_settings(active) == connection_settings(saved) {
            return Self::None;
        }
        let only_read_only = ConnectionConfig {
            read_only: saved.read_only,
            ..active.clone()
        };
        if connection_settings(&only_read_only) == connection_settings(saved) {
            Self::ReadOnly
        } else {
            Self::Settings
        }
    }
}

/// 决定后端连接行为的全部设置，含明文凭据，只能在内存中比较。
/// 只排除后端连接不使用的字段，新增的配置项默认视为需要重连。
fn connection_settings(config: &ConnectionConfig) -> Value {
    let ConnectionConfig { ssl_mode, .. } = config;
    let ssl_mode = ssl_mode.as_deref().unwrap_or_default().trim();
    let ssl_mode = match ssl_mode.to_lowercase().as_str() {
        "disabled" | "none" | "off" => None,
        mode => Some(mode.to_string()),
    };
    let mut settings = serde_json::to_value(ConnectionConfig {
        ssl_mode,
        ..config.clone()
    })
    .expect("连接配置总能序列化");
    if let Value::Object(fields) = &mut settings {
        for unused in ["id", "name", "group_id", "skip_dangerous_sql_confirm"] {
            fields.remove(unused);
        }
    }
    drop_unset(&mut settings);
    settings
}

/// 空值、空串、空列表和 `false` 与未填写等价。
fn drop_unset(value: &mut Value) {
    let Value::Object(fields) = value else {
        return;
    };
    fields.retain(|_, field| {
        drop_unset(field);
        match field {
            Value::Null | Value::Bool(false) => false,
            Value::String(text) => !text.is_empty(),
            Value::Array(items) => !items.is_empty(),
            _ => true,
        }
    });
}

#[derive(PartialEq)]
enum Target<'a> {
    File(&'a str),
    Server {
        database_type: DatabaseType,
        address: (&'a str, u16),
        ssh: Option<(&'a str, u16, &'a str)>,
        /// 默认数据库；未指定时由登录用户决定。只用于「库名」实为 schema 的引擎。
        connected_database: Option<(&'a str, &'a str)>,
    },
}

/// 配置指向的数据：目标相同时，「库名.表名」相同就是同一张表。
/// 只看配置本身，同一服务器的不同写法（如 localhost 与 127.0.0.1）视为不同。
fn target(config: &ConnectionConfig) -> Target<'_> {
    if config.database_type == DatabaseType::Sqlite {
        return Target::File(config.sqlite_path.as_deref().unwrap_or_default());
    }
    let ssh = config.ssh.as_ref().map(|ssh: &SshConfig| {
        let terminal_host = ssh.terminal_ssh_connection_id.as_deref();
        (ssh.host.as_str(), ssh.port, terminal_host.unwrap_or(""))
    });
    let connected_database = matches!(
        config.database_type,
        DatabaseType::Postgres | DatabaseType::SqlServer
    )
    .then(|| match config.database.as_deref().unwrap_or_default() {
        "" => ("", config.username.as_str()),
        database => (database, ""),
    });
    Target::Server {
        database_type: config.database_type,
        address: (&config.host, config.port),
        ssh,
        connected_database,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config(changes: Value) -> ConnectionConfig {
        let mut config = json!({
            "id": "a", "name": "a", "host": "db", "port": 3306, "username": "root",
            "password": "db-old",
            "ssh": {"host": "jump", "port": 22, "username": "ops", "password": "ssh-old"},
            "ssl_mode": "required",
            "ssl_pkcs12_path": "/tmp/client.p12",
            "ssl_pkcs12_password": "p12-old",
        });
        for (name, value) in changes.as_object().unwrap() {
            config[name] = value.clone();
        }
        serde_json::from_value(config).unwrap()
    }

    fn change(before: Value, after: Value) -> ConnectionChange {
        ConnectionChange::between(&config(before), &config(after))
    }

    #[test]
    fn every_credential_alone_requires_a_reconnect() {
        let ssh = |password| json!({"ssh": {"host": "jump", "port": 22, "username": "ops", "password": password}});
        for after in [
            json!({"password": "db-new"}),
            json!({"password": null}),
            json!({"ssl_pkcs12_password": "p12-new"}),
            json!({"ssl_pkcs12_password": null}),
            ssh(json!("ssh-new")),
            ssh(json!(null)),
        ] {
            assert_eq!(
                change(json!({}), after.clone()),
                ConnectionChange::Settings,
                "{after}"
            );
        }
    }

    #[test]
    fn settings_that_do_not_affect_the_backend_are_ignored() {
        let after = json!({
            "id": "b", "name": "新名称", "group_id": "g", "skip_dangerous_sql_confirm": true,
            "read_only": false, "database": "", "session_init_commands": [], "ssl_mode": " Required ",
        });
        assert_eq!(change(json!({}), after), ConnectionChange::None);
        for mode in [json!(null), json!(""), json!("none"), json!("OFF")] {
            assert_eq!(
                change(json!({"ssl_mode": "disabled"}), json!({"ssl_mode": mode})),
                ConnectionChange::None
            );
        }
    }

    #[test]
    fn a_read_only_change_is_told_apart_from_other_settings() {
        assert_eq!(
            change(json!({}), json!({"read_only": true})),
            ConnectionChange::ReadOnly
        );
        for after in [
            json!({"read_only": true, "password": "db-new"}),
            json!({"username": "app"}),
            json!({"database": "app"}),
            json!({"ssl_mode": "verify_ca"}),
            json!({"client_charset": "latin1"}),
            json!({"session_init_commands": ["SET a = 1"]}),
        ] {
            assert_eq!(
                change(json!({}), after.clone()),
                ConnectionChange::Settings,
                "{after}"
            );
        }
    }

    #[test]
    fn a_different_target_is_reported_for_every_engine() {
        for after in [
            json!({"host": "other"}),
            json!({"port": 3307}),
            json!({"ssh": null}),
            json!({"ssh": {"host": "jump2", "port": 22, "username": "ops"}}),
            json!({"ssh": {"host": "jump", "port": 22, "username": "ops", "terminal_ssh_connection_id": "t"}}),
            json!({"database_type": "postgres"}),
        ] {
            assert_eq!(
                change(json!({}), after.clone()),
                ConnectionChange::Target,
                "{after}"
            );
        }

        let sqlite = |path| json!({"database_type": "sqlite", "sqlite_path": path, "ssh": null});
        assert_eq!(
            change(sqlite("/a.db"), sqlite("/b.db")),
            ConnectionChange::Target
        );
        assert_eq!(
            change(sqlite("/a.db"), sqlite("/a.db")),
            ConnectionChange::None
        );

        for engine in ["postgres", "sqlserver"] {
            let on = |database: Value, username| json!({"database_type": engine, "database": database, "username": username});
            assert_eq!(
                change(on(json!("app"), "root"), on(json!("other"), "root")),
                ConnectionChange::Target
            );
            // 未指定数据库时，换用户可能进入另一个库；指定后换用户不影响目标。
            assert_eq!(
                change(on(json!(null), "root"), on(json!(""), "app")),
                ConnectionChange::Target
            );
            assert_eq!(
                change(on(json!("app"), "root"), on(json!("app"), "app")),
                ConnectionChange::Settings
            );
        }
    }
}
