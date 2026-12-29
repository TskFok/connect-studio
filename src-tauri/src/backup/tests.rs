use super::*;
use crate::{api_ws::vault::ApiVault, redis_ws::RedisAppState};

#[test]
fn encrypted_backup_rejects_wrong_password_tampering_and_versions() {
    let payload = fixture();
    let encrypted = encrypt(&payload, "备份密码").unwrap();
    assert!(!encrypted.contains("redis-password"));
    assert_eq!(
        decrypt(&encrypted, "备份密码").unwrap().redis.secrets["redis"]
            .password
            .as_deref(),
        Some("redis-password")
    );
    assert!(decrypt(&encrypted, "错误密码")
        .err()
        .unwrap()
        .contains("密码错误"));
    assert!(encrypt(&payload, "   ")
        .err()
        .unwrap()
        .contains("请输入备份密码"));
    assert!(decrypt("", "备份密码").err().unwrap().contains("格式"));
    let mut envelope: serde_json::Value = serde_json::from_str(&encrypted).unwrap();
    envelope["version"] = 2.into();
    assert!(decrypt(&envelope.to_string(), "备份密码")
        .err()
        .unwrap()
        .contains("版本"));
    envelope["version"] = 1.into();
    envelope["format"] = "other".into();
    assert!(decrypt(&envelope.to_string(), "备份密码")
        .err()
        .unwrap()
        .contains("格式"));
    envelope["format"] = ENCRYPTED_FORMAT.into();
    envelope["exported_at"] = 0.into();
    assert!(decrypt(&envelope.to_string(), "备份密码")
        .err()
        .unwrap()
        .contains("篡改"));
}

/// `v1.0.1.json` 由 v1.0.1 的代码把 `v1.0.1-content.json` 还原到空白数据目录后重新导出，
/// 内容均为虚构。旧版备份必须始终可以导入，因此不要重新生成。
#[test]
fn v1_0_1_backup_keeps_its_format_and_can_still_be_imported() {
    let content: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/v1.0.1-content.json")).unwrap();
    let mut backup = decrypt(include_str!("fixtures/v1.0.1.json"), "示例密码").unwrap();
    assert_eq!(serde_json::to_value(&backup).unwrap(), content);
    backup.remap(Mode::Merge).unwrap();
    assert_ne!(backup.terminal.connections[0].id, "term-password");
}

#[test]
fn merge_remaps_every_ssh_reference_and_its_credentials() {
    let mut payload = fixture();
    payload.remap(Mode::Merge).unwrap();
    let id = &payload.terminal.connections[0].id;
    assert_ne!(id, "term");
    assert_eq!(
        payload.database.connections[0]
            .ssh
            .as_ref()
            .unwrap()
            .terminal_ssh_connection_id
            .as_ref(),
        Some(id)
    );
    assert_eq!(
        payload.redis.profiles[0]
            .ssh
            .as_ref()
            .unwrap()
            .terminal_ssh_connection_id
            .as_ref(),
        Some(id)
    );
    assert_eq!(
        payload.elasticsearch.connections[0]["sshTunnel"]["terminalSshConnectionId"],
        id.as_str()
    );
    let es_id = payload.elasticsearch.connections[0]["id"].as_str().unwrap();
    assert_eq!(payload.elasticsearch.requests[0]["connectionId"], es_id);
    let legacy_id = payload.elasticsearch.ssh_profiles[0]["id"]
        .as_str()
        .unwrap();
    assert_ne!(legacy_id, "legacy");
    assert_eq!(
        payload.elasticsearch.connections[1]["sshProfileId"],
        legacy_id
    );
    assert_eq!(
        payload.elasticsearch.secrets[&format!("sec:{legacy_id}:ssh-auth-secret")],
        "ssh secret"
    );
    assert_eq!(
        payload.elasticsearch.secrets[&format!("sec:{es_id}:bearer-token")],
        "es-token"
    );
    let redis_id = &payload.redis.profiles[0].id;
    assert_ne!(redis_id, "redis");
    assert!(payload.redis.connection_tags.contains_key(redis_id));
    assert_eq!(
        payload.redis.secrets[redis_id].ca_certificate.as_deref(),
        Some("CA PEM")
    );
}

fn fixture() -> Backup {
    let time = "2026-12-11T00:00:00Z";
    serde_json::from_value(serde_json::json!({
        "format": FORMAT, "version": VERSION, "exported_at": 1,
        "terminal": {
            "groups": [{ "id": "group", "name": "Group", "color": "#000", "createdAt": 1, "sortOrder": 0 }],
            "connections": [{
                "id": "term", "name": "Host", "host": "localhost", "port": 22, "username": "user",
                "authType": "key_password", "password": "ssh-password", "privateKey": "private-key",
                "privateKeyPassphrase": "passphrase", "groupId": "group",
                "createdAt": 1, "updatedAt": 1, "sortOrder": 0,
            }],
        },
        "database": {
            "groups": [{ "id": "db-group", "name": "Database", "collapsed": true }],
            "connections": [{
                "id": "db", "name": "Database", "host": "localhost", "port": 3306, "username": "user",
                "password": "db-password", "ssl_ca_path": "/test/ca.pem", "group_id": "db-group",
                "ssh": { "host": "", "port": 22, "username": "", "terminal_ssh_connection_id": "term" },
            }],
        },
        "redis": {
            "profiles": [{
                "id": "redis", "name": "Redis", "host": "localhost", "port": 6379, "database": 0,
                "has_password": true, "tls": true, "has_ca_certificate": true, "has_client_certificate": true,
                "ssh": { "host": "", "port": 22, "username": "", "terminal_ssh_connection_id": "term" },
            }],
            "connection_tags": { "redis": [{ "key": "env", "value": "test" }] },
            "secrets": {
                "redis": { "password": "redis-password", "ca_certificate": "CA PEM", "client_certificate": "Client PEM",
                    "client_key": "Key PEM", "ssh_private_key": "SSH key", "ssh_password": "SSH password",
                    "ssh_passphrase": "SSH passphrase", "sentinel_password": "sentinel" },
            },
        },
        "elasticsearch": {
            "connections": [{
                "id": "es", "name": "Search", "baseUrl": "https://localhost:9200", "username": "",
                "auth": { "type": "bearer" }, "tls": { "mode": "default" },
                "environment": "dev", "readonly": false, "insecureTls": false,
                "sshProfileId": "term", "createdAt": time, "updatedAt": time, "lastUsedAt": time,
                "sshTunnel": { "host": "localhost", "port": 22, "username": "user", "authMethod": "password",
                    "privateKeyPath": "", "terminalSshConnectionId": "term" },
            }, {
                "id": "es-legacy", "name": "Legacy search", "baseUrl": "https://localhost:9201", "username": "user",
                "auth": { "type": "basic" }, "tls": { "mode": "default" },
                "environment": "dev", "readonly": true, "insecureTls": false,
                "sshProfileId": "legacy", "createdAt": time, "updatedAt": time, "lastUsedAt": time,
            }],
            "sshProfiles": [{
                "id": "legacy", "name": "Legacy SSH", "hostKeyPolicy": "strict",
                "createdAt": time, "updatedAt": time, "lastVerifiedAt": time,
                "tunnel": { "host": "localhost", "port": 22, "username": "user", "authMethod": "password", "privateKeyPath": "" },
            }],
            "requests": [{
                "id": "request", "connectionId": "es", "name": "Health", "method": "GET", "path": "/_cluster/health",
                "body": "", "tags": ["health"], "sortOrder": 1, "updatedAt": time,
            }],
            "secrets": { "sec:es:bearer-token": "es-token", "pwd:es-legacy:user": "basic password",
                "sec:legacy:ssh-auth-secret": "ssh secret" },
        },
        "api": {
            "projects": [{
                "id": 1, "name": "Project", "global_config": "{\"headers\":[],\"variables\":[]}",
                "sort_order": 0, "created_at": 1, "updated_at": 1,
                "modules": [{
                    "id": 1, "project_id": 1, "name": "Module", "sort_order": 0, "created_at": 1, "updated_at": 1,
                    "endpoints": [{
                        "id": 1, "module_id": 1, "name": "Endpoint", "protocol": "http", "method": "GET", "url": "/health",
                        "sort_order": 0, "created_at": 1, "updated_at": 1, "response_status": 200, "response_body": "{\"ok\":true}",
                    }],
                }],
            }],
            "favorites": [{
                "id": 1, "name": "Favorite", "protocol": "http", "method": "GET", "url": "/health",
                "created_at": 1, "updated_at": 1,
            }],
        },
    })).unwrap()
}

fn attach_test_api(conn: &Connection) {
    conn.execute_batch(
        "ATTACH DATABASE ':memory:' AS api_backup;
        CREATE TABLE api_backup.projects (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, sort_order INTEGER, global_config TEXT, created_at INTEGER, updated_at INTEGER);
        CREATE TABLE api_backup.modules (id INTEGER PRIMARY KEY AUTOINCREMENT, project_id INTEGER REFERENCES projects(id), name TEXT, sort_order INTEGER, created_at INTEGER, updated_at INTEGER);
        CREATE TABLE api_backup.api_endpoints (id INTEGER PRIMARY KEY AUTOINCREMENT, module_id INTEGER REFERENCES modules(id), name TEXT, protocol TEXT, method TEXT, url TEXT, headers TEXT, params TEXT, body TEXT, sort_order INTEGER, created_at INTEGER, updated_at INTEGER, response_status INTEGER, response_time_ms INTEGER, response_headers TEXT, response_body TEXT);
        CREATE TABLE api_backup.favorites (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, protocol TEXT, method TEXT, url TEXT, headers TEXT, params TEXT, body TEXT, created_at INTEGER, updated_at INTEGER);
        CREATE TABLE api_backup.request_history (id INTEGER PRIMARY KEY);
        INSERT INTO api_backup.request_history VALUES (42);"
    ).unwrap();
}

#[test]
fn merge_preserves_existing_sqlite_rows_and_creates_new_projects_with_responses() {
    let conn = crate::terminal::db::create_test_db();
    attach_test_api(&conn);
    let original = fixture();
    terminal::write(&conn, &original.terminal, Mode::Replace).unwrap();
    api::write(&conn, original.api, Mode::Replace, &test_api_vault(1)).unwrap();
    let mut imported = fixture();
    imported.remap(Mode::Merge).unwrap();
    terminal::write(&conn, &imported.terminal, Mode::Merge).unwrap();
    api::write(&conn, imported.api, Mode::Merge, &test_api_vault(1)).unwrap();

    let catalog = terminal::read(&conn).unwrap();
    assert_eq!(catalog.connections.len(), 2);
    assert_eq!(catalog.groups.len(), 2);
    assert_eq!(catalog.connections[0].id, "term");
    assert_eq!(
        catalog.connections[1].group_id.as_deref(),
        Some(catalog.groups[1].id.as_str())
    );
    assert_eq!(
        catalog.connections[1].private_key_passphrase.as_deref(),
        Some("passphrase")
    );
    let read = serde_json::to_value(api::read(&conn, &test_api_vault(1)).unwrap()).unwrap();
    let existing = &read["projects"][0];
    let added = &read["projects"][1];
    assert_eq!(existing["id"], 1);
    assert_eq!(added["id"], 2);
    assert_eq!(added["modules"][0]["project_id"], 2);
    assert_eq!(added["modules"][0]["endpoints"][0]["module_id"], 2);
    assert_eq!(
        added["modules"][0]["endpoints"][0]["response_body"],
        "{\"ok\":true}"
    );
    assert_eq!(read["favorites"].as_array().unwrap().len(), 2);
}

#[test]
fn replace_restores_complete_catalog_and_redis_vault_and_removes_old_entries() {
    use crate::redis_ws::persistence::{
        CredentialVault, JsonProfileRepository, MemoryKeys, NoopSecretStore, SecretStore,
    };
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(CredentialVault::new(
        dir.path().join("vault.json"),
        Arc::new(MemoryKeys::new(4)),
        Arc::new(NoopSecretStore),
    ));
    let state = RedisAppState::with_data_dir(
        Arc::new(JsonProfileRepository::new(
            dir.path().join("connections.json"),
        )),
        vault.clone(),
        dir.path().to_owned(),
    );
    let mut old = fixture();
    old.redis.profiles[0].id = "old".into();
    let old_secret = old.redis.secrets.remove("redis").unwrap();
    old.redis.secrets.insert("old".into(), old_secret);
    old.redis.connection_tags.clear();
    old.redis.write(&state, &[], false).unwrap();
    vault.write("orphan", &old.redis.secrets["old"]).unwrap();

    let mut backup = fixture();
    backup.remap(Mode::Replace).unwrap();
    backup.redis.write(&state, &["old".into()], true).unwrap();
    assert_eq!(state.profiles.load().unwrap(), backup.redis.profiles);
    assert_eq!(
        redis::RedisBackup::read(&state, false)
            .unwrap()
            .connection_tags,
        backup.redis.connection_tags
    );
    assert_eq!(
        vault.read("redis").unwrap().unwrap(),
        backup.redis.secrets["redis"]
    );
    assert!(vault.read("old").unwrap().is_none());
    assert!(vault.read("orphan").unwrap().is_none());

    let conn = crate::terminal::db::create_test_db();
    attach_test_api(&conn);
    let mut original = fixture();
    original.remap(Mode::Merge).unwrap();
    conn.execute_batch(
        "INSERT INTO api_backup.projects VALUES (10, 'Old', 0, '{}', 0, 0);
        INSERT INTO api_backup.modules VALUES (10, 10, 'Old', 0, 0, 0);
        INSERT INTO api_backup.favorites (id, name) VALUES (10, 'Old');",
    )
    .unwrap();
    terminal::write(&conn, &original.terminal, Mode::Merge).unwrap();
    terminal::write(&conn, &backup.terminal, Mode::Replace).unwrap();
    api::write(&conn, backup.api, Mode::Replace, &test_api_vault(1)).unwrap();
    assert_eq!(terminal::read(&conn).unwrap().connections[0].id, "term");
    assert_eq!(terminal::read(&conn).unwrap().connections.len(), 1);
    assert_eq!(
        api::read(&conn, &test_api_vault(1)).unwrap().counts(),
        (1, 1, 1, 1)
    );
    assert_eq!(
        conn.query_row("SELECT id FROM api_backup.request_history", [], |row| row
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        42
    );
}

#[test]
fn refuses_authenticated_payload_with_missing_references_or_wrong_inner_version() {
    let mut backup = fixture();
    backup.elasticsearch.requests[0]["connectionId"] = "missing".into();
    let ciphertext = encrypt(&backup, "test").unwrap();
    assert!(decrypt(&ciphertext, "test")
        .err()
        .unwrap()
        .contains("请求关联连接"));
    let mut backup = fixture();
    backup.version = 2;
    let ciphertext = encrypt(&backup, "test").unwrap();
    assert!(decrypt(&ciphertext, "test").err().unwrap().contains("版本"));
}

#[test]
fn missing_terminal_host_reference_never_points_to_a_different_local_host() {
    let mut backup = fixture();
    backup.terminal.connections.clear();
    backup.identify_missing_terminal_hosts();
    assert_eq!(backup.missing_terminal_hosts, ["term"]);
    backup.remap(Mode::Merge).unwrap();
    let id = &backup.missing_terminal_hosts[0];
    assert_ne!(id, "term");
    assert_eq!(
        backup.elasticsearch.connections[0]["sshTunnel"]["terminalSshConnectionId"],
        id.as_str()
    );
    assert_eq!(
        backup.redis.profiles[0]
            .ssh
            .as_ref()
            .unwrap()
            .terminal_ssh_connection_id
            .as_ref(),
        Some(id)
    );
}

#[test]
fn es_credentials_append_in_merge_and_replace_completely_in_replace() {
    let old = es::Secrets::from([
        ("pwd:old:user".into(), "old".into()),
        ("ai:api-key".into(), "local-ai".into()),
    ]);
    let imported = es::Secrets::from([
        ("sec:new:bearer-token".into(), "new".into()),
        ("ai:api-key".into(), "backup-ai".into()),
    ]);
    let merged = es::import_secrets(&old, &imported, Mode::Merge);
    assert_eq!(merged["pwd:old:user"], "old");
    assert_eq!(merged["sec:new:bearer-token"], "new");
    assert_eq!(merged["ai:api-key"], "local-ai");
    assert_eq!(es::import_secrets(&old, &imported, Mode::Replace), imported);
}

fn test_api_vault(byte: u8) -> ApiVault {
    use crate::shared::master_key::{test_support::MemoryMasterKeyStore, MasterKeyProvider};
    let provider = MasterKeyProvider::new(std::sync::Arc::new(MemoryMasterKeyStore::with_key(
        vec![byte; 32],
    )));
    ApiVault::new(&provider).unwrap()
}

#[test]
fn api_backup_transfers_plain_business_data_between_different_local_keys() {
    let source = crate::terminal::db::create_test_db();
    attach_test_api(&source);
    source.execute_batch(r#"
        INSERT INTO api_backup.projects VALUES (1, 'P', 0, '{"token":"old-key"}', 1, 1);
        INSERT INTO api_backup.modules VALUES (1, 1, 'M', 0, 1, 1);
        INSERT INTO api_backup.api_endpoints VALUES
            (1, 1, 'E', 'http', 'GET', '/', 'secret-h', 'secret-p', 'secret-b', 0, 1, 1, 200, 10, 'secret-rh', 'secret-rb');
        INSERT INTO api_backup.favorites VALUES (1, 'F', 'http', 'GET', '/', 'secret-fh', 'secret-fp', 'secret-fb', 1, 1);
    "#).unwrap();
    let a = test_api_vault(1);
    let b = test_api_vault(2);
    let mut backup = fixture();
    backup.api = api::read(&source, &a).unwrap();
    let legacy = serde_json::to_value(&backup.api).unwrap();
    assert_eq!(
        legacy["projects"][0]["global_config"],
        r#"{"token":"old-key"}"#
    );
    assert_eq!(legacy["favorites"][0]["body"], "secret-fb");
    api::write(&source, backup.api, Mode::Replace, &a).unwrap();
    assert!(api::read(&source, &b).is_err());
    backup.api = api::read(&source, &a).unwrap();
    let plain = serde_json::to_string(&backup.api).unwrap();
    assert!(!plain.contains("cs-api-enc:"));
    assert!(plain.contains("secret-rb"));
    let encrypted = encrypt(&backup, "迁移密码").unwrap();
    assert!(!encrypted.contains("secret-rb"));
    let target = crate::terminal::db::create_test_db();
    attach_test_api(&target);
    let restored = decrypt(&encrypted, "迁移密码").unwrap();
    api::write(&target, restored.api, Mode::Merge, &b).unwrap();
    let raw: String = target
        .query_row(
            "SELECT json_array(p.global_config, e.headers, e.params, e.body, e.response_headers,
         e.response_body, f.headers, f.params, f.body)
         FROM api_backup.projects p, api_backup.api_endpoints e, api_backup.favorites f",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(raw.matches("cs-api-enc:v1:").count(), 9);
    assert!(api::read(&target, &a).is_err());
    let recovered = serde_json::to_value(api::read(&target, &b).unwrap()).unwrap();
    assert_eq!(recovered, legacy);
}

#[test]
fn encrypted_backup_preserves_database_types_groups_and_credentials() {
    let mut payload = fixture();
    for (id, kind) in [("mssql", "sqlserver"), ("ch", "clickhouse")] {
        payload.database.connections.push(
            serde_json::from_value(serde_json::json!({
                "id": id, "database_type": kind, "name": id, "host": "db.example.com",
                "port": 1433, "username": "user", "password": "plain-secret",
                "database": "appdb", "ssl_mode": "required", "read_only": true,
                "group_id": "db-group", "ssh": null,
            }))
            .unwrap(),
        );
    }
    let encrypted = encrypt(&payload, "迁移密码").unwrap();
    assert!(!encrypted.contains("plain-secret"));
    assert!(!encrypted.contains("db.example.com"));

    let restored = decrypt(&encrypted, "迁移密码").unwrap();
    assert_eq!(
        serde_json::to_value(&restored.database).unwrap(),
        serde_json::to_value(&payload.database).unwrap()
    );
    let kinds: Vec<_> = restored
        .database
        .connections
        .iter()
        .map(|connection| serde_json::to_value(connection.database_type).unwrap())
        .collect();
    assert_eq!(kinds, ["mysql", "sqlserver", "clickhouse"]);
}

#[test]
fn merge_appends_database_and_redis_entries_after_existing_ones() {
    let existing = fixture();
    let mut imported = fixture();
    imported.remap(Mode::Merge).unwrap();
    let redis_id = imported.redis.profiles[0].id.clone();
    imported.database.append(&existing.database);
    imported.redis.append(&existing.redis);

    let database = &imported.database;
    assert_eq!(database.groups.len(), 2);
    assert_eq!(database.connections.len(), 2);
    assert_eq!(database.groups[0].id, "db-group");
    assert_ne!(database.groups[1].id, "db-group");
    assert_eq!(database.connections[0].id.as_deref(), Some("db"));
    assert_ne!(database.connections[1].id.as_deref(), Some("db"));
    assert_eq!(
        database.connections[0].group_id.as_deref(),
        Some("db-group")
    );
    assert_eq!(
        database.connections[1].group_id.as_deref(),
        Some(database.groups[1].id.as_str())
    );
    assert_eq!(
        database.connections[1].password.as_deref(),
        Some("db-password")
    );

    let ids: Vec<_> = imported.redis.profiles.iter().map(|p| &p.id).collect();
    assert_eq!(ids, ["redis", redis_id.as_str()]);
    assert_eq!(
        imported.redis.connection_tags["redis"],
        imported.redis.connection_tags[&redis_id]
    );
}

#[test]
fn terminal_restore_preserves_fields_and_reencrypts_credentials_for_new_rows() {
    let mut backup = fixture();
    let connection = &mut backup.terminal.connections[0];
    connection.keepalive_interval_secs = 45;
    connection.keepalive_max = 4;
    connection.is_important = true;
    backup.remap(Mode::Merge).unwrap();
    let conn = crate::terminal::db::create_test_db();
    terminal::write(&conn, &backup.terminal, Mode::Merge).unwrap();

    let raw: [String; 3] = conn
        .query_row(
            "SELECT password, private_key, private_key_passphrase FROM connections",
            [],
            |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?]),
        )
        .unwrap();
    assert!(raw.iter().all(|value| value.starts_with("sshx:v1:")));
    assert_eq!(
        serde_json::to_value(terminal::read(&conn).unwrap()).unwrap(),
        serde_json::to_value(&backup.terminal).unwrap()
    );
}

/// 首次保存写入数据后仍报错，模拟还原中途失败。
struct FailingOnceProfiles {
    inner: crate::redis_ws::persistence::JsonProfileRepository,
    fail_next: std::sync::atomic::AtomicBool,
}

impl crate::redis_ws::persistence::ProfileRepository for FailingOnceProfiles {
    fn load(
        &self,
    ) -> Result<Vec<crate::redis_ws::domain::ConnectionProfile>, crate::redis_ws::error::AppError>
    {
        self.inner.load()
    }

    fn save(
        &self,
        profiles: &[crate::redis_ws::domain::ConnectionProfile],
    ) -> Result<(), crate::redis_ws::error::AppError> {
        self.inner.save(profiles)?;
        if self
            .fail_next
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(crate::redis_ws::error::AppError::PersistenceFailed);
        }
        Ok(())
    }
}

#[test]
fn failed_redis_restore_rolls_back_profiles_and_credentials() {
    use crate::redis_ws::persistence::{
        CredentialVault, JsonProfileRepository, MemoryKeys, NoopSecretStore, SecretStore,
    };
    use std::sync::{atomic::Ordering, Arc};

    let dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(CredentialVault::new(
        dir.path().join("vault.json"),
        Arc::new(MemoryKeys::new(4)),
        Arc::new(NoopSecretStore),
    ));
    let profiles = Arc::new(FailingOnceProfiles {
        inner: JsonProfileRepository::new(dir.path().join("connections.json")),
        fail_next: false.into(),
    });
    let state =
        RedisAppState::with_data_dir(profiles.clone(), vault.clone(), dir.path().to_owned());
    fixture().redis.write(&state, &[], false).unwrap();
    let old = redis::RedisBackup::read(&state, false).unwrap();

    let mut imported = fixture();
    imported.remap(Mode::Merge).unwrap();
    let imported_id = imported.redis.profiles[0].id.clone();
    imported.redis.append(&old);
    profiles.fail_next.store(true, Ordering::SeqCst);
    assert!(imported.redis.write(&state, &[], false).is_err());
    assert!(vault.read(&imported_id).unwrap().is_some());

    old.write(&state, std::slice::from_ref(&imported_id), false)
        .unwrap();
    let restored = redis::RedisBackup::read(&state, false).unwrap();
    assert_eq!(restored.profiles, old.profiles);
    assert_eq!(restored.connection_tags, old.connection_tags);
    assert_eq!(restored.secrets["redis"], old.secrets["redis"]);
    assert!(vault.read(&imported_id).unwrap().is_none());
}
