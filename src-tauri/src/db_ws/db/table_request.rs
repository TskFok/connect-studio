//! 表数据读取的请求参数，由命令层构造、各引擎共用。

use crate::db_ws::db::table_pagination::{Engine, PageContext};
use crate::db_ws::models::types::{TablePageNavigation, TableSortField};
use serde_json::Value as JsonValue;
use std::collections::HashMap;

/// 一页表数据。
#[derive(Debug, Clone, Default)]
pub struct TableDataRequest {
    /// 连接标识，只用来隔离分页元数据和游标。
    pub connection: String,
    pub database: String,
    pub table: String,
    pub page: u32,
    pub page_size: u32,
    pub sort_fields: Vec<TableSortField>,
    pub where_clause: Option<String>,
    /// 为 `None` 或空时读取全部列；除 SQLite 外会补上定位行所需的主键列。
    pub select_columns: Option<Vec<String>>,
    pub skip_count: Option<bool>,
    /// 只有支持游标翻页的 MySQL 与 PostgreSQL 使用。
    pub navigation: Option<TablePageNavigation>,
}

impl TableDataRequest {
    /// 排序列与方向，顺序为 ORDER BY 优先级。
    pub fn sort_pairs(&self) -> Vec<(&str, &str)> {
        self.sort_fields
            .iter()
            .map(|field| (field.column.as_str(), field.order.as_str()))
            .collect()
    }

    /// 在用户排序后追加未参与排序的主键列，使排序值相同的行在各页之间次序固定；用户未排序时不追加。
    /// 沿用最后一个排序列的方向，单列索引（InnoDB 隐含主键）仍可整体正向或反向扫描。
    pub fn stable_sort_pairs<'a>(&'a self, primary_keys: &'a [String]) -> Vec<(&'a str, &'a str)> {
        let mut pairs = self.sort_pairs();
        pairs.retain(|(column, _)| !column.trim().is_empty());
        let Some(&(_, order)) = pairs.last() else {
            return pairs;
        };
        for primary in primary_keys {
            if !pairs.iter().any(|(column, _)| column.trim() == primary) {
                pairs.push((primary, order));
            }
        }
        pairs
    }

    pub fn page_context(&self, engine: Engine) -> PageContext {
        PageContext {
            engine,
            connection: self.connection.clone(),
            database: self.database.clone(),
            table: self.table.clone(),
            filter: self
                .where_clause
                .as_deref()
                .unwrap_or("")
                .trim()
                .to_string(),
            sort: self
                .sort_fields
                .iter()
                .map(|field| (field.column.clone(), field.order.clone()))
                .collect(),
            page_size: self.page_size,
        }
    }
}

/// 按主键读取完整行。
#[derive(Debug, Clone)]
pub struct FullRowsRequest {
    pub database: String,
    pub table: String,
    pub primary_key_column: String,
    pub primary_key_values: Vec<JsonValue>,
    /// 复合主键的定位值，优先于上面的单列主键。
    pub primary_keys: Option<Vec<HashMap<String, JsonValue>>>,
    /// 只有 MySQL 使用，其他引擎总是返回整行。
    pub select_columns: Option<Vec<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_sort_appends_missing_primary_keys_in_the_last_sort_direction() {
        let keys = ["tenant".to_string(), "id".to_string()];
        for (requested, primary_keys, expected) in [
            (
                &[("value", "DESC")][..],
                &keys[..],
                &[("value", "DESC"), ("tenant", "DESC"), ("id", "DESC")][..],
            ),
            (
                &[(" id ", "DESC"), ("value", "ASC")],
                &keys,
                &[(" id ", "DESC"), ("value", "ASC"), ("tenant", "ASC")],
            ),
            (
                &[("tenant", "ASC"), ("id", "DESC")],
                &keys,
                &[("tenant", "ASC"), ("id", "DESC")],
            ),
            (&[], &keys, &[]),
            (&[(" ", "DESC")], &keys, &[]),
            (&[("value", "ASC")], &[], &[("value", "ASC")]),
        ] {
            let request = TableDataRequest {
                sort_fields: requested
                    .iter()
                    .map(|(column, order)| TableSortField {
                        column: column.to_string(),
                        order: order.to_string(),
                    })
                    .collect(),
                ..TableDataRequest::default()
            };
            assert_eq!(request.stable_sort_pairs(primary_keys), expected);
        }
    }
}
