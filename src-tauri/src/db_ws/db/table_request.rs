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
    /// 复合主键的定位值，优先于上面的单列主键；PostgreSQL 忽略它。
    pub primary_keys: Option<Vec<HashMap<String, JsonValue>>>,
    /// 只有 MySQL 使用，其他引擎总是返回整行。
    pub select_columns: Option<Vec<String>>,
}
