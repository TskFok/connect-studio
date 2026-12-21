//! Redis 连接管理：RedisOperations 契约、RedisService 状态与构造、共享错误映射。

use std::{collections::HashMap, sync::Arc};

use tokio::sync::{Mutex, RwLock};

use crate::redis_ws::{
    domain::{
        AcknowledgeStreamPendingEntriesInput, AddVectorSetElementsInput, AggregateArrayInput,
        AnalyzeDatabaseInput, AppendArrayInput, AppendJsonArrayInput, ArrayKeyInput,
        ArrayMultiGetInput, ArrayRangeInput, ArrayScanInput, ClusterTopology, CommandDefinition,
        CommandExecutionItem, CommandResult, ConnectionInfo, ConnectionProfile, ConnectionTarget,
        CreateArrayInput, CreateKeyInput, CreateSearchIndexInput, CreateStreamConsumerGroupInput,
        CreateVectorSetInput, DatabaseAnalysisReport, DatabaseOverview, DeleteArrayElementsInput,
        DeleteArrayRangeInput, DeleteJsonPathInput, DeleteKeysInput,
        DeleteStreamConsumerGroupInput, DeleteStreamConsumerInput, DeleteVectorSetElementsInput,
        ExecuteCommandsInput, ExportKeysInput, ExportedKey, GetJsonPathInput,
        GetKeySearchIndexesInput, GetSlowLogsInput, GetStreamConsumerGroupsInput,
        GetStreamConsumersInput, GetStreamPendingEntriesInput, ImportKeysInput, InstanceDetails,
        InstanceOverview, JsonMutationResult, JsonPathValue, KeyInfo, KeyInfoInput,
        KeySearchIndexSummary, KeyValue, ListSearchIndexesResult, ModuleCapabilities,
        PublishPubSubInput, RenameKeyInput, ScanPage, SearchIndexInfo, SearchIndexInput,
        SearchQueryInput, SearchQueryResult, SelectDatabaseInput, SetArrayElementInput,
        SetJsonPathInput, SetKeyInput, SetKeyTtlInput, SetVectorSetAttributesInput, SlowLogConfig,
        SlowLogEntry, StreamConsumer, StreamConsumerGroup, StreamPendingEntry,
        UpdateSlowLogConfigInput, VectorSetElement, VectorSetElementInput, VectorSetKeyInput,
        VectorSetPage, VectorSetSummary, VectorSimilarityQueryInput, VectorSimilarityResult,
    },
    error::AppError,
    persistence::{ConnectionSecrets, ProfileRepository, SecretStore, SshHostKeyStore},
};

use crate::redis_ws::redis::{
    observability::{ProfilerManager, PubSubManager},
    routed_connection::{RoutedClient, RoutedConnection},
    ClusterNodeConnectionFactory,
};

mod client;
mod cluster_ops;
mod connection;
mod extra_ops;
mod key_io;
mod lifecycle;
mod module_capabilities;
mod operations;
mod tasks;
#[cfg(test)]
mod tests;
mod vector_set_ops;

pub use client::*;
use cluster_ops::*;
pub(crate) use key_io::*;
use module_capabilities::*;
use vector_set_ops::*;

const CLUSTER_NODE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

#[allow(async_fn_in_trait)]
pub trait RedisOperations: Send + Sync {
    async fn test_connection(
        &self,
        profile: &ConnectionProfile,
        secrets: &ConnectionSecrets,
    ) -> Result<ConnectionInfo, AppError>;
    async fn open_connection(&self, connection_id: &str) -> Result<ConnectionInfo, AppError>;
    async fn close_connection(&self, connection_id: &str) -> Result<(), AppError>;
    async fn get_slow_logs(&self, input: GetSlowLogsInput) -> Result<Vec<SlowLogEntry>, AppError>;
    async fn clear_slow_logs(&self, connection_id: &str) -> Result<(), AppError>;
    async fn get_slow_log_config(&self, connection_id: &str) -> Result<SlowLogConfig, AppError>;
    async fn update_slow_log_config(
        &self,
        input: UpdateSlowLogConfigInput,
    ) -> Result<SlowLogConfig, AppError>;
    async fn publish_pub_sub(&self, input: PublishPubSubInput) -> Result<u64, AppError>;
    async fn scan_keys(
        &self,
        input: crate::redis_ws::domain::ScanKeysInput,
    ) -> Result<ScanPage, AppError>;
    async fn get_key(
        &self,
        connection_id: &str,
        key: impl AsRef<[u8]> + Send + Sync,
    ) -> Result<KeyValue, AppError>;
    async fn create_array(&self, input: CreateArrayInput) -> Result<KeyValue, AppError>;
    async fn get_array_summary(
        &self,
        input: ArrayKeyInput,
    ) -> Result<crate::redis_ws::domain::ArraySummary, AppError>;
    async fn get_array_range(
        &self,
        input: ArrayRangeInput,
    ) -> Result<crate::redis_ws::domain::ArrayRange, AppError>;
    async fn scan_array(
        &self,
        input: ArrayScanInput,
    ) -> Result<crate::redis_ws::domain::ArrayScan, AppError>;
    async fn get_array_elements(
        &self,
        input: ArrayMultiGetInput,
    ) -> Result<Vec<Option<String>>, AppError>;
    async fn set_array_element(
        &self,
        input: SetArrayElementInput,
    ) -> Result<crate::redis_ws::domain::ArrayMutationResult, AppError>;
    async fn append_array_elements(
        &self,
        input: AppendArrayInput,
    ) -> Result<crate::redis_ws::domain::ArrayMutationResult, AppError>;
    async fn delete_array_elements(
        &self,
        input: DeleteArrayElementsInput,
    ) -> Result<crate::redis_ws::domain::ArrayMutationResult, AppError>;
    async fn delete_array_range(
        &self,
        input: DeleteArrayRangeInput,
    ) -> Result<crate::redis_ws::domain::ArrayMutationResult, AppError>;
    async fn search_array(
        &self,
        input: crate::redis_ws::domain::SearchArrayInput,
    ) -> Result<crate::redis_ws::domain::ArraySearchResult, AppError>;
    async fn aggregate_array(
        &self,
        input: AggregateArrayInput,
    ) -> Result<crate::redis_ws::domain::ArrayAggregateResult, AppError>;
    async fn create_vector_set(&self, input: CreateVectorSetInput) -> Result<KeyValue, AppError>;
    async fn add_vector_set_elements(
        &self,
        input: AddVectorSetElementsInput,
    ) -> Result<(), AppError>;
    async fn get_vector_set_summary(
        &self,
        input: VectorSetKeyInput,
    ) -> Result<VectorSetSummary, AppError>;
    async fn list_vector_set_elements(
        &self,
        input: crate::redis_ws::domain::ListVectorSetElementsInput,
    ) -> Result<VectorSetPage, AppError>;
    async fn get_vector_set_element(
        &self,
        input: VectorSetElementInput,
    ) -> Result<VectorSetElement, AppError>;
    async fn set_vector_set_attributes(
        &self,
        input: SetVectorSetAttributesInput,
    ) -> Result<VectorSetElement, AppError>;
    async fn delete_vector_set_attributes(
        &self,
        input: VectorSetElementInput,
    ) -> Result<(), AppError>;
    async fn delete_vector_set_elements(
        &self,
        input: DeleteVectorSetElementsInput,
    ) -> Result<u64, AppError>;
    async fn search_vector_set(
        &self,
        input: VectorSimilarityQueryInput,
    ) -> Result<VectorSimilarityResult, AppError>;
    async fn download_vector_embedding(
        &self,
        input: VectorSetElementInput,
    ) -> Result<String, AppError>;
    async fn get_module_capabilities(
        &self,
        connection_id: &str,
    ) -> Result<ModuleCapabilities, AppError>;
    async fn list_search_indexes(
        &self,
        connection_id: &str,
    ) -> Result<ListSearchIndexesResult, AppError>;
    async fn create_search_index(&self, input: CreateSearchIndexInput) -> Result<(), AppError>;
    async fn get_search_index(&self, input: SearchIndexInput) -> Result<SearchIndexInfo, AppError>;
    async fn delete_search_index(&self, input: SearchIndexInput) -> Result<(), AppError>;
    async fn search_keys(&self, input: SearchQueryInput) -> Result<SearchQueryResult, AppError>;
    async fn get_key_search_indexes(
        &self,
        input: GetKeySearchIndexesInput,
    ) -> Result<Vec<KeySearchIndexSummary>, AppError>;
    async fn get_json_path(&self, input: GetJsonPathInput) -> Result<JsonPathValue, AppError>;
    async fn set_json_path(&self, input: SetJsonPathInput) -> Result<JsonMutationResult, AppError>;
    async fn append_json_array(
        &self,
        input: AppendJsonArrayInput,
    ) -> Result<JsonMutationResult, AppError>;
    async fn delete_json_path(
        &self,
        input: DeleteJsonPathInput,
    ) -> Result<JsonMutationResult, AppError>;
    async fn set_key(&self, input: SetKeyInput) -> Result<KeyValue, AppError>;
    async fn create_key(&self, input: CreateKeyInput) -> Result<KeyValue, AppError>;
    async fn rename_key(&self, input: RenameKeyInput) -> Result<KeyValue, AppError>;
    async fn delete_key(
        &self,
        connection_id: &str,
        key: impl AsRef<[u8]> + Send + Sync,
    ) -> Result<(), AppError>;
    async fn delete_keys(&self, input: DeleteKeysInput) -> Result<u64, AppError>;
    async fn set_key_ttl(&self, input: SetKeyTtlInput) -> Result<i64, AppError>;
    async fn get_key_info(&self, input: KeyInfoInput) -> Result<KeyInfo, AppError>;
    async fn get_stream_consumer_groups(
        &self,
        input: GetStreamConsumerGroupsInput,
    ) -> Result<Vec<StreamConsumerGroup>, AppError>;
    async fn create_stream_consumer_group(
        &self,
        input: CreateStreamConsumerGroupInput,
    ) -> Result<(), AppError>;
    async fn delete_stream_consumer_group(
        &self,
        input: DeleteStreamConsumerGroupInput,
    ) -> Result<u64, AppError>;
    async fn get_stream_consumers(
        &self,
        input: GetStreamConsumersInput,
    ) -> Result<Vec<StreamConsumer>, AppError>;
    async fn get_stream_pending_entries(
        &self,
        input: GetStreamPendingEntriesInput,
    ) -> Result<Vec<StreamPendingEntry>, AppError>;
    async fn acknowledge_stream_pending_entries(
        &self,
        input: AcknowledgeStreamPendingEntriesInput,
    ) -> Result<u64, AppError>;
    async fn delete_stream_consumer(
        &self,
        input: DeleteStreamConsumerInput,
    ) -> Result<u64, AppError>;
    async fn export_keys(&self, input: ExportKeysInput) -> Result<Vec<ExportedKey>, AppError>;
    async fn import_keys(&self, input: ImportKeysInput) -> Result<u64, AppError>;
    async fn get_instance_overview(
        &self,
        connection_id: &str,
    ) -> Result<InstanceOverview, AppError>;
    async fn get_instance_details(&self, connection_id: &str) -> Result<InstanceDetails, AppError>;
    async fn get_cluster_topology(&self, connection_id: &str) -> Result<ClusterTopology, AppError>;
    async fn refresh_cluster_topology(
        &self,
        connection_id: &str,
    ) -> Result<ClusterTopology, AppError>;
    async fn analyze_database(
        &self,
        input: AnalyzeDatabaseInput,
    ) -> Result<DatabaseAnalysisReport, AppError>;
    async fn get_database_overview(
        &self,
        connection_id: &str,
    ) -> Result<Vec<DatabaseOverview>, AppError>;
    async fn select_database(
        &self,
        input: SelectDatabaseInput,
    ) -> Result<ConnectionProfile, AppError>;
    async fn execute_command(
        &self,
        connection_id: &str,
        input: &str,
    ) -> Result<CommandResult, AppError>;
    async fn execute_commands(
        &self,
        input: ExecuteCommandsInput,
    ) -> Result<Vec<CommandExecutionItem>, AppError>;
    fn command_catalog(&self) -> Vec<CommandDefinition>;
}

pub struct RedisService {
    ssh_host_keys: Arc<SshHostKeyStore>,
    terminal_ssh: Option<Arc<dyn crate::redis_ws::terminal_ssh::TerminalSshResolver>>,
    profiles: Arc<dyn ProfileRepository>,
    secrets: Arc<dyn SecretStore>,
    profile_transaction: Mutex<()>,
    active: Arc<RwLock<HashMap<String, ConnectionHandle>>>,
    capabilities: Arc<RwLock<HashMap<String, ModuleCapabilities>>>,
    generations: Arc<RwLock<HashMap<String, u64>>>,
    pending_attempts: Arc<Mutex<HashMap<String, u64>>>,
    pubsub: Arc<PubSubManager>,
    profiler: Arc<ProfilerManager>,
    #[cfg(test)]
    test_ssh_transport: Option<crate::redis_ws::redis::ssh::SshTransport>,
    #[cfg(test)]
    test_node_scoped_snapshot_gate: Option<Arc<NodeScopedSnapshotGate>>,
}

#[cfg(test)]
#[derive(Default)]
struct NodeScopedSnapshotGate {
    captured: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}

#[derive(Clone)]
struct ConnectionHandle {
    published_token: Option<u64>,
    client: RoutedClient,
    profile: ConnectionProfile,
    target: ConnectionTarget,
    cluster_node_factory: Option<Arc<ClusterNodeConnectionFactory>>,
    _ssh: Option<crate::redis_ws::redis::ssh::SshTransport>,
}

struct PendingConnectionAttempt {
    connection_id: String,
    token: u64,
    generations: Arc<RwLock<HashMap<String, u64>>>,
    pending: Arc<Mutex<HashMap<String, u64>>>,
    armed: bool,
}

impl PendingConnectionAttempt {
    async fn finish(mut self) {
        clear_connection_attempt(
            &self.generations,
            &self.pending,
            &self.connection_id,
            self.token,
        )
        .await;
        self.armed = false;
    }
}

impl Drop for PendingConnectionAttempt {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // An aborted connection future cannot await cleanup. The token comparison keeps
        // this deferred cleanup from removing an attempt started by a newer request.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let generations = self.generations.clone();
            let pending = self.pending.clone();
            let connection_id = self.connection_id.clone();
            let token = self.token;
            drop(runtime.spawn(async move {
                clear_connection_attempt(&generations, &pending, &connection_id, token).await;
            }));
        }
    }
}

async fn clear_connection_attempt(
    generations: &RwLock<HashMap<String, u64>>,
    pending: &Mutex<HashMap<String, u64>>,
    connection_id: &str,
    token: u64,
) {
    let _generation_guard = generations.write().await;
    let mut pending = pending.lock().await;
    if pending.get(connection_id).copied() == Some(token) {
        pending.remove(connection_id);
    }
}

#[derive(Clone)]
struct ActiveConnectionSnapshot {
    token: u64,
    client: RoutedClient,
    profile: ConnectionProfile,
    target: ConnectionTarget,
    cluster_node_factory: Option<Arc<ClusterNodeConnectionFactory>>,
}

struct CapabilityConnection {
    capabilities: ModuleCapabilities,
    connection: RoutedConnection,
}

impl RedisService {
    pub fn new(profiles: Arc<dyn ProfileRepository>, secrets: Arc<dyn SecretStore>) -> Self {
        Self::with_ssh_host_keys(
            profiles,
            secrets,
            Arc::new(SshHostKeyStore::new(std::path::PathBuf::from(
                "known_hosts",
            ))),
        )
    }

    pub fn with_ssh_host_keys(
        profiles: Arc<dyn ProfileRepository>,
        secrets: Arc<dyn SecretStore>,
        ssh_host_keys: Arc<SshHostKeyStore>,
    ) -> Self {
        Self {
            ssh_host_keys,
            terminal_ssh: None,
            profiles,
            secrets,
            profile_transaction: Mutex::new(()),
            active: Arc::new(RwLock::new(HashMap::new())),
            capabilities: Arc::new(RwLock::new(HashMap::new())),
            generations: Arc::new(RwLock::new(HashMap::new())),
            pending_attempts: Arc::new(Mutex::new(HashMap::new())),
            pubsub: Arc::new(PubSubManager::new()),
            profiler: Arc::new(ProfilerManager::new()),
            #[cfg(test)]
            test_ssh_transport: None,
            #[cfg(test)]
            test_node_scoped_snapshot_gate: None,
        }
    }

    pub fn with_terminal_ssh(
        mut self,
        resolver: Arc<dyn crate::redis_ws::terminal_ssh::TerminalSshResolver>,
    ) -> Self {
        self.terminal_ssh = Some(resolver);
        self
    }

    fn resolve_terminal_ssh_overlay(
        &self,
        profile: &ConnectionProfile,
        secrets: &ConnectionSecrets,
    ) -> Result<Option<(ConnectionProfile, ConnectionSecrets)>, AppError> {
        let Some(term_id) = profile
            .ssh
            .as_ref()
            .and_then(|ssh| ssh.terminal_ssh_connection_id.as_deref())
        else {
            return Ok(None);
        };
        let resolver = self
            .terminal_ssh
            .as_ref()
            .ok_or(AppError::SshTunnelFailed)?;
        let (resolved_ssh, ssh_secrets) = resolver.resolve(term_id)?;
        let mut merged_profile = profile.clone();
        merged_profile.ssh = Some(resolved_ssh);
        let mut merged_secrets = secrets.clone();
        merged_secrets.ssh_password = ssh_secrets.ssh_password;
        merged_secrets.ssh_private_key = ssh_secrets.ssh_private_key;
        merged_secrets.ssh_passphrase = ssh_secrets.ssh_passphrase;
        merged_secrets.ssh_identity_file = ssh_secrets.ssh_identity_file;
        merged_secrets.ssh_known_hosts_file = None;
        Ok(Some((merged_profile, merged_secrets)))
    }

    #[cfg(test)]
    fn with_test_ssh_transport(
        mut self,
        transport: crate::redis_ws::redis::ssh::SshTransport,
    ) -> Self {
        self.test_ssh_transport = Some(transport);
        self
    }

    #[cfg(test)]
    fn with_test_node_scoped_snapshot_gate(mut self, gate: Arc<NodeScopedSnapshotGate>) -> Self {
        self.test_node_scoped_snapshot_gate = Some(gate);
        self
    }
}

pub(crate) fn map_command_error(error: ::redis::RedisError) -> AppError {
    match error.kind() {
        ::redis::ErrorKind::Server(::redis::ServerErrorKind::CrossSlot) => AppError::CrossSlot,
        ::redis::ErrorKind::AuthenticationFailed => AppError::AuthenticationFailed,
        ::redis::ErrorKind::Io => AppError::ConnectionFailed,
        _ => AppError::CommandFailed,
    }
}

fn is_unknown_command_error(error: &::redis::RedisError) -> bool {
    error.detail().is_some_and(|detail| {
        let detail = detail.to_ascii_lowercase();
        detail.contains("unknown command") || detail.contains("unknown subcommand")
    })
}

fn is_multi_section_info_unsupported(error: &::redis::RedisError) -> bool {
    error.code() == Some("ERR")
        && error.detail().is_some_and(|detail| {
            detail == "syntax error"
                || detail.eq_ignore_ascii_case("wrong number of arguments for 'info' command")
        })
}

fn is_with_attributes_unsupported(error: &::redis::RedisError) -> bool {
    error.detail().is_some_and(|detail| {
        let detail = detail.to_ascii_lowercase();
        detail.contains("withattribs")
            && (detail.contains("unknown")
                || detail.contains("unsupported")
                || detail.contains("not supported")
                || detail.contains("syntax")
                || detail.contains("invalid"))
    })
}

pub(crate) fn map_json_command_error(error: ::redis::RedisError) -> AppError {
    if error.kind() == ::redis::ErrorKind::Server(::redis::ServerErrorKind::CrossSlot) {
        return AppError::CrossSlot;
    }
    let unsupported = error.detail().is_some_and(|detail| {
        let detail = detail.to_ascii_lowercase();
        detail.contains("unknown command")
            || detail.contains("unknown subcommand")
            || detail.contains("module command")
    });
    if unsupported {
        AppError::UnsupportedDataType
    } else {
        map_command_error(error)
    }
}
