//! RedisOperations 之外的公开操作：Pub/Sub、Profiler、浏览器键操作等。

use crate::redis_ws::{
    domain::{
        KeySummary, KeyValue, ProfilerSession, PubSubSession, RenameKeyInput, ScanAllKeysInput,
        ScanKeysInput, StartProfilerInput, StartPubSubInput, StopProfilerInput, StopPubSubInput,
    },
    error::AppError,
};

use crate::redis_ws::redis::observability::map_pubsub_error;

use super::*;

impl RedisService {
    pub async fn claim_stream_pending_entries(
        &self,
        input: crate::redis_ws::domain::ClaimStreamPendingEntriesInput,
    ) -> Result<Vec<String>, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        ::redis::cmd("XCLAIM")
            .arg(&input.key)
            .arg(&input.group)
            .arg(&input.consumer)
            .arg(input.min_idle_ms)
            .arg(&input.entries)
            .arg("JUSTID")
            .query_async::<Vec<String>>(&mut connection)
            .await
            .map_err(map_command_error)
    }

    pub async fn start_pub_sub(
        &self,
        app: tauri::AppHandle,
        input: StartPubSubInput,
    ) -> Result<PubSubSession, AppError> {
        input.validate()?;
        let (snapshot, _) = self.active_snapshot(&input.connection_id).await?;
        let client = snapshot.client.standalone_client()?.clone();
        let mut pubsub = client.pubsub().await?;
        for topic in input.normalized_topics() {
            if topic.pattern {
                pubsub
                    .psubscribe(topic.name)
                    .await
                    .map_err(map_pubsub_error)?;
            } else {
                pubsub
                    .subscribe(topic.name)
                    .await
                    .map_err(map_pubsub_error)?;
            }
        }
        let connection_id = input.connection_id.clone();
        self.register_observability_if_current(&connection_id, snapshot.token, || {
            self.pubsub.start(app, pubsub, input)
        })
        .await
    }

    /// Browser collection values are placeholders; the dedicated editor reads bounded pages.
    /// Full reads remain available to explicit export and legacy operations through get_key.
    pub async fn get_browser_key(
        &self,
        connection_id: &str,
        key: impl AsRef<[u8]> + Send + Sync,
    ) -> Result<KeyValue, AppError> {
        let key = key.as_ref();
        if key.len() > 65536 {
            return Err(AppError::InvalidInput);
        }
        let mut connection = self.connection(connection_id).await?;
        read_key_mode(&mut connection, key, true).await
    }

    pub async fn scan_all_keys(
        &self,
        input: ScanAllKeysInput,
    ) -> Result<Vec<KeySummary>, AppError> {
        let input = ScanKeysInput::from(input);
        input.validate()?;
        let token = self.active_snapshot(&input.connection_id).await?.0.token;
        let connection_id = &input.connection_id;
        let keys = crate::redis_ws::redis::key_ops::collect_scan_pages(|cursor| {
            let page_input = ScanKeysInput {
                cursor,
                ..input.clone()
            };
            async move {
                self.ensure_generation_current(connection_id, token).await?;
                let page = self.scan_keys(page_input).await;
                // A reconnect or database switch invalidates every page accumulated so far.
                self.ensure_generation_current(connection_id, token).await?;
                page
            }
        })
        .await?;
        self.ensure_generation_current(connection_id, token).await?;
        Ok(keys)
    }

    pub async fn rename_browser_key(&self, input: RenameKeyInput) -> Result<KeyValue, AppError> {
        input.validate()?;
        let mut connection = self.connection(&input.connection_id).await?;
        let renamed: i64 = ::redis::cmd("RENAMENX")
            .arg(&input.key)
            .arg(&input.new_key)
            .query_async(&mut connection)
            .await
            .map_err(map_command_error)?;
        if renamed == 0 {
            return Err(AppError::CommandFailed);
        }
        read_key_mode(&mut connection, &input.new_key, true).await
    }

    pub async fn stop_pub_sub(&self, input: StopPubSubInput) -> Result<(), AppError> {
        self.pubsub.stop(input)
    }

    pub async fn start_profiler(
        &self,
        app: tauri::AppHandle,
        input: StartProfilerInput,
    ) -> Result<ProfilerSession, AppError> {
        input.validate()?;
        let (snapshot, _) = self.active_snapshot(&input.connection_id).await?;
        let client = snapshot.client.standalone_client()?.clone();
        let monitor = client.monitor_stream().await?;
        let connection_id = input.connection_id.clone();
        self.register_observability_if_current(&connection_id, snapshot.token, || {
            self.profiler.start(app, monitor, input)
        })
        .await
    }

    pub async fn stop_profiler(&self, input: StopProfilerInput) -> Result<(), AppError> {
        self.profiler.stop(input)
    }
}
