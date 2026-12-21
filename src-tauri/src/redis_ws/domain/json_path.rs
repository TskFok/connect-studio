use crate::redis_ws::domain::RedisBytes;
use crate::redis_ws::error::AppError;

const MAX_JSON_PATH_BYTES: usize = 512;
const MAX_JSON_PAYLOAD_BYTES: usize = 5 * 1024 * 1024;
const MAX_JSON_ARRAY_APPEND_VALUES: usize = 500;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq, specta::Type)]
pub struct GetJsonPathInput {
    pub connection_id: String,
    pub key: RedisBytes,
    pub path: String,
}

impl GetJsonPathInput {
    pub fn validate(&self) -> Result<(), AppError> {
        validate_connection_and_key(&self.connection_id, &self.key)?;
        validate_json_path(&self.path, false)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, specta::Type)]
pub struct SetJsonPathInput {
    pub connection_id: String,
    pub key: RedisBytes,
    pub path: String,
    pub value: serde_json::Value,
}

impl SetJsonPathInput {
    pub fn validate(&self) -> Result<(), AppError> {
        validate_connection_and_key(&self.connection_id, &self.key)?;
        validate_json_path(&self.path, false)?;
        validate_json_payload(&self.value)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, specta::Type)]
pub struct AppendJsonArrayInput {
    pub connection_id: String,
    pub key: RedisBytes,
    pub path: String,
    pub values: Vec<serde_json::Value>,
}

impl AppendJsonArrayInput {
    pub fn validate(&self) -> Result<(), AppError> {
        validate_connection_and_key(&self.connection_id, &self.key)?;
        validate_json_path(&self.path, false)?;
        validate_json_array_append(&self.values)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq, specta::Type)]
pub struct DeleteJsonPathInput {
    pub connection_id: String,
    pub key: RedisBytes,
    pub path: String,
}

impl DeleteJsonPathInput {
    pub fn validate(&self) -> Result<(), AppError> {
        validate_connection_and_key(&self.connection_id, &self.key)?;
        validate_json_path(&self.path, false)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, specta::Type)]
pub struct JsonPathValue {
    pub key: RedisBytes,
    pub path: String,
    pub found: bool,
    pub value: Option<serde_json::Value>,
    pub ttl_ms: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq, specta::Type)]
pub struct JsonMutationResult {
    pub key: RedisBytes,
    pub path: String,
    pub affected: u64,
    pub new_length: Option<u64>,
    pub ttl_ms: i64,
}

pub fn validate_json_path(path: &str, _allow_legacy_root: bool) -> Result<(), AppError> {
    let path_bytes = path.len();
    if !(1..=MAX_JSON_PATH_BYTES).contains(&path_bytes) {
        return Err(AppError::InvalidInput);
    }

    if path.chars().any(char::is_control) {
        return Err(AppError::InvalidInput);
    }

    if matches!(path, "$" | ".") {
        return Ok(());
    }

    let normalized = if path.starts_with('$') {
        path.to_owned()
    } else if path.starts_with('.') {
        format!("${path}")
    } else {
        return Err(AppError::InvalidInput);
    };

    validate_normalized_json_path(&normalized)
}

pub fn normalize_json_path(path: &str, legacy: bool) -> Result<String, AppError> {
    validate_json_path(path, legacy)?;

    if legacy {
        if matches!(path, "$" | ".") {
            return Ok(".".to_string());
        }
        if let Some(stripped) = path.strip_prefix('$') {
            if stripped.starts_with('.') {
                return Ok(stripped.to_string());
            }
            if stripped.starts_with('[') {
                return Ok(format!(".{stripped}"));
            }
        }
    }

    Ok(path.to_string())
}

pub fn validate_json_array_append(values: &[serde_json::Value]) -> Result<(), AppError> {
    if values.is_empty() || values.len() > MAX_JSON_ARRAY_APPEND_VALUES {
        return Err(AppError::InvalidInput);
    }

    let mut total_bytes = 0usize;
    for value in values {
        let encoded = serde_json::to_vec(value).map_err(|_| AppError::InvalidInput)?;
        total_bytes = total_bytes.saturating_add(encoded.len());
        if total_bytes > MAX_JSON_PAYLOAD_BYTES {
            return Err(AppError::InvalidInput);
        }
    }

    Ok(())
}

fn validate_connection_and_key(connection_id: &str, key: &RedisBytes) -> Result<(), AppError> {
    if connection_id.trim().is_empty() || key.len() > 65536 {
        return Err(AppError::InvalidInput);
    }

    Ok(())
}

fn validate_json_payload(value: &serde_json::Value) -> Result<(), AppError> {
    let encoded = serde_json::to_vec(value).map_err(|_| AppError::InvalidInput)?;
    if encoded.len() > MAX_JSON_PAYLOAD_BYTES {
        return Err(AppError::InvalidInput);
    }

    Ok(())
}

fn validate_normalized_json_path(path: &str) -> Result<(), AppError> {
    let bytes = path.as_bytes();
    let mut cursor = 1;

    while cursor < bytes.len() {
        cursor = match bytes[cursor] {
            b'.' => parse_member_chain(path, cursor + 1)?,
            b'[' => parse_bracket_segment(path, cursor)?,
            _ => return Err(AppError::InvalidInput),
        };
    }

    Ok(())
}

fn parse_member_chain(path: &str, cursor: usize) -> Result<usize, AppError> {
    let bytes = path.as_bytes();
    if cursor >= bytes.len() {
        return Err(AppError::InvalidInput);
    }

    if bytes[cursor] == b'[' {
        return parse_bracket_segment(path, cursor);
    }

    if !is_identifier_start(bytes[cursor]) {
        return Err(AppError::InvalidInput);
    }

    let mut next = cursor + 1;
    while next < bytes.len() && is_identifier_continue(bytes[next]) {
        next += 1;
    }
    Ok(next)
}

fn parse_bracket_segment(path: &str, cursor: usize) -> Result<usize, AppError> {
    let bytes = path.as_bytes();
    let Some(first) = bytes.get(cursor + 1).copied() else {
        return Err(AppError::InvalidInput);
    };

    match first {
        b'\'' | b'"' => parse_quoted_key(path, cursor + 2, first),
        b'0'..=b'9' => parse_index_segment(path, cursor + 1),
        _ => Err(AppError::InvalidInput),
    }
}

fn parse_quoted_key(path: &str, mut cursor: usize, quote: u8) -> Result<usize, AppError> {
    let bytes = path.as_bytes();

    while let Some(byte) = bytes.get(cursor).copied() {
        match byte {
            b'\\' => {
                let Some(escaped) = bytes.get(cursor + 1).copied() else {
                    return Err(AppError::InvalidInput);
                };
                if escaped != quote && escaped != b'\\' {
                    return Err(AppError::InvalidInput);
                }
                cursor += 2;
            }
            byte if byte == quote => {
                if bytes.get(cursor + 1) != Some(&b']') {
                    return Err(AppError::InvalidInput);
                }
                return Ok(cursor + 2);
            }
            _ => {
                cursor += 1;
            }
        }
    }

    Err(AppError::InvalidInput)
}

fn parse_index_segment(path: &str, mut cursor: usize) -> Result<usize, AppError> {
    let bytes = path.as_bytes();
    while matches!(bytes.get(cursor), Some(b'0'..=b'9')) {
        cursor += 1;
    }

    if bytes.get(cursor) != Some(&b']') {
        return Err(AppError::InvalidInput);
    }

    Ok(cursor + 1)
}

fn is_identifier_start(byte: u8) -> bool {
    matches!(byte, b'_' | b'$' | b'a'..=b'z' | b'A'..=b'Z') || byte >= 0x80
}

fn is_identifier_continue(byte: u8) -> bool {
    is_identifier_start(byte) || byte.is_ascii_digit()
}
