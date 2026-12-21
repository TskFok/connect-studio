//! 集群拓扑、集群扫描与集群级数据库概览/分析。

use std::sync::Arc;

use ::redis::Value;

use crate::redis_ws::{
    domain::{
        parse_info_sections, parse_keyspace_line, AnalyzeDatabaseInput, ClusterNodeRole,
        ClusterTopology, ConnectionTarget, DatabaseAnalysisReport, DatabaseOverview, NodeFailure,
    },
    error::AppError,
};

use crate::redis_ws::redis::{
    apply_node_info_results, cluster_node_info_command,
    database_analysis::{
        allocate_primary_key_limits, analyze_connection_accumulator, merge_node_reports,
        NodeAnalysisState,
    },
    fan_out_cluster_nodes,
    key_ops::scan_key_names,
    parse_cluster_info, parse_cluster_node_info_reply, parse_cluster_nodes,
    parse_cluster_shards_for_tls,
    routed_connection::RoutedConnection,
    ClusterNodeConnectionFactory, ClusterNodeInfoResult, ClusterScanBackend, ClusterScanNode,
};

use super::*;

#[derive(Clone)]
pub(super) struct RedisClusterScanBackend {
    pub(super) factory: Arc<ClusterNodeConnectionFactory>,
    pub(super) key_type: Option<String>,
}

impl ClusterScanBackend for RedisClusterScanBackend {
    fn scan_node<'a>(
        &'a self,
        node: &'a ClusterScanNode,
        cursor: u64,
        pattern: &'a str,
        count: usize,
    ) -> futures_util::future::BoxFuture<'a, Result<(u64, Vec<Vec<u8>>), AppError>> {
        Box::pin(async move {
            let mut connection = self
                .factory
                .connection_for_node_id(&node.node_id, &node.endpoint)
                .await?;
            let (next_cursor, keys) = scan_key_names(
                &mut connection,
                cursor,
                pattern,
                count,
                self.key_type.as_deref(),
            )
            .await
            .map_err(|_| AppError::ClusterNodeUnavailable)?;
            Ok((next_cursor, keys))
        })
    }
}

impl RedisService {
    pub(super) async fn load_live_cluster_topology(
        &self,
        connection_id: &str,
    ) -> Result<ClusterTopology, AppError> {
        validate_connection_id(connection_id)?;
        let (snapshot, _) = self.active_snapshot(connection_id).await?;
        self.load_live_cluster_topology_snapshot(connection_id, snapshot)
            .await
    }

    pub(super) async fn load_live_cluster_topology_snapshot(
        &self,
        connection_id: &str,
        snapshot: ActiveConnectionSnapshot,
    ) -> Result<ClusterTopology, AppError> {
        if !matches!(snapshot.target, ConnectionTarget::Cluster(_)) {
            return Err(AppError::UnsupportedFeature);
        }
        let factory = snapshot
            .cluster_node_factory
            .clone()
            .ok_or(AppError::ClusterNodeUnavailable)?;
        let mut routed = snapshot.client.connection().await?;
        let mut nodes = load_cluster_nodes(&mut routed, snapshot.profile.tls).await?;
        let cluster_info = ::redis::cmd("CLUSTER")
            .arg("INFO")
            .query_async::<String>(&mut routed)
            .await
            .map_err(|_| AppError::ClusterTopologyFailed)?;
        let summary = parse_cluster_info(&cluster_info)?;

        let results = fan_out_cluster_nodes(nodes.clone(), |node| {
            let factory = factory.clone();
            async move {
                let node_id = node.id.clone();
                let operation = async {
                    let mut connection = factory
                        .connection_for_node_id(&node.id, &node.endpoint)
                        .await?;
                    let reply = match cluster_node_info_command()
                        .query_async::<Value>(&mut connection)
                        .await
                    {
                        Err(error) if is_multi_section_info_unsupported(&error) => {
                            // Redis 6 accepts at most one section. Keep this fallback on
                            // the same connection and inside the node's overall deadline.
                            ::redis::cmd("INFO")
                                .query_async::<Value>(&mut connection)
                                .await
                        }
                        result => result,
                    }
                    .map_err(|_| AppError::ClusterNodeUnavailable)?;
                    let info = parse_cluster_node_info_reply(reply)?;
                    Ok::<_, AppError>(ClusterNodeInfoResult::success(
                        &node.id,
                        node.endpoint,
                        info,
                    ))
                };
                match tokio::time::timeout(CLUSTER_NODE_TIMEOUT, operation).await {
                    Ok(Ok(result)) => result,
                    Ok(Err(_)) | Err(_) => ClusterNodeInfoResult::failure(node_id),
                }
            }
        })
        .await;
        let failures = apply_node_info_results(&mut nodes, results);
        for node in &mut nodes {
            if let Some(endpoint) = factory.connection_endpoint(&node.id) {
                node.connection_endpoint = Some(endpoint);
            }
        }
        self.ensure_generation_current(connection_id, snapshot.token)
            .await?;
        Ok(ClusterTopology {
            summary,
            nodes,
            failures,
        })
    }

    pub(super) async fn cluster_database_overview(
        &self,
        connection_id: &str,
        snapshot: ActiveConnectionSnapshot,
    ) -> Result<Vec<DatabaseOverview>, AppError> {
        let factory = snapshot
            .cluster_node_factory
            .clone()
            .ok_or(AppError::ClusterNodeUnavailable)?;
        let mut routed = snapshot.client.connection().await?;
        let primaries = load_cluster_nodes(&mut routed, snapshot.profile.tls)
            .await?
            .into_iter()
            .filter(|node| node.role == ClusterNodeRole::Primary)
            .collect::<Vec<_>>();
        if primaries.is_empty() {
            return Err(AppError::ClusterTopologyFailed);
        }
        let nodes = fan_out_cluster_nodes(primaries, |node| {
            let factory = factory.clone();
            async move {
                let operation = async {
                    let mut connection = factory
                        .connection_for_node_id(&node.id, &node.endpoint)
                        .await?;
                    let reply = ::redis::cmd("INFO")
                        .arg("keyspace")
                        .query_async::<Value>(&mut connection)
                        .await;
                    if let Ok(reply) = reply {
                        let info = parse_cluster_node_info_reply(reply)?;
                        let sections = parse_info_sections(&info);
                        if let Some(keyspace) = sections.get("Keyspace") {
                            return match keyspace.get("db0") {
                                Some(line) => parse_keyspace_line("db0", line),
                                None => Ok(DatabaseOverview {
                                    database: 0,
                                    key_count: Some(0),
                                    expires: Some(0),
                                    avg_ttl_ms: None,
                                }),
                            };
                        }
                    }
                    let key_count = ::redis::cmd("DBSIZE")
                        .query_async::<u64>(&mut connection)
                        .await
                        .map_err(|_| AppError::ClusterNodeUnavailable)?;
                    Ok(DatabaseOverview {
                        database: 0,
                        key_count: Some(key_count),
                        expires: None,
                        avg_ttl_ms: None,
                    })
                };
                tokio::time::timeout(CLUSTER_NODE_TIMEOUT, operation)
                    .await
                    .ok()
                    .and_then(Result::ok)
            }
        })
        .await;
        let result = DatabaseOverview::from_cluster_primaries(&nodes);
        self.ensure_generation_current(connection_id, snapshot.token)
            .await?;
        Ok(vec![result])
    }

    pub(super) async fn analyze_cluster_database(
        &self,
        connection_id: &str,
        snapshot: ActiveConnectionSnapshot,
        input: &AnalyzeDatabaseInput,
    ) -> Result<DatabaseAnalysisReport, AppError> {
        let factory = snapshot
            .cluster_node_factory
            .clone()
            .ok_or(AppError::ClusterNodeUnavailable)?;
        let mut routed = snapshot.client.connection().await?;
        let mut primaries = load_cluster_nodes(&mut routed, snapshot.profile.tls)
            .await?
            .into_iter()
            .filter(|node| node.role == ClusterNodeRole::Primary)
            .collect::<Vec<_>>();
        if primaries.is_empty() || primaries.len() > 128 {
            return Err(AppError::ClusterTopologyFailed);
        }
        // CLUSTER SHARDS order can change between reads; assign remainder slots by stable node ID.
        primaries.sort_by(|left, right| left.id.cmp(&right.id));
        let quotas = allocate_primary_key_limits(input.max_keys, primaries.len())?;
        let results = fan_out_cluster_nodes(
            primaries.into_iter().zip(quotas).collect(),
            |(node, quota)| {
                let factory = factory.clone();
                let mut node_input = input.clone();
                node_input.max_keys = quota;
                async move {
                    let result = async {
                        let mut connection = factory
                            .connection_for_node_id(&node.id, &node.endpoint)
                            .await?;
                        let (accumulator, progress) =
                            analyze_connection_accumulator(&mut connection, 0, &node_input, true)
                                .await?;
                        Ok::<_, AppError>(NodeAnalysisState {
                            node_id: node.id.clone(),
                            endpoint: node.endpoint.clone(),
                            accumulator,
                            progress,
                        })
                    }
                    .await;
                    match result {
                        Ok(result) => Ok(result),
                        Err(_) => Err(NodeFailure {
                            node_id: node.id,
                            code: AppError::ClusterNodeUnavailable.code().to_owned(),
                        }),
                    }
                }
            },
        )
        .await;
        let mut node_results = Vec::new();
        let mut failed_nodes = Vec::new();
        for result in results {
            match result {
                Ok(result) => node_results.push(result),
                Err(failure) => failed_nodes.push(failure),
            }
        }
        let mut report = merge_node_reports(node_results, failed_nodes);
        report.database = snapshot.profile.database;
        report.pattern = input.pattern.clone();
        report.delimiter = input.delimiter.clone();
        report.progress.max_keys = input.max_keys;
        self.ensure_generation_current(connection_id, snapshot.token)
            .await?;
        Ok(report)
    }
}

pub(super) async fn load_cluster_scan_nodes(
    connection: &mut RoutedConnection,
    tls: bool,
) -> Result<Vec<ClusterScanNode>, AppError> {
    let topology = load_cluster_nodes(connection, tls).await?;
    let primaries = topology
        .into_iter()
        .filter(|node| node.role == ClusterNodeRole::Primary)
        .map(|node| ClusterScanNode {
            node_id: node.id,
            endpoint: node.endpoint,
        })
        .collect::<Vec<_>>();
    if primaries.is_empty() || primaries.len() > 128 {
        return Err(AppError::ClusterTopologyFailed);
    }
    Ok(primaries)
}

pub(super) async fn load_cluster_nodes(
    connection: &mut RoutedConnection,
    tls: bool,
) -> Result<Vec<crate::redis_ws::domain::ClusterNode>, AppError> {
    let shards = ::redis::cmd("CLUSTER")
        .arg("SHARDS")
        .query_async::<Value>(&mut *connection)
        .await;
    let topology = match shards {
        Ok(reply) => match parse_cluster_shards_for_tls(reply, tls) {
            Ok(nodes) => nodes,
            Err(AppError::UnsupportedFeature) => load_cluster_nodes_fallback(connection).await?,
            Err(_) => return Err(AppError::ClusterTopologyFailed),
        },
        Err(error) if is_unknown_command_error(&error) => {
            load_cluster_nodes_fallback(connection).await?
        }
        Err(_) => return Err(AppError::ClusterTopologyFailed),
    };
    if topology.is_empty() || topology.len() > 128 {
        return Err(AppError::ClusterTopologyFailed);
    }
    Ok(topology)
}

pub(super) async fn load_cluster_nodes_fallback(
    connection: &mut RoutedConnection,
) -> Result<Vec<crate::redis_ws::domain::ClusterNode>, AppError> {
    let reply = ::redis::cmd("CLUSTER")
        .arg("NODES")
        .query_async::<String>(connection)
        .await
        .map_err(|_| AppError::ClusterTopologyFailed)?;
    parse_cluster_nodes(&reply).map_err(|_| AppError::ClusterTopologyFailed)
}
