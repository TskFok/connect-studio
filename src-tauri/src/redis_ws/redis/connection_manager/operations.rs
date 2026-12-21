//! RedisOperations 在 RedisService 上的实现。

use std::collections::HashMap;

use ::redis::Value;

use crate::redis_ws::{
    domain::{
        parse_info_sections, parse_keyspace_line, AcknowledgeStreamPendingEntriesInput,
        AddVectorSetElementsInput, AggregateArrayInput, AnalyzeDatabaseInput, AppendArrayInput,
        AppendJsonArrayInput, ArrayKeyInput, ArrayMultiGetInput, ArrayRangeInput, ArrayScanInput,
        ClusterTopology, CommandDefinition, CommandExecutionItem, CommandResult, ConnectionInfo,
        ConnectionProfile, ConnectionTarget, CreateArrayInput, CreateKeyInput,
        CreateSearchIndexInput, CreateStreamConsumerGroupInput, CreateVectorSetInput,
        DatabaseAnalysisReport, DatabaseOverview, DeleteArrayElementsInput, DeleteArrayRangeInput,
        DeleteJsonPathInput, DeleteKeysInput, DeleteStreamConsumerGroupInput,
        DeleteStreamConsumerInput, DeleteVectorSetElementsInput, ExecuteCommandsInput,
        ExportKeysInput, ExportedKey, GetJsonPathInput, GetKeySearchIndexesInput, GetSlowLogsInput,
        GetStreamConsumerGroupsInput, GetStreamConsumersInput, GetStreamPendingEntriesInput,
        ImportKeysInput, InstanceDetails, InstanceOverview, JsonMutationResult, JsonPathValue,
        KeyInfo, KeyInfoInput, KeySearchIndexSummary, KeyValue, ListSearchIndexesResult,
        ModuleCapabilities, PublishPubSubInput, RenameKeyInput, ScanCursor, ScanKeysInput,
        ScanPage, SearchIndexInfo, SearchIndexInput, SearchQueryInput, SearchQueryResult,
        SelectDatabaseInput, SetArrayElementInput, SetJsonPathInput, SetKeyInput, SetKeyTtlInput,
        SetVectorSetAttributesInput, SlowLogConfig, SlowLogEntry, StreamConsumer,
        StreamConsumerGroup, StreamPendingEntry, UpdateSlowLogConfigInput, VectorSetElement,
        VectorSetElementInput, VectorSetKeyInput, VectorSetPage, VectorSetSummary,
        VectorSimilarityQueryInput, VectorSimilarityResult,
    },
    error::AppError,
    persistence::ConnectionSecrets,
};

use crate::redis_ws::redis::{
    array::{
        build_array_aggregate_command, build_array_append_command, build_array_delete_command,
        build_array_delete_range_command, build_array_multi_get_command, build_array_range_command,
        build_array_scan_command, build_array_search_command, build_array_set_command,
        build_create_array_command, parse_array_aggregate, parse_array_multi_get,
        parse_array_range, parse_array_scan, parse_array_search_with_values, parse_array_summary,
    },
    database_analysis::{analyze_connection, load_instance_details, parse_module_list},
    json_ops::{
        append_json_array_path, delete_json_path_value, json_path_uses_legacy_syntax,
        read_json_path, write_json_path,
    },
    key_ops::{ensure_cluster_scan_page_size, key_summaries, scan_key_names},
    observability::{parse_slow_log_config_reply, parse_slow_log_reply},
    routed_connection::RoutedConnection,
    scan_cluster,
    search::{
        build_create_search_index_command, parse_max_search_results, parse_search_index_info,
        parse_search_index_list, parse_search_query,
    },
    stream_groups::{
        parse_stream_consumer_groups, parse_stream_consumers, parse_stream_pending_entries,
    },
    tokenize_command,
    vector_set::{
        build_vadd_command, build_vemb_command, build_vrange_command, build_vrem_command,
        build_vsetattr_command, build_vsim_command, parse_vector_set_element,
        parse_vector_set_info, parse_vector_set_page, parse_vsim_reply,
    },
};

use super::*;

impl RedisOperations for RedisService {
    async fn test_connection(
        &self,
        profile: &ConnectionProfile,
        secrets: &ConnectionSecrets,
    ) -> Result<ConnectionInfo, AppError> {
        profile.validate()?;
        let (handle, endpoint) = self.connect_handle(profile, secrets).await?;
        let mut info = Self::inspect_client(&handle.client).await?;
        info.resolved_endpoint = endpoint;
        Ok(info)
    }

    async fn open_connection(&self, connection_id: &str) -> Result<ConnectionInfo, AppError> {
        let attempt = self.begin_connection_attempt(connection_id).await;
        let result = async {
            let (profile, secrets) = self.connection_snapshot(connection_id).await?;
            let (handle, endpoint) = self.connect_handle(&profile, &secrets).await?;
            let mut info = Self::inspect_client(&handle.client).await?;
            info.resolved_endpoint = endpoint;
            let published_token = self
                .publish_connection_if_current(connection_id, attempt.token, handle, None, &secrets)
                .await?;
            info.connection_token = Some(published_token.to_string());
            Ok(info)
        }
        .await;
        attempt.finish().await;
        result
    }

    async fn close_connection(&self, connection_id: &str) -> Result<(), AppError> {
        self.close_connection_for_generation(connection_id, None)
            .await
            .map(|_| ())
    }

    async fn get_slow_logs(&self, input: GetSlowLogsInput) -> Result<Vec<SlowLogEntry>, AppError> {
        input.validate()?;
        let mut connection = self.node_scoped_connection(&input.connection_id).await?;
        let count = if input.count == -1 {
            let config = get_slow_log_config_with_connection(&mut connection).await?;
            i64::try_from(config.slowlog_max_len).map_err(|_| AppError::CommandFailed)?
        } else {
            input.count
        };
        let reply = ::redis::cmd("SLOWLOG")
            .arg("GET")
            .arg(count)
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        parse_slow_log_reply(reply)
    }

    async fn clear_slow_logs(&self, connection_id: &str) -> Result<(), AppError> {
        validate_connection_id(connection_id)?;
        let mut connection = self.node_scoped_connection(connection_id).await?;
        ::redis::cmd("SLOWLOG")
            .arg("RESET")
            .query_async::<String>(&mut connection)
            .await
            .map_err(map_command_error)?;
        Ok(())
    }

    async fn get_slow_log_config(&self, connection_id: &str) -> Result<SlowLogConfig, AppError> {
        validate_connection_id(connection_id)?;
        let mut connection = self.node_scoped_connection(connection_id).await?;
        get_slow_log_config_with_connection(&mut connection).await
    }

    async fn update_slow_log_config(
        &self,
        input: UpdateSlowLogConfigInput,
    ) -> Result<SlowLogConfig, AppError> {
        input.validate()?;
        let mut connection = self.node_scoped_connection(&input.connection_id).await?;
        if let Some(value) = input.slowlog_max_len {
            ::redis::cmd("CONFIG")
                .arg("SET")
                .arg("slowlog-max-len")
                .arg(value)
                .query_async::<String>(&mut connection)
                .await
                .map_err(map_command_error)?;
        }
        if let Some(value) = input.slowlog_log_slower_than {
            ::redis::cmd("CONFIG")
                .arg("SET")
                .arg("slowlog-log-slower-than")
                .arg(value)
                .query_async::<String>(&mut connection)
                .await
                .map_err(map_command_error)?;
        }
        get_slow_log_config_with_connection(&mut connection).await
    }

    async fn publish_pub_sub(&self, input: PublishPubSubInput) -> Result<u64, AppError> {
        input.validate()?;
        let mut connection = self.node_scoped_connection(&input.connection_id).await?;
        let receivers = ::redis::cmd("PUBLISH")
            .arg(&input.channel)
            .arg(&input.message)
            .query_async::<i64>(&mut connection)
            .await
            .map_err(map_command_error)?;
        u64::try_from(receivers).map_err(|_| AppError::CommandFailed)
    }

    async fn scan_keys(&self, input: ScanKeysInput) -> Result<ScanPage, AppError> {
        input.validate()?;
        let requested_type = input.key_type.as_deref();
        let (snapshot, _) = self.active_snapshot(&input.connection_id).await?;
        if matches!(snapshot.target, ConnectionTarget::Cluster(_)) {
            let mut routed = snapshot.client.connection().await?;
            let primary_nodes = load_cluster_scan_nodes(&mut routed, snapshot.profile.tls).await?;
            let cluster_cursor = match &input.cursor {
                ScanCursor::Standalone(0) => None,
                ScanCursor::Cluster(cursor) => Some(cursor.as_str()),
                ScanCursor::Standalone(_) => return Err(AppError::InvalidInput),
            };
            let backend = RedisClusterScanBackend {
                key_type: input.key_type.clone(),
                factory: snapshot
                    .cluster_node_factory
                    .ok_or(AppError::ClusterNodeUnavailable)?,
            };
            let page = scan_cluster(
                &backend,
                snapshot.token,
                &primary_nodes,
                cluster_cursor,
                &input.pattern,
                input.count,
            )
            .await?;
            let keys = key_summaries(page.keys, requested_type)?;
            let page = ScanPage {
                cursor: ScanCursor::Cluster(page.cursor),
                keys,
                has_more: page.has_more,
                node_failures: page.node_failures,
            };
            ensure_cluster_scan_page_size(&page)?;
            self.ensure_generation_current(&input.connection_id, snapshot.token)
                .await?;
            return Ok(page);
        }
        let standalone_cursor = match input.cursor {
            ScanCursor::Standalone(cursor) => cursor,
            ScanCursor::Cluster(_) => return Err(AppError::InvalidInput),
        };
        let mut connection = snapshot.client.connection().await?;
        let (cursor, keys) = scan_key_names(
            &mut connection,
            standalone_cursor,
            &input.pattern,
            input.count,
            requested_type,
        )
        .await?;
        let summaries = key_summaries(keys, requested_type)?;

        Ok(ScanPage {
            cursor: ScanCursor::Standalone(cursor),
            keys: summaries,
            has_more: cursor != 0,
            node_failures: Vec::new(),
        })
    }

    async fn get_key(
        &self,
        connection_id: &str,
        key: impl AsRef<[u8]> + Send + Sync,
    ) -> Result<KeyValue, AppError> {
        let key = key.as_ref();
        let mut connection = self.connection(connection_id).await?;
        read_key(&mut connection, key).await
    }

    async fn create_array(&self, input: CreateArrayInput) -> Result<KeyValue, AppError> {
        input.validate()?;
        let mut connection = self.array_connection(&input.connection_id).await?;
        let exists: i64 = ::redis::cmd("EXISTS")
            .arg(&input.key)
            .query_async::<i64>(&mut connection)
            .await
            .map_err(map_command_error)?;
        if exists > 0 {
            return Err(AppError::CommandFailed);
        }

        build_create_array_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        if let Some(ttl_ms) = input.ttl_ms {
            apply_ttl(&mut connection, &input.key, ttl_ms).await?;
        }
        read_key(&mut connection, &input.key).await
    }

    async fn get_array_summary(
        &self,
        input: ArrayKeyInput,
    ) -> Result<crate::redis_ws::domain::ArraySummary, AppError> {
        input.validate()?;
        let mut connection = self.array_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "array").await?;
        let mut pipeline = ::redis::pipe();
        pipeline
            .cmd("ARLEN")
            .arg(&input.key)
            .cmd("ARCOUNT")
            .arg(&input.key)
            .cmd("ARNEXT")
            .arg(&input.key);
        let replies = pipeline
            .query_async::<Vec<Value>>(&mut connection)
            .await
            .map_err(map_command_error)?;
        if replies.len() != 3 {
            return Err(AppError::CommandFailed);
        }
        parse_array_summary(
            &input.key,
            replies[0].clone(),
            replies[1].clone(),
            replies[2].clone(),
        )
    }

    async fn get_array_range(
        &self,
        input: ArrayRangeInput,
    ) -> Result<crate::redis_ws::domain::ArrayRange, AppError> {
        input.validate()?;
        let mut connection = self.array_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "array").await?;
        let reply = build_array_range_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        parse_array_range(reply, &input.start, &input.end)
    }

    async fn scan_array(
        &self,
        input: ArrayScanInput,
    ) -> Result<crate::redis_ws::domain::ArrayScan, AppError> {
        input.validate()?;
        let mut connection = self.array_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "array").await?;
        let reply = build_array_scan_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        parse_array_scan(reply, input.limit)
    }

    async fn get_array_elements(
        &self,
        input: ArrayMultiGetInput,
    ) -> Result<Vec<Option<String>>, AppError> {
        input.validate()?;
        let mut connection = self.array_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "array").await?;
        let reply = build_array_multi_get_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        parse_array_multi_get(reply)
    }

    async fn set_array_element(
        &self,
        input: SetArrayElementInput,
    ) -> Result<crate::redis_ws::domain::ArrayMutationResult, AppError> {
        input.validate()?;
        let mut connection = self.array_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "array").await?;
        build_array_set_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        Ok(crate::redis_ws::domain::ArrayMutationResult {
            affected: 1,
            key_exists: true,
            next_index: None,
        })
    }

    async fn append_array_elements(
        &self,
        input: AppendArrayInput,
    ) -> Result<crate::redis_ws::domain::ArrayMutationResult, AppError> {
        input.validate()?;
        let mut connection = self.array_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "array").await?;
        let length = ::redis::cmd("ARLEN")
            .arg(&input.key)
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        let index = value_as_decimal_string(&length)?;
        if index == u64::MAX.to_string() {
            return Err(AppError::InvalidInput);
        }
        build_array_append_command(&input.key, &index, &input.values)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        Ok(crate::redis_ws::domain::ArrayMutationResult {
            affected: input.values.len() as u64,
            key_exists: true,
            next_index: Some(index),
        })
    }

    async fn delete_array_elements(
        &self,
        input: DeleteArrayElementsInput,
    ) -> Result<crate::redis_ws::domain::ArrayMutationResult, AppError> {
        input.validate()?;
        let mut connection = self.array_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "array").await?;
        let reply = build_array_delete_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        let affected = value_as_decimal_string(&reply)?
            .parse::<u64>()
            .map_err(|_| AppError::CommandFailed)?;
        let key_exists = redis_key_exists(&mut connection, &input.key).await?;
        Ok(crate::redis_ws::domain::ArrayMutationResult {
            affected,
            key_exists,
            next_index: None,
        })
    }

    async fn delete_array_range(
        &self,
        input: DeleteArrayRangeInput,
    ) -> Result<crate::redis_ws::domain::ArrayMutationResult, AppError> {
        input.validate()?;
        let mut connection = self.array_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "array").await?;
        let reply = build_array_delete_range_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        let affected = value_as_decimal_string(&reply)?
            .parse::<u64>()
            .map_err(|_| AppError::CommandFailed)?;
        let key_exists = redis_key_exists(&mut connection, &input.key).await?;
        Ok(crate::redis_ws::domain::ArrayMutationResult {
            affected,
            key_exists,
            next_index: None,
        })
    }

    async fn search_array(
        &self,
        input: crate::redis_ws::domain::SearchArrayInput,
    ) -> Result<crate::redis_ws::domain::ArraySearchResult, AppError> {
        input.validate()?;
        let mut connection = self.array_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "array").await?;
        let reply = build_array_search_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        parse_array_search_with_values(reply, input.limit, input.with_values)
    }

    async fn aggregate_array(
        &self,
        input: AggregateArrayInput,
    ) -> Result<crate::redis_ws::domain::ArrayAggregateResult, AppError> {
        input.validate()?;
        let mut connection = self.array_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "array").await?;
        let operation = input.operation.clone();
        let reply = build_array_aggregate_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        parse_array_aggregate(reply, &operation)
    }

    async fn create_vector_set(&self, input: CreateVectorSetInput) -> Result<KeyValue, AppError> {
        input.validate()?;
        let mut connection = self.vector_set_connection(&input.connection_id).await?;
        if redis_key_exists(&mut connection, &input.key).await? {
            return Err(AppError::CommandFailed);
        }

        let mut pipeline = ::redis::pipe();
        for element in &input.elements {
            pipeline.add_command(build_vadd_command(
                &input.key,
                element,
                Some(input.dimension),
            )?);
        }
        if let Some(ttl_ms) = input.ttl_ms {
            validate_ttl(ttl_ms)?;
            pipeline.cmd("PEXPIRE").arg(&input.key).arg(ttl_ms);
        }
        pipeline
            .query_async::<Vec<Value>>(&mut connection)
            .await
            .map_err(map_command_error)?;
        read_key(&mut connection, &input.key).await
    }

    async fn add_vector_set_elements(
        &self,
        input: AddVectorSetElementsInput,
    ) -> Result<(), AppError> {
        input.validate()?;
        let mut connection = self.vector_set_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "vector-set").await?;
        let expected_dimension = read_vector_set_dimension(&mut connection, &input.key).await?;
        let mut pipeline = ::redis::pipe();
        for element in &input.elements {
            pipeline.add_command(build_vadd_command(&input.key, element, expected_dimension)?);
        }
        pipeline
            .query_async::<Vec<Value>>(&mut connection)
            .await
            .map_err(map_command_error)?;
        Ok(())
    }

    async fn get_vector_set_summary(
        &self,
        input: VectorSetKeyInput,
    ) -> Result<VectorSetSummary, AppError> {
        input.validate()?;
        let mut connection = self.vector_set_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "vector-set").await?;
        let mut pipeline = ::redis::pipe();
        pipeline
            .cmd("VCARD")
            .arg(&input.key)
            .cmd("VINFO")
            .arg(&input.key);
        let replies = pipeline
            .query_async::<Vec<Value>>(&mut connection)
            .await
            .map_err(map_command_error)?;
        if replies.len() != 2 {
            return Err(AppError::CommandFailed);
        }
        let total = value_as_decimal_string(&replies[0])?;
        let (dimension, quantization) = parse_vector_set_info(replies[1].clone())?;
        Ok(VectorSetSummary {
            key: input.key,
            total,
            dimension,
            quantization,
        })
    }

    async fn list_vector_set_elements(
        &self,
        input: crate::redis_ws::domain::ListVectorSetElementsInput,
    ) -> Result<VectorSetPage, AppError> {
        input.validate()?;
        let mut connection = self.vector_set_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "vector-set").await?;

        let (names, pagination_supported) = match build_vrange_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
        {
            Ok(reply) => (parse_vector_set_page(reply, input.limit)?, true),
            Err(error) if is_unknown_command_error(&error) => {
                let reply = ::redis::cmd("VRANDMEMBER")
                    .arg(&input.key)
                    .arg(input.limit)
                    .query_async::<Value>(&mut connection)
                    .await
                    .map_err(map_command_error)?;
                (parse_vector_set_page(reply, input.limit)?, false)
            }
            Err(error) => return Err(map_command_error(error)),
        };
        let cursor = if pagination_supported && names.len() == input.limit {
            names.last().map(|name| format!("({name}"))
        } else {
            None
        };
        let has_more = pagination_supported && cursor.is_some();
        let elements = load_vector_set_page_elements(&mut connection, &input.key, names).await?;
        Ok(VectorSetPage {
            elements,
            cursor,
            has_more,
        })
    }

    async fn get_vector_set_element(
        &self,
        input: VectorSetElementInput,
    ) -> Result<VectorSetElement, AppError> {
        input.validate()?;
        let mut connection = self.vector_set_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "vector-set").await?;
        read_vector_set_element_with_connection(&mut connection, &input.key, &input.element).await
    }

    async fn set_vector_set_attributes(
        &self,
        input: SetVectorSetAttributesInput,
    ) -> Result<VectorSetElement, AppError> {
        input.validate()?;
        let mut connection = self.vector_set_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "vector-set").await?;
        build_vsetattr_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        read_vector_set_element_with_connection(&mut connection, &input.key, &input.element).await
    }

    async fn delete_vector_set_attributes(
        &self,
        input: VectorSetElementInput,
    ) -> Result<(), AppError> {
        input.validate()?;
        let mut connection = self.vector_set_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "vector-set").await?;
        let mut command = ::redis::cmd("VSETATTR");
        command.arg(&input.key).arg(&input.element).arg("{}");
        command
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        Ok(())
    }

    async fn delete_vector_set_elements(
        &self,
        input: DeleteVectorSetElementsInput,
    ) -> Result<u64, AppError> {
        input.validate()?;
        let mut connection = self.vector_set_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "vector-set").await?;
        let mut pipeline = ::redis::pipe();
        for element in &input.elements {
            let single = DeleteVectorSetElementsInput {
                connection_id: input.connection_id.clone(),
                key: input.key.clone(),
                elements: vec![element.clone()],
            };
            pipeline.add_command(build_vrem_command(&single)?);
        }
        let replies = pipeline
            .query_async::<Vec<Value>>(&mut connection)
            .await
            .map_err(map_command_error)?;
        if replies.len() != input.elements.len() {
            return Err(AppError::CommandFailed);
        }
        let mut affected = 0_u64;
        for reply in replies {
            affected = affected
                .checked_add(
                    value_as_decimal_string(&reply)?
                        .parse::<u64>()
                        .map_err(|_| AppError::CommandFailed)?,
                )
                .ok_or(AppError::CommandFailed)?;
        }
        Ok(affected)
    }

    async fn search_vector_set(
        &self,
        input: VectorSimilarityQueryInput,
    ) -> Result<VectorSimilarityResult, AppError> {
        input.validate()?;
        let mut connection = self.vector_set_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "vector-set").await?;

        let (mut matches, with_attributes) = match build_vsim_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
        {
            Ok(reply) => (
                parse_vsim_reply(reply, input.with_attributes)?,
                input.with_attributes,
            ),
            Err(error) if input.with_attributes && is_with_attributes_unsupported(&error) => {
                let mut fallback = input.clone();
                fallback.with_attributes = false;
                let reply = build_vsim_command(&fallback)?
                    .query_async::<Value>(&mut connection)
                    .await
                    .map_err(map_command_error)?;
                (parse_vsim_reply(reply, false)?, false)
            }
            Err(error) => return Err(map_command_error(error)),
        };
        if !with_attributes {
            load_vector_set_match_attributes(&mut connection, &input.key, &mut matches).await?;
        }
        Ok(VectorSimilarityResult {
            has_more: matches.len() == input.count as usize,
            matches,
        })
    }

    async fn download_vector_embedding(
        &self,
        input: VectorSetElementInput,
    ) -> Result<String, AppError> {
        input.validate()?;
        let mut connection = self.vector_set_connection(&input.connection_id).await?;
        ensure_existing_key_type(&mut connection, &input.key, "vector-set").await?;
        let reply = build_vemb_command(&input.key, &input.element)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        if matches!(reply, Value::Nil) {
            return Err(AppError::KeyNotFound);
        }
        let element = parse_vector_set_element(reply, Value::Nil, &input.element)?;
        element.vector_base64.ok_or(AppError::InvalidInput)
    }

    async fn get_module_capabilities(
        &self,
        connection_id: &str,
    ) -> Result<ModuleCapabilities, AppError> {
        validate_connection_id(connection_id)?;
        let (snapshot, cached) = self.active_snapshot(connection_id).await?;
        if let Some(capabilities) = cached {
            return Ok(capabilities);
        }
        let mut connection = snapshot.client.connection().await?;
        let capabilities = probe_module_capabilities(&mut connection).await?;
        let _ = self
            .cache_capabilities_if_current(connection_id, snapshot.token, capabilities.clone())
            .await;
        Ok(capabilities)
    }

    async fn list_search_indexes(
        &self,
        connection_id: &str,
    ) -> Result<ListSearchIndexesResult, AppError> {
        let input = crate::redis_ws::domain::ListSearchIndexesInput {
            connection_id: connection_id.to_owned(),
        };
        input.validate()?;
        let mut connection = self.search_connection(connection_id).await?;
        let reply = ::redis::cmd("FT._LIST")
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        Ok(ListSearchIndexesResult {
            indexes: parse_search_index_list(reply)?,
        })
    }

    async fn create_search_index(&self, input: CreateSearchIndexInput) -> Result<(), AppError> {
        input.validate()?;
        let context = self.capability_connection(&input.connection_id).await?;
        if !context.capabilities.search_compatible() {
            return Err(AppError::UnsupportedFeature);
        }
        input.validate_search_version(context.capabilities.search_version.as_deref())?;
        let mut connection = context.connection;
        build_create_search_index_command(&input)?
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        Ok(())
    }

    async fn get_search_index(&self, input: SearchIndexInput) -> Result<SearchIndexInfo, AppError> {
        input.validate()?;
        let mut connection = self.search_connection(&input.connection_id).await?;
        let reply = ::redis::cmd("FT.INFO")
            .arg(&input.index)
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        parse_search_index_info(reply)
    }

    async fn delete_search_index(&self, input: SearchIndexInput) -> Result<(), AppError> {
        input.validate()?;
        let mut connection = self.search_connection(&input.connection_id).await?;
        ::redis::cmd("FT.DROPINDEX")
            .arg(&input.index)
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        Ok(())
    }

    async fn search_keys(&self, input: SearchQueryInput) -> Result<SearchQueryResult, AppError> {
        input.validate()?;
        let mut connection = self.search_connection(&input.connection_id).await?;
        let max_results = ::redis::cmd("FT.CONFIG")
            .arg("GET")
            .arg("MAXSEARCHRESULTS")
            .query_async::<Value>(&mut connection)
            .await
            .ok()
            .and_then(parse_max_search_results);
        let safe_limit = max_results
            .and_then(|value| u32::try_from(value.saturating_sub(input.offset)).ok())
            .map_or(input.limit, |value| input.limit.min(value));
        if safe_limit == 0 {
            return Err(AppError::InvalidInput);
        }
        let mut command = ::redis::cmd("FT.SEARCH");
        command.arg(&input.index).arg(&input.query);
        if !input.include_content {
            command.arg("NOCONTENT");
        }
        let reply = command
            .arg("LIMIT")
            .arg(input.offset)
            .arg(safe_limit)
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        let mut result =
            parse_search_query(reply, input.offset, safe_limit, input.include_content)?;
        result.max_results = max_results;
        if let Some(max_results) = max_results {
            result.next_offset = result.next_offset.filter(|next| *next < max_results);
        }
        if result.keys.is_empty() {
            return Ok(result);
        }

        let mut pipeline = ::redis::pipe();
        for key in &result.keys {
            pipeline.cmd("TYPE").arg(&key.key);
        }
        let key_types = pipeline
            .query_async::<Vec<String>>(&mut connection)
            .await
            .map_err(map_command_error)?;
        if key_types.len() != result.keys.len() {
            return Err(AppError::CommandFailed);
        }
        for (key, key_type) in result.keys.iter_mut().zip(key_types) {
            key.key_type = key_type;
        }
        Ok(result)
    }

    async fn get_key_search_indexes(
        &self,
        input: GetKeySearchIndexesInput,
    ) -> Result<Vec<KeySearchIndexSummary>, AppError> {
        input.validate()?;
        let mut connection = self.search_connection(&input.connection_id).await?;
        let key_type = ::redis::cmd("TYPE")
            .arg(&input.key)
            .query_async::<String>(&mut connection)
            .await
            .map_err(map_command_error)?;
        let normalized_key_type = key_type.to_ascii_lowercase();
        if !matches!(
            normalized_key_type.as_str(),
            "hash" | "rejson-rl" | "rejson-rs" | "json"
        ) {
            return Ok(Vec::new());
        }

        let list_reply = ::redis::cmd("FT._LIST")
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        let indexes = parse_search_index_list(list_reply)?;
        let mut matches = Vec::new();
        for chunk in indexes.chunks(32) {
            let mut pipeline = ::redis::pipe();
            for index in chunk {
                pipeline.cmd("FT.INFO").arg(&index.name);
            }
            let replies = pipeline
                .query_async::<Vec<Value>>(&mut connection)
                .await
                .map_err(map_command_error)?;
            if replies.len() != chunk.len() {
                return Err(AppError::CommandFailed);
            }
            for (index, reply) in chunk.iter().zip(replies) {
                let Ok(info) = parse_search_index_info(reply) else {
                    continue;
                };
                if search_index_covers_key(&info, &input.key, &normalized_key_type) {
                    matches.push(KeySearchIndexSummary {
                        name: index.name.clone(),
                        key_type: info.key_type,
                        prefixes: info.prefixes,
                    });
                }
            }
        }
        Ok(matches)
    }

    async fn get_json_path(&self, input: GetJsonPathInput) -> Result<JsonPathValue, AppError> {
        input.validate()?;
        let context = self.capability_connection(&input.connection_id).await?;
        if !context.capabilities.json_supported {
            return Err(AppError::UnsupportedDataType);
        }
        let legacy = json_path_uses_legacy_syntax(&context.capabilities);
        let mut connection = context.connection;
        read_json_path(&mut connection, input, legacy).await
    }

    async fn set_json_path(&self, input: SetJsonPathInput) -> Result<JsonMutationResult, AppError> {
        input.validate()?;
        let context = self.capability_connection(&input.connection_id).await?;
        if !context.capabilities.json_supported {
            return Err(AppError::UnsupportedDataType);
        }
        let legacy = json_path_uses_legacy_syntax(&context.capabilities);
        let mut connection = context.connection;
        write_json_path(&mut connection, input, legacy).await
    }

    async fn append_json_array(
        &self,
        input: AppendJsonArrayInput,
    ) -> Result<JsonMutationResult, AppError> {
        input.validate()?;
        let context = self.capability_connection(&input.connection_id).await?;
        if !context.capabilities.json_supported {
            return Err(AppError::UnsupportedDataType);
        }
        let legacy = json_path_uses_legacy_syntax(&context.capabilities);
        let mut connection = context.connection;
        append_json_array_path(&mut connection, input, legacy).await
    }

    async fn delete_json_path(
        &self,
        input: DeleteJsonPathInput,
    ) -> Result<JsonMutationResult, AppError> {
        input.validate()?;
        let context = self.capability_connection(&input.connection_id).await?;
        if !context.capabilities.json_supported {
            return Err(AppError::UnsupportedDataType);
        }
        let legacy = json_path_uses_legacy_syntax(&context.capabilities);
        let mut connection = context.connection;
        delete_json_path_value(&mut connection, input, legacy).await
    }

    async fn set_key(&self, input: SetKeyInput) -> Result<KeyValue, AppError> {
        let mut connection = self.connection(&input.connection_id).await?;
        write_key(&mut connection, &input.key, &input.value).await?;
        read_key(&mut connection, &input.key).await
    }

    async fn create_key(&self, input: CreateKeyInput) -> Result<KeyValue, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let exists: i64 = ::redis::cmd("EXISTS")
            .arg(&input.key)
            .query_async::<i64>(&mut connection)
            .await
            .map_err(map_command_error)?;
        if exists > 0 {
            return Err(AppError::CommandFailed);
        }

        write_key(&mut connection, &input.key, &input.value).await?;
        if let Some(ttl_ms) = input.ttl_ms {
            apply_ttl(&mut connection, &input.key, ttl_ms).await?;
        }
        read_key(&mut connection, &input.key).await
    }

    async fn rename_key(&self, input: RenameKeyInput) -> Result<KeyValue, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let renamed: i64 = ::redis::cmd("RENAMENX")
            .arg(&input.key)
            .arg(&input.new_key)
            .query_async::<i64>(&mut connection)
            .await
            .map_err(map_command_error)?;
        if renamed == 0 {
            return Err(AppError::CommandFailed);
        }
        read_key(&mut connection, &input.new_key).await
    }

    async fn delete_key(
        &self,
        connection_id: &str,
        key: impl AsRef<[u8]> + Send + Sync,
    ) -> Result<(), AppError> {
        let key = key.as_ref();
        let mut connection = self.connection(connection_id).await?;
        ::redis::cmd("DEL")
            .arg(key)
            .query_async::<i64>(&mut connection)
            .await
            .map_err(map_command_error)?;
        Ok(())
    }

    async fn delete_keys(&self, input: DeleteKeysInput) -> Result<u64, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let deleted: i64 = ::redis::cmd("DEL")
            .arg(&input.keys)
            .query_async::<i64>(&mut connection)
            .await
            .map_err(map_command_error)?;
        u64::try_from(deleted).map_err(|_| AppError::CommandFailed)
    }

    async fn set_key_ttl(&self, input: SetKeyTtlInput) -> Result<i64, AppError> {
        validate_ttl(input.ttl_ms)?;
        let mut connection = self.connection(&input.connection_id).await?;
        let updated: i64 = ::redis::cmd("PEXPIRE")
            .arg(&input.key)
            .arg(input.ttl_ms)
            .query_async::<i64>(&mut connection)
            .await
            .map_err(map_command_error)?;
        if updated == 0 {
            return Err(AppError::CommandFailed);
        }
        ::redis::cmd("PTTL")
            .arg(&input.key)
            .query_async::<i64>(&mut connection)
            .await
            .map_err(map_command_error)
    }

    async fn get_key_info(&self, input: KeyInfoInput) -> Result<KeyInfo, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        read_key_info(&mut connection, &input.key).await
    }

    async fn get_stream_consumer_groups(
        &self,
        input: GetStreamConsumerGroupsInput,
    ) -> Result<Vec<StreamConsumerGroup>, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let reply = ::redis::cmd("XINFO")
            .arg("GROUPS")
            .arg(&input.key)
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        parse_stream_consumer_groups(reply)
    }

    async fn create_stream_consumer_group(
        &self,
        input: CreateStreamConsumerGroupInput,
    ) -> Result<(), AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        ::redis::cmd("XGROUP")
            .arg("CREATE")
            .arg(&input.key)
            .arg(&input.name)
            .arg(&input.last_delivered_id)
            .query_async::<String>(&mut connection)
            .await
            .map_err(map_command_error)?;
        Ok(())
    }

    async fn delete_stream_consumer_group(
        &self,
        input: DeleteStreamConsumerGroupInput,
    ) -> Result<u64, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let deleted = ::redis::cmd("XGROUP")
            .arg("DESTROY")
            .arg(&input.key)
            .arg(&input.name)
            .query_async::<i64>(&mut connection)
            .await
            .map_err(map_command_error)?;
        u64::try_from(deleted).map_err(|_| AppError::CommandFailed)
    }

    async fn get_stream_consumers(
        &self,
        input: GetStreamConsumersInput,
    ) -> Result<Vec<StreamConsumer>, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let reply = ::redis::cmd("XINFO")
            .arg("CONSUMERS")
            .arg(&input.key)
            .arg(&input.group)
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        parse_stream_consumers(reply)
    }

    async fn get_stream_pending_entries(
        &self,
        input: GetStreamPendingEntriesInput,
    ) -> Result<Vec<StreamPendingEntry>, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let mut command = ::redis::cmd("XPENDING");
        command
            .arg(&input.key)
            .arg(&input.group)
            .arg("-")
            .arg("+")
            .arg(input.count);
        if let Some(consumer) = input.consumer.as_deref() {
            command.arg(consumer);
        }
        let reply = command
            .query_async::<Value>(&mut connection)
            .await
            .map_err(map_command_error)?;
        parse_stream_pending_entries(reply)
    }

    async fn acknowledge_stream_pending_entries(
        &self,
        input: AcknowledgeStreamPendingEntriesInput,
    ) -> Result<u64, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let acknowledged = ::redis::cmd("XACK")
            .arg(&input.key)
            .arg(&input.group)
            .arg(&input.entries)
            .query_async::<i64>(&mut connection)
            .await
            .map_err(map_command_error)?;
        u64::try_from(acknowledged).map_err(|_| AppError::CommandFailed)
    }

    async fn delete_stream_consumer(
        &self,
        input: DeleteStreamConsumerInput,
    ) -> Result<u64, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let pending = ::redis::cmd("XGROUP")
            .arg("DELCONSUMER")
            .arg(&input.key)
            .arg(&input.group)
            .arg(&input.consumer)
            .query_async::<i64>(&mut connection)
            .await
            .map_err(map_command_error)?;
        u64::try_from(pending).map_err(|_| AppError::CommandFailed)
    }

    async fn export_keys(&self, input: ExportKeysInput) -> Result<Vec<ExportedKey>, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let mut exported = Vec::with_capacity(input.keys.len());
        for key in input.keys {
            let value = read_key(&mut connection, &key).await?;
            exported.push(ExportedKey {
                key,
                ttl_ms: value.ttl_ms,
                value: value.value,
            });
        }
        Ok(exported)
    }

    async fn import_keys(&self, input: ImportKeysInput) -> Result<u64, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let mut imported = 0_u64;
        for entry in input.entries {
            let exists: i64 = ::redis::cmd("EXISTS")
                .arg(&entry.key)
                .query_async::<i64>(&mut connection)
                .await
                .map_err(map_command_error)?;
            if exists > 0 {
                continue;
            }

            write_key(&mut connection, &entry.key, &entry.value).await?;
            if entry.ttl_ms >= 0 {
                apply_ttl(&mut connection, &entry.key, entry.ttl_ms).await?;
            }
            imported += 1;
        }
        Ok(imported)
    }

    async fn get_instance_overview(
        &self,
        connection_id: &str,
    ) -> Result<InstanceOverview, AppError> {
        let (snapshot, _) = self.active_snapshot(connection_id).await?;
        if matches!(snapshot.target, ConnectionTarget::Cluster(_)) {
            let token = snapshot.token;
            let topology = self
                .load_live_cluster_topology_snapshot(connection_id, snapshot)
                .await?;
            let overview = InstanceOverview::from_cluster_topology(&topology);
            self.ensure_generation_current(connection_id, token).await?;
            return Ok(overview);
        }
        let mut connection = snapshot.client.connection().await?;
        let info = ::redis::cmd("INFO")
            .query_async::<String>(&mut connection)
            .await
            .unwrap_or_default();
        let sections = parse_info_sections(&info);

        let modules = ::redis::cmd("MODULE")
            .arg("LIST")
            .query_async::<Value>(&mut connection)
            .await
            .map(parse_module_list)
            .unwrap_or_default();

        InstanceOverview::from_info_and_modules(&sections, modules)
    }

    async fn get_instance_details(&self, connection_id: &str) -> Result<InstanceDetails, AppError> {
        let (snapshot, _) = self.active_snapshot(connection_id).await?;
        if matches!(snapshot.target, ConnectionTarget::Cluster(_)) {
            return Err(AppError::UnsupportedFeature);
        }
        let mut connection = snapshot.client.connection().await?;
        load_instance_details(&mut connection).await
    }

    async fn get_cluster_topology(&self, connection_id: &str) -> Result<ClusterTopology, AppError> {
        self.load_live_cluster_topology(connection_id).await
    }

    async fn refresh_cluster_topology(
        &self,
        connection_id: &str,
    ) -> Result<ClusterTopology, AppError> {
        self.load_live_cluster_topology(connection_id).await
    }

    async fn analyze_database(
        &self,
        input: AnalyzeDatabaseInput,
    ) -> Result<DatabaseAnalysisReport, AppError> {
        input.validate()?;
        let (snapshot, _) = self.active_snapshot(&input.connection_id).await?;
        if matches!(snapshot.target, ConnectionTarget::Cluster(_)) {
            let connection_id = input.connection_id.clone();
            return self
                .analyze_cluster_database(&connection_id, snapshot, &input)
                .await;
        }
        let mut connection = snapshot.client.connection().await?;
        analyze_connection(&mut connection, snapshot.profile.database, &input).await
    }

    async fn get_database_overview(
        &self,
        connection_id: &str,
    ) -> Result<Vec<DatabaseOverview>, AppError> {
        let (snapshot, _) = self.active_snapshot(connection_id).await?;
        snapshot.profile.validate()?;
        if matches!(snapshot.target, ConnectionTarget::Cluster(_)) {
            return self
                .cluster_database_overview(connection_id, snapshot)
                .await;
        }
        let mut connection = snapshot.client.connection().await?;
        let info = ::redis::cmd("INFO")
            .arg("keyspace")
            .query_async::<String>(&mut connection)
            .await;

        if let Ok(info) = info {
            let sections = parse_info_sections(&info);
            if let Some(entries) = sections.get("Keyspace") {
                let mut databases = entries
                    .iter()
                    .filter(|(database, _)| database.starts_with("db"))
                    .map(|(database, line)| parse_keyspace_line(database, line))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .map(|overview| (overview.database, overview))
                    .collect::<HashMap<_, _>>();
                return Ok((0..=15)
                    .map(|database| {
                        databases.remove(&database).unwrap_or(DatabaseOverview {
                            database,
                            key_count: Some(0),
                            expires: Some(0),
                            avg_ttl_ms: Some(0),
                        })
                    })
                    .collect());
            }
        }

        let key_count: u64 = ::redis::cmd("DBSIZE")
            .query_async::<u64>(&mut connection)
            .await
            .map_err(map_command_error)?;
        Ok(vec![DatabaseOverview {
            database: snapshot.profile.database,
            key_count: Some(key_count),
            expires: None,
            avg_ttl_ms: None,
        }])
    }

    async fn select_database(
        &self,
        input: SelectDatabaseInput,
    ) -> Result<ConnectionProfile, AppError> {
        input.validate()?;
        let attempt = self.begin_connection_attempt(&input.connection_id).await;
        let result = async {
            let (old_profile, secrets) = self.connection_snapshot(&input.connection_id).await?;
            if old_profile.cluster.is_some() && input.database != 0 {
                return Err(AppError::UnsupportedFeature);
            }
            let mut new_profile = old_profile.clone();
            new_profile.database = input.database;
            let (handle, _) = self.connect_handle(&new_profile, &secrets).await?;
            Self::inspect_client(&handle.client).await?;

            self.publish_connection_if_current(
                &input.connection_id,
                attempt.token,
                handle,
                Some(&old_profile),
                &secrets,
            )
            .await?;
            Ok(new_profile)
        }
        .await;
        attempt.finish().await;
        result
    }

    async fn execute_command(
        &self,
        connection_id: &str,
        input: &str,
    ) -> Result<CommandResult, AppError> {
        let mut connection = self.connection(connection_id).await?;
        execute_tokenized_command(&mut connection, input).await
    }

    async fn execute_commands(
        &self,
        input: ExecuteCommandsInput,
    ) -> Result<Vec<CommandExecutionItem>, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let mut items = Vec::with_capacity(input.commands.len());
        for raw_command in input.commands {
            let command = raw_command.trim().to_owned();
            match execute_tokenized_command(&mut connection, &command).await {
                Ok(result) => items.push(CommandExecutionItem {
                    command,
                    result: Some(result),
                    error_code: None,
                }),
                Err(error) => {
                    items.push(CommandExecutionItem {
                        command,
                        result: None,
                        error_code: Some(error.code().to_owned()),
                    });
                    if !input.continue_on_error {
                        break;
                    }
                }
            }
        }
        Ok(items)
    }

    fn command_catalog(&self) -> Vec<CommandDefinition> {
        crate::redis_ws::domain::command_catalog()
    }
}

pub(super) async fn execute_tokenized_command(
    connection: &mut RoutedConnection,
    input: &str,
) -> Result<CommandResult, AppError> {
    let arguments = tokenize_command(input)?;
    connection.validate_user_command(&arguments)?;
    let mut command = ::redis::cmd(&arguments[0]);
    command.arg(&arguments[1..]);
    let value: Value = command
        .query_async::<Value>(connection)
        .await
        .map_err(map_command_error)?;
    command_result(value)
}

pub(super) async fn get_slow_log_config_with_connection(
    connection: &mut RoutedConnection,
) -> Result<SlowLogConfig, AppError> {
    let reply = ::redis::cmd("CONFIG")
        .arg("GET")
        .arg("slowlog-*")
        .query_async::<Value>(connection)
        .await
        .map_err(map_command_error)?;
    parse_slow_log_config_reply(reply)
}

pub(super) fn search_index_covers_key(
    info: &SearchIndexInfo,
    key: impl AsRef<[u8]> + Send + Sync,
    redis_key_type: &str,
) -> bool {
    let key = key.as_ref();
    let expected_type = match redis_key_type {
        "hash" => "hash",
        "rejson-rl" | "rejson-rs" | "json" => "json",
        _ => return false,
    };
    let index_type = info.key_type.trim().to_ascii_lowercase();
    let type_matches = match expected_type {
        "hash" => index_type == "hash",
        "json" => index_type == "json",
        _ => false,
    };
    type_matches
        && (info.prefixes.is_empty()
            || info
                .prefixes
                .iter()
                .any(|prefix| key.starts_with(prefix.as_bytes())))
}
