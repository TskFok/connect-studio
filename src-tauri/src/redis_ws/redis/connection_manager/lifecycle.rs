//! 连接代际（generation）、打开/发布/关闭的生命周期控制。

use std::collections::HashMap;

use crate::redis_ws::{domain::ConnectionProfile, error::AppError, persistence::ConnectionSecrets};

use super::*;

impl RedisService {
    pub(super) async fn register_observability_if_current<T>(
        &self,
        connection_id: &str,
        token: u64,
        register: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let generations = self.generations.read().await;
        if generations.get(connection_id).copied().unwrap_or(0) != token {
            return Err(AppError::OperationCancelled);
        }
        register()
    }

    pub(super) async fn ensure_generation_current(
        &self,
        connection_id: &str,
        token: u64,
    ) -> Result<(), AppError> {
        let generations = self.generations.read().await;
        if generations.get(connection_id).copied().unwrap_or(0) == token {
            Ok(())
        } else {
            Err(AppError::OperationCancelled)
        }
    }

    #[cfg(test)]
    pub(super) async fn bump_connection_generation(&self, connection_id: &str) -> u64 {
        let mut generations = self.generations.write().await;
        bump_generation(&mut generations, connection_id)
    }

    pub(super) async fn begin_connection_attempt(
        &self,
        connection_id: &str,
    ) -> PendingConnectionAttempt {
        let mut generations = self.generations.write().await;
        let token = bump_generation(&mut generations, connection_id);
        self.pending_attempts
            .lock()
            .await
            .insert(connection_id.to_owned(), token);
        PendingConnectionAttempt {
            connection_id: connection_id.to_owned(),
            token,
            generations: self.generations.clone(),
            pending: self.pending_attempts.clone(),
            armed: true,
        }
    }

    pub(crate) async fn close_connection_if_current(
        &self,
        connection_id: &str,
        token: u64,
    ) -> Result<bool, AppError> {
        self.close_connection_for_generation(connection_id, Some(token))
            .await
    }

    pub(super) async fn close_connection_for_generation(
        &self,
        connection_id: &str,
        expected: Option<u64>,
    ) -> Result<bool, AppError> {
        let mut generations = self.generations.write().await;
        let mut pending = self.pending_attempts.lock().await;
        let mut capabilities = self.capabilities.write().await;
        let mut active = self.active.write().await;
        if expected.is_some_and(|token| {
            active
                .get(connection_id)
                .and_then(|handle| handle.published_token)
                != Some(token)
        }) {
            return Ok(false);
        }
        // Expire every old snapshot/task even when a newer connection is pending.
        // Its independent attempt token remains valid until publication or cancellation.
        bump_generation(&mut generations, connection_id);
        if expected.is_none() {
            pending.remove(connection_id);
        }
        self.pubsub.cancel_connection(connection_id);
        self.profiler.cancel_connection(connection_id);
        capabilities.remove(connection_id);
        active.remove(connection_id);
        Ok(true)
    }

    pub(super) async fn publish_connection_if_current(
        &self,
        connection_id: &str,
        token: u64,
        mut handle: ConnectionHandle,
        previous_profile: Option<&ConnectionProfile>,
        expected_secrets: &ConnectionSecrets,
    ) -> Result<u64, AppError> {
        // Serialize the check, optional persistence, cache invalidation and publication.
        // Network work must stay outside this guard so close/newer attempts can cancel it.
        let _transaction = self.profile_transaction().await;
        let mut generations = self.generations.write().await;
        let mut pending = self.pending_attempts.lock().await;
        if pending.get(connection_id).copied() != Some(token) {
            return Err(AppError::OperationCancelled);
        }
        let mut capabilities = self.capabilities.write().await;
        let mut active = self.active.write().await;

        // Reload under the transaction lock: neither an edited/deleted profile nor
        // rotated credentials may publish a connection built from an earlier snapshot.
        let old_profiles = self.profiles.load()?;
        let current_profile = old_profiles
            .iter()
            .find(|profile| profile.id == connection_id)
            .filter(|profile| *profile == previous_profile.unwrap_or(&handle.profile))
            .ok_or(AppError::OperationCancelled)?;
        if self.connection_secrets(current_profile)? != *expected_secrets {
            return Err(AppError::OperationCancelled);
        }

        if previous_profile.is_some() {
            let mut profiles = old_profiles.clone();
            let profile = profiles
                .iter_mut()
                .find(|profile| profile.id == connection_id)
                .ok_or(AppError::OperationCancelled)?;
            *profile = handle.profile.clone();
            if self.profiles.save(&profiles).is_err() {
                let _ = self.profiles.save(&old_profiles);
                return Err(AppError::PersistenceFailed);
            }
        }

        // The generation guard stays held across synchronous persistence and publication,
        // so no close or newer operation can invalidate the token between these steps.
        self.pubsub.cancel_connection(connection_id);
        self.profiler.cancel_connection(connection_id);
        // Probes started against the previous active handle during this attempt must
        // also expire, even though they captured the attempt's generation.
        let published_token = bump_generation(&mut generations, connection_id);
        handle.published_token = Some(published_token);
        pending.remove(connection_id);
        capabilities.remove(connection_id);
        active.insert(connection_id.to_owned(), handle);
        Ok(published_token)
    }
}

pub(super) fn bump_generation(generations: &mut HashMap<String, u64>, connection_id: &str) -> u64 {
    let next = generations
        .get(connection_id)
        .copied()
        .unwrap_or(0)
        .wrapping_add(1);
    generations.insert(connection_id.to_owned(), next);
    next
}
