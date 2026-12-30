use super::*;
use crate::{
    es::ssh_transport::{POOL_TESTS, SSH_RUNTIME},
    shared::{
        master_key::{test_support::MemoryMasterKeyStore, MasterKeyProvider},
        ssh_transport::{
            test_server::{random_key, Require, TestServer},
            SshCredential,
        },
    },
};
use futures_util::future::BoxFuture;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::TcpListener,
};

/// 收到的请求文本；每个连接只处理一个请求。
struct Upstream {
    url: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Upstream {
    fn start(response: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let received = requests.clone();
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let mut socket = socket.unwrap();
                let mut buffer = [0; 8192];
                let size = socket.read(&mut buffer).unwrap();
                received
                    .lock()
                    .push(String::from_utf8_lossy(&buffer[..size]).into_owned());
                let _ = socket.write_all(response.as_bytes());
            }
        });
        Self { url, requests }
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.requests.lock())
    }
}

const OK: &str = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}";

/// 只认识一个主机的终端工作台。
struct Hosts {
    known: Option<(&'static str, SshHost)>,
    known_hosts: PathBuf,
}

impl TerminalHosts for Hosts {
    fn resolve<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<SshHost, SshHostError>> {
        let host = self.known.as_ref().filter(|(known, _)| *known == id);
        let host = host.map(|(_, host)| host.clone());
        Box::pin(async move { host.ok_or(SshHostError::NotFound) })
    }

    fn known_hosts_path(&self) -> Result<PathBuf, String> {
        Ok(self.known_hosts.clone())
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    store: EsConnectionStore,
    vault: EsSecretsVault,
    hosts: Hosts,
}

impl Fixture {
    fn new(connection: Value, profiles: Value) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let state = json!({ "app-state-v2": {
            "version": 2, "connections": [connection], "sshProfiles": profiles
        }});
        std::fs::write(directory.path().join("cs-es-store.json"), state.to_string()).unwrap();
        let master_key = Arc::new(MasterKeyProvider::new(Arc::new(
            MemoryMasterKeyStore::with_key(vec![9; 32]),
        )));
        let vault = EsSecretsVault::without_legacy_keychain(
            directory.path().join("es/secrets-vault.json"),
            master_key,
        );
        vault
            .with_mut(|vault| {
                for (key, value) in [
                    ("sec:es:auth-basic:elastic", "elastic:fixture-password"),
                    ("sec:ssh:ssh-auth-secret", "fixture-ssh"),
                ] {
                    vault.values.insert(key.into(), value.into());
                }
                Ok(())
            })
            .unwrap();
        Self {
            store: EsConnectionStore::new(directory.path()),
            vault,
            hosts: Hosts {
                known: None,
                known_hosts: directory.path().join("known_hosts"),
            },
            _directory: directory,
        }
    }

    fn send(&self, method: &str, path: &str) -> Result<HttpResponsePayload, String> {
        let input = serde_json::from_value(json!({
            "connectionId": "es", "method": method, "path": path, "bodyText": ""
        }))
        .unwrap();
        let prepared = prepare(&self.store, &self.vault, input)?;
        tauri::async_runtime::block_on(send(&self.hosts, prepared))
    }

    fn probe(&self, input: Value, probe: EsProbe) -> Result<HttpResponsePayload, String> {
        let input = serde_json::from_value(input).unwrap();
        let prepared = prepare_probe(&self.store, &self.vault, input, probe)?;
        tauri::async_runtime::block_on(send(&self.hosts, prepared))
    }
}

fn connection(base_url: &str, readonly: bool) -> Value {
    json!({ "id": "es", "baseUrl": base_url, "username": "elastic", "readonly": readonly })
}

const BASIC: &str = "authorization: Basic ZWxhc3RpYzpmaXh0dXJlLXBhc3N3b3Jk";

#[test]
fn read_only_connections_refuse_writes_before_anything_is_sent() {
    let upstream = Upstream::start(OK);
    let fixture = Fixture::new(connection(&upstream.url, true), json!([]));
    let absolute = format!("{}/orders/_doc", upstream.url);
    for (method, path) in [
        ("DELETE", "/orders"),
        ("delete", "/orders"),
        ("PUT", "/orders/_doc/1"),
        ("POST", "/orders/_doc"),
        ("POST", "/orders/_doc/_search"),
        ("POST", "/orders/_search/../_doc"),
        ("POST", "/orders/_search/%2e%2e/_doc"),
        ("POST", "/orders/%5Fsearch"),
        ("POST", "/orders/_doc?x=/_search"),
        ("POST", "/orders/_doc#/_search"),
        ("POST", "/orders/_doc//_search"),
        ("POST", "/orders%2F_doc/_search"),
        ("GET", "/_bulk"),
        ("POST", absolute.as_str()),
    ] {
        let error = fixture.send(method, path).unwrap_err();
        assert_eq!(error, READ_ONLY, "{method} {path}");
    }
    assert!(upstream.take().is_empty());

    for (method, path) in [("GET", "/orders"), ("POST", "/orders/_search")] {
        assert!(fixture.send(method, path).unwrap().ok);
    }
    let requests = upstream.take();
    assert!(requests[1].starts_with("POST /orders/_search HTTP/1.1\r\n"));
    assert!(requests.iter().all(|request| request.contains(BASIC)));
}

#[test]
fn requests_never_leave_the_saved_address() {
    let upstream = Upstream::start(OK);
    let other = Upstream::start(OK);
    let fixture = Fixture::new(
        connection(&format!("{}/es", upstream.url), false),
        json!([]),
    );
    let absolute = format!("{}/orders", other.url);
    let embedded = upstream.url.replace("://", "://user:hunter2@");
    for path in [
        absolute.as_str(),
        embedded.as_str(),
        "//other.example.com/",
        "/\\other.example.com/",
        "/../admin",
        "/%2e%2e/admin",
    ] {
        let error = fixture.send("GET", path).unwrap_err();
        assert!(!error.contains("hunter2"), "{error}");
    }
    assert!(upstream.take().is_empty() && other.take().is_empty());
    fixture.send("PUT", "orders?pretty#x").unwrap();
    assert!(upstream.take()[0].starts_with("PUT /es/orders?pretty HTTP/1.1\r\n"));
}

#[test]
fn redirects_are_returned_instead_of_followed() {
    let upstream = Upstream::start(
        "HTTP/1.1 307 Temporary Redirect\r\nlocation: /orders/_doc\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
    );
    let fixture = Fixture::new(connection(&upstream.url, true), json!([]));
    assert_eq!(fixture.send("POST", "/_search").unwrap().status, 307);
    assert_eq!(upstream.take().len(), 1);
}

#[test]
fn connections_without_a_saved_secret_send_no_authorization() {
    let upstream = Upstream::start(OK);
    let mut anonymous = connection(&upstream.url, false);
    anonymous["username"] = json!("someone");
    let fixture = Fixture::new(anonymous, json!([]));
    let response = fixture.send("GET", "/").unwrap();
    assert!(response.diagnostics.join("\n").contains("没有保存凭据"));
    assert!(!upstream.take()[0].contains("authorization"));
}

#[test]
fn an_unavailable_ssh_host_never_falls_back_to_a_direct_request() {
    let upstream = Upstream::start(OK);
    let mut linked = connection(&upstream.url, false);
    linked["sshProfileId"] = json!("deleted");
    let fixture = Fixture::new(linked, json!([]));
    assert_eq!(fixture.send("GET", "/").unwrap_err(), MISSING_SSH);
    assert!(upstream.take().is_empty());
}

#[test]
fn probes_use_the_unsaved_settings_and_only_read() {
    let upstream = Upstream::start(OK);
    let fixture = Fixture::new(connection("https://es.example.com", true), json!([]));
    let input = |id: Value, secret: Value| {
        json!({
            "id": id, "name": "", "baseUrl": upstream.url, "username": "elastic",
            "authType": "basic", "tls": { "mode": "default" }, "environment": "dev",
            "readonly": true, "sshProfileId": null, "secret": secret,
            "allowInsecureProductionTls": false
        })
    };
    let keep = json!({ "action": "keep" });
    fixture
        .probe(input(json!("es"), keep.clone()), EsProbe::Health)
        .unwrap();
    let set = json!({ "action": "set", "value": "new" });
    fixture
        .probe(input(Value::Null, set), EsProbe::Root)
        .unwrap();
    let requests = upstream.take();
    assert!(requests[0].starts_with("GET /_cluster/health "));
    assert!(requests[0].contains(BASIC));
    assert!(requests[1].contains("authorization: Basic ZWxhc3RpYzpuZXc=\r\n"));
    // 没有保存过的连接没有可沿用的凭据。
    assert!(fixture
        .probe(input(Value::Null, keep), EsProbe::Root)
        .is_err());
    let saved = fixture.store.lock().unwrap().connection("es").unwrap();
    assert_eq!(saved.base_url, "https://es.example.com");
}

#[test]
fn ssh_requests_use_the_saved_profile_or_the_terminal_host() {
    let _pool = POOL_TESTS.lock();
    let require = Require::Password("fixture-ssh".into());
    let server = SSH_RUNTIME.block_on(TestServer::start_with_keys(require, vec![random_key()]));
    let upstream = Upstream::start(OK);
    let mut linked = connection(&upstream.url, false);
    linked["sshProfileId"] = json!("ssh");
    let profile = json!([{
        "id": "ssh", "hostKeyPolicy": "strict",
        "trustedHostKeySha256": server.host_key.fingerprint(russh::keys::HashAlg::Sha256).to_string(),
        "tunnel": { "host": "127.0.0.1", "port": server.port, "username": "manual",
            "authMethod": "password", "privateKeyPath": "" }
    }]);
    let mut fixture = Fixture::new(linked.clone(), profile);
    let response = fixture.send("GET", "/").unwrap();
    assert!(response.ok, "{response:?}");
    assert!(response.diagnostics[0].contains("manual@127.0.0.1"));

    // 终端工作台有同一 ID 的主机时使用它，信任记录也以共用的 known_hosts 为准。
    let host = SshHost {
        host: "127.0.0.1".into(),
        port: server.port,
        username: "terminal".into(),
        credentials: vec![SshCredential::Password("fixture-ssh".into())],
    };
    fixture.hosts.known = Some(("ssh", host));
    let response = fixture.send("GET", "/").unwrap();
    assert!(
        response.body_text.contains("尚未信任主机指纹"),
        "{response:?}"
    );
    let key = server.host_key.to_openssh().unwrap();
    let record = format!("[127.0.0.1]:{} {key}\n", server.port);
    std::fs::write(&fixture.hosts.known_hosts, record).unwrap();
    let response = fixture.send("GET", "/").unwrap();
    assert!(response.ok, "{response:?}");
    assert!(response.diagnostics[0].contains("terminal@127.0.0.1"));
    assert_eq!(upstream.take().len(), 2);
}
