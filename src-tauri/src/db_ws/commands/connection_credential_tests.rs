//! 已保存凭据的保留、替换与清空，以及凭据不返回前端的契约。

use super::*;
use crate::db_ws::models::types::PASSWORD_REDACTED;
use serde_json::json;

const SAVED: [&str; 3] = ["db-saved-1f", "ssh-saved-2e", "p12-saved-3d"];
const NEW: &str = "typed-by-user-4c";

fn keep() -> Value {
    json!({"action": "keep"})
}

fn clear() -> Value {
    json!({"action": "clear"})
}

fn set(value: &str) -> Value {
    json!({"action": "set", "value": value})
}

/// `secrets` 依次为数据库、SSH、PKCS#12 密码。
fn connection(id: Option<&str>, [password, ssh, pkcs12]: [Value; 3]) -> Value {
    json!({
        "id": id, "name": "主库", "host": "db.internal", "port": 5432, "username": "app",
        "database_type": "postgres", "password": password, "database": "app",
        "ssh": {"host": "jump", "port": 22, "username": "ops", "password": ssh},
        "ssl_mode": "required_insecure",
        "ssl_pkcs12_path": "/tmp/client.p12", "ssl_pkcs12_password": pkcs12,
    })
}

fn input(id: Option<&str>, secrets: [Value; 3]) -> ConnectionInput {
    serde_json::from_value(connection(id, secrets)).unwrap()
}

fn storage() -> ConnectionStorageData {
    let saved = connection(Some("a"), SAVED.map(Value::from));
    ConnectionStorageData {
        connections: vec![serde_json::from_value(saved).unwrap()],
        groups: vec![],
    }
}

fn secrets(config: &ConnectionConfig) -> [Option<&str>; 3] {
    [
        config.password.as_deref(),
        config.ssh.as_ref().and_then(|ssh| ssh.password.as_deref()),
        config.ssl_pkcs12_password.as_deref(),
    ]
}

#[test]
fn editing_without_touching_credentials_keeps_all_three() {
    let mut storage = storage();
    let mut edited = input(Some("a"), [keep(), keep(), keep()]);
    edited.name = "新名称".into();
    save_connection_in_storage(&mut storage, edited).unwrap();
    assert_eq!(storage.connections.len(), 1);
    assert_eq!(storage.connections[0].name, "新名称");
    assert_eq!(secrets(&storage.connections[0]), SAVED.map(Some));
}

#[test]
fn each_credential_can_be_replaced_or_cleared_alone() {
    for index in 0..3 {
        for (action, expected) in [(set(NEW), Some(NEW)), (clear(), None)] {
            let mut storage = storage();
            let mut actions = [keep(), keep(), keep()];
            actions[index] = action;
            save_connection_in_storage(&mut storage, input(Some("a"), actions)).unwrap();
            let mut all = SAVED.map(Some);
            all[index] = expected;
            assert_eq!(secrets(&storage.connections[0]), all);
        }
    }
}

#[test]
fn saving_and_testing_resolve_credentials_identically() {
    let actions = || input(Some("a"), [keep(), set(NEW), clear()]);
    let mut storage = storage();
    let tested = resolve_input(&storage.connections, actions()).unwrap();
    let saved = save_connection_in_storage(&mut storage, actions()).unwrap();
    assert_eq!(secrets(&tested), [Some(SAVED[0]), Some(NEW), None]);
    assert_eq!(secrets(&saved), secrets(&tested));
}

#[test]
fn unresolvable_credentials_are_rejected_without_changing_the_storage() {
    let before = serde_json::to_value(storage()).unwrap();
    for (rejected, reason) in [
        // ID 不存在时，无论是否需要沿用凭据都不能另存一份。
        (input(Some("gone"), [keep(), keep(), keep()]), "不存在"),
        (input(Some("gone"), [set(NEW), clear(), clear()]), "不存在"),
        (input(None, [keep(), clear(), clear()]), "重新输入"),
        (
            input(Some("a"), [set(PASSWORD_REDACTED), keep(), keep()]),
            "占位符",
        ),
        (
            input(None, [clear(), set(PASSWORD_REDACTED), clear()]),
            "占位符",
        ),
    ] {
        let mut storage = storage();
        let error = save_connection_in_storage(&mut storage, rejected)
            .err()
            .unwrap();
        assert!(error.contains(reason), "{error}");
        assert_eq!(serde_json::to_value(&storage).unwrap(), before);
    }
}

#[test]
fn a_missing_intent_is_an_error_rather_than_a_guess() {
    let mut value = connection(Some("a"), [keep(), keep(), keep()]);
    value.as_object_mut().unwrap().remove("ssl_pkcs12_password");
    assert!(serde_json::from_value::<ConnectionInput>(value).is_err());
    // 旧前端直接提交字符串，也不会被当作密码。
    let plain = connection(Some("a"), SAVED.map(Value::from));
    assert!(serde_json::from_value::<ConnectionInput>(plain).is_err());
}

#[test]
fn saved_connections_only_tell_whether_a_credential_exists() {
    let mut config = storage().connections.remove(0);
    let status = |config: &ConnectionConfig| {
        let view = serde_json::to_value(SavedConnection::from(config.clone())).unwrap();
        [
            view["password"].clone(),
            view["ssh"]["password"].clone(),
            view["ssl_pkcs12_password"].clone(),
        ]
    };
    assert_eq!(status(&config), ["saved"; 3]);
    config.password = None;
    config.ssl_pkcs12_password = Some(String::new());
    assert_eq!(status(&config), ["none", "saved", "none"]);
}

#[test]
fn stored_json_keeps_the_v1_0_1_shape() {
    // 字段与顺序取自 v1.0.1 的 `ConnectionConfig`，本地存储和备份都直接使用它。
    let stored = concat!(
        r#"{"id":"a","database_type":"postgres","name":"n","host":"h","port":1,"username":"u","#,
        r#""password":"p","database":null,"sqlite_path":null,"ssh":{"host":"s","port":22,"#,
        r#""username":"o","password":"q","private_key_path":null,"terminal_ssh_connection_id":null},"#,
        r#""ssl_mode":null,"ssl_ca_path":null,"ssl_pkcs12_path":null,"ssl_pkcs12_password":"r","#,
        r#""ssl_tls_hostname":null,"client_charset":null,"session_init_commands":null,"#,
        r#""read_only":null,"skip_dangerous_sql_confirm":null,"group_id":null}"#
    );
    let config: ConnectionConfig = serde_json::from_str(stored).unwrap();
    assert_eq!(serde_json::to_string(&config).unwrap(), stored);
    // 更早的版本可以缺少凭据字段。
    let minimal: ConnectionConfig =
        serde_json::from_str(r#"{"name":"n","host":"h","port":1,"username":"u"}"#).unwrap();
    assert_eq!(secrets(&minimal), [None; 3]);
}

/// 在真实的本地存储上调用命令，连接进程内的 SSH 与 PostgreSQL 服务端。
/// 数据目录由环境变量决定，因此在独立进程中运行；Windows 无法这样隔离。
#[cfg(unix)]
mod commands {
    use super::*;
    use crate::db_ws::{crypto, terminal_ssh, DbAppState};
    use crate::shared::{
        logging::test_support::run_isolated,
        master_key::{test_support::MemoryMasterKeyStore, MasterKeyProvider},
        ssh_transport::{
            test_server::{Require, TestServer},
            SshCredential, SshHost, SshHostError,
        },
        terminal_hosts::TerminalHosts,
        tls::ring_provider,
    };
    use futures_util::future::BoxFuture;
    use parking_lot::Mutex;
    use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
    use std::{path::PathBuf, sync::Arc};
    use tauri::{test::MockRuntime, Manager};
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

    const SSH_PASSWORD: &str = "ssh-saved-2e";
    /// `client-pbes2.p12` 的归档密码。
    const PKCS12_PASSWORD: &str = "fixture-pass";

    fn fixture(name: &str) -> String {
        format!(
            "{}/src/db_ws/db/fixtures/tls/{name}",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    /// 接受任意密码并记录下来的 PostgreSQL 服务端。
    struct Postgres {
        port: u16,
        passwords: Arc<Mutex<Vec<String>>>,
    }

    impl Postgres {
        async fn start() -> Self {
            let tls = rustls::ServerConfig::builder_with_provider(ring_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from_pem_file(fixture("server-cert.pem")).unwrap()],
                    PrivateKeyDer::from_pem_file(fixture("server-key.pem")).unwrap(),
                )
                .unwrap();
            let tls = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            let passwords = Arc::new(Mutex::new(Vec::new()));
            let log = Arc::clone(&passwords);
            tokio::spawn(async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let (tls, log) = (tls.clone(), Arc::clone(&log));
                    tokio::spawn(async move {
                        let _ssl_request = read_body(&mut socket).await?;
                        socket.write_all(b"S").await?;
                        serve(tls.accept(socket).await?, &log).await
                    });
                }
            });
            Self { port, passwords }
        }

        fn take_passwords(&self) -> Vec<String> {
            std::mem::take(&mut self.passwords.lock())
        }
    }

    async fn read_body(stream: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Vec<u8>> {
        let mut body = vec![0; stream.read_u32().await? as usize - 4];
        stream.read_exact(&mut body).await?;
        Ok(body)
    }

    async fn serve(
        mut stream: impl AsyncRead + AsyncWrite + Unpin,
        passwords: &Mutex<Vec<String>>,
    ) -> std::io::Result<()> {
        const READY: &[u8] = b"Z\0\0\0\x05I";
        let _startup = read_body(&mut stream).await?;
        stream.write_all(b"R\0\0\0\x08\0\0\0\x03").await?;
        assert_eq!(stream.read_u8().await?, b'p');
        let password = read_body(&mut stream).await?;
        let password = String::from_utf8_lossy(&password);
        passwords
            .lock()
            .push(password.trim_end_matches('\0').to_string());
        stream.write_all(b"R\0\0\0\x08\0\0\0\0").await?;
        stream.write_all(READY).await?;
        while stream.read_u8().await? == b'Q' {
            read_body(&mut stream).await?;
            stream.write_all(b"C\0\0\0\x0dSELECT 1\0").await?;
            stream.write_all(READY).await?;
        }
        Ok(())
    }

    /// 只有一台主机的终端工作台。
    struct OneTerminalHost {
        port: u16,
        known_hosts: PathBuf,
    }

    impl TerminalHosts for OneTerminalHost {
        fn resolve<'a>(&'a self, _id: &'a str) -> BoxFuture<'a, Result<SshHost, SshHostError>> {
            Box::pin(async {
                Ok(SshHost {
                    host: "127.0.0.1".into(),
                    port: self.port,
                    username: "ops".into(),
                    credentials: vec![SshCredential::Password(SSH_PASSWORD.into())],
                })
            })
        }

        fn known_hosts_path(&self) -> Result<PathBuf, String> {
            Ok(self.known_hosts.clone())
        }
    }

    struct Workspace {
        app: tauri::App<MockRuntime>,
        ssh: TestServer,
        postgres: Postgres,
        /// 命令返回给前端的全部内容，包括错误。
        returned: Mutex<String>,
        home: tempfile::TempDir,
    }

    impl Workspace {
        async fn new() -> Self {
            let home = tempfile::tempdir().unwrap();
            for name in ["HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME"] {
                std::env::set_var(name, home.path());
            }
            let mut context = tauri::test::mock_context(tauri::test::noop_assets());
            context.config_mut().identifier = "connect-studio-credential-test".into();
            let app = tauri::test::mock_builder().build(context).unwrap();
            assert!(app.path().app_data_dir().unwrap().starts_with(home.path()));
            app.manage(DbAppState::new());
            crypto::init_master_key(Arc::new(MasterKeyProvider::new(Arc::new(
                MemoryMasterKeyStore::with_key(vec![7; 32]),
            ))));
            let ssh = TestServer::start(Require::Password(SSH_PASSWORD.into())).await;
            terminal_ssh::init_terminal_hosts(Arc::new(OneTerminalHost {
                port: ssh.port,
                known_hosts: home.path().join("terminal_known_hosts"),
            }));
            Self {
                app,
                ssh,
                postgres: Postgres::start().await,
                returned: Mutex::default(),
                home,
            }
        }

        fn record<T: Serialize>(&self, result: Result<T, String>) -> Result<Value, String> {
            let result = result.map(|value| serde_json::to_value(value).unwrap());
            self.returned.lock().push_str(&format!("{result:?}\n"));
            result
        }

        fn input(&self, id: Option<&str>, secrets: [Value; 3]) -> ConnectionInput {
            let mut value = connection(id, secrets);
            value["host"] = json!("127.0.0.1");
            value["port"] = json!(self.postgres.port);
            value["ssh"]["host"] = json!("127.0.0.1");
            value["ssh"]["port"] = json!(self.ssh.port);
            value["ssl_pkcs12_path"] = json!(fixture("client-pbes2.p12"));
            serde_json::from_value(value).unwrap()
        }

        fn new_input(&self) -> ConnectionInput {
            self.input(
                None,
                [set(SAVED[0]), set(SSH_PASSWORD), set(PKCS12_PASSWORD)],
            )
        }

        async fn save(&self, input: ConnectionInput) -> Result<Value, String> {
            self.record(
                db_save_connection(self.app.handle().clone(), self.app.state(), input).await,
            )
        }

        async fn save_new(&self, input: ConnectionInput) -> String {
            let saved = self.save(input).await.unwrap();
            assert_eq!(saved["needs_reconnect"], false);
            saved["id"].as_str().unwrap().to_string()
        }

        async fn test(&self, input: ConnectionInput) -> Result<Value, String> {
            self.record(db_test_connection(self.app.handle().clone(), input).await)
        }

        async fn connect(&self, id: &str) -> Result<String, String> {
            let opened = connect(self.app.handle().clone(), self.app.state(), id.to_string()).await;
            let opened = self.record(opened)?;
            assert_eq!(opened["config"]["id"], id);
            Ok(opened["conn_id"].as_str().unwrap().to_string())
        }

        async fn reconnect(&self, conn_id: &str, allow: bool) -> Result<Value, String> {
            let app = self.app.handle().clone();
            self.record(reconnect(app, self.app.state(), conn_id.to_string(), allow).await)
        }

        async fn list(&self) -> Value {
            self.record(list_saved_connections(self.app.handle().clone()).await)
                .unwrap()
        }

        /// 服务端至今收到的 SSH 与数据库密码。
        fn received(&self) -> [Vec<String>; 2] {
            [self.ssh.take_passwords(), self.postgres.take_passwords()]
        }

        async fn open_connections(&self) -> usize {
            let state = self.app.state::<DbAppState>();
            let manager = state.connection_manager.lock().await;
            manager.active_connection_ids().len()
        }

        async fn ping(&self, conn_id: &str) -> bool {
            ping_connection(self.app.state(), conn_id.to_string())
                .await
                .unwrap()
        }
    }

    fn run<F: std::future::Future<Output = Workspace>>(test: &str, body: impl FnOnce() -> F) {
        const PASSED: &str = "执行完毕，未返回凭据";
        let name = format!("db_ws::commands::connection::credential_tests::commands::{test}");
        let run = run_isolated(&name, || {
            let workspace = tauri::async_runtime::block_on(body());
            let returned = workspace.returned.lock();
            for secret in SAVED.iter().chain(&[NEW, PKCS12_PASSWORD]) {
                assert!(!returned.contains(secret), "返回了 {secret}：{returned}");
            }
            log::error!("{PASSED}");
        });
        if let Some(run) = run {
            assert!(run.success, "{}", run.stderr);
            // 测试名与实际不符时，子进程不会执行任何测试，但同样返回成功。
            assert!(run.log.contains(PASSED), "{name} 未执行");
            for secret in SAVED.iter().chain(&[NEW, PKCS12_PASSWORD]) {
                assert!(!run.log.contains(secret), "日志含有 {secret}");
                assert!(!run.stderr.contains(secret), "标准错误含有 {secret}");
            }
        }
    }

    fn all(ssh: &str, database: &str) -> [Vec<String>; 2] {
        [vec![ssh.to_string()], vec![database.to_string()]]
    }

    #[test]
    fn a_new_connection_opens_once_by_id_with_the_saved_credentials() {
        run(
            "a_new_connection_opens_once_by_id_with_the_saved_credentials",
            || async {
                let workspace = Workspace::new().await;
                let id = workspace.save_new(workspace.new_input()).await;
                let conn_id = workspace.connect(&id).await.unwrap();
                assert_eq!(workspace.received(), all(SSH_PASSWORD, SAVED[0]));
                assert_eq!(workspace.open_connections().await, 1);
                assert!(workspace.ping(&conn_id).await);
                assert_eq!(workspace.list().await.as_array().unwrap().len(), 1);

                let unchanged = workspace.reconnect(&conn_id, true).await.unwrap();
                assert_eq!(unchanged["change"], "none");
                assert_eq!(unchanged["reconnected"], false);
                assert_eq!(workspace.received(), [vec![], Vec::<String>::new()]);
                workspace
            },
        );
    }

    #[test]
    fn testing_uses_saved_credentials_until_they_are_replaced() {
        run(
            "testing_uses_saved_credentials_until_they_are_replaced",
            || async {
                let workspace = Workspace::new().await;
                let id = workspace.save_new(workspace.new_input()).await;
                let edit = |secrets| workspace.input(Some(&id), secrets);

                let kept = workspace.test(edit([keep(), keep(), keep()])).await;
                assert_eq!(kept.unwrap()["success"], true);
                assert_eq!(workspace.received(), all(SSH_PASSWORD, SAVED[0]));

                let replaced = workspace.test(edit([set(NEW), keep(), keep()])).await;
                assert_eq!(replaced.unwrap()["success"], true);
                assert_eq!(workspace.received(), all(SSH_PASSWORD, NEW));

                let wrong = workspace.test(edit([keep(), keep(), set(NEW)])).await;
                let wrong = wrong.unwrap();
                assert_eq!(wrong["success"], false);
                assert!(wrong["message"].as_str().unwrap().contains("PKCS#12"));

                // 测试不会改动已保存的凭据。
                workspace.received();
                workspace.connect(&id).await.unwrap();
                assert_eq!(workspace.received(), all(SSH_PASSWORD, SAVED[0]));
                workspace
            },
        );
    }

    #[test]
    fn changing_any_single_password_reconnects_with_the_new_one() {
        run(
            "changing_any_single_password_reconnects_with_the_new_one",
            || async {
                let workspace = Workspace::new().await;
                let id = workspace.save_new(workspace.new_input()).await;
                let conn_id = workspace.connect(&id).await.unwrap();
                workspace.received();
                let save = |secrets| workspace.save(workspace.input(Some(&id), secrets));

                let saved = save([set(NEW), keep(), keep()]).await.unwrap();
                assert_eq!(saved["needs_reconnect"], true);
                let result = workspace.reconnect(&conn_id, false).await.unwrap();
                assert_eq!(result["change"], "settings");
                assert_eq!(result["reconnected"], true);
                assert_eq!(workspace.received(), all(SSH_PASSWORD, NEW));

                // 错误的 SSH 密码确实发给了跳板机；失败后原连接继续可用。
                let saved = save([keep(), set(NEW), keep()]).await.unwrap();
                assert_eq!(saved["needs_reconnect"], true);
                assert!(workspace.reconnect(&conn_id, false).await.is_err());
                assert_eq!(workspace.received(), [vec![NEW.to_string()], vec![]]);
                assert!(workspace.ping(&conn_id).await);

                let saved = save([keep(), set(SSH_PASSWORD), set(NEW)]).await.unwrap();
                assert_eq!(saved["needs_reconnect"], true);
                let error = workspace.reconnect(&conn_id, false).await.unwrap_err();
                assert!(error.contains("PKCS#12"), "{error}");
                assert!(workspace.ping(&conn_id).await);

                let saved = save([keep(), keep(), set(PKCS12_PASSWORD)]).await.unwrap();
                assert_eq!(saved["needs_reconnect"], false);
                assert_eq!(workspace.open_connections().await, 1);
                workspace
            },
        );
    }

    #[test]
    fn another_target_is_only_opened_when_allowed() {
        run("another_target_is_only_opened_when_allowed", || async {
            let workspace = Workspace::new().await;
            let id = workspace.save_new(workspace.new_input()).await;
            let conn_id = workspace.connect(&id).await.unwrap();
            workspace.received();
            let mut moved = workspace.input(Some(&id), [keep(), keep(), keep()]);
            moved.database = Some("other".into());
            workspace.save(moved).await.unwrap();

            let refused = workspace.reconnect(&conn_id, false).await.unwrap();
            assert_eq!(refused["change"], "target");
            assert_eq!(refused["reconnected"], false);
            assert_eq!(workspace.received(), [vec![], Vec::<String>::new()]);

            let allowed = workspace.reconnect(&conn_id, true).await.unwrap();
            assert_eq!(allowed["reconnected"], true);
            assert_eq!(allowed["config"]["database"], "other");
            assert_eq!(workspace.received(), all(SSH_PASSWORD, SAVED[0]));
            workspace
        });
    }

    #[test]
    fn unknown_ids_are_reported_and_leave_the_file_untouched() {
        run(
            "unknown_ids_are_reported_and_leave_the_file_untouched",
            || async {
                let workspace = Workspace::new().await;
                let id = workspace.save_new(workspace.new_input()).await;
                let conn_id = workspace.connect(&id).await.unwrap();
                workspace.received();
                let file = get_connections_file(workspace.app.handle()).unwrap();
                assert!(file.starts_with(workspace.home.path()));
                let before = std::fs::read(&file).unwrap();
                let stale = || workspace.input(Some("gone"), [keep(), keep(), keep()]);

                for error in [
                    workspace.save(stale()).await.unwrap_err(),
                    workspace.test(stale()).await.unwrap_err(),
                    workspace.connect("gone").await.unwrap_err(),
                ] {
                    assert!(error.contains("连接配置不存在"), "{error}");
                }
                assert!(workspace.reconnect("gone", true).await.is_err());
                assert_eq!(std::fs::read(&file).unwrap(), before);
                assert_eq!(workspace.received(), [vec![], Vec::<String>::new()]);

                delete_saved_connection_for_test(workspace.app.handle(), &id);
                let error = workspace.reconnect(&conn_id, true).await.unwrap_err();
                assert!(error.contains("连接配置不存在"), "{error}");
                workspace
            },
        );
    }

    /// `delete_saved_connection` 只接受正式运行时，这里直接改写存储。
    fn delete_saved_connection_for_test(app: &AppHandle<MockRuntime>, id: &str) {
        let mut storage = load_connection_storage_internal(app).unwrap();
        storage
            .connections
            .retain(|saved| saved.id.as_deref() != Some(id));
        save_connection_storage_to_file(app, &storage).unwrap();
    }

    #[test]
    fn terminal_hosts_and_passwordless_sqlite_open_by_id() {
        run(
            "terminal_hosts_and_passwordless_sqlite_open_by_id",
            || async {
                let workspace = Workspace::new().await;
                let mut reused = workspace.input(None, [set(SAVED[0]), clear(), clear()]);
                reused.ssl_pkcs12_path = None;
                reused.ssh.as_mut().unwrap().terminal_ssh_connection_id = Some("term-1".into());
                let id = workspace.save_new(reused).await;
                workspace.connect(&id).await.unwrap();
                assert_eq!(workspace.received(), all(SSH_PASSWORD, SAVED[0]));
                let listed = workspace.list().await;
                assert_eq!(listed[0]["ssh"]["password"], "none");
                assert_eq!(listed[0]["ssh"]["terminal_ssh_connection_id"], "term-1");

                let path = workspace.home.path().join("app.db");
                std::fs::File::create(&path).unwrap();
                let sqlite = |id: Option<&str>, read_only| {
                    serde_json::from_value::<ConnectionInput>(json!({
                        "id": id, "name": "本地", "database_type": "sqlite",
                        "host": "", "port": 0, "username": "", "sqlite_path": path,
                        "password": clear(), "ssl_pkcs12_password": clear(),
                        "read_only": read_only,
                    }))
                    .unwrap()
                };
                let id = workspace.save_new(sqlite(None, false)).await;
                let tested = workspace.test(sqlite(Some(&id), false)).await.unwrap();
                assert_eq!(tested["success"], true);
                let conn_id = workspace.connect(&id).await.unwrap();
                let saved = workspace.save(sqlite(Some(&id), true)).await.unwrap();
                assert_eq!(saved["needs_reconnect"], true);
                let result = workspace.reconnect(&conn_id, false).await.unwrap();
                assert_eq!(result["change"], "read_only");
                assert_eq!(result["reconnected"], true);
                workspace
            },
        );
    }
}
