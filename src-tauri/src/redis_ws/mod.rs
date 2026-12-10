use std::{path::PathBuf, sync::Arc};

use tauri::Manager;

pub mod commands;
pub mod domain;
pub mod error;
pub mod persistence;
pub mod redis;
pub mod terminal_ssh;

use persistence::{
    CredentialVault, JsonProfileRepository, NoopSecretStore, ProfileRepository, SecretStore,
    SharedMasterVaultKeyStore, SystemVaultKeyStore,
};

pub struct RedisAppState {
    pub(crate) analysis_tasks: redis::analysis_tasks::AnalysisTaskManager,
    pub(crate) bulk_tasks: redis::bulk_tasks::BulkTaskManager,
    pub(crate) profiles: Arc<dyn ProfileRepository>,
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) ssh_host_keys: Arc<persistence::SshHostKeyStore>,
    pub(crate) redis: redis::RedisService,
    pub(crate) cli: redis::CliManager,
    pub(crate) data_dir: PathBuf,
    pub(crate) analysis_history: persistence::analysis_history::AnalysisHistoryStore,
}

pub(crate) type AppState = RedisAppState;

impl RedisAppState {
    pub fn new(profiles: Arc<dyn ProfileRepository>, secrets: Arc<dyn SecretStore>) -> Self {
        Self::with_data_dir(profiles, secrets, PathBuf::from("."))
    }

    pub fn with_data_dir(
        profiles: Arc<dyn ProfileRepository>,
        secrets: Arc<dyn SecretStore>,
        data_dir: PathBuf,
    ) -> Self {
        Self::with_data_dir_and_integrations(profiles, secrets, data_dir, None, None)
    }

    pub fn with_data_dir_and_integrations(
        profiles: Arc<dyn ProfileRepository>,
        secrets: Arc<dyn SecretStore>,
        data_dir: PathBuf,
        shared_known_hosts: Option<PathBuf>,
        terminal_ssh: Option<Arc<dyn terminal_ssh::TerminalSshResolver>>,
    ) -> Self {
        let ssh_host_keys = Arc::new(match shared_known_hosts {
            Some(shared) => persistence::SshHostKeyStore::with_shared_known_hosts(
                data_dir.join("known_hosts"),
                shared,
            ),
            None => persistence::SshHostKeyStore::new(data_dir.join("known_hosts")),
        });
        let mut redis_service = redis::RedisService::with_ssh_host_keys(
            profiles.clone(),
            secrets.clone(),
            ssh_host_keys.clone(),
        );
        if let Some(resolver) = terminal_ssh {
            redis_service = redis_service.with_terminal_ssh(resolver);
        }
        Self {
            analysis_tasks: redis::analysis_tasks::AnalysisTaskManager::default(),
            bulk_tasks: redis::bulk_tasks::BulkTaskManager::default(),
            redis: redis_service,
            cli: redis::CliManager::new(),
            analysis_history: persistence::analysis_history::AnalysisHistoryStore::new(
                data_dir.join("analysis-history.json"),
            ),
            profiles,
            secrets,
            ssh_host_keys,
            data_dir,
        }
    }
}

pub fn init_redis_state(
    app_handle: &tauri::AppHandle,
    master_key: &Arc<crate::master_key::MasterKeyProvider>,
) -> Result<(), Box<dyn std::error::Error>> {
    let app_data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法确定 Connect Studio 应用数据目录: {e}"))?;
    let redis_data_dir = app_data_dir.join("redis");
    persistence::prepare_sensitive_storage(&redis_data_dir)
        .map_err(|e| format!("初始化 Redis 私密存储目录失败: {e}"))?;
    let profiles: Arc<dyn ProfileRepository> = Arc::new(JsonProfileRepository::new(
        redis_data_dir.join("connections.json"),
    ));
    let secrets: Arc<dyn SecretStore> = Arc::new(CredentialVault::with_legacy_keys(
        redis_data_dir.join("connection-secrets.json"),
        Arc::new(SharedMasterVaultKeyStore::new(Arc::clone(master_key))),
        Arc::new(SystemVaultKeyStore),
        Arc::new(NoopSecretStore),
    ));
    let shared_known_hosts = app_data_dir.join("known_hosts");
    let resolver = terminal_ssh::app_handle_resolver(app_handle.clone());
    app_handle.manage(RedisAppState::with_data_dir_and_integrations(
        profiles,
        secrets,
        redis_data_dir,
        Some(shared_known_hosts),
        Some(resolver),
    ));
    Ok(())
}
