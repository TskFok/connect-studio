//! 在真实的本地存储上执行整体导出与还原，检查五个工作台的写入与失败恢复。
//!
//! 应用数据目录由环境变量决定，因此每个测试在独立进程中运行，并把主目录指向临时目录。
//! Windows 的数据目录不受环境变量影响，无法隔离，不在该平台运行。

use super::*;
use crate::{
    api_ws::{
        store::{self as api_store, ApiStore},
        vault::ApiVault,
    },
    db_ws::crypto,
    es::{EsConnectionStore, EsSecretsVault},
    redis_ws::{
        domain::ConnectionProfile,
        error::AppError,
        persistence::{
            CredentialVault, JsonProfileRepository, MemoryKeys, NoopSecretStore, ProfileRepository,
        },
        RedisAppState,
    },
    shared::{
        logging::test_support::run_isolated,
        master_key::{test_support::MemoryMasterKeyStore, MasterKeyProvider},
    },
    terminal::db::Database,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tauri::test::MockRuntime;

/// 前若干次保存在写入后报错。
struct FailingProfiles {
    inner: JsonProfileRepository,
    failures: Arc<AtomicUsize>,
}

impl ProfileRepository for FailingProfiles {
    fn load(&self) -> Result<Vec<ConnectionProfile>, AppError> {
        self.inner.load()
    }

    fn save(&self, profiles: &[ConnectionProfile]) -> Result<(), AppError> {
        self.inner.save(profiles)?;
        if self.failures.load(Ordering::SeqCst) == 0 {
            return Ok(());
        }
        self.failures.fetch_sub(1, Ordering::SeqCst);
        Err(AppError::PersistenceFailed)
    }
}

struct Studio {
    app: tauri::App<MockRuntime>,
    data_dir: PathBuf,
    profile_failures: Arc<AtomicUsize>,
    _home: tempfile::TempDir,
}

impl Studio {
    /// 只能在独立进程中调用：会改写环境变量和数据库工作台的全局主密钥。
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        for name in ["HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME"] {
            std::env::set_var(name, home.path());
        }
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().identifier = "connect-studio-backup-test".into();
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_store::Builder::default().build())
            .build(context)
            .unwrap();
        let data_dir = app.path().app_data_dir().unwrap();
        assert!(data_dir.starts_with(home.path()));

        let master_key = Arc::new(MasterKeyProvider::new(Arc::new(
            MemoryMasterKeyStore::with_key(vec![9; 32]),
        )));
        let terminal = crate::terminal::db::open_database(&data_dir, &master_key).unwrap();
        app.manage(Database(Mutex::new(terminal)));
        let vault = ApiVault::new(&master_key).unwrap();
        app.manage(ApiStore::new(
            app.path()
                .app_config_dir()
                .unwrap()
                .join("connect-studio.db"),
            vault.clone(),
        ));
        app.manage(vault);
        tauri::async_runtime::block_on(api_store::api_init(app.state())).unwrap();
        crypto::init_master_key(Arc::clone(&master_key));
        let redis_dir = data_dir.join("redis");
        let profile_failures = Arc::new(AtomicUsize::new(0));
        app.manage(RedisAppState::with_data_dir(
            Arc::new(FailingProfiles {
                inner: JsonProfileRepository::new(redis_dir.join("connections.json")),
                failures: Arc::clone(&profile_failures),
            }),
            Arc::new(CredentialVault::new(
                redis_dir.join("connection-secrets.json"),
                Arc::new(MemoryKeys::new(4)),
                Arc::new(NoopSecretStore),
            )),
            redis_dir,
        ));
        app.manage(EsConnectionStore::new(&data_dir));
        app.manage(EsSecretsVault::without_legacy_keychain(
            data_dir.join("es/secrets-vault.json"),
            master_key,
        ));
        Self {
            app,
            data_dir,
            profile_failures,
            _home: home,
        }
    }

    fn restore(&self, content: &Value, mode: Mode) -> Result<Vec<String>, String> {
        let mut backup: Backup = serde_json::from_value(content.clone()).unwrap();
        backup.remap(mode)?;
        restore(self.app.handle(), backup, mode)
    }

    /// 重新导出的备份内容，不含导出时间。
    fn exported(&self) -> Value {
        let mut content = serde_json::to_value(snapshot(self.app.handle()).unwrap()).unwrap();
        content["exported_at"] = json!(1);
        content
    }

    fn es_file(&self, name: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.data_dir.join(name)).unwrap()).unwrap()
    }

    /// 备份内容，以及不在备份中的 ES 草稿等本地状态。
    fn state(&self) -> [Value; 4] {
        [
            self.exported(),
            self.es_file("cs-es-store.json"),
            self.es_file("cs-es-hot.json"),
            self.es_file("es/connections.json"),
        ]
    }

    fn fail_commit(&self, fail: bool) {
        let database = self.app.state::<Database>();
        let hook = fail.then_some(|| true);
        database.0.lock().commit_hook(hook).unwrap();
    }
}

fn content() -> Value {
    serde_json::from_str(include_str!("fixtures/v1.0.1-content.json")).unwrap()
}

/// 与 `content` 的 ID 部分相同、内容不同，用于检查还原前的数据。
fn other_content() -> Value {
    let mut other = content();
    other["terminal"]["connections"][0]["name"] = json!("本机主机");
    other["database"]["connections"][0]["password"] = json!("local-password");
    other["database"]["connections"][1]["id"] = json!("db-local");
    other["redis"]["profiles"][2]["id"] = json!("redis-local");
    other["redis"]["secrets"]["redis-tls"]["password"] = json!("local-password");
    other["elasticsearch"]["connections"][0]["name"] = json!("本机搜索");
    other["elasticsearch"]["secrets"]["ai:api-key"] = json!("local-ai-key");
    other["elasticsearch"]["aiSettings"]["model"] = json!("local");
    other["api"]["projects"][0]["name"] = json!("本机项目");
    other
}

fn length(value: &Value, path: &str) -> usize {
    value.pointer(path).unwrap().as_array().unwrap().len()
}

const LISTS: [&str; 10] = [
    "/terminal/groups",
    "/terminal/connections",
    "/database/groups",
    "/database/connections",
    "/redis/profiles",
    "/elasticsearch/connections",
    "/elasticsearch/sshProfiles",
    "/elasticsearch/requests",
    "/api/projects",
    "/api/favorites",
];

fn run(test: &str, body: impl FnOnce(Studio)) {
    let name = format!("backup::restore_tests::{test}");
    let finished = format!("{name} 执行完毕");
    let run = run_isolated(&name, || {
        body(Studio::new());
        log::error!("{finished}");
    });
    if let Some(run) = run {
        assert!(run.success, "{}", run.stderr);
        // 测试名与实际不符时，子进程不会执行任何测试，但同样返回成功。
        assert!(run.log.contains(&finished), "{name} 未执行");
    }
}

#[test]
fn replace_round_trips_every_workspace() {
    run("replace_round_trips_every_workspace", |studio| {
        assert!(studio
            .restore(&content(), Mode::Replace)
            .unwrap()
            .is_empty());
        assert_eq!(studio.exported(), content());

        // 覆盖时清除本机数据，包括不在备份中的草稿。
        let hot = studio.es_file("cs-es-hot.json");
        assert_eq!(
            hot["app-state-hot-v2"],
            json!({ "currentConnectionId": "es-bearer", "drafts": {} })
        );
        let old_ids = studio.restore(&other_content(), Mode::Replace).unwrap();
        assert_eq!(old_ids, ["redis-tls", "redis-sentinel", "redis-cluster"]);
        let mut exported = studio.exported();
        // 接口记录每次还原都分配新的 ID。
        assert_eq!(exported["api"]["projects"][0]["id"], 3);
        exported["api"] = Value::Null;
        let mut expected = other_content();
        expected["api"] = Value::Null;
        assert_eq!(exported, expected);
    });
}

#[test]
fn merge_keeps_existing_records_first_and_local_ai_settings() {
    run(
        "merge_keeps_existing_records_first_and_local_ai_settings",
        |studio| {
            studio.restore(&other_content(), Mode::Replace).unwrap();
            let before = studio.exported();
            studio.restore(&content(), Mode::Merge).unwrap();
            // 导出时会检查全部引用，因此引用关系已经得到验证。
            let after = studio.exported();
            for list in LISTS {
                let count = length(&before, list);
                assert_eq!(length(&after, list), count + length(&content(), list));
                for index in 0..count {
                    let item = format!("{list}/{index}");
                    assert_eq!(after.pointer(&item), before.pointer(&item), "{item}");
                }
            }
            let (old, new) = (&before["elasticsearch"], &after["elasticsearch"]);
            assert_eq!(old["aiSettings"], new["aiSettings"]);
            for (key, value) in old["secrets"].as_object().unwrap() {
                assert_eq!(&new["secrets"][key], value, "{key}");
            }
            assert_eq!(new["secrets"].as_object().unwrap().len(), 12);
            for (id, secret) in before["redis"]["secrets"].as_object().unwrap() {
                assert_eq!(&after["redis"]["secrets"][id], secret, "{id}");
            }
            assert_eq!(after["redis"]["secrets"].as_object().unwrap().len(), 4);
        },
    );
}

#[test]
fn failed_commit_restores_every_workspace() {
    run("failed_commit_restores_every_workspace", |studio| {
        studio.restore(&other_content(), Mode::Replace).unwrap();
        let before = studio.state();
        for mode in [Mode::Merge, Mode::Replace] {
            // 提交是最后一步，此时其他存储都已写入。
            studio.fail_commit(true);
            let error = studio.restore(&content(), mode).unwrap_err();
            studio.fail_commit(false);
            assert!(error.starts_with("备份数据库操作失败："), "{error}");
            assert!(!error.contains("恢复原数据时出错"), "{error}");
            assert_eq!(studio.state(), before);
        }
        studio.restore(&content(), Mode::Merge).unwrap();
    });
}

#[test]
fn failed_redis_write_restores_the_stores_written_before_it() {
    run(
        "failed_redis_write_restores_the_stores_written_before_it",
        |studio| {
            studio.restore(&other_content(), Mode::Replace).unwrap();
            let before = studio.state();
            for mode in [Mode::Merge, Mode::Replace] {
                studio.profile_failures.store(1, Ordering::SeqCst);
                let error = studio.restore(&content(), mode).unwrap_err();
                assert!(error.starts_with("Redis 配置或凭据操作失败："), "{error}");
                assert!(!error.contains("恢复原数据时出错"), "{error}");
                assert_eq!(studio.state(), before);
            }

            // 某一处无法恢复时仍要恢复其余部分，并同时报告两个错误。
            studio.profile_failures.store(2, Ordering::SeqCst);
            let error = studio.restore(&content(), Mode::Replace).unwrap_err();
            assert_eq!(error.matches("Redis 配置或凭据操作失败：").count(), 2);
            assert!(error.contains("。恢复原数据时出错："), "{error}");
            assert_eq!(studio.exported()["database"], before[0]["database"]);
        },
    );
}
