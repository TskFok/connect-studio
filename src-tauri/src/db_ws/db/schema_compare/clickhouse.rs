use crate::db_ws::db::clickhouse::{clickhouse_id, deserialize_u64, fetch_json_each_rows};
use crate::db_ws::db::sql_tokens::sql_tokens;
use crate::db_ws::models::types::ColumnSnapshot;
use clickhouse_rs::Client;
use serde::Deserialize;

use super::{
    exact_expression, exact_name, rows_to_tables, ColumnOrder, ColumnRules, NameKey, NameKeys,
    SnapshotRow, TableSnapshot,
};

pub(crate) const COLUMN_RULES: ColumnRules = ColumnRules {
    order: ColumnOrder::Position,
    comparable_expression: exact_expression,
};

pub(crate) const NAME_KEYS: NameKeys = NameKeys {
    table: NameKey::Rule(exact_name),
    column: NameKey::Rule(exact_name),
};

pub(crate) fn snapshot_sql() -> &'static str {
    "SELECT tables.name AS table_name, columns.name AS column_name, \
            columns.position AS ordinal_position, columns.type AS column_type, \
            (startsWith(columns.type, 'Nullable(') OR \
             startsWith(columns.type, 'LowCardinality(Nullable(')) AS nullable, \
            if(columns.default_kind = '', NULL, columns.default_expression) AS default_value, \
            columns.is_in_primary_key AS primary_key, \
            tables.primary_key AS primary_key_expression, \
            lower(columns.default_kind) AS extra, columns.comment AS comment \
     FROM system.tables AS tables \
     JOIN system.columns AS columns \
       ON columns.database = tables.database AND columns.table = tables.name \
     WHERE tables.database = ? \
       AND tables.engine NOT IN ('View', 'MaterializedView', 'LiveView', 'WindowView') \
     ORDER BY tables.name, columns.position, columns.name"
}

#[derive(Debug, Deserialize, specta::Type)]
struct ClickHouseSnapshotRow {
    table_name: String,
    column_name: String,
    #[serde(deserialize_with = "deserialize_u64")]
    ordinal_position: u64,
    column_type: String,
    nullable: u8,
    default_value: Option<String>,
    primary_key: u8,
    primary_key_expression: String,
    extra: String,
    comment: String,
}

/// 字段首次出现在主键的第几项。
///
/// ClickHouse 的主键不约束唯一性，但决定稀疏索引的顺序；其中每一项都可以是引用字段的表达式。
fn primary_key_ordinal(primary_key: &str, column: &str) -> Option<u32> {
    let quoted = clickhouse_id(column);
    let mut tokens = sql_tokens(primary_key, false).peekable();
    let mut depth = 0usize;
    let mut ordinal = 1;
    while let Some(token) = tokens.next() {
        match token.text {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            "," if depth == 0 => ordinal += 1,
            text => {
                let is_call = tokens.peek().is_some_and(|next| next.is("("));
                if text == quoted || (text == column && !is_call) {
                    return Some(ordinal);
                }
            }
        }
    }
    None
}

pub(crate) async fn load_snapshot(
    client: &Client,
    database: &str,
) -> Result<Vec<TableSnapshot>, String> {
    let rows: Vec<ClickHouseSnapshotRow> = fetch_json_each_rows(
        client.query(snapshot_sql()).bind(database),
        "查询 ClickHouse 对比元数据失败",
    )
    .await?;
    let mapped = rows
        .into_iter()
        .map(|row| SnapshotRow {
            table_name: row.table_name,
            details: ColumnSnapshot {
                ordinal_position: u32::try_from(row.ordinal_position).unwrap_or_default(),
                column_type: row.column_type,
                nullable: row.nullable != 0,
                default_value: row.default_value,
                primary_key: row.primary_key != 0,
                primary_key_ordinal: primary_key_ordinal(
                    &row.primary_key_expression,
                    &row.column_name,
                ),
                extra: row.extra,
                generation_expression: None,
                comment: row.comment,
            },
            column_name: row.column_name,
        })
        .collect();
    Ok(rows_to_tables(mapped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_key_ordinals_follow_the_expression_list() {
        let key = "b, toDate(t), `c d`, lower(concat(a, 'x, y')), lower";
        for (column, expected) in [
            ("b", Some(1)),
            ("t", Some(2)),
            ("c d", Some(3)),
            ("a", Some(4)),
            // 与函数同名的字段。
            ("lower", Some(5)),
            ("y", None),
        ] {
            assert_eq!(primary_key_ordinal(key, column), expected, "{column}");
        }
        assert_eq!(primary_key_ordinal("", "a"), None);
    }

    #[test]
    fn clickhouse_snapshot_query_joins_tables_and_columns_once() {
        let sql = snapshot_sql();
        assert!(sql.contains("FROM system.tables AS tables"));
        assert!(sql.contains("JOIN system.columns AS columns"));
        assert!(sql.contains("tables.database = ?"));
        assert!(sql.contains("tables.primary_key AS primary_key_expression"));
        assert!(sql.contains("startsWith(columns.type, 'LowCardinality(Nullable(')"));
        assert!(sql.contains("NOT IN ('View', 'MaterializedView', 'LiveView', 'WindowView')"));
    }
}
