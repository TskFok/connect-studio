use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use tauri::Manager;

use crate::shared::master_key::MasterKeyProvider;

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

const VAULT_FILE_NAME: &str = "connection-secrets.json";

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
        let terminal_known_hosts = data_dir.join("terminal_known_hosts");
        Self::with_data_dir_and_integrations(
            profiles,
            secrets,
            data_dir,
            terminal_known_hosts,
            None,
        )
    }

    pub(crate) fn with_data_dir_and_integrations(
        profiles: Arc<dyn ProfileRepository>,
        secrets: Arc<dyn SecretStore>,
        data_dir: PathBuf,
        terminal_known_hosts: PathBuf,
        terminal_ssh: Option<Arc<dyn terminal_ssh::TerminalSshResolver>>,
    ) -> Self {
        let ssh_host_keys = Arc::new(persistence::SshHostKeyStore::new(
            data_dir.join("known_hosts"),
            terminal_known_hosts,
        ));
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

pub(crate) fn require_existing_master_key(
    app_data_dir: &Path,
    master_key: &MasterKeyProvider,
) -> Result<(), Box<dyn std::error::Error>> {
    // Terminal 数据库首次初始化时可以创建主密钥，已有 v2 金库时先确认原密钥存在。
    let vault_path = app_data_dir.join("redis").join(VAULT_FILE_NAME);
    if CredentialVault::requires_existing_key(&vault_path)
        .map_err(|e| format!("读取 Redis 凭据金库失败: {e}"))?
    {
        master_key.load_master_key(false)?;
    }
    Ok(())
}

pub fn init_redis_state(
    app_handle: &tauri::AppHandle,
    master_key: &Arc<MasterKeyProvider>,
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
    let vault = CredentialVault::new(
        redis_data_dir.join(VAULT_FILE_NAME),
        Arc::new(SharedMasterVaultKeyStore::new(Arc::clone(master_key))),
        Arc::new(NoopSecretStore),
    );
    vault
        .initialize(&SystemVaultKeyStore)
        .map_err(|_| "初始化 Redis 凭据金库失败，请检查系统钥匙串及金库文件后重新启动")?;
    let terminal_known_hosts = crate::terminal::ssh::known_hosts::app_known_hosts_path(app_handle)?;
    let resolver = terminal_ssh::app_handle_resolver(app_handle.clone());
    app_handle.manage(RedisAppState::with_data_dir_and_integrations(
        profiles,
        Arc::new(vault),
        redis_data_dir,
        terminal_known_hosts,
        Some(resolver),
    ));
    Ok(())
}
