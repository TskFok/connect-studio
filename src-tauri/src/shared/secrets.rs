//! 已保存凭据与前端之间的契约：前端只提交修改意图，只能看到是否已保存。

use serde::{Deserialize, Serialize};
use std::fmt;

/// 日志、`Debug` 与错误信息中代替凭据的占位符。
pub const REDACTED: &str = "••••••••";

/// 前端对一项凭据的修改意图。
#[derive(Clone, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(tag = "action", content = "value", rename_all = "snake_case")]
pub enum SecretInput {
    /// 沿用已保存的凭据。
    Keep,
    /// 不使用凭据；已保存的会被删除。
    Clear,
    /// 使用用户刚输入的凭据。
    Set(String),
}

impl SecretInput {
    /// 得到实际使用的凭据。`saved` 为已保存记录中的同一项；尚未保存过记录时传 `None`。
    pub fn resolve(self, saved: Option<&Option<String>>) -> Result<Option<String>, String> {
        match self {
            Self::Keep => saved
                .cloned()
                .ok_or_else(|| "没有可沿用的已保存密码，请重新输入".to_string()),
            Self::Clear => Ok(None),
            Self::Set(value) if value == REDACTED => {
                Err("输入的内容是密码占位符，请输入真实密码".to_string())
            }
            Self::Set(value) => Ok(Some(value).filter(|value| !value.is_empty())),
        }
    }
}

impl fmt::Debug for SecretInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keep => f.write_str("Keep"),
            Self::Clear => f.write_str("Clear"),
            Self::Set(_) => f.debug_tuple("Set").field(&REDACTED).finish(),
        }
    }
}

/// 返回给前端的凭据状态，不含内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SecretStatus {
    None,
    Saved,
}

impl SecretStatus {
    pub fn of(secret: &Option<String>) -> Self {
        match secret.as_deref() {
            None | Some("") => Self::None,
            Some(_) => Self::Saved,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(json: &str) -> SecretInput {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn the_three_intents_are_distinct() {
        let saved = Some("old".to_string());
        for (json, expected) in [
            (r#"{"action":"keep"}"#, Some("old")),
            (r#"{"action":"clear"}"#, None),
            (r#"{"action":"set","value":"new"}"#, Some("new")),
            (r#"{"action":"set","value":""}"#, None),
        ] {
            let resolved = input(json).resolve(Some(&saved)).unwrap();
            assert_eq!(resolved.as_deref(), expected, "{json}");
        }
    }

    #[test]
    fn keep_needs_a_saved_record_but_not_a_saved_secret() {
        assert!(SecretInput::Keep.resolve(None).is_err());
        assert_eq!(SecretInput::Keep.resolve(Some(&None)), Ok(None));
    }

    #[test]
    fn the_placeholder_is_never_accepted_as_a_secret() {
        let saved = Some("old".to_string());
        for saved in [None, Some(&saved)] {
            assert!(SecretInput::Set(REDACTED.into()).resolve(saved).is_err());
        }
    }

    #[test]
    fn debug_hides_the_new_secret() {
        let debug = format!("{:?}", SecretInput::Set("hunter2".into()));
        assert_eq!(debug, format!("Set({REDACTED:?})"));
    }

    #[test]
    fn status_only_tells_whether_a_secret_is_saved() {
        for (secret, expected) in [
            (None, "none"),
            (Some(String::new()), "none"),
            (Some("x".into()), "saved"),
        ] {
            let status = serde_json::to_value(SecretStatus::of(&secret)).unwrap();
            assert_eq!(status, expected);
        }
    }
}
