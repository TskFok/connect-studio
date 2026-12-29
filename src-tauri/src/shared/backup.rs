//! 整体备份的公共约定：还原方式、ID 映射和校验错误的文案。
//!
//! 各工作台在自己的 `backup` 模块中实现备份接口，整体备份（`crate::backup`）负责组合。
//! 五个工作台的存储方式不同，因此只共用这里的工具，不定义统一的 trait。

use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

/// 备份中的 ID 到写入本机时所用 ID 的映射。
pub(crate) type IdMap = HashMap<String, String>;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, specta::Type)]
#[serde(rename = "BackupMode")]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    Merge,
    Replace,
}

pub(crate) fn invalid(field: &str) -> String {
    format!("备份内容无效，请检查{field}。")
}

pub(crate) fn sql_error(error: rusqlite::Error) -> String {
    format!("备份数据库操作失败：{error}")
}

/// 检查 ID 并建立映射：合并时分配新 ID，覆盖时沿用原 ID。
pub(crate) fn id_map<'a>(
    ids: impl Iterator<Item = &'a str>,
    mode: Mode,
    field: &str,
) -> Result<IdMap, String> {
    let mut map = IdMap::new();
    for id in ids {
        if id.trim().is_empty() || id.chars().any(char::is_control) || map.contains_key(id) {
            return Err(invalid(&format!("{field}的 ID 存在空值或重复")));
        }
        map.insert(
            id.to_owned(),
            match mode {
                Mode::Merge => Uuid::new_v4().to_string(),
                Mode::Replace => id.to_owned(),
            },
        );
    }
    Ok(map)
}

pub(crate) fn reference<'a>(ids: &'a IdMap, id: &str, field: &str) -> Result<&'a String, String> {
    ids.get(id)
        .ok_or_else(|| invalid(&format!("{field}关联的记录不存在")))
}

pub(crate) fn map_optional_ref(
    id: &mut Option<String>,
    ids: &IdMap,
    field: &str,
) -> Result<(), String> {
    if let Some(id) = id {
        *id = reference(ids, id, field)?.clone();
    }
    Ok(())
}

pub(crate) fn map_entries<T>(
    entries: BTreeMap<String, T>,
    ids: &IdMap,
    field: &str,
) -> Result<BTreeMap<String, T>, String> {
    entries
        .into_iter()
        .map(|(id, value)| Ok((reference(ids, &id, field)?.clone(), value)))
        .collect()
}
