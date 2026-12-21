//! Vector Set 读取辅助函数。

use ::redis::Value;

use crate::redis_ws::{
    domain::{VectorSetElement, VectorSimilarityMatch},
    error::AppError,
};

use crate::redis_ws::redis::{
    routed_connection::RoutedConnection,
    vector_set::{
        build_vemb_command, build_vgetattr_command, parse_vector_set_attributes,
        parse_vector_set_element, parse_vector_set_info,
    },
};

use super::*;

pub(super) async fn read_vector_set_dimension(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
) -> Result<Option<u32>, AppError> {
    let key = key.as_ref();
    let reply = ::redis::cmd("VINFO")
        .arg(key)
        .query_async::<Value>(connection)
        .await
        .map_err(map_command_error)?;
    parse_vector_set_info(reply).map(|(dimension, _)| dimension)
}

pub(super) async fn read_vector_set_element_with_connection(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
    element: &str,
) -> Result<VectorSetElement, AppError> {
    let key = key.as_ref();
    let mut pipeline = ::redis::pipe();
    pipeline
        .add_command(build_vemb_command(key, element)?)
        .add_command(build_vgetattr_command(key, element)?);
    let replies = pipeline
        .query_async::<Vec<Value>>(connection)
        .await
        .map_err(map_command_error)?;
    if replies.len() != 2 {
        return Err(AppError::CommandFailed);
    }
    if matches!(replies[0], Value::Nil) && matches!(replies[1], Value::Nil) {
        return Err(AppError::KeyNotFound);
    }
    parse_vector_set_element(replies[0].clone(), replies[1].clone(), element)
}

pub(super) async fn load_vector_set_page_elements(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
    names: Vec<String>,
) -> Result<Vec<VectorSetElement>, AppError> {
    let key = key.as_ref();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut pipeline = ::redis::pipe();
    for name in &names {
        pipeline.add_command(build_vgetattr_command(key, name)?);
    }
    let replies = pipeline
        .query_async::<Vec<Value>>(connection)
        .await
        .map_err(map_command_error)?;
    if replies.len() != names.len() {
        return Err(AppError::CommandFailed);
    }
    names
        .into_iter()
        .zip(replies)
        .map(|(name, reply)| {
            Ok(VectorSetElement {
                name,
                score: None,
                vector_base64: None,
                attributes: parse_vector_set_attributes(reply)?,
            })
        })
        .collect()
}

pub(super) async fn load_vector_set_match_attributes(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
    matches: &mut [VectorSimilarityMatch],
) -> Result<(), AppError> {
    let key = key.as_ref();
    if matches.is_empty() {
        return Ok(());
    }
    let mut pipeline = ::redis::pipe();
    for item in matches.iter() {
        pipeline.add_command(build_vgetattr_command(key, &item.name)?);
    }
    let replies = pipeline
        .query_async::<Vec<Value>>(connection)
        .await
        .map_err(map_command_error)?;
    if replies.len() != matches.len() {
        return Err(AppError::CommandFailed);
    }
    for (item, reply) in matches.iter_mut().zip(replies) {
        item.attributes = parse_vector_set_attributes(reply)?;
    }
    Ok(())
}
