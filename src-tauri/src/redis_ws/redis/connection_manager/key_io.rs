//! 键值读写、TTL、键信息与回复值转换。

use crate::redis_ws::domain::RedisBytes;

use ::redis::Value;

use crate::redis_ws::{
    domain::{
        normalize_key_type, CommandResult, HashEntry, KeyInfo, KeyValue, RedisValue,
        SortedSetEntry, StreamEntry,
    },
    error::AppError,
};

use crate::redis_ws::redis::{
    capabilities::parse_vector_set_info_summary,
    key_ops::{decode_json_value, decode_stream_entry, encode_json_value, encode_stream_entry},
    routed_connection::RoutedConnection,
};

use super::*;

pub(crate) async fn key_size(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
    key_type: &str,
) -> Result<Option<u64>, AppError> {
    let key = key.as_ref();
    let Some(command) = key_size_command(key_type) else {
        return Ok(None);
    };
    ::redis::cmd(command)
        .arg(key)
        .query_async::<u64>(connection)
        .await
        .map(Some)
        .map_err(map_command_error)
}

pub(crate) fn key_size_command(key_type: &str) -> Option<&'static str> {
    Some(match key_type {
        "string" => "STRLEN",
        "hash" => "HLEN",
        "list" => "LLEN",
        "set" => "SCARD",
        "zset" => "ZCARD",
        "stream" => "XLEN",
        "array" => "ARLEN",
        "vectorset" | "vector-set" => "VCARD",
        _ => return None,
    })
}

pub(super) async fn ensure_existing_key_type(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
    expected: &str,
) -> Result<(), AppError> {
    let key = key.as_ref();
    let key_type: String = ::redis::cmd("TYPE")
        .arg(key)
        .query_async::<String>(connection)
        .await
        .map_err(map_command_error)?;
    if key_type == "none" {
        return Err(AppError::KeyNotFound);
    }
    if normalize_key_type(&key_type) != Some(expected) {
        return Err(AppError::UnsupportedDataType);
    }
    Ok(())
}

pub(super) async fn redis_key_exists(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
) -> Result<bool, AppError> {
    let key = key.as_ref();
    let exists: i64 = ::redis::cmd("EXISTS")
        .arg(key)
        .query_async::<i64>(connection)
        .await
        .map_err(map_command_error)?;
    Ok(exists > 0)
}

pub(super) async fn apply_ttl(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
    ttl_ms: i64,
) -> Result<i64, AppError> {
    let key = key.as_ref();
    validate_ttl(ttl_ms)?;
    let updated: i64 = ::redis::cmd("PEXPIRE")
        .arg(key)
        .arg(ttl_ms)
        .query_async::<i64>(connection)
        .await
        .map_err(map_command_error)?;
    if updated == 0 {
        return Err(AppError::CommandFailed);
    }
    ::redis::cmd("PTTL")
        .arg(key)
        .query_async::<i64>(connection)
        .await
        .map_err(map_command_error)
}

pub(super) async fn read_key_info(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
) -> Result<KeyInfo, AppError> {
    let key = key.as_ref();
    let key_type: String = ::redis::cmd("TYPE")
        .arg(key)
        .query_async::<String>(connection)
        .await
        .map_err(map_command_error)?;
    if key_type == "none" {
        return Err(AppError::KeyNotFound);
    }
    let ttl_ms: i64 = ::redis::cmd("PTTL")
        .arg(key)
        .query_async::<i64>(connection)
        .await
        .map_err(map_command_error)?;
    let size = key_size(connection, key, &key_type).await?;
    let memory_bytes = ::redis::cmd("MEMORY")
        .arg("USAGE")
        .arg(key)
        .query_async::<Option<u64>>(connection)
        .await
        .ok()
        .flatten();
    let encoding = ::redis::cmd("OBJECT")
        .arg("ENCODING")
        .arg(key)
        .query_async::<Option<String>>(connection)
        .await
        .ok()
        .flatten();
    let idle_seconds = ::redis::cmd("OBJECT")
        .arg("IDLETIME")
        .arg(key)
        .query_async::<Option<u64>>(connection)
        .await
        .ok()
        .flatten();

    Ok(KeyInfo {
        key: key.into(),
        key_type,
        ttl_ms,
        size,
        memory_bytes,
        encoding,
        idle_seconds,
    })
}

pub(super) async fn read_key(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
) -> Result<KeyValue, AppError> {
    let key = key.as_ref();
    read_key_mode(connection, key, false).await
}

pub(super) async fn read_key_mode(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
    preview: bool,
) -> Result<KeyValue, AppError> {
    let key = key.as_ref();
    let key_type: String = ::redis::cmd("TYPE")
        .arg(key)
        .query_async::<String>(connection)
        .await
        .map_err(map_command_error)?;
    if key_type == "none" {
        return Err(AppError::KeyNotFound);
    }

    if preview {
        let value = match key_type.as_str() {
            "string" => Some(RedisValue::String {
                value: RedisBytes::default(),
            }),
            "hash" => Some(RedisValue::Hash { fields: vec![] }),
            "list" => Some(RedisValue::List { items: vec![] }),
            "set" => Some(RedisValue::Set { members: vec![] }),
            "zset" => Some(RedisValue::SortedSet { members: vec![] }),
            "stream" => Some(RedisValue::Stream { entries: vec![] }),
            _ => None,
        };
        if let Some(value) = value {
            let ttl_ms = ::redis::cmd("PTTL")
                .arg(key)
                .query_async::<i64>(connection)
                .await
                .map_err(map_command_error)?;
            if ttl_ms == -2 {
                return Err(AppError::KeyNotFound);
            }
            return Ok(KeyValue {
                key: key.into(),
                key_type,
                ttl_ms,
                value,
            });
        }
    }
    let value = match key_type.as_str() {
        "string" => RedisValue::String {
            value: ::redis::cmd("GET")
                .arg(key)
                .query_async::<RedisBytes>(connection)
                .await
                .map_err(map_command_error)?,
        },
        "hash" => RedisValue::Hash {
            fields: ::redis::cmd("HGETALL")
                .arg(key)
                .query_async::<Vec<(RedisBytes, RedisBytes)>>(connection)
                .await
                .map_err(map_command_error)?
                .into_iter()
                .map(|(field, value)| HashEntry { field, value })
                .collect(),
        },
        "list" => RedisValue::List {
            items: ::redis::cmd("LRANGE")
                .arg(key)
                .arg(0)
                .arg(-1)
                .query_async::<Vec<RedisBytes>>(connection)
                .await
                .map_err(map_command_error)?,
        },
        "set" => RedisValue::Set {
            members: ::redis::cmd("SMEMBERS")
                .arg(key)
                .query_async::<Vec<RedisBytes>>(connection)
                .await
                .map_err(map_command_error)?,
        },
        "zset" => RedisValue::SortedSet {
            members: ::redis::cmd("ZRANGE")
                .arg(key)
                .arg(0)
                .arg(-1)
                .arg("WITHSCORES")
                .query_async::<Vec<(RedisBytes, f64)>>(connection)
                .await
                .map_err(map_command_error)?
                .into_iter()
                .map(|(member, score)| SortedSetEntry { member, score })
                .collect(),
        },
        "stream" => {
            let reply: ::redis::streams::StreamRangeReply = ::redis::cmd("XRANGE")
                .arg(key)
                .arg("-")
                .arg("+")
                .arg("COUNT")
                .arg(500)
                .query_async::<::redis::streams::StreamRangeReply>(connection)
                .await
                .map_err(map_command_error)?;
            let entries = reply
                .ids
                .into_iter()
                .map(stream_entry_from_reply)
                .collect::<Result<Vec<_>, AppError>>()?;
            RedisValue::Stream { entries }
        }
        "array" => {
            let mut pipeline = ::redis::pipe();
            pipeline
                .cmd("ARLEN")
                .arg(key)
                .cmd("ARCOUNT")
                .arg(key)
                .cmd("ARNEXT")
                .arg(key);
            let replies = pipeline
                .query_async::<Vec<Value>>(connection)
                .await
                .map_err(map_command_error)?;
            if replies.len() != 3 {
                return Err(AppError::CommandFailed);
            }
            RedisValue::Array {
                length: value_as_decimal_string(&replies[0])?,
                count: value_as_decimal_string(&replies[1])?,
            }
        }
        "vectorset" | "vector-set" => {
            let mut pipeline = ::redis::pipe();
            pipeline.cmd("VCARD").arg(key).cmd("VINFO").arg(key);
            let replies = pipeline
                .query_async::<Vec<Value>>(connection)
                .await
                .map_err(map_command_error)?;
            if replies.len() != 2 {
                return Err(AppError::CommandFailed);
            }
            let (dimension, quantization) = parse_vector_set_info_summary(replies[1].clone())?;
            RedisValue::VectorSet {
                total: value_as_decimal_string(&replies[0])?,
                dimension,
                quantization,
            }
        }
        "ReJSON-RL" | "ReJSON-RS" | "JSON" => {
            let raw: String = ::redis::cmd("JSON.GET")
                .arg(key)
                .arg(".")
                .query_async::<String>(connection)
                .await
                .map_err(map_json_command_error)?;
            RedisValue::Json {
                value: decode_json_value(&raw)?,
            }
        }
        _ => return Err(AppError::UnsupportedDataType),
    };
    let ttl_ms = ::redis::cmd("PTTL")
        .arg(key)
        .query_async::<i64>(connection)
        .await
        .map_err(map_command_error)?;
    Ok(KeyValue {
        key: key.into(),
        key_type,
        ttl_ms,
        value,
    })
}

pub(super) fn value_as_decimal_string(value: &Value) -> Result<String, AppError> {
    let value = match value {
        Value::Int(value) => u64::try_from(*value)
            .map_err(|_| AppError::CommandFailed)?
            .to_string(),
        Value::BulkString(value) => {
            String::from_utf8(value.clone()).map_err(|_| AppError::CommandFailed)?
        }
        Value::SimpleString(value) | Value::VerbatimString { text: value, .. } => value.clone(),
        Value::Attribute { data, .. } => return value_as_decimal_string(data),
        _ => return Err(AppError::CommandFailed),
    };
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(AppError::CommandFailed);
    }
    value
        .parse::<u64>()
        .map(|number| number.to_string())
        .map_err(|_| AppError::CommandFailed)
}

pub(super) fn stream_entry_from_reply(
    entry: ::redis::streams::StreamId,
) -> Result<StreamEntry, AppError> {
    let id = entry.id;
    let mut fields = Vec::with_capacity(entry.map.len());
    for (field, value) in entry.map {
        let value =
            ::redis::from_redis_value::<String>(value).map_err(|_| AppError::CommandFailed)?;
        fields.push((field, value));
    }
    fields.sort_by(|left, right| left.0.cmp(&right.0));
    decode_stream_entry(
        &id,
        fields
            .into_iter()
            .flat_map(|(field, value)| [field, value])
            .collect(),
    )
}

pub(super) async fn write_key(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
    value: &RedisValue,
) -> Result<(), AppError> {
    let key = key.as_ref();
    value.validate()?;
    match value {
        RedisValue::String { value } => {
            ::redis::cmd("SET")
                .arg(key)
                .arg(value)
                .query_async::<String>(connection)
                .await
                .map_err(map_command_error)?;
        }
        RedisValue::Hash { fields } => {
            if fields.is_empty() {
                return Err(AppError::CommandFailed);
            }
            replace_collection(connection, key).await?;
            let mut command = ::redis::cmd("HSET");
            command.arg(key);
            for entry in fields {
                command.arg(&entry.field).arg(&entry.value);
            }
            command
                .query_async::<i64>(connection)
                .await
                .map_err(map_command_error)?;
        }
        RedisValue::List { items } => {
            if items.is_empty() {
                return Err(AppError::CommandFailed);
            }
            replace_collection(connection, key).await?;
            let mut command = ::redis::cmd("RPUSH");
            command.arg(key);
            for item in items {
                command.arg(item);
            }
            command
                .query_async::<i64>(connection)
                .await
                .map_err(map_command_error)?;
        }
        RedisValue::Set { members } => {
            if members.is_empty() {
                return Err(AppError::CommandFailed);
            }
            replace_collection(connection, key).await?;
            let mut command = ::redis::cmd("SADD");
            command.arg(key);
            for member in members {
                command.arg(member);
            }
            command
                .query_async::<i64>(connection)
                .await
                .map_err(map_command_error)?;
        }
        RedisValue::SortedSet { members } => {
            replace_collection(connection, key).await?;
            let mut command = ::redis::cmd("ZADD");
            command.arg(key);
            for entry in members {
                command.arg(entry.score).arg(&entry.member);
            }
            command
                .query_async::<i64>(connection)
                .await
                .map_err(map_command_error)?;
        }
        RedisValue::Json { value } => {
            let encoded = encode_json_value(value)?;
            ::redis::cmd("JSON.SET")
                .arg(key)
                .arg(".")
                .arg(encoded)
                .query_async::<String>(connection)
                .await
                .map_err(map_json_command_error)?;
        }
        RedisValue::Stream { entries } => {
            replace_collection(connection, key).await?;
            for entry in entries {
                let encoded = encode_stream_entry(entry)?;
                ::redis::cmd("XADD")
                    .arg(key)
                    .arg(&encoded)
                    .query_async::<String>(connection)
                    .await
                    .map_err(map_command_error)?;
            }
        }
        RedisValue::Array { .. } | RedisValue::VectorSet { .. } => {
            return Err(AppError::UnsupportedFeature);
        }
    }
    Ok(())
}

pub(super) async fn replace_collection(
    connection: &mut RoutedConnection,
    key: impl AsRef<[u8]> + Send + Sync,
) -> Result<(), AppError> {
    let key = key.as_ref();
    ::redis::cmd("DEL")
        .arg(key)
        .query_async::<i64>(connection)
        .await
        .map(|_| ())
        .map_err(map_command_error)
}

pub(crate) fn command_result(value: Value) -> Result<CommandResult, AppError> {
    let kind = match &value {
        Value::Nil => "null",
        Value::Int(_) | Value::Double(_) => "number",
        Value::Boolean(_) => "boolean",
        Value::Array(_) | Value::Set(_) | Value::Push { .. } => "array",
        Value::Map(_) => "array",
        Value::BulkString(_)
        | Value::SimpleString(_)
        | Value::Okay
        | Value::VerbatimString { .. }
        | Value::BigNumber(_) => "string",
        Value::Attribute { data, .. } => return command_result(*data.clone()),
        Value::ServerError(error) if error.kind() == Some(::redis::ServerErrorKind::CrossSlot) => {
            return Err(AppError::CrossSlot);
        }
        Value::ServerError(_) => return Err(AppError::CommandFailed),
        _ => "unknown",
    }
    .to_owned();
    Ok(CommandResult {
        kind,
        value: value_to_json(value)?,
    })
}

pub(super) fn value_to_json(value: Value) -> Result<serde_json::Value, AppError> {
    match value {
        Value::Nil => Ok(serde_json::Value::Null),
        Value::Int(value) => Ok(value.into()),
        Value::Double(value) => serde_json::Number::from_f64(value)
            .map(serde_json::Value::Number)
            .ok_or(AppError::CommandFailed),
        Value::Boolean(value) => Ok(value.into()),
        Value::BulkString(value) => Ok(String::from_utf8_lossy(&value).into_owned().into()),
        Value::SimpleString(value) => Ok(value.into()),
        Value::Okay => Ok("OK".into()),
        Value::Array(values) | Value::Set(values) => values
            .into_iter()
            .map(value_to_json)
            .collect::<Result<Vec<_>, _>>()
            .map(serde_json::Value::Array),
        Value::Map(entries) => entries
            .into_iter()
            .map(|(key, value)| {
                Ok(serde_json::json!([
                    value_to_json(key)?,
                    value_to_json(value)?
                ]))
            })
            .collect::<Result<Vec<_>, AppError>>()
            .map(serde_json::Value::Array),
        Value::Attribute { data, .. } => value_to_json(*data),
        Value::VerbatimString { text, .. } => Ok(text.into()),
        Value::BigNumber(value) => Ok(value.to_string().into()),
        Value::Push { data, .. } => data
            .into_iter()
            .map(value_to_json)
            .collect::<Result<Vec<_>, _>>()
            .map(serde_json::Value::Array),
        Value::ServerError(error) if error.kind() == Some(::redis::ServerErrorKind::CrossSlot) => {
            Err(AppError::CrossSlot)
        }
        Value::ServerError(_) => Err(AppError::CommandFailed),
        _ => Err(AppError::CommandFailed),
    }
}
