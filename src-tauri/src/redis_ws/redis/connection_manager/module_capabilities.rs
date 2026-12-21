//! 模块能力探测、缓存与按能力获取连接。

use ::redis::Value;

use crate::redis_ws::{domain::ModuleCapabilities, error::AppError};

use crate::redis_ws::redis::{
    capabilities::{
        build_command_info_command, is_array_command_set_supported,
        is_vector_set_command_set_supported, parse_command_info,
    },
    json_ops::parse_module_capabilities,
    routed_connection::RoutedConnection,
};

use super::*;

impl RedisService {
    pub(in crate::redis_ws::redis) async fn search_vector_connection(
        &self,
        connection_id: &str,
    ) -> Result<RoutedConnection, AppError> {
        let context = self.capability_connection(connection_id).await?;
        if !context.capabilities.search_compatible() {
            return Err(AppError::UnsupportedFeature);
        }
        crate::redis_ws::domain::search::SearchVectorQueryInput::validate_search_version(
            context.capabilities.search_version.as_deref(),
        )?;
        Ok(context.connection)
    }

    pub(in crate::redis_ws::redis) async fn search_connection(
        &self,
        connection_id: &str,
    ) -> Result<RoutedConnection, AppError> {
        let context = self.capability_connection(connection_id).await?;
        if !context.capabilities.search_compatible() {
            return Err(AppError::UnsupportedFeature);
        }
        Ok(context.connection)
    }

    pub(super) async fn array_connection(
        &self,
        connection_id: &str,
    ) -> Result<RoutedConnection, AppError> {
        let context = self.capability_connection(connection_id).await?;
        if !context.capabilities.array_supported {
            return Err(AppError::UnsupportedFeature);
        }
        Ok(context.connection)
    }

    pub(super) async fn vector_set_connection(
        &self,
        connection_id: &str,
    ) -> Result<RoutedConnection, AppError> {
        let context = self.capability_connection(connection_id).await?;
        if !context.capabilities.vector_set_supported {
            return Err(AppError::UnsupportedFeature);
        }
        Ok(context.connection)
    }

    #[cfg(test)]
    pub(super) async fn capture_capability_token(&self, connection_id: &str) -> u64 {
        self.generations
            .read()
            .await
            .get(connection_id)
            .copied()
            .unwrap_or(0)
    }

    pub(super) async fn cache_capabilities_if_current(
        &self,
        connection_id: &str,
        token: u64,
        capabilities: ModuleCapabilities,
    ) -> bool {
        let generations = self.generations.write().await;
        if generations.get(connection_id).copied().unwrap_or(0) != token {
            return false;
        }

        self.capabilities
            .write()
            .await
            .insert(connection_id.to_owned(), capabilities);
        true
    }
}

pub(super) async fn probe_module_capabilities(
    connection: &mut RoutedConnection,
) -> Result<ModuleCapabilities, AppError> {
    let module_reply = match ::redis::cmd("MODULE")
        .arg("LIST")
        .query_async::<Value>(connection)
        .await
    {
        Ok(reply) => reply,
        Err(error) if is_unknown_command_error(&error) => Value::Array(Vec::new()),
        Err(error) => return Err(map_command_error(error)),
    };
    let module_capabilities = parse_module_capabilities(module_reply)?;
    let command_reply = match build_command_info_command()
        .query_async::<Value>(connection)
        .await
    {
        Ok(reply) => reply,
        Err(error) if is_unknown_command_error(&error) => Value::Array(Vec::new()),
        Err(error) => return Err(map_command_error(error)),
    };
    let commands = parse_command_info(command_reply)?;
    let mut capabilities = ModuleCapabilities::from_modules_and_commands(
        module_capabilities.modules,
        commands.clone(),
    );
    capabilities.array_supported = is_array_command_set_supported(&commands);
    capabilities.vector_set_supported = is_vector_set_command_set_supported(&commands);
    Ok(capabilities)
}
