//! 连接句柄、连接快照与按用途获取连接。

use tokio::sync::MutexGuard;

use crate::redis_ws::{
    domain::{
        ClusterNodeRole, ConnectionEndpoint, ConnectionInfo, ConnectionProfile, ConnectionTarget,
        ModuleCapabilities,
    },
    error::AppError,
    persistence::ConnectionSecrets,
};

use crate::redis_ws::redis::{
    routed_connection::{RoutedClient, RoutedConnection},
    standalone_transport::StandaloneClient,
};

use super::*;

impl RedisService {
    pub(super) async fn connect_handle(
        &self,
        profile: &ConnectionProfile,
        secrets: &ConnectionSecrets,
    ) -> Result<(ConnectionHandle, Option<ConnectionEndpoint>), AppError> {
        let resolved = self.resolve_terminal_ssh_overlay(profile, secrets)?;
        let (effective_profile, effective_secrets) = match resolved.as_ref() {
            Some((resolved_profile, resolved_secrets)) => (resolved_profile, resolved_secrets),
            None => (profile, secrets),
        };
        #[cfg(test)]
        if let Some(transport) = self.test_ssh_transport.as_ref() {
            let (mut handle, endpoint) = connect_handle_with_transport(
                effective_profile,
                effective_secrets,
                self.ssh_host_keys.clone(),
                Some(transport.clone()),
            )
            .await?;
            handle.profile = profile.clone();
            return Ok((handle, endpoint));
        }
        let (mut handle, endpoint) = connect_handle_with_transport(
            effective_profile,
            effective_secrets,
            self.ssh_host_keys.clone(),
            None,
        )
        .await?;
        handle.profile = profile.clone();
        Ok((handle, endpoint))
    }

    // Shared with commands so profile and keyring writes, including rollback, are atomic
    // with respect to connection snapshots and publication. Lock order is transaction,
    // generation, capabilities, active; never wait for this lock while holding the others.
    pub(crate) async fn profile_transaction(&self) -> MutexGuard<'_, ()> {
        self.profile_transaction.lock().await
    }

    pub(super) fn connection_secrets(
        &self,
        profile: &ConnectionProfile,
    ) -> Result<ConnectionSecrets, AppError> {
        if profile.has_password
            || profile.has_ca_certificate
            || profile.has_client_certificate
            || profile
                .sentinel
                .as_ref()
                .is_some_and(|sentinel| sentinel.has_password)
            || profile.ssh.is_some()
        {
            Ok(self.secrets.read(&profile.id)?.unwrap_or_default())
        } else {
            Ok(ConnectionSecrets::default())
        }
    }

    pub(super) async fn connection_snapshot(
        &self,
        connection_id: &str,
    ) -> Result<(ConnectionProfile, ConnectionSecrets), AppError> {
        let _transaction = self.profile_transaction().await;
        let profile = self
            .profiles
            .load()?
            .into_iter()
            .find(|profile| profile.id == connection_id)
            .ok_or(AppError::InvalidConnection)?;
        profile.validate()?;
        let secrets = self.connection_secrets(&profile)?;
        Ok((profile, secrets))
    }

    pub(super) async fn active_snapshot(
        &self,
        connection_id: &str,
    ) -> Result<(ActiveConnectionSnapshot, Option<ModuleCapabilities>), AppError> {
        // Keep this acquisition order aligned with every lifecycle writer. Holding the
        // generation guard until the handle is cloned makes the token, cache and handle one
        // indivisible view without retaining any lock across network I/O.
        let generations = self.generations.read().await;
        let capabilities = self.capabilities.read().await;
        let active = self.active.read().await;
        let handle = active
            .get(connection_id)
            .ok_or(AppError::ConnectionFailed)?;
        let snapshot = ActiveConnectionSnapshot {
            token: generations.get(connection_id).copied().unwrap_or(0),
            client: handle.client.clone(),
            profile: handle.profile.clone(),
            target: handle.target.clone(),
            cluster_node_factory: handle.cluster_node_factory.clone(),
        };
        Ok((snapshot, capabilities.get(connection_id).cloned()))
    }

    pub(super) async fn client(&self, connection_id: &str) -> Result<RoutedClient, AppError> {
        Ok(self.active_snapshot(connection_id).await?.0.client)
    }

    pub async fn standalone_client(
        &self,
        connection_id: &str,
    ) -> Result<StandaloneClient, AppError> {
        self.client(connection_id)
            .await?
            .standalone_client()
            .cloned()
    }

    pub async fn connection_target(
        &self,
        connection_id: &str,
    ) -> Result<ConnectionTarget, AppError> {
        Ok(self.active_snapshot(connection_id).await?.0.target)
    }

    /// Pin collection writes to one socket: ClusterConnection can replay an EVAL
    /// after an ambiguous failure, which would remove additional List elements.
    pub(crate) async fn collection_write_connection(
        &self,
        connection_id: &str,
        key: impl AsRef<[u8]> + Send + Sync,
    ) -> Result<RoutedConnection, AppError> {
        let key = key.as_ref();
        let (snapshot, _) = self.active_snapshot(connection_id).await?;
        let mut connection = snapshot.client.connection().await?;
        if matches!(connection, RoutedConnection::Cluster(_)) {
            let slot = ::redis::cluster_routing::Slot::for_key(key);
            let nodes = load_cluster_nodes(&mut connection, snapshot.profile.tls).await?;
            let mut owners = nodes.iter().filter(|node| {
                node.role == ClusterNodeRole::Primary
                    && node.slots.iter().any(|range| {
                        // Slot's integer representation stays inside redis-rs.
                        (range.start..=range.end)
                            .any(|number| ::redis::cluster_routing::Slot::new(number) == Some(slot))
                    })
            });
            let owner = owners.next().ok_or(AppError::ClusterTopologyFailed)?;
            if owners.next().is_some() {
                return Err(AppError::ClusterTopologyFailed);
            }
            let factory = snapshot
                .cluster_node_factory
                .as_ref()
                .ok_or(AppError::ClusterNodeUnavailable)?;
            let direct = factory.connection(&owner.endpoint).await?;
            connection = RoutedConnection::Standalone(
                crate::redis_ws::redis::standalone_transport::ManagedMultiplexedConnection::direct(
                    direct,
                ),
            );
        }
        self.ensure_generation_current(connection_id, snapshot.token)
            .await?;
        Ok(connection)
    }

    pub(super) async fn node_scoped_connection(
        &self,
        connection_id: &str,
    ) -> Result<RoutedConnection, AppError> {
        let (snapshot, _) = self.active_snapshot(connection_id).await?;
        if matches!(snapshot.target, ConnectionTarget::Cluster(_)) {
            return Err(AppError::UnsupportedFeature);
        }
        #[cfg(test)]
        if let Some(gate) = self.test_node_scoped_snapshot_gate.as_ref() {
            gate.captured.notify_one();
            gate.resume.notified().await;
        }
        snapshot.client.connection().await
    }

    pub async fn routed_connection(
        &self,
        connection_id: &str,
    ) -> Result<RoutedConnection, AppError> {
        self.client(connection_id).await?.connection().await
    }

    pub(crate) async fn connection(
        &self,
        connection_id: &str,
    ) -> Result<RoutedConnection, AppError> {
        self.routed_connection(connection_id).await
    }

    pub(super) async fn capability_connection(
        &self,
        connection_id: &str,
    ) -> Result<CapabilityConnection, AppError> {
        let (snapshot, cached) = self.active_snapshot(connection_id).await?;
        let mut connection = snapshot.client.connection().await?;
        let capabilities = match cached {
            Some(capabilities) => capabilities,
            None => {
                let capabilities = probe_module_capabilities(&mut connection).await?;
                let _ = self
                    .cache_capabilities_if_current(
                        connection_id,
                        snapshot.token,
                        capabilities.clone(),
                    )
                    .await;
                capabilities
            }
        };
        Ok(CapabilityConnection {
            capabilities,
            connection,
        })
    }

    pub(super) async fn inspect_client(client: &RoutedClient) -> Result<ConnectionInfo, AppError> {
        let mut connection = client.connection().await?;
        let pong: String = ::redis::cmd("PING")
            .query_async::<String>(&mut connection)
            .await
            .map_err(map_connection_error)?;
        if pong != "PONG" {
            return Err(AppError::ConnectionFailed);
        }

        let server_info: Result<String, _> = ::redis::cmd("INFO")
            .arg("server")
            .query_async(&mut connection)
            .await;
        let server_version = server_info
            .ok()
            .and_then(|info| {
                info.lines()
                    .find_map(|line| line.strip_prefix("redis_version:"))
                    .map(str::trim)
                    .filter(|version| !version.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "unknown".into());

        Ok(ConnectionInfo {
            server_version,
            connection_token: None,
            resolved_endpoint: None,
        })
    }

    #[cfg(test)]
    pub(super) async fn profile(&self, connection_id: &str) -> Result<ConnectionProfile, AppError> {
        if let Some(handle) = self.active.read().await.get(connection_id) {
            return Ok(handle.profile.clone());
        }
        let _transaction = self.profile_transaction().await;
        self.profiles
            .load()?
            .into_iter()
            .find(|profile| profile.id == connection_id)
            .ok_or(AppError::InvalidConnection)
    }
}
