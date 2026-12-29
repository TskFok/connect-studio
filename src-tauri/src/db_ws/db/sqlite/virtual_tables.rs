//! 虚拟表导出：决定数据如何写入脚本，使导入后内容和索引与原表一致。

use crate::db_ws::db::sql_tokens::{sql_tokens, SqlTokenKind};
use crate::db_ws::db::sql_utils::{sqlite_id, sqlite_str};
use std::collections::BTreeSet;

use super::*;

/// 全文索引可能用到的影子表后缀。
const FULL_TEXT_SHADOW_SUFFIXES: [&str; 8] = [
    "config", "content", "data", "docsize", "idx", "segdir", "segments", "stat",
];

#[derive(Debug, PartialEq, Eq)]
pub(super) enum VirtualTableData {
    /// 只是其他对象的视图，没有自己的数据。
    None,
    /// 逐行写入；全文索引的 rowid 是关联其他表的唯一依据，需要一并写入。
    Rows { with_rowid: bool },
    /// 内容在另一张表中，导入后重建索引。
    Rebuild,
    /// 逐行读取会丢失信息，改为原样复制这些影子表。
    ShadowTables(Vec<String>),
}

/// `shadows` 为所在库中全部影子表的名称。
pub(super) fn virtual_table_data(
    name: &str,
    sql: &str,
    shadows: &BTreeSet<String>,
) -> Result<VirtualTableData, String> {
    let module = virtual_table_module(sql).unwrap_or_default();
    match module.as_str() {
        "rtree" | "rtree_i32" => Ok(VirtualTableData::Rows { with_rowid: false }),
        "fts5vocab" | "fts4aux" | "fts3tokenize" | "dbstat" => Ok(VirtualTableData::None),
        "fts3" => Ok(VirtualTableData::Rows { with_rowid: true }),
        "fts4" | "fts5" => {
            let options = virtual_table_options(sql);
            let option = |key: &str| {
                let found = options.iter().find(|(name, _)| name == key);
                found.map(|(_, value)| value.as_str())
            };
            let copy_shadow_tables = || {
                let names = FULL_TEXT_SHADOW_SUFFIXES.map(|suffix| format!("{name}_{suffix}"));
                let existing = names.into_iter().filter(|name| shadows.contains(name));
                VirtualTableData::ShadowTables(existing.collect())
            };
            match option("content") {
                // 没有保存原文，读出的列都是 NULL。
                Some("") => Ok(copy_shadow_tables()),
                Some(_) => Ok(VirtualTableData::Rebuild),
                None if !shadows.contains(&format!("{name}_content")) => Err(format!(
                    "无法识别全文索引「{name}」的内容来源，不能无损导出"
                )),
                // 每行的语言标识不会随普通列读出。
                None if option("languageid").is_some() || option("locale") == Some("1") => {
                    Ok(copy_shadow_tables())
                }
                None => Ok(VirtualTableData::Rows { with_rowid: true }),
            }
        }
        _ => Err(format!(
            "虚拟表「{name}」使用的模块 {module} 不受支持，无法无损导出；可改为逐个导出其他表"
        )),
    }
}

/// `CREATE VIRTUAL TABLE 名称 USING 模块(参数, ...)` 中的模块名，转为小写。
fn virtual_table_module(sql: &str) -> Option<String> {
    let mut tokens = sql_tokens(sql, false).filter(|token| token.kind != SqlTokenKind::Comment);
    tokens.find(|token| token.is("USING"))?;
    Some(unquoted(tokens.next()?.text).to_ascii_lowercase())
}

/// 参数中形如 `名称 = 值` 的选项，名称转为小写。
fn virtual_table_options(sql: &str) -> Vec<(String, String)> {
    index_key_definitions(sql)
        .into_iter()
        .filter_map(|argument| {
            let (key, value) = argument.split_once('=')?;
            Some((key.trim().to_ascii_lowercase(), unquoted(value.trim())))
        })
        .collect()
}

pub(in crate::db_ws::db) fn unquoted(text: &str) -> String {
    let Some(quote) = text.chars().next().filter(|c| "'\"`[".contains(*c)) else {
        return text.to_string();
    };
    let close = if quote == '[' { ']' } else { quote };
    let inner = text[1..].strip_suffix(close).unwrap_or(&text[1..]);
    inner.replace(&format!("{close}{close}"), &close.to_string())
}

/// 恢复 FTS5 保存在影子表中的设置（如 `rank`、`automerge`）的语句。
pub(super) fn load_fts5_settings(
    conn: &rusqlite::Connection,
    schema: &str,
    name: &str,
) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT quote(k), quote(v) FROM {} WHERE k <> 'version' ORDER BY k",
        sqlite_qualified_id(schema, &format!("{name}_config"))
    ))?;
    let table = sqlite_id(name);
    let settings = stmt.query_map([], |row| {
        let (key, value): (String, String) = (row.get(0)?, row.get(1)?);
        Ok(format!(
            "INSERT INTO {table} ({table}, rank) VALUES ({key}, {value});"
        ))
    })?;
    settings.collect()
}

pub(super) fn rebuild_full_text_sql(name: &str) -> String {
    let table = sqlite_id(name);
    format!(
        "INSERT INTO {table} ({table}) VALUES ({});",
        sqlite_str("rebuild")
    )
}
