use super::*;
use std::fs;

struct Fixture {
    directory: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            directory: tempfile::tempdir().unwrap(),
        }
    }

    fn frontend(&self) -> PathBuf {
        self.directory.path().join("cs-es-store.json")
    }

    fn saved(&self) -> PathBuf {
        self.directory.path().join("es/connections.json")
    }

    /// 相当于重新启动应用。
    fn start(&self) -> EsConnectionStore {
        EsConnectionStore::new(self.directory.path())
    }

    fn write_frontend(&self, value: &Value) {
        fs::write(self.frontend(), value.to_string()).unwrap();
    }

    fn write_state(&self, connections: Value, profiles: Value) {
        self.write_frontend(&json!({ "app-state-v2": {
            "version": 2, "connections": connections, "sshProfiles": profiles, "requests": []
        }}));
    }
}

fn error(store: &EsConnectionStore) -> String {
    store.lock().err().expect("应当失败")
}

fn ids(store: &EsConnectionStore) -> Vec<String> {
    let store = store.lock().unwrap();
    store.connections().into_iter().map(|c| c.id).collect()
}

fn connection(id: &str, updated_at: &str) -> Value {
    json!({
        "id": id, "name": id, "baseUrl": "https://es.example.com", "username": "elastic",
        "auth": { "type": "basic" }, "tls": { "mode": "default" }, "environment": "prod",
        "readonly": true, "insecureTls": false, "sshProfileId": null, "sshTunnel": null,
        "createdAt": "2026-01-01T00:00:00.000Z", "updatedAt": updated_at, "lastUsedAt": updated_at
    })
}

const OLD: &str = "2026-01-01T00:00:00.000Z";
const NEW: &str = "2026-06-01T00:00:00.000Z";

#[test]
fn empty_data_needs_no_migration() {
    let fixture = Fixture::new();
    assert!(ids(&fixture.start()).is_empty());
    assert!(!fixture.saved().exists());

    // 旧文件存在，但从未保存过连接。
    for state in [
        json!({}),
        json!({ "app-state-v2": { "version": 2, "requests": [] } }),
    ] {
        fixture.write_frontend(&state);
        assert!(ids(&fixture.start()).is_empty(), "{state}");
    }
}

#[test]
fn migrates_complete_old_data_with_the_frontend_rules() {
    let connections = json!([
        connection("complete", NEW),
        {
            "id": "sparse", "baseUrl": "https://user:hunter2@es.example.com/es?token=hunter2",
            "insecureTls": true, "environment": "unknown", "readonly": "yes",
            "auth": { "type": "unknown" }, "updatedAt": "2026-03-01T00:00:00.000Z"
        },
        {
            "id": "inline", "name": "跳板", "baseUrl": "https://es.example.com",
            "tls": { "mode": "caCertificate", "caPath": " /ca.pem ", "fingerprint": " " },
            "createdAt": OLD,
            "sshTunnel": { "host": "jump", "port": 22, "username": "ops", "authMethod": "password" }
        },
        { "id": "broken-tunnel", "sshTunnel": { "host": "jump", "port": 0 } },
        connection("complete", OLD),
        { "id": "", "name": "没有 ID" },
        "不是记录"
    ]);
    let profiles = json!([
        { "id": "ssh", "name": " ", "createdAt": OLD, "trustedHostKeySha256": " SHA256:pin ",
          "tunnel": { "host": "jump", "port": 2222, "username": "ops", "authMethod": "privateKey",
              "privateKeyPath": "/key" } },
        { "id": "invalid", "tunnel": { "host": "jump", "port": 70000, "username": "ops",
              "authMethod": "password" } }
    ]);
    // 更早的版本使用 `app-state`，两种格式的迁移规则相同。
    for state in [
        json!({ "app-state-v2": { "version": 2, "connections": connections, "sshProfiles": profiles } }),
        json!({ "app-state": { "connections": connections, "sshProfiles": profiles, "drafts": {} } }),
    ] {
        let fixture = Fixture::new();
        fixture.write_frontend(&state);
        let before = fs::read(fixture.frontend()).unwrap();
        let store = fixture.start();
        assert_eq!(
            ids(&store),
            ["complete", "sparse", "inline", "broken-tunnel"]
        );
        assert_eq!(fs::read(fixture.frontend()).unwrap(), before);

        // 重新启动后从新存储读取，内容相同。
        for store in [store, fixture.start()] {
            let store = store.lock().unwrap();
            let complete = store.connection("complete").unwrap();
            assert_eq!(complete.updated_at, NEW);
            assert!(complete.readonly);
            assert_eq!(complete.environment, EsEnvironment::Prod);

            let sparse = store.connection("sparse").unwrap();
            assert_eq!(sparse.name, "sparse");
            assert_eq!(sparse.base_url, "https://es.example.com/es");
            assert_eq!(sparse.auth.r#type, ConnectionAuthType::Basic);
            assert_eq!(sparse.tls.mode, ConnectionTlsMode::Insecure);
            assert!(sparse.insecure_tls && !sparse.readonly);
            assert_eq!(sparse.environment, EsEnvironment::Dev);
            assert_eq!(sparse.created_at, DATE_FALLBACK);
            assert_eq!(sparse.last_used_at, "2026-03-01T00:00:00.000Z");

            let inline = store.connection("inline").unwrap();
            assert_eq!(inline.ssh_profile_id.as_deref(), Some("inline"));
            assert_eq!(inline.tls.ca_path.as_deref(), Some("/ca.pem"));
            assert_eq!(inline.tls.fingerprint, None);
            assert_eq!(store.ssh_profile("inline").unwrap().name, "跳板 SSH");
            // 通道无效时仍记录需要经过 SSH，请求会被拒绝而不是直连。
            let broken = store.connection("broken-tunnel").unwrap();
            assert_eq!(broken.ssh_profile_id.as_deref(), Some("broken-tunnel"));

            let ssh = store.ssh_profile("ssh").unwrap();
            assert_eq!(ssh.name, "ops@jump");
            assert_eq!(ssh.trusted_host_key_sha256.as_deref(), Some("SHA256:pin"));
            assert_eq!(ssh.trusted_host_key_algorithm, None);
            assert_eq!(ssh.host_key_policy, SshHostKeyPolicy::TrustOnFirstUse);
            assert_eq!(store.ssh_profiles().len(), 2);
        }
        assert!(!fs::read_to_string(fixture.saved())
            .unwrap()
            .contains("hunter2"));
    }
}

#[test]
fn damaged_old_data_stops_the_migration_and_can_be_retried() {
    let fixture = Fixture::new();
    let valid = json!({ "app-state-v2": { "version": 2, "connections": [connection("a", OLD)] } });
    let text = valid.to_string();
    let store = fixture.start();
    for damaged in [
        &text[..text.len() / 2],
        "",
        "[]",
        r#"{"app-state-v2":{"version":3,"connections":[]}}"#,
        r#"{"app-state-v2":{"version":2,"connections":{}}}"#,
        r#"{"app-state":"text"}"#,
    ] {
        fs::write(fixture.frontend(), damaged).unwrap();
        assert!(
            error(&store).contains("cs-es-store.json 已损坏"),
            "{damaged}"
        );
        assert_eq!(fs::read_to_string(fixture.frontend()).unwrap(), damaged);
        assert!(!fixture.saved().exists());
    }
    fixture.write_frontend(&valid);
    assert_eq!(ids(&store), ["a"]);
}

#[test]
fn interrupted_migration_leaves_old_data_and_retries() {
    let fixture = Fixture::new();
    fixture.write_state(json!([connection("a", OLD)]), json!([]));
    let before = fs::read(fixture.frontend()).unwrap();
    let staged = fixture.saved().with_extension("migrating.json");

    // 无法写入临时文件。
    fs::create_dir_all(&staged).unwrap();
    assert!(error(&fixture.start()).contains("迁移 Elasticsearch 连接失败"));
    assert_eq!(fs::read(fixture.frontend()).unwrap(), before);
    assert!(!fixture.saved().exists());

    // 上次在换为正式文件之前中断，留下不完整的临时文件。
    fs::remove_dir(&staged).unwrap();
    fs::write(&staged, "{\"version\":1,\"conn").unwrap();
    assert_eq!(ids(&fixture.start()), ["a"]);
    assert!(fixture.saved().exists() && !staged.exists());
    assert_eq!(fs::read(fixture.frontend()).unwrap(), before);
}

#[test]
fn repeated_starts_do_not_bring_back_old_records() {
    let fixture = Fixture::new();
    fixture.write_state(
        json!([connection("a", OLD), connection("b", OLD)]),
        json!([]),
    );
    let store = fixture.start();
    let mut guard = store.lock().unwrap();
    let mut document = (*guard).clone();
    document.remove_connection("a");
    guard.replace(document).unwrap();
    drop(guard);

    // 前端写入的副本可能落后，例如删除后还没来得及保存。
    let mut frontend: Value =
        serde_json::from_slice(&fs::read(fixture.frontend()).unwrap()).unwrap();
    frontend[COLD][MIRROR_MARK] = json!(1);
    fixture.write_frontend(&frontend);
    let saved = fs::read(fixture.saved()).unwrap();
    for _ in 0..2 {
        assert_eq!(ids(&fixture.start()), ["b"]);
    }
    assert_eq!(fs::read(fixture.saved()).unwrap(), saved);
}

#[test]
fn records_changed_by_an_older_version_are_merged() {
    let fixture = Fixture::new();
    fixture.write_state(
        json!([connection("a", OLD), connection("b", NEW)]),
        json!([]),
    );
    fixture.start().lock().unwrap();

    // 旧版本保存时不写副本标记。
    let mut changed = connection("a", NEW);
    changed["name"] = json!("旧版本改名");
    let mut stale = connection("b", OLD);
    stale["name"] = json!("过期的名称");
    fixture.write_state(json!([changed, stale, connection("added", NEW)]), json!([]));
    let store = fixture.start();
    let store = store.lock().unwrap();
    assert_eq!(store.connection("a").unwrap().name, "旧版本改名");
    assert_eq!(store.connection("b").unwrap().name, "b");
    assert!(store.connection("added").is_some());
}

#[test]
fn damaged_or_newer_connection_file_is_never_overwritten() {
    let fixture = Fixture::new();
    fixture.write_state(json!([connection("a", OLD)]), json!([]));
    fs::create_dir_all(fixture.saved().parent().unwrap()).unwrap();
    for (content, expected) in [
        ("{", "connections.json 已损坏"),
        (
            r#"{"version":2,"connections":[],"sshProfiles":[]}"#,
            "不支持的 Elasticsearch 连接数据版本 2",
        ),
    ] {
        fs::write(fixture.saved(), content).unwrap();
        assert!(error(&fixture.start()).contains(expected));
        assert_eq!(fs::read_to_string(fixture.saved()).unwrap(), content);
    }
}

#[test]
fn removing_records_keeps_other_references_intact() {
    let mut inline = connection("inline", NEW);
    inline["sshTunnel"] =
        json!({ "host": "jump", "port": 22, "username": "ops", "authMethod": "password" });
    inline["sshProfileId"] = json!("inline");
    let mut shared = connection("shared", OLD);
    shared["sshProfileId"] = json!("inline");
    let document = Document::new(vec![inline, shared], vec![]);

    // 旧式通道仍被其他连接使用，删除所在的连接后继续保留。
    let mut removed = document.clone();
    removed.remove_connection("inline");
    assert!(removed.ssh_profile("inline").is_some());
    assert_eq!(removed.connections().len(), 1);

    let mut removed = document;
    removed.remove_ssh_profile("inline");
    assert!(removed.ssh_profiles().is_empty());
    assert!(removed
        .connections()
        .iter()
        .all(|connection| connection.ssh_profile_id.is_none()));
}

#[test]
fn failed_save_keeps_the_file_and_memory() {
    let fixture = Fixture::new();
    fixture.write_state(json!([connection("a", OLD)]), json!([]));
    let store = fixture.start();
    let mut guard = store.lock().unwrap();
    fs::remove_file(fixture.saved()).unwrap();
    fs::create_dir(fixture.saved()).unwrap();
    assert!(guard.replace(Document::default()).is_err());
    assert_eq!(guard.connections().len(), 1);
}
