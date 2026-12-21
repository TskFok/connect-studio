//! 后台分析任务与批量删除任务。

use std::{collections::HashMap, sync::Arc};

use crate::redis_ws::{
    domain::{ClusterNodeRole, ConnectionTarget, NodeFailure},
    error::AppError,
};

use crate::redis_ws::redis::{
    database_analysis::{allocate_primary_key_limits, merge_node_reports, NodeAnalysisState},
    fan_out_cluster_nodes,
    routed_connection::RoutedConnection,
};

use super::*;

impl RedisService {
    pub async fn start_analysis_task(
        &self,
        manager: &crate::redis_ws::redis::analysis_tasks::AnalysisTaskManager,
        input: crate::redis_ws::redis::analysis_tasks::StartAnalysisTaskInput,
    ) -> Result<crate::redis_ws::redis::analysis_tasks::AnalysisTask, AppError> {
        input.validate()?;
        let (snapshot, _) = self.active_snapshot(&input.analysis.connection_id).await?;
        if snapshot.profile.database != input.database {
            return Err(AppError::OperationCancelled);
        }
        let is_cluster = matches!(snapshot.target, ConnectionTarget::Cluster(_));
        let tls = snapshot.profile.tls;
        let database = snapshot.profile.database;
        let client = snapshot.client;
        let factory = snapshot.cluster_node_factory;
        let generation = crate::redis_ws::redis::analysis_tasks::AnalysisGeneration::new(
            snapshot.token,
            self.generations.clone(),
        );
        let analysis = input.analysis.clone();
        manager.start(input, generation, move |control| async move {
            control.checkpoint().await?;
            let mut connection = client.connection().await?;
            control.checkpoint().await?;
            if !is_cluster {
                let (accumulator, progress) =
                    crate::redis_ws::redis::database_analysis::analyze_connection_observed(
                        &mut connection,
                        database,
                        &analysis,
                        false,
                        Some(&control),
                        "instance",
                    )
                    .await?;
                control.node_finished("instance");
                return Ok(accumulator.finish(
                    progress.scanned,
                    progress.processed,
                    progress.truncated,
                ));
            }
            let factory = factory.ok_or(AppError::ClusterNodeUnavailable)?;
            let mut primaries = load_cluster_nodes(&mut connection, tls)
                .await?
                .into_iter()
                .filter(|node| node.role == ClusterNodeRole::Primary)
                .collect::<Vec<_>>();
            primaries.sort_by(|left, right| left.id.cmp(&right.id));
            control.checkpoint().await?;
            let quotas = allocate_primary_key_limits(analysis.max_keys, primaries.len())?;
            control.set_nodes_total(primaries.len());
            let results = fan_out_cluster_nodes(
                primaries.into_iter().zip(quotas).collect(),
                |(node, quota)| {
                    let factory = factory.clone();
                    let control = control.clone();
                    let mut node_input = analysis.clone();
                    node_input.max_keys = quota;
                    async move {
                        let result = async {
                            control.checkpoint().await?;
                            let mut connection = factory
                                .connection_for_node_id(&node.id, &node.endpoint)
                                .await?;
                            let (accumulator, progress) =
                                crate::redis_ws::redis::database_analysis::analyze_connection_observed(
                                    &mut connection,
                                    0,
                                    &node_input,
                                    true,
                                    Some(&control),
                                    &node.id,
                                )
                                .await?;
                            Ok::<_, AppError>(NodeAnalysisState {
                                node_id: node.id.clone(),
                                endpoint: node.endpoint.clone(),
                                accumulator,
                                progress,
                            })
                        }
                        .await;
                        control.node_finished(&node.id);
                        result.map_err(|_| NodeFailure {
                            node_id: node.id,
                            code: AppError::ClusterNodeUnavailable.code().to_owned(),
                        })
                    }
                },
            )
            .await;
            control.checkpoint().await?;
            let mut nodes = Vec::new();
            let mut failures = Vec::new();
            for result in results {
                match result {
                    Ok(node) => nodes.push(node),
                    Err(failure) => failures.push(failure),
                }
            }
            let mut report = merge_node_reports(nodes, failures);
            report.database = database;
            report.pattern = analysis.pattern;
            report.delimiter = analysis.delimiter;
            report.progress.max_keys = analysis.max_keys;
            Ok(report)
        })
    }

    pub async fn start_bulk_delete(
        &self,
        manager: &crate::redis_ws::redis::bulk_tasks::BulkTaskManager,
        input: crate::redis_ws::redis::bulk_tasks::StartBulkDeleteInput,
    ) -> Result<crate::redis_ws::redis::bulk_tasks::BulkTask, AppError> {
        let input = input.normalize()?;
        let (snapshot, _) = self.active_snapshot(&input.connection_id).await?;
        let mut connection = snapshot.client.connection().await?;
        let target = match &mut connection {
            RoutedConnection::Standalone(connection) => {
                crate::redis_ws::redis::bulk_tasks::BulkDeleteTarget::Single(connection.clone())
            }
            RoutedConnection::Cluster(_) => {
                let nodes = load_cluster_nodes(&mut connection, snapshot.profile.tls).await?;
                let primaries: Vec<_> = nodes
                    .into_iter()
                    .filter(|node| node.role == ClusterNodeRole::Primary)
                    .collect();
                let factory = snapshot
                    .cluster_node_factory
                    .clone()
                    .ok_or(AppError::ClusterNodeUnavailable)?;
                let results = fan_out_cluster_nodes(primaries, |node| {
                    let factory = factory.clone();
                    async move {
                        let connection = factory.connection(&node.endpoint).await;
                        (node.slots, connection)
                    }
                })
                .await;
                let mut owners = HashMap::new();
                let mut connections = Vec::new();
                for (ranges, connection) in results {
                    for range in ranges {
                        for number in range.start..=range.end {
                            let slot = ::redis::cluster_routing::Slot::new(number)
                                .ok_or(AppError::ClusterTopologyFailed)?;
                            if owners.insert(slot, connections.len()).is_some() {
                                return Err(AppError::ClusterTopologyFailed);
                            }
                        }
                    }
                    connections.push(connection);
                }
                if owners.len() != 16_384 {
                    return Err(AppError::ClusterTopologyFailed);
                }
                crate::redis_ws::redis::bulk_tasks::BulkDeleteTarget::Cluster {
                    owners: Arc::new(owners),
                    nodes: Arc::new(connections),
                }
            }
        };
        let generations = self.generations.clone();
        let connection_id = input.connection_id.clone();
        self.ensure_generation_current(&connection_id, snapshot.token)
            .await?;
        manager.start(input, move |key| {
            let target = target.clone();
            let generations = generations.clone();
            let connection_id = connection_id.clone();
            async move {
                if generations
                    .read()
                    .await
                    .get(&connection_id)
                    .copied()
                    .unwrap_or(0)
                    != snapshot.token
                {
                    return Err(AppError::OperationCancelled);
                }
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    target.delete(&key).await
                })
                .await
                .map_err(|_| AppError::CommandFailed)?
            }
        })
    }
}
