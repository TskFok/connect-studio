//! MySQL 索引与外键：元数据查询和 DDL 构建、执行；语句构建供预览与执行共用。

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::mysql_column_definition::find_fulltext_parser;
use crate::db_ws::db::mysql_ddl::run_sql;
use crate::db_ws::db::mysql_metadata::get_table_definition;
use crate::db_ws::db::sql_utils::{esc_id, esc_str};
use crate::db_ws::models::types::{
    AddForeignKeyRequest, CreateIndexColumn, CreateIndexRequest, ForeignKeyInfo, IndexColumnInfo,
    IndexInfo, SqlCompletionForeignKey,
};
use mysql_async::prelude::*;
use mysql_async::Pool;
use std::collections::{BTreeMap, HashMap};

/// 获取指定表的索引列表。
pub async fn list_indexes(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<Vec<IndexInfo>, String> {
    let mut conn = get_conn_with_retry(pool).await?;

    let query = format!("SHOW INDEX FROM {}.{}", esc_id(database), esc_id(table));
    let rows: Vec<mysql_async::Row> = conn
        .query(&query)
        .await
        .map_err(|e| format!("查询索引信息失败: {}", e))?;

    // SHOW INDEX 每个索引列占一行，需要按索引名聚合
    // 使用 BTreeMap 保持插入顺序
    let mut index_map: BTreeMap<String, IndexInfo> = BTreeMap::new();

    for row in &rows {
        let key_name: String = row
            .get::<Option<String>, _>("Key_name")
            .flatten()
            .unwrap_or_default();
        let non_unique: i64 = row
            .get::<Option<i64>, _>("Non_unique")
            .flatten()
            .unwrap_or(1);
        let seq_in_index: u32 = row
            .get::<Option<u32>, _>("Seq_in_index")
            .flatten()
            .unwrap_or(1);
        let column_name: String = row
            .get::<Option<String>, _>("Column_name")
            .flatten()
            .unwrap_or_default();
        let collation: Option<String> = row.get::<Option<String>, _>("Collation").flatten();
        let sub_part: Option<u64> = row.get::<Option<u64>, _>("Sub_part").flatten();
        let index_type: String = row
            .get::<Option<String>, _>("Index_type")
            .flatten()
            .unwrap_or_else(|| "BTREE".to_string());
        let index_comment: String = row
            .get::<Option<String>, _>("Index_comment")
            .flatten()
            .unwrap_or_default();

        let col_info = IndexColumnInfo {
            column_name,
            seq_in_index,
            collation,
            sub_part,
        };

        index_map
            .entry(key_name.clone())
            .and_modify(|idx| {
                idx.columns.push(col_info.clone());
            })
            .or_insert_with(|| IndexInfo {
                name: key_name.clone(),
                unique: non_unique == 0,
                index_type: index_type.clone(),
                columns: vec![col_info],
                is_primary: key_name == "PRIMARY",
                comment: index_comment,
            });
    }

    // 对每个索引的列按 seq_in_index 排序
    let mut indexes: Vec<IndexInfo> = index_map.into_values().collect();
    for idx in &mut indexes {
        idx.columns.sort_by_key(|c| c.seq_in_index);
    }

    Ok(indexes)
}

/// 校验请求并返回索引种类（如 `UNIQUE INDEX`），以及名称之后的列、方法和注释。
fn build_index_definition(request: &CreateIndexRequest) -> Result<(&'static str, String), String> {
    if request.index_name.is_empty() {
        return Err("索引名称不能为空".to_string());
    }
    if request.columns.is_empty() {
        return Err("至少需要选择一列".to_string());
    }
    // 构建列定义部分（与单测共用同一实现，避免逻辑漂移）
    let columns_sql = build_columns_sql(&request.columns);

    let index_kind = match request.index_type.to_uppercase().as_str() {
        "UNIQUE" => "UNIQUE INDEX",
        "FULLTEXT" => "FULLTEXT INDEX",
        "SPATIAL" => "SPATIAL INDEX",
        _ => "INDEX",
    };

    let mut sql = format!("({})", columns_sql.join(", "));

    // 添加索引方法 (USING BTREE/HASH)
    if let Some(ref method) = request.index_method {
        let method_upper = method.to_uppercase();
        if method_upper == "BTREE" || method_upper == "HASH" {
            sql.push_str(&format!(" USING {}", method_upper));
        }
    }

    // 添加注释
    if let Some(ref comment) = request.comment {
        if !comment.is_empty() {
            sql.push_str(&format!(" COMMENT {}", esc_str(comment)));
        }
    }

    Ok((index_kind, sql))
}

/// 创建索引 SQL，供预览和执行共用。
pub fn build_create_index_sql(
    database: &str,
    table: &str,
    request: &CreateIndexRequest,
) -> Result<String, String> {
    let (kind, definition) = build_index_definition(request)?;
    Ok(format!(
        "CREATE {} {} ON {}.{} {}",
        kind,
        esc_id(&request.index_name),
        esc_id(database),
        esc_id(table),
        definition
    ))
}

/// 重建索引 SQL。请求不含全文解析器和索引的可见性，须从原索引保留。
pub async fn rebuild_index_sql(
    pool: &Pool,
    database: &str,
    table: &str,
    original_name: &str,
    request: &CreateIndexRequest,
) -> Result<String, String> {
    let mut sql = build_rebuild_index_sql(database, table, original_name, request)?;
    // `SHOW INDEX` 不含解析器；改成其他类型后解析器不再适用。
    if request.index_type.eq_ignore_ascii_case("FULLTEXT") {
        let create_table = get_table_definition(pool, database, table).await?;
        if let Some(parser) = find_fulltext_parser(&create_table, original_name) {
            sql.push_str(&format!(" {parser}"));
        }
    }
    if let Some(visibility) = hidden_index_option(pool, database, table, original_name).await? {
        sql.push_str(&format!(" {visibility}"));
    }
    Ok(sql)
}

/// 对优化器隐藏的索引返回建索引时的对应选项：MySQL 8.0 为 `INVISIBLE`，MariaDB 10.6 为 `IGNORED`。
/// 更早的版本没有这些列，也没有隐藏索引。
async fn hidden_index_option(
    pool: &Pool,
    database: &str,
    table: &str,
    index_name: &str,
) -> Result<Option<&'static str>, String> {
    let mut conn = get_conn_with_retry(pool).await?;
    let row: Option<mysql_async::Row> = conn
        .query_first(format!(
            "SHOW INDEX FROM {}.{} WHERE Key_name = {}",
            esc_id(database),
            esc_id(table),
            esc_str(index_name)
        ))
        .await
        .map_err(|e| format!("查询索引可见性失败: {}", e))?;
    Ok(row.and_then(|row| {
        [
            ("Visible", "NO", "INVISIBLE"),
            ("Ignored", "YES", "IGNORED"),
        ]
        .into_iter()
        .find(|(column, hidden, _)| {
            row.get::<Option<String>, _>(*column)
                .flatten()
                .is_some_and(|value| value.eq_ignore_ascii_case(hidden))
        })
        .map(|(_, _, option)| option)
    }))
}

/// MySQL 的 DDL 会隐式提交，只有合并为一条 `ALTER TABLE` 才能在失败时保留旧索引。
fn build_rebuild_index_sql(
    database: &str,
    table: &str,
    original_name: &str,
    request: &CreateIndexRequest,
) -> Result<String, String> {
    let (kind, definition) = build_index_definition(request)?;
    Ok(format!(
        "{}, ADD {} {} {}",
        build_drop_index_sql(database, table, original_name)?,
        kind,
        esc_id(&request.index_name),
        definition
    ))
}

pub fn build_drop_index_sql(
    database: &str,
    table: &str,
    index_name: &str,
) -> Result<String, String> {
    if index_name.is_empty() {
        return Err("索引名称不能为空".to_string());
    }
    // 主键使用 ALTER TABLE ... DROP PRIMARY KEY
    // 普通索引使用 ALTER TABLE ... DROP INDEX
    let sql = if index_name == "PRIMARY" {
        format!(
            "ALTER TABLE {}.{} DROP PRIMARY KEY",
            esc_id(database),
            esc_id(table)
        )
    } else {
        format!(
            "ALTER TABLE {}.{} DROP INDEX {}",
            esc_id(database),
            esc_id(table),
            esc_id(index_name)
        )
    };

    Ok(sql)
}

/// 构建索引列定义片段（`column`(`len`) ASC/DESC）。
fn build_columns_sql(columns: &[CreateIndexColumn]) -> Vec<String> {
    columns
        .iter()
        .map(|col| {
            let mut s = esc_id(&col.column_name);
            if let Some(len) = col.length {
                s.push_str(&format!("({})", len));
            }
            if let Some(ref order) = col.order {
                let order_upper = order.to_uppercase();
                if order_upper == "ASC" || order_upper == "DESC" {
                    s.push_str(&format!(" {}", order_upper));
                }
            }
            s
        })
        .collect()
}

pub async fn create_index(
    pool: &Pool,
    database: &str,
    table: &str,
    request: &CreateIndexRequest,
) -> Result<(), String> {
    let sql = build_create_index_sql(database, table, request)?;
    run_sql(pool, sql, "创建索引失败").await
}

pub async fn drop_index(
    pool: &Pool,
    database: &str,
    table: &str,
    index_name: &str,
) -> Result<(), String> {
    let sql = build_drop_index_sql(database, table, index_name)?;
    run_sql(pool, sql, "删除索引失败").await
}

#[derive(Debug, Clone)]
struct FkAgg {
    constraint_name: String,
    table_schema: String,
    table_name: String,
    referenced_table_schema: String,
    referenced_table_name: String,
    cols: Vec<(u64, String, String)>,
    update_rule: String,
    delete_rule: String,
}

fn ordinal_as_u64(row: &mysql_async::Row) -> u64 {
    row.get::<Option<u64>, _>("ORDINAL_POSITION")
        .flatten()
        .or_else(|| {
            row.get::<Option<i64>, _>("ORDINAL_POSITION")
                .flatten()
                .filter(|&i| i >= 0)
                .map(|i| i as u64)
        })
        .unwrap_or(0)
}

/// 列出与指定表相关的外键：本表作为子表 (outgoing) 或作为父表被引用 (incoming)。
pub async fn list_foreign_keys(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<Vec<ForeignKeyInfo>, String> {
    let mut conn = get_conn_with_retry(pool).await?;

    let sql = r#"
SELECT
  kcu.CONSTRAINT_SCHEMA,
  kcu.CONSTRAINT_NAME,
  kcu.TABLE_SCHEMA,
  kcu.TABLE_NAME,
  kcu.COLUMN_NAME,
  kcu.ORDINAL_POSITION,
  kcu.REFERENCED_TABLE_SCHEMA,
  kcu.REFERENCED_TABLE_NAME,
  kcu.REFERENCED_COLUMN_NAME,
  rc.UPDATE_RULE,
  rc.DELETE_RULE
FROM information_schema.KEY_COLUMN_USAGE kcu
INNER JOIN information_schema.REFERENTIAL_CONSTRAINTS rc
  ON kcu.CONSTRAINT_SCHEMA = rc.CONSTRAINT_SCHEMA
  AND kcu.CONSTRAINT_NAME = rc.CONSTRAINT_NAME
WHERE kcu.REFERENCED_TABLE_NAME IS NOT NULL
  AND (
    (kcu.TABLE_SCHEMA = ? AND kcu.TABLE_NAME = ?)
    OR
    (kcu.REFERENCED_TABLE_SCHEMA = ? AND kcu.REFERENCED_TABLE_NAME = ?)
  )
ORDER BY kcu.CONSTRAINT_SCHEMA, kcu.CONSTRAINT_NAME, kcu.ORDINAL_POSITION
"#;

    let rows: Vec<mysql_async::Row> = conn
        .exec(sql, (database, table, database, table))
        .await
        .map_err(|e| format!("查询外键信息失败: {}", e))?;

    let mut map: HashMap<(String, String), FkAgg> = HashMap::new();

    for row in rows {
        let constraint_schema: String = row
            .get::<Option<String>, _>("CONSTRAINT_SCHEMA")
            .flatten()
            .unwrap_or_default();
        let constraint_name: String = row
            .get::<Option<String>, _>("CONSTRAINT_NAME")
            .flatten()
            .unwrap_or_default();
        let table_schema: String = row
            .get::<Option<String>, _>("TABLE_SCHEMA")
            .flatten()
            .unwrap_or_default();
        let table_name: String = row
            .get::<Option<String>, _>("TABLE_NAME")
            .flatten()
            .unwrap_or_default();
        let column: String = row
            .get::<Option<String>, _>("COLUMN_NAME")
            .flatten()
            .unwrap_or_default();
        let ord = ordinal_as_u64(&row);
        let ref_schema: String = row
            .get::<Option<String>, _>("REFERENCED_TABLE_SCHEMA")
            .flatten()
            .unwrap_or_default();
        let ref_table: String = row
            .get::<Option<String>, _>("REFERENCED_TABLE_NAME")
            .flatten()
            .unwrap_or_default();
        let ref_col: String = row
            .get::<Option<String>, _>("REFERENCED_COLUMN_NAME")
            .flatten()
            .unwrap_or_default();
        let update_rule: String = row
            .get::<Option<String>, _>("UPDATE_RULE")
            .flatten()
            .unwrap_or_default();
        let delete_rule: String = row
            .get::<Option<String>, _>("DELETE_RULE")
            .flatten()
            .unwrap_or_default();

        let key = (constraint_schema, constraint_name.clone());
        map.entry(key)
            .and_modify(|agg| {
                agg.cols.push((ord, column.clone(), ref_col.clone()));
            })
            .or_insert_with(|| FkAgg {
                constraint_name,
                table_schema: table_schema.clone(),
                table_name: table_name.clone(),
                referenced_table_schema: ref_schema.clone(),
                referenced_table_name: ref_table.clone(),
                cols: vec![(ord, column, ref_col)],
                update_rule,
                delete_rule,
            });
    }

    let mut result: Vec<ForeignKeyInfo> = map
        .into_values()
        .map(|mut agg| {
            agg.cols.sort_by_key(|(o, _, _)| *o);
            let column_names: Vec<String> = agg.cols.iter().map(|(_, c, _)| c.clone()).collect();
            let referenced_column_names: Vec<String> =
                agg.cols.iter().map(|(_, _, r)| r.clone()).collect();
            let direction = if agg.table_schema == database && agg.table_name == table {
                "outgoing".to_string()
            } else {
                "incoming".to_string()
            };
            ForeignKeyInfo {
                constraint_name: agg.constraint_name,
                direction,
                table_schema: agg.table_schema,
                table_name: agg.table_name,
                column_names,
                referenced_table_schema: agg.referenced_table_schema,
                referenced_table_name: agg.referenced_table_name,
                referenced_column_names,
                update_rule: agg.update_rule,
                delete_rule: agg.delete_rule,
            }
        })
        .collect();

    result.sort_by(|a, b| {
        a.direction
            .cmp(&b.direction)
            .then_with(|| a.constraint_name.cmp(&b.constraint_name))
    });

    Ok(result)
}

#[derive(Debug)]
struct MysqlCompletionForeignKeyRow {
    constraint_schema: String,
    constraint_name: String,
    table_namespace: String,
    table_name: String,
    column: String,
    ordinal: u64,
    referenced_namespace: String,
    referenced_table: String,
    referenced_column: String,
}

impl MysqlCompletionForeignKeyRow {
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn new(
        constraint_schema: &str,
        constraint_name: &str,
        table_namespace: &str,
        table_name: &str,
        column: &str,
        ordinal: u64,
        referenced_namespace: &str,
        referenced_table: &str,
        referenced_column: &str,
    ) -> Self {
        Self {
            constraint_schema: constraint_schema.into(),
            constraint_name: constraint_name.into(),
            table_namespace: table_namespace.into(),
            table_name: table_name.into(),
            column: column.into(),
            ordinal,
            referenced_namespace: referenced_namespace.into(),
            referenced_table: referenced_table.into(),
            referenced_column: referenced_column.into(),
        }
    }
}

fn aggregate_completion_foreign_key_rows(
    rows: Vec<MysqlCompletionForeignKeyRow>,
) -> Vec<SqlCompletionForeignKey> {
    let mut groups: BTreeMap<(String, String, String, String), Vec<MysqlCompletionForeignKeyRow>> =
        BTreeMap::new();
    for row in rows {
        groups
            .entry((
                row.constraint_schema.clone(),
                row.table_namespace.clone(),
                row.table_name.clone(),
                row.constraint_name.clone(),
            ))
            .or_default()
            .push(row);
    }

    groups
        .into_values()
        .filter_map(|mut rows| {
            rows.sort_by_key(|row| row.ordinal);
            let first = rows.first()?;
            if rows.iter().any(|row| {
                row.ordinal == 0
                    || row.constraint_schema.is_empty()
                    || row.constraint_name.is_empty()
                    || row.table_namespace.is_empty()
                    || row.table_name.is_empty()
                    || row.column.is_empty()
                    || row.referenced_column.is_empty()
                    || row.referenced_namespace.is_empty()
                    || row.referenced_table.is_empty()
                    || row.referenced_namespace != first.referenced_namespace
                    || row.referenced_table != first.referenced_table
            }) || rows
                .windows(2)
                .any(|pair| pair[0].ordinal == pair[1].ordinal)
            {
                return None;
            }
            Some(SqlCompletionForeignKey {
                id: format!(
                    "mysql:{}",
                    serde_json::json!([
                        first.constraint_schema,
                        first.table_namespace,
                        first.table_name,
                        first.constraint_name
                    ])
                ),
                constraint_name: first.constraint_name.clone(),
                table_namespace: first.table_namespace.clone(),
                table_name: first.table_name.clone(),
                columns: rows.iter().map(|row| row.column.clone()).collect(),
                referenced_namespace: first.referenced_namespace.clone(),
                referenced_table: first.referenced_table.clone(),
                referenced_columns: rows
                    .iter()
                    .map(|row| row.referenced_column.clone())
                    .collect(),
            })
        })
        .collect()
}

fn completion_text(value: Option<mysql_async::Value>) -> String {
    value
        .and_then(|value| mysql_async::from_value_opt::<Option<String>>(value).ok())
        .flatten()
        .unwrap_or_default()
}

/// 一次性读取与所选 MySQL 库相邻的全部外键约束。
pub async fn list_sql_completion_foreign_keys(
    pool: &Pool,
    namespace: &str,
) -> Result<Vec<SqlCompletionForeignKey>, String> {
    let mut conn = get_conn_with_retry(pool).await?;
    let rows: Vec<mysql_async::Row> = conn
        .exec(
            r#"SELECT kcu.CONSTRAINT_SCHEMA, kcu.CONSTRAINT_NAME,
                      kcu.TABLE_SCHEMA, kcu.TABLE_NAME, kcu.COLUMN_NAME,
                      kcu.ORDINAL_POSITION, kcu.REFERENCED_TABLE_SCHEMA,
                      kcu.REFERENCED_TABLE_NAME, kcu.REFERENCED_COLUMN_NAME
                 FROM information_schema.KEY_COLUMN_USAGE AS kcu
                 JOIN information_schema.REFERENTIAL_CONSTRAINTS AS rc
                   ON rc.CONSTRAINT_SCHEMA = kcu.CONSTRAINT_SCHEMA
                  AND rc.CONSTRAINT_NAME = kcu.CONSTRAINT_NAME
                  AND rc.TABLE_NAME = kcu.TABLE_NAME
                WHERE kcu.REFERENCED_TABLE_NAME IS NOT NULL
                  AND (kcu.TABLE_SCHEMA = ? OR kcu.REFERENCED_TABLE_SCHEMA = ?)
                ORDER BY kcu.CONSTRAINT_SCHEMA, kcu.TABLE_SCHEMA,
                         kcu.TABLE_NAME, kcu.CONSTRAINT_NAME, kcu.ORDINAL_POSITION"#,
            (namespace, namespace),
        )
        .await
        .map_err(|e| format!("查询 SQL 补全外键失败: {e}"))?;
    let rows = rows
        .into_iter()
        .map(|row| MysqlCompletionForeignKeyRow {
            constraint_schema: completion_text(row.get("CONSTRAINT_SCHEMA")),
            constraint_name: completion_text(row.get("CONSTRAINT_NAME")),
            table_namespace: completion_text(row.get("TABLE_SCHEMA")),
            table_name: completion_text(row.get("TABLE_NAME")),
            column: completion_text(row.get("COLUMN_NAME")),
            ordinal: ordinal_as_u64(&row),
            referenced_namespace: completion_text(row.get("REFERENCED_TABLE_SCHEMA")),
            referenced_table: completion_text(row.get("REFERENCED_TABLE_NAME")),
            referenced_column: completion_text(row.get("REFERENCED_COLUMN_NAME")),
        })
        .collect();
    Ok(aggregate_completion_foreign_key_rows(rows))
}

fn validate_referential_action(rule: &str) -> Result<(), String> {
    let u = rule.to_uppercase();
    match u.as_str() {
        "RESTRICT" | "CASCADE" | "SET NULL" | "NO ACTION" | "SET DEFAULT" => Ok(()),
        _ => Err(format!(
            "无效的引用动作: {}（允许 RESTRICT、CASCADE、SET NULL、NO ACTION、SET DEFAULT）",
            rule
        )),
    }
}

pub fn build_add_foreign_key_sql(
    database: &str,
    table: &str,
    request: &AddForeignKeyRequest,
) -> Result<String, String> {
    if request.constraint_name.trim().is_empty() {
        return Err("约束名不能为空".to_string());
    }
    if request.columns.is_empty() {
        return Err("至少需要一列本地列".to_string());
    }
    if request.referenced_columns.len() != request.columns.len() {
        return Err("本地列与引用列数量必须一致".to_string());
    }
    if request.referenced_table.trim().is_empty() {
        return Err("被引用表不能为空".to_string());
    }
    validate_referential_action(&request.on_update)?;
    validate_referential_action(&request.on_delete)?;

    let cols: Vec<String> = request.columns.iter().map(|c| esc_id(c.trim())).collect();
    let refcols: Vec<String> = request
        .referenced_columns
        .iter()
        .map(|c| esc_id(c.trim()))
        .collect();

    // referenced_table 允许 "db.table" 或仅 "table"（默认当前库）
    let (ref_schema, ref_tbl) = parse_qualified_table(database, &request.referenced_table)?;

    let fk_cols = cols.join(", ");
    let ref_fk_cols = refcols.join(", ");
    let on_up = request.on_update.to_uppercase();
    let on_del = request.on_delete.to_uppercase();

    Ok(format!(
        "ALTER TABLE {}.{} ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {}.{} ({}) ON UPDATE {} ON DELETE {}",
        esc_id(database),
        esc_id(table),
        esc_id(request.constraint_name.trim()),
        fk_cols,
        esc_id(&ref_schema),
        esc_id(&ref_tbl),
        ref_fk_cols,
        on_up,
        on_del
    ))
}

/// `name` 为 `table` 或 `otherdb.table`
fn parse_qualified_table(default_db: &str, name: &str) -> Result<(String, String), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("被引用表名无效".to_string());
    }
    if let Some(dot) = name.rfind('.') {
        let (a, b) = name.split_at(dot);
        let b = &b[1..];
        let a = a.trim();
        let b = b.trim();
        if a.is_empty() || b.is_empty() {
            return Err("被引用表限定名格式无效".to_string());
        }
        Ok((a.to_string(), b.to_string()))
    } else {
        Ok((default_db.to_string(), name.to_string()))
    }
}

pub fn build_drop_foreign_key_sql(
    database: &str,
    table: &str,
    constraint_name: &str,
) -> Result<String, String> {
    if constraint_name.trim().is_empty() {
        return Err("约束名不能为空".to_string());
    }
    Ok(format!(
        "ALTER TABLE {}.{} DROP FOREIGN KEY {}",
        esc_id(database),
        esc_id(table),
        esc_id(constraint_name.trim())
    ))
}

/// 添加外键（谨慎：会锁表；失败时由 MySQL 返回错误）。
pub async fn add_foreign_key(
    pool: &Pool,
    database: &str,
    table: &str,
    request: &AddForeignKeyRequest,
) -> Result<(), String> {
    let sql = build_add_foreign_key_sql(database, table, request)?;
    run_sql(pool, sql, "添加外键失败").await
}

/// 删除外键（在子表上 DROP FOREIGN KEY）。
pub async fn drop_foreign_key(
    pool: &Pool,
    database: &str,
    table: &str,
    constraint_name: &str,
) -> Result<(), String> {
    let sql = build_drop_foreign_key_sql(database, table, constraint_name)?;
    run_sql(pool, sql, "删除外键失败").await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_sql_preserves_prefix_order_method_comment_and_escaping() {
        let request = CreateIndexRequest {
            index_name: "idx`new".into(),
            index_type: "UNIQUE".into(),
            index_method: Some("HASH".into()),
            columns: vec![CreateIndexColumn {
                column_name: "user`name".into(),
                length: Some(12),
                order: Some("DESC".into()),
            }],
            comment: Some("owner's index".into()),
        };
        assert_eq!(build_create_index_sql("app", "users", &request).unwrap(),
            "CREATE UNIQUE INDEX `idx``new` ON `app`.`users` (`user``name`(12) DESC) USING HASH COMMENT 'owner''s index'");
        assert_eq!(
            build_rebuild_index_sql("app", "users", "idx`old", &request).unwrap(),
            "ALTER TABLE `app`.`users` DROP INDEX `idx``old`, ADD UNIQUE INDEX `idx``new` \
             (`user``name`(12) DESC) USING HASH COMMENT 'owner''s index'"
        );
        assert_eq!(
            build_drop_index_sql("app", "users", "idx`old").unwrap(),
            "ALTER TABLE `app`.`users` DROP INDEX `idx``old`"
        );
        assert_eq!(
            build_drop_index_sql("app", "users", "PRIMARY").unwrap(),
            "ALTER TABLE `app`.`users` DROP PRIMARY KEY"
        );
    }

    #[test]
    fn create_index_sql_maps_index_type_and_ignores_unknown_method() {
        for (index_type, expected) in [
            ("UNIQUE", "UNIQUE INDEX"),
            ("fulltext", "FULLTEXT INDEX"),
            ("SPATIAL", "SPATIAL INDEX"),
            ("INDEX", "INDEX"),
            ("index", "INDEX"),
            ("other", "INDEX"),
        ] {
            let request = CreateIndexRequest {
                index_name: "idx".into(),
                index_type: index_type.into(),
                index_method: Some("RTREE".into()),
                columns: vec![CreateIndexColumn {
                    column_name: "c".into(),
                    length: None,
                    order: None,
                }],
                comment: Some(String::new()),
            };
            assert_eq!(
                build_create_index_sql("app", "t", &request).unwrap(),
                format!("CREATE {expected} `idx` ON `app`.`t` (`c`)")
            );
        }
    }

    #[test]
    fn test_build_columns_sql_simple() {
        let columns = vec![CreateIndexColumn {
            column_name: "name".to_string(),
            length: None,
            order: None,
        }];
        let result = build_columns_sql(&columns);
        assert_eq!(result, vec!["`name`"]);
    }

    #[test]
    fn test_build_columns_sql_with_length() {
        let columns = vec![CreateIndexColumn {
            column_name: "email".to_string(),
            length: Some(10),
            order: None,
        }];
        let result = build_columns_sql(&columns);
        assert_eq!(result, vec!["`email`(10)"]);
    }

    #[test]
    fn test_build_columns_sql_with_order() {
        let columns = vec![CreateIndexColumn {
            column_name: "created_at".to_string(),
            length: None,
            order: Some("DESC".to_string()),
        }];
        let result = build_columns_sql(&columns);
        assert_eq!(result, vec!["`created_at` DESC"]);
    }

    #[test]
    fn test_build_columns_sql_multiple() {
        let columns = vec![
            CreateIndexColumn {
                column_name: "user_id".to_string(),
                length: None,
                order: Some("ASC".to_string()),
            },
            CreateIndexColumn {
                column_name: "name".to_string(),
                length: Some(20),
                order: None,
            },
        ];
        let result = build_columns_sql(&columns);
        assert_eq!(result, vec!["`user_id` ASC", "`name`(20)"]);
    }

    #[test]
    fn test_build_columns_sql_invalid_order_ignored() {
        let columns = vec![CreateIndexColumn {
            column_name: "col".to_string(),
            length: None,
            order: Some("INVALID".to_string()),
        }];
        let result = build_columns_sql(&columns);
        // 无效排序不应追加
        assert_eq!(result, vec!["`col`"]);
    }

    #[test]
    fn sql_completion_foreign_keys_nullable_catalog_column_does_not_panic() {
        assert_eq!(completion_text(Some(mysql_async::Value::NULL)), "");
        assert_eq!(completion_text(None), "");
        assert_eq!(
            completion_text(Some(mysql_async::Value::Bytes(b"customer_id".to_vec()))),
            "customer_id"
        );
    }

    #[test]
    fn sql_completion_foreign_keys_groups_by_child_table_and_preserves_ordinals() {
        let rows = vec![
            MysqlCompletionForeignKeyRow::new(
                "sales",
                "same_fk",
                "sales",
                "orders",
                "customer_id",
                2,
                "auth",
                "users",
                "id",
            ),
            MysqlCompletionForeignKeyRow::new(
                "sales", "same_fk", "sales", "invoices", "payer_id", 1, "auth", "users", "id",
            ),
            MysqlCompletionForeignKeyRow::new(
                "sales",
                "same_fk",
                "sales",
                "orders",
                "tenant_id",
                1,
                "auth",
                "users",
                "tenant_id",
            ),
        ];
        let keys = aggregate_completion_foreign_key_rows(rows);
        assert_eq!(keys.len(), 2);
        let orders = keys.iter().find(|key| key.table_name == "orders").unwrap();
        assert_eq!(orders.table_namespace, "sales");
        assert_eq!(orders.referenced_namespace, "auth");
        assert_eq!(orders.columns, ["tenant_id", "customer_id"]);
        assert_eq!(orders.referenced_columns, ["tenant_id", "id"]);
        assert_ne!(
            orders.id,
            keys.iter()
                .find(|key| key.table_name == "invoices")
                .unwrap()
                .id
        );
    }

    #[test]
    fn sql_completion_foreign_keys_rejects_incomplete_column_mapping() {
        let rows = vec![
            MysqlCompletionForeignKeyRow::new(
                "sales",
                "fk",
                "sales",
                "orders",
                "tenant_id",
                1,
                "auth",
                "users",
                "tenant_id",
            ),
            MysqlCompletionForeignKeyRow::new(
                "sales",
                "fk",
                "sales",
                "orders",
                "customer_id",
                2,
                "auth",
                "users",
                "",
            ),
        ];
        assert!(aggregate_completion_foreign_key_rows(rows).is_empty());
    }

    #[test]
    fn test_build_add_foreign_key_sql_simple() {
        let req = AddForeignKeyRequest {
            constraint_name: "fk_user".to_string(),
            columns: vec!["user_id".to_string()],
            referenced_table: "users".to_string(),
            referenced_columns: vec!["id".to_string()],
            on_update: "CASCADE".to_string(),
            on_delete: "RESTRICT".to_string(),
        };
        let s = build_add_foreign_key_sql("mydb", "orders", &req).unwrap();
        assert!(s.contains("ADD CONSTRAINT"));
        assert!(s.contains("`fk_user`"));
        assert!(s.contains("FOREIGN KEY (`user_id`)"));
        assert!(s.contains("REFERENCES `mydb`.`users` (`id`)"));
        assert!(s.contains("ON UPDATE CASCADE"));
        assert!(s.contains("ON DELETE RESTRICT"));
    }

    #[test]
    fn test_build_add_foreign_key_qualified_ref() {
        let req = AddForeignKeyRequest {
            constraint_name: "fk_x".to_string(),
            columns: vec!["a".to_string(), "b".to_string()],
            referenced_table: "other.refs".to_string(),
            referenced_columns: vec!["x".to_string(), "y".to_string()],
            on_update: "NO ACTION".to_string(),
            on_delete: "SET NULL".to_string(),
        };
        let s = build_add_foreign_key_sql("db1", "t1", &req).unwrap();
        assert!(s.contains("REFERENCES `other`.`refs` (`x`, `y`)"));
    }

    #[test]
    fn test_validate_referential_action_rejects() {
        assert!(validate_referential_action("BADCASE").is_err());
    }

    #[test]
    fn drop_foreign_key_sql_trims_and_escapes_constraint_name() {
        assert_eq!(
            build_drop_foreign_key_sql("mydb", "orders", " fk`o ").unwrap(),
            "ALTER TABLE `mydb`.`orders` DROP FOREIGN KEY `fk``o`"
        );
        assert_eq!(
            build_drop_foreign_key_sql("mydb", "orders", " "),
            Err("约束名不能为空".to_string())
        );
    }
}
