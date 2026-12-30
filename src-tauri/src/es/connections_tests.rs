use super::*;
use crate::{
    es::ssh_transport::{POOL_TESTS, SSH_RUNTIME},
    shared::{
        master_key::{test_support::MemoryMasterKeyStore, MasterKeyProvider},
        ssh_transport::test_server::{random_ecdsa_key, random_key, Require, TestServer},
    },
};
use russh::keys::{HashAlg, PrivateKey};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, sync::Arc};

struct Fixture {
    directory: tempfile::TempDir,
    store: EsConnectionStore,
    vault: EsSecretsVault,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let master_key = Arc::new(MasterKeyProvider::new(Arc::new(
            MemoryMasterKeyStore::with_key(vec![9; 32]),
        )));
        Self {
            store: EsConnectionStore::new(directory.path()),
            vault: EsSecretsVault::without_legacy_keychain(
                directory.path().join("es/secrets-vault.json"),
                master_key,
            ),
            directory,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join("es").join(name)
    }

    /// 用目录占据文件位置，使之后的写入失败。
    fn block(&self, name: &str) {
        fs::remove_file(self.path(name)).unwrap();
        fs::create_dir(self.path(name)).unwrap();
    }

    fn save(&self, input: Value) -> Result<Value, String> {
        save_connection(&self.store, &self.vault, from(input)).map(|view| json!(view))
    }

    fn secrets(&self) -> Value {
        json!(self.vault.backup_values().unwrap())
    }

    fn save_profile(&self, input: Value) -> Result<Value, String> {
        let (profile, secret) =
            resolve_ssh_profile(&*self.store.lock()?, &self.vault, from(input))?;
        save_ssh_profile(&self.store, &self.vault, profile, secret).map(|view| json!(view))
    }
}

fn from<T: for<'de> Deserialize<'de>>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn input(id: Option<&Value>, auth_type: &str, username: &str, secret: Value) -> Value {
    json!({
        "id": id, "name": "搜索", "baseUrl": "https://es.example.com:9200/", "username": username,
        "authType": auth_type, "tls": { "mode": "default" }, "environment": "dev",
        "readonly": false, "sshProfileId": null, "secret": secret,
        "allowInsecureProductionTls": false
    })
}

fn profile(id: Option<&Value>, auth_method: &str, secret: Value) -> Value {
    json!({
        "id": id, "name": "", "host": "jump", "port": 22, "username": "ops",
        "authMethod": auth_method, "privateKeyPath": "/key", "secret": secret
    })
}

fn set(value: &str) -> Value {
    json!({ "action": "set", "value": value })
}

fn keep() -> Value {
    json!({ "action": "keep" })
}

fn clear() -> Value {
    json!({ "action": "clear" })
}

#[test]
fn every_auth_type_can_be_kept_replaced_and_cleared() {
    for auth_type in ["basic", "apiKey", "bearer"] {
        let fixture = Fixture::new();
        // 密码中的冒号不能被当作分隔符。
        let created = fixture
            .save(input(None, auth_type, "elastic", set("fixture:one")))
            .unwrap();
        assert_eq!(created["baseUrl"], "https://es.example.com:9200");
        assert_eq!(created["secret"], "saved");
        let id = &created["id"];
        let saved = |fixture: &Fixture| {
            let connection = fixture
                .store
                .lock()
                .unwrap()
                .connection(id.as_str().unwrap());
            fixture
                .vault
                .with_read(|vault| auth_secret(vault, &connection.unwrap()))
                .unwrap()
        };
        assert_eq!(saved(&fixture).as_deref(), Some("fixture:one"));

        let before = fixture.secrets();
        fixture
            .save(input(Some(id), auth_type, "elastic", keep()))
            .unwrap();
        assert_eq!(fixture.secrets(), before);

        fixture
            .save(input(Some(id), auth_type, "elastic", set("fixture-two")))
            .unwrap();
        assert_eq!(saved(&fixture).as_deref(), Some("fixture-two"));

        let cleared = fixture
            .save(input(Some(id), auth_type, "elastic", clear()))
            .unwrap();
        assert_eq!(cleared["secret"], "none");
        assert_eq!(fixture.secrets(), json!({}));
        assert_eq!(fixture.store.lock().unwrap().connections().len(), 1);
    }
}

#[test]
fn kept_password_follows_a_renamed_user_but_not_another_auth_type() {
    let fixture = Fixture::new();
    let created = fixture
        .save(input(None, "basic", "elastic", set("fixture")))
        .unwrap();
    let id = &created["id"];
    fixture
        .save(input(Some(id), "basic", " reader ", keep()))
        .unwrap();
    let id_text = id.as_str().unwrap();
    // 两种旧键都更新，降级后仍可读取；原用户名的凭据已删除。
    assert_eq!(
        fixture.secrets(),
        json!({
            format!("sec:{id_text}:auth-basic:reader"): "reader:fixture",
            format!("pwd:{id_text}:reader"): "fixture"
        })
    );

    let before = fixture.secrets();
    let error = fixture
        .save(input(Some(id), "apiKey", "reader", keep()))
        .unwrap_err();
    assert!(error.contains("重新输入"), "{error}");
    assert_eq!(fixture.secrets(), before);
}

#[test]
fn reads_passwords_saved_only_in_the_oldest_format() {
    let fixture = Fixture::new();
    let created = fixture
        .save(input(None, "basic", "elastic", clear()))
        .unwrap();
    let id = created["id"].as_str().unwrap().to_owned();
    fixture
        .vault
        .with_mut(|vault| {
            vault
                .values
                .insert(password_vault_key(&id, "elastic"), "fixture".into());
            Ok(())
        })
        .unwrap();
    let loaded = json!(load(&fixture.store, Some(&fixture.vault)).unwrap());
    assert_eq!(loaded["connections"][0]["secret"], "saved");
    fixture
        .save(input(Some(&created["id"]), "basic", "elastic", keep()))
        .unwrap();
    assert_eq!(
        fixture.secrets()[format!("sec:{id}:auth-basic:elastic")],
        "elastic:fixture"
    );
}

#[test]
fn ssh_secrets_can_be_kept_replaced_and_cleared() {
    let fixture = Fixture::new();
    let created = fixture
        .save_profile(profile(None, "privateKey", set("fixture-one")))
        .unwrap();
    assert_eq!(created["secret"], "saved");
    let id = &created["id"];
    let key = format!("sec:{}:ssh-auth-secret", id.as_str().unwrap());
    fixture
        .save_profile(profile(Some(id), "privateKey", keep()))
        .unwrap();
    assert_eq!(fixture.secrets()[&key], "fixture-one");
    fixture
        .save_profile(profile(Some(id), "privateKey", set("fixture-two")))
        .unwrap();
    assert_eq!(fixture.secrets()[&key], "fixture-two");
    // 私钥口令不能当作密码沿用；密码认证必须有密码。
    for secret in [keep(), clear()] {
        assert!(fixture
            .save_profile(profile(Some(id), "password", secret))
            .is_err());
    }
    let cleared = fixture
        .save_profile(profile(Some(id), "privateKey", clear()))
        .unwrap();
    assert_eq!(cleared["secret"], "none");
    assert_eq!(fixture.secrets(), json!({}));
}

#[test]
fn deleting_removes_only_the_secrets_of_that_record() {
    let fixture = Fixture::new();
    let tunnel = fixture
        .save_profile(profile(None, "password", set("fixture-ssh")))
        .unwrap();
    let mut linked = input(None, "basic", "elastic", set("fixture-a"));
    linked["sshProfileId"] = tunnel["id"].clone();
    let first = fixture.save(linked).unwrap();
    let second = fixture
        .save(input(None, "bearer", "", set("fixture-b")))
        .unwrap();
    let (first, second) = (
        first["id"].as_str().unwrap(),
        second["id"].as_str().unwrap(),
    );

    delete_connection(&fixture.store, &fixture.vault, second).unwrap();
    assert_eq!(fixture.secrets().as_object().unwrap().len(), 3);
    delete_ssh_profile(
        &fixture.store,
        &fixture.vault,
        tunnel["id"].as_str().unwrap(),
    )
    .unwrap();
    assert_eq!(fixture.secrets().as_object().unwrap().len(), 2);
    let remaining = fixture.store.lock().unwrap().connection(first).unwrap();
    assert_eq!(remaining.ssh_profile_id, None);
    delete_connection(&fixture.store, &fixture.vault, first).unwrap();
    assert_eq!(fixture.secrets(), json!({}));
}

#[test]
fn a_failed_write_restores_connections_and_secrets() {
    // 连接文件写入失败。
    let fixture = Fixture::new();
    let created = fixture
        .save(input(None, "basic", "elastic", set("fixture-one")))
        .unwrap();
    let id = &created["id"];
    let before = fixture.secrets();
    fixture.block("connections.json");
    let error = fixture
        .save(input(Some(id), "basic", "reader", set("fixture-two")))
        .unwrap_err();
    assert!(!error.contains("恢复原数据时出错"), "{error}");
    assert_eq!(fixture.secrets(), before);
    let current = fixture.store.lock().unwrap().connections();
    assert_eq!(current[0].username, "elastic");

    // 金库写入失败时，连接不能先被删除。
    let fixture = Fixture::new();
    let created = fixture
        .save(input(None, "basic", "elastic", set("fixture-one")))
        .unwrap();
    let id = created["id"].as_str().unwrap();
    let before = fs::read(fixture.path("connections.json")).unwrap();
    fixture.block("secrets-vault.json");
    delete_connection(&fixture.store, &fixture.vault, id).unwrap_err();
    let restored: Value =
        serde_json::from_slice(&fs::read(fixture.path("connections.json")).unwrap()).unwrap();
    assert_eq!(restored, serde_json::from_slice::<Value>(&before).unwrap());
    assert!(fixture.store.lock().unwrap().connection(id).is_some());
}

#[test]
fn nothing_returned_to_the_frontend_contains_a_secret() {
    let fixture = Fixture::new();
    let mut returned = String::new();
    for auth_type in ["basic", "apiKey", "bearer"] {
        let request = input(None, auth_type, "elastic", set("fixture-secret"));
        returned += &format!("{:?}", from::<EsConnectionInput>(request.clone()));
        returned += &fixture.save(request).unwrap().to_string();
    }
    let request = profile(None, "password", set("fixture-secret"));
    returned += &format!("{:?}", from::<EsSshProfileInput>(request.clone()));
    returned += &fixture.save_profile(request).unwrap().to_string();
    let loaded = load(&fixture.store, Some(&fixture.vault)).unwrap();
    returned += &format!("{loaded:?}{}", json!(loaded));
    returned += &fs::read_to_string(fixture.path("connections.json")).unwrap();
    // 地址中的凭据被拒绝，错误信息也不复述。
    let mut embedded = input(None, "basic", "elastic", keep());
    embedded["baseUrl"] = json!("https://elastic:fixture-secret@es.example.com");
    returned += &fixture.save(embedded).unwrap_err();
    assert!(returned.contains("saved"));
    assert!(!returned.contains("fixture-secret"), "{returned}");
}

#[test]
fn unavailable_vault_still_lists_connections_without_losing_secrets() {
    let fixture = Fixture::new();
    fixture
        .save(input(None, "basic", "elastic", set("fixture")))
        .unwrap();
    let loaded = json!(load(&fixture.store, None).unwrap());
    assert_eq!(loaded["secretsAvailable"], false);
    assert_eq!(loaded["connections"][0]["secret"], "saved");
}

#[test]
fn unsafe_or_incomplete_settings_are_rejected() {
    let fixture = Fixture::new();
    for (field, value) in [
        ("baseUrl", json!("ftp://es.example.com")),
        ("baseUrl", json!("https://es.example.com?x=1")),
        ("baseUrl", json!("https://es.example.com/%zz")),
        ("baseUrl", json!("https://es.example.com/a b")),
        ("tls", json!({ "mode": "caCertificate", "caPath": " " })),
        ("tls", json!({ "mode": "certificateFingerprint" })),
        ("username", json!(" ")),
    ] {
        let mut request = input(None, "basic", "elastic", set("fixture"));
        request[field] = value.clone();
        assert!(fixture.save(request).is_err(), "{field} {value}");
    }
    let mut request = input(None, "basic", "elastic", set("fixture"));
    request["environment"] = json!("prod");
    request["tls"] = json!({ "mode": "insecure" });
    assert!(fixture.save(request.clone()).is_err());
    request["allowInsecureProductionTls"] = json!(true);
    assert_eq!(fixture.save(request).unwrap()["insecureTls"], true);
    assert_eq!(fixture.secrets().as_object().unwrap().len(), 2);
}

#[test]
fn legacy_ai_key_status_binds_the_first_origin_only() {
    let fixture = Fixture::new();
    fixture
        .vault
        .with_mut(|vault| {
            vault.values.insert("ai:api-key".into(), "fixture".into());
            Ok(())
        })
        .unwrap();
    let status = |url: &str| ai_api_key_status(&fixture.store, &fixture.vault, url.into()).unwrap();
    assert_eq!(status("https://a.example.com/v1"), SecretStatus::Saved);
    assert_eq!(status("https://b.example.com/v1"), SecretStatus::None);
    assert_eq!(status("https://a.example.com/v2"), SecretStatus::Saved);
}

fn validate(server: &TestServer, pin: Option<&PrivateKey>, algorithm: bool) -> TunnelValidation {
    let key = pin.map(PrivateKey::public_key);
    let config = SshTunnelConfig {
        host: "127.0.0.1".into(),
        port: server.port,
        username: "ops".into(),
        auth_method: SshAuthMethod::Password,
        private_key_path: String::new(),
        host_key_policy: Some(SshHostKeyPolicy::TrustOnFirstUse),
        trusted_host_key_sha256: key.map(|key| key.fingerprint(HashAlg::Sha256).to_string()),
        trusted_host_key_algorithm: key
            .filter(|_| algorithm)
            .map(|key| key.algorithm().to_string()),
    };
    tauri::async_runtime::block_on(validate_ssh_tunnel_config(config, Some("secret".into())))
        .unwrap()
}

#[test]
fn trusted_host_key_algorithm_is_negotiated_first() {
    let _pool = POOL_TESTS.lock();
    let keys = [random_key(), random_ecdsa_key()];
    let require = Require::Password("secret".into());
    let server = SSH_RUNTIME.block_on(TestServer::start_with_keys(require, keys.to_vec()));
    let first_use = validate(&server, None, false);
    assert!(first_use.ok, "{first_use:?}");
    server.take_passwords();
    let default = first_use.host_key_algorithm.unwrap();
    for key in &keys {
        let is_default = key.algorithm().to_string() == default;
        let known = validate(&server, Some(key), true);
        assert!(known.ok, "{known:?}");
        assert_eq!(known.host_key_algorithm, Some(key.algorithm().to_string()));
        assert_eq!(server.take_passwords().len(), 1);

        // 只有指纹的旧记录使用默认顺序；协商出另一把密钥时，不会发送凭据。
        let legacy = validate(&server, Some(key), false);
        assert_eq!(legacy.ok, is_default, "{legacy:?}");
        assert_eq!(server.take_passwords().len(), usize::from(is_default));
    }
}

#[test]
fn testing_an_old_record_adds_only_the_missing_algorithm() {
    let fixture = Fixture::new();
    let id = "old-profile";
    let old = json!({
        "id": id, "name": "旧通道", "hostKeyPolicy": "strict", "trustedHostKeySha256": "SHA256:pin",
        "createdAt": "2026-01-01T00:00:00.000Z", "updatedAt": "2026-01-01T00:00:00.000Z",
        "lastVerifiedAt": "2026-01-01T00:00:00.000Z",
        "tunnel": { "host": "jump", "port": 22, "username": "ops", "authMethod": "password",
            "privateKeyPath": "" }
    });
    let mut guard = fixture.store.lock().unwrap();
    guard.replace(Document::new(vec![], vec![old])).unwrap();
    let tested = guard.ssh_profile(id).unwrap();
    drop(guard);
    let validation = TunnelValidation {
        ok: true,
        host_key_sha256: Some("SHA256:pin=".into()),
        host_key_algorithm: Some("ssh-ed25519".into()),
        error_message: None,
        diagnostics: vec![],
    };
    remember_host_key_algorithm(&fixture.store, &tested, &validation).unwrap();
    let mut expected = tested.clone();
    expected.trusted_host_key_algorithm = Some("ssh-ed25519".into());
    assert_eq!(
        fixture.store.lock().unwrap().ssh_profile(id),
        Some(expected)
    );
}
