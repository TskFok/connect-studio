//! 启动初始化：逐个初始化工作台，失败的工作台单独停用并提示用户，其余照常运行。
//!
//! 主密钥是各工作台共用的前置条件。启动阶段结束时仍不可用的主密钥会在本次运行内固定为失败，
//! 避免保持可用的工作台另行生成主密钥，覆盖用户仍可恢复的原密钥。

use std::path::Path;
use std::sync::Arc;

use rusqlite::Connection;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::{
    api_store, api_vault, db_ws, es, redis_ws,
    shared::{
        master_key::{MasterKeyError, MasterKeyProvider},
        terminal_hosts::TerminalHosts,
    },
    terminal::{
        self,
        commands::{settings, wallpaper},
        db::Database,
    },
};

/// 取值与前端 `WorkspaceId` 一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub(crate) enum StartupWorkspace {
    Term,
    Db,
    Redis,
    Es,
    Api,
}

impl StartupWorkspace {
    const ALL: [Self; 5] = [Self::Term, Self::Db, Self::Redis, Self::Es, Self::Api];

    fn label(self) -> &'static str {
        match self {
            Self::Term => "终端",
            Self::Db => "数据库",
            Self::Redis => "Redis",
            Self::Es => "Elasticsearch",
            Self::Api => "接口",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct StartupFailure {
    workspace: StartupWorkspace,
    message: String,
}

/// 本次启动中未能初始化的工作台，启动后不再变化。
pub(crate) struct StartupReport(Vec<StartupFailure>);

impl StartupReport {
    fn from_results(
        results: impl IntoIterator<Item = (StartupWorkspace, Result<(), String>)>,
    ) -> Self {
        Self(
            results
                .into_iter()
                .filter_map(|(workspace, result)| {
                    let message = result.err()?;
                    log::error!("{}工作台启动失败: {message}", workspace.label());
                    Some(StartupFailure { workspace, message })
                })
                .collect(),
        )
    }

    fn labels(&self) -> String {
        join_labels(self.0.iter())
    }

    /// 错误框正文；没有失败时返回 `None`。原因相同的工作台合并展示。
    fn dialog_message(&self) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        let mut reasons: Vec<&str> = Vec::new();
        for failure in &self.0 {
            if !reasons.contains(&failure.message.as_str()) {
                reasons.push(&failure.message);
            }
        }
        let details = reasons.into_iter().map(|reason| {
            let labels = join_labels(self.0.iter().filter(|failure| failure.message == reason));
            format!("{labels}：\n{reason}")
        });
        let summary = if self.0.len() == StartupWorkspace::ALL.len() {
            "所有工作台均未能启动，已保存的数据不会被改动。"
        } else {
            "以下工作台未能启动，已暂时停用，其余工作台可继续使用。"
        };
        Some(
            std::iter::once(summary.to_owned())
                .chain(details)
                .collect::<Vec<_>>()
                .join("\n\n"),
        )
    }

    /// 整体备份需要读写全部工作台，有工作台停用时不能执行。
    pub(crate) fn require_all_workspaces(&self) -> Result<(), String> {
        if self.0.is_empty() {
            return Ok(());
        }
        Err(format!(
            "{}工作台未能启动，整体备份需要全部工作台可用。请解决启动问题并重新启动后再试。",
            self.labels()
        ))
    }
}

fn join_labels<'a>(failures: impl Iterator<Item = &'a StartupFailure>) -> String {
    failures
        .map(|failure| failure.workspace.label())
        .collect::<Vec<_>>()
        .join("、")
}

/// 前端据此停用对应工作台并展示原因。
#[tauri::command]
pub(crate) fn get_startup_failures(report: State<'_, StartupReport>) -> Vec<StartupFailure> {
    report.0.clone()
}

/// 准备主密钥并打开终端库，返回终端库与主密钥各自的结果。
///
/// 只有终端库首次初始化可以创建主密钥；已有数据依赖原密钥时一律不创建。
fn open_credentials(
    app_data_dir: &Path,
    master_key: &MasterKeyProvider,
) -> (Result<Connection, String>, Result<(), MasterKeyError>) {
    let prepared = match master_key.load_master_key(false) {
        Ok(_) => Ok(()),
        Err(MasterKeyError::MissingKey)
            if redis_ws::require_existing_master_key(app_data_dir, master_key).is_ok() =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    };
    let terminal = match prepared {
        Ok(()) => {
            terminal::db::open_database(app_data_dir, master_key).map_err(|error| error.to_string())
        }
        Err(error) => Err(error.to_string()),
    };
    // 终端库损坏不影响已有主密钥；重新确认后，其余工作台仍可启动。
    let key = prepared.and_then(|()| master_key.load_master_key(false).map(|_| ()));
    if let Err(error) = key {
        master_key.disable(error);
    }
    (terminal, key)
}

fn initialize_workspaces(
    app: &AppHandle,
    terminal_hosts: &Arc<dyn TerminalHosts>,
) -> StartupReport {
    let app_data_dir = match app.path().app_data_dir() {
        Ok(dir) => dir,
        Err(error) => {
            let message = format!("无法确定 Connect Studio 应用数据目录: {error}");
            return StartupReport::from_results(
                StartupWorkspace::ALL.map(|workspace| (workspace, Err(message.clone()))),
            );
        }
    };
    let master_key = Arc::new(MasterKeyProvider::system());
    let (terminal, key) = open_credentials(&app_data_dir, &master_key);
    let with_key = |init: &dyn Fn() -> Result<(), Box<dyn std::error::Error>>| {
        key.map_err(|error| error.to_string())
            .and_then(|()| init().map_err(|error| error.to_string()))
    };

    let terminal = terminal.map(|conn| {
        app.manage(Database(parking_lot::Mutex::new(conn)));
        wallpaper::migrate_legacy_wallpaper(app);
    });
    let api = with_key(&|| {
        let vault = api_vault::ApiVault::new(&master_key)?;
        app.manage(api_store::ApiStore::new(
            api_store::database_path(app)?,
            vault.clone(),
        ));
        app.manage(vault);
        Ok(())
    });
    // 数据库连接文件整体加密，没有主密钥时无法读取或保存任何连接。
    let db = with_key(&|| db_ws::init_db_state(app, &master_key, terminal_hosts));
    let redis = with_key(&|| redis_ws::init_redis_state(app, &master_key, terminal_hosts));
    // ES 只有凭据依赖主密钥，不可用时由工作台自行提示，匿名连接与本地请求仍可使用。
    let es = es::init_es_vault(app, &master_key).map_err(|error| error.to_string());

    StartupReport::from_results([
        (StartupWorkspace::Term, terminal),
        (StartupWorkspace::Db, db),
        (StartupWorkspace::Redis, redis),
        (StartupWorkspace::Es, es),
        (StartupWorkspace::Api, api),
    ])
}

/// 初始化全部工作台并登记结果；单个工作台失败不会中断应用启动。
pub(crate) fn initialize(app: &AppHandle) {
    // ES 命令直接读取该状态，必须先于可能提前返回的工作台初始化登记。
    let terminal_hosts = terminal::tunnel_host::provider(app);
    app.manage(Arc::clone(&terminal_hosts));
    app.manage(initialize_workspaces(app, &terminal_hosts));
    let capture_on = app
        .try_state::<Database>()
        .is_some_and(|db| settings::read_diagnostic_logging_enabled(&db.0.lock()));
    terminal::diagnostic::init(app, 2500, capture_on);
}

/// 有工作台未能启动时弹出原生错误框。需在事件循环就绪后调用。
pub(crate) fn show_failures(app: &AppHandle) {
    let Some(message) = app
        .try_state::<StartupReport>()
        .and_then(|report| report.dialog_message())
    else {
        return;
    };
    let dialog = app
        .dialog()
        .message(message)
        .title("Connect Studio 启动异常")
        .kind(MessageDialogKind::Error)
        .buttons(MessageDialogButtons::OkCustom("知道了".into()));
    #[cfg(desktop)]
    let dialog = match app.get_webview_window("main") {
        Some(window) => dialog.parent(&window),
        None => dialog,
    };
    dialog.show(|_| {});
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::master_key::{test_support::MemoryMasterKeyStore, KeyDomain, KEY_BYTES};
    use std::sync::atomic::Ordering;

    fn provider(store: MemoryMasterKeyStore) -> (Arc<MemoryMasterKeyStore>, MasterKeyProvider) {
        let store = Arc::new(store);
        (store.clone(), MasterKeyProvider::new(store))
    }

    fn failure(
        workspace: StartupWorkspace,
        message: &str,
    ) -> (StartupWorkspace, Result<(), String>) {
        (workspace, Err(message.to_owned()))
    }

    #[test]
    fn first_launch_creates_master_key_once() {
        let dir = tempfile::tempdir().unwrap();
        let (store, provider) = provider(MemoryMasterKeyStore::default());

        let (terminal, key) = open_credentials(dir.path(), &provider);

        assert!(terminal.is_ok());
        assert_eq!(key, Ok(()));
        assert_eq!(store.set_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn unavailable_keychain_is_asked_once_and_stays_failed() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = MemoryMasterKeyStore::default();
        store.fail_get = true;
        let (store, provider) = provider(store);

        let (terminal, key) = open_credentials(dir.path(), &provider);

        assert!(terminal.unwrap_err().contains("请解锁系统钥匙串"));
        assert_eq!(key, Err(MasterKeyError::StoreUnavailable));
        // ES 等仍在运行的工作台再次取用密钥时，既不重复弹出授权，也不会创建新密钥。
        assert_eq!(
            provider.derive_key(KeyDomain::EsVault, true),
            Err(MasterKeyError::StoreUnavailable)
        );
        assert_eq!(store.get_calls.load(Ordering::SeqCst), 1);
        assert_eq!(store.set_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn corrupted_terminal_database_keeps_existing_key_usable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("terminal.db");
        let garbage = vec![b'x'; 8192];
        std::fs::write(&path, &garbage).unwrap();
        let (_, provider) = provider(MemoryMasterKeyStore::with_key(vec![5; KEY_BYTES]));

        let (terminal, key) = open_credentials(dir.path(), &provider);

        assert!(terminal.unwrap_err().contains("终端数据库"));
        assert_eq!(key, Ok(()));
        assert!(provider.derive_key(KeyDomain::DbVault, false).is_ok());
        assert_eq!(std::fs::read(&path).unwrap(), garbage);
    }

    #[test]
    fn lost_key_is_never_replaced_while_encrypted_data_exists() {
        // 终端库已由原密钥加密，之后钥匙串条目丢失。
        let encrypted_terminal = tempfile::tempdir().unwrap();
        let (_, original) = provider(MemoryMasterKeyStore::with_key(vec![5; KEY_BYTES]));
        open_credentials(encrypted_terminal.path(), &original)
            .0
            .unwrap();
        // 终端库是全新的，但 Redis 金库无法确认是否依赖原密钥。
        let unreadable_redis = tempfile::tempdir().unwrap();
        std::fs::create_dir(unreadable_redis.path().join("redis")).unwrap();
        std::fs::write(
            unreadable_redis
                .path()
                .join("redis/connection-secrets.json"),
            "{",
        )
        .unwrap();

        for dir in [encrypted_terminal, unreadable_redis] {
            let (store, provider) = provider(MemoryMasterKeyStore::default());
            let (terminal, key) = open_credentials(dir.path(), &provider);
            assert!(terminal.is_err());
            assert_eq!(key, Err(MasterKeyError::MissingKey));
            assert_eq!(
                provider.derive_key(KeyDomain::EsVault, true),
                Err(MasterKeyError::MissingKey)
            );
            assert_eq!(store.stored_key(), None);
        }
    }

    #[test]
    fn startup_failure_reaches_log_file() {
        let Some(run) = crate::shared::logging::test_support::run_isolated(
            "startup::tests::startup_failure_reaches_log_file",
            || {
                let dir = tempfile::tempdir().unwrap();
                std::fs::write(dir.path().join("terminal.db"), vec![b'x'; 8192]).unwrap();
                let (_, provider) = provider(MemoryMasterKeyStore::with_key(vec![5; KEY_BYTES]));
                let (terminal, _) = open_credentials(dir.path(), &provider);
                StartupReport::from_results([(StartupWorkspace::Term, terminal.map(|_| ()))]);
            },
        ) else {
            return;
        };
        assert!(run.success, "{}", run.stderr);
        assert!(
            run.log.contains("终端工作台启动失败: ") && run.log.contains("终端数据库"),
            "{}",
            run.log
        );
    }

    #[test]
    fn dialog_groups_workspaces_by_reason() {
        let ok = StartupReport::from_results([(StartupWorkspace::Term, Ok(()))]);
        assert_eq!(ok.dialog_message(), None);
        assert_eq!(ok.require_all_workspaces(), Ok(()));

        let partial = StartupReport::from_results([
            failure(StartupWorkspace::Term, "钥匙串不可用"),
            failure(StartupWorkspace::Redis, "金库损坏"),
            (StartupWorkspace::Es, Ok(())),
            failure(StartupWorkspace::Api, "钥匙串不可用"),
        ]);
        assert_eq!(
            partial.dialog_message().unwrap(),
            "以下工作台未能启动，已暂时停用，其余工作台可继续使用。\n\n\
             终端、接口：\n钥匙串不可用\n\nRedis：\n金库损坏"
        );
        assert!(partial
            .require_all_workspaces()
            .unwrap_err()
            .starts_with("终端、Redis、接口工作台未能启动"));

        let all = StartupReport::from_results(
            StartupWorkspace::ALL.map(|workspace| failure(workspace, "目录不可用")),
        );
        assert!(all
            .dialog_message()
            .unwrap()
            .starts_with("所有工作台均未能启动"));
    }
}
