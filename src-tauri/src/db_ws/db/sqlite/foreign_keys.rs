//! 外键查询（含 SQL 补全使用的外键）。

use crate::db_ws::db::sql_utils::sqlite_id;
use crate::db_ws::models::types::{ForeignKeyInfo, SqlCompletionForeignKey};
use deadpool_sqlite::Pool;
use std::collections::BTreeMap;

use super::*;

#[derive(Debug, Clone)]
pub(super) struct SqliteForeignKeyAgg {
    id: i64,
    table_name: String,
    referenced_table_name: String,
    columns: Vec<(i64, String, String)>,
    update_rule: String,
    delete_rule: String,
}

pub(super) struct SqliteCompletionForeignKeyAgg {
    referenced_table: String,
    columns: Vec<(i64, String, String)>,
    complete: bool,
}

pub(super) fn escape_sqlite_completion_fk_id_part(value: &str) -> String {
    value.replace('%', "%25").replace('.', "%2E")
}

/// `pragma_foreign_key_list` 的 `table` 保留 `REFERENCES` 中书写的大小写。
/// 用这段 JOIN 查出父表，以 `COALESCE(parent.name, fk."table")` 取其实际名称；父表不存在时保留原文。
fn join_parent_table_sql(database: &str) -> String {
    format!(
        "LEFT JOIN {}.sqlite_schema AS parent
                ON parent.type = 'table' AND parent.name = fk.\"table\" COLLATE NOCASE",
        sqlite_id(database)
    )
}

/// 一次表值 pragma 查询读取所选 attached database 的全部显式列外键。
/// `REFERENCES parent` 未声明目标列时，pragma 的 `to` 为 NULL，本期跳过整条约束。
pub async fn list_sql_completion_foreign_keys(
    pool: &Pool,
    namespace: &str,
) -> Result<Vec<SqlCompletionForeignKey>, String> {
    let namespace = namespace.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| list_sql_completion_foreign_keys_on_conn(conn, &namespace))
        .await
        .map_err(|e| format!("SQLite 外键查询任务失败: {}", e))?
}

pub(super) fn list_sql_completion_foreign_keys_on_conn(
    conn: &rusqlite::Connection,
    namespace: &str,
) -> Result<Vec<SqlCompletionForeignKey>, String> {
    validate_sqlite_object_name("数据库名", namespace)?;
    let sql = format!(
        "SELECT m.name AS table_name, fk.id, fk.seq, \
                COALESCE(parent.name, fk.\"table\") AS referenced_table, \
                fk.\"from\" AS child_column, \
                fk.\"to\" AS parent_column \
         FROM {}.sqlite_schema AS m \
         JOIN pragma_foreign_key_list(m.name, ?1) AS fk \
         {} \
         WHERE m.type = 'table' AND lower(m.name) NOT GLOB 'sqlite_*' \
         ORDER BY m.name, fk.id, fk.seq",
        sqlite_id(namespace),
        join_parent_table_sql(namespace)
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("查询 SQLite 外键失败: {}", e))?;
    let mut rows = stmt
        .query([namespace])
        .map_err(|e| format!("查询 SQLite 外键失败: {}", e))?;
    let mut map: BTreeMap<(String, String, i64), SqliteCompletionForeignKeyAgg> = BTreeMap::new();
    while let Some(row) = rows
        .next()
        .map_err(|e| format!("读取 SQLite 外键失败: {}", e))?
    {
        let table_name: String = row.get("table_name").map_err(|e| e.to_string())?;
        let id: i64 = row.get("id").map_err(|e| e.to_string())?;
        let seq: i64 = row.get("seq").map_err(|e| e.to_string())?;
        let referenced_table: String = row.get("referenced_table").map_err(|e| e.to_string())?;
        let child_column: Option<String> = row.get("child_column").map_err(|e| e.to_string())?;
        let parent_column: Option<String> = row.get("parent_column").map_err(|e| e.to_string())?;
        let complete = child_column.as_deref().is_some_and(|s| !s.is_empty())
            && parent_column.as_deref().is_some_and(|s| !s.is_empty());
        let entry = map
            .entry((namespace.to_string(), table_name, id))
            .or_insert_with(|| SqliteCompletionForeignKeyAgg {
                referenced_table,
                columns: Vec::new(),
                complete: true,
            });
        entry.complete &= complete;
        if let (Some(child), Some(parent)) = (child_column, parent_column) {
            entry.columns.push((seq, child, parent));
        }
    }
    Ok(map
        .into_iter()
        .filter_map(|((database, table_name, id), mut agg)| {
            if !agg.complete || agg.columns.is_empty() || agg.referenced_table.is_empty() {
                return None;
            }
            agg.columns.sort_by_key(|(seq, _, _)| *seq);
            Some(SqlCompletionForeignKey {
                id: format!(
                    "{}.{}.fk_{}",
                    escape_sqlite_completion_fk_id_part(&database),
                    escape_sqlite_completion_fk_id_part(&table_name),
                    id
                ),
                constraint_name: format!("fk_{}_{}", table_name, id),
                table_namespace: database.clone(),
                table_name,
                columns: agg
                    .columns
                    .iter()
                    .map(|(_, child, _)| child.clone())
                    .collect(),
                referenced_namespace: database,
                referenced_table: agg.referenced_table,
                referenced_columns: agg
                    .columns
                    .into_iter()
                    .map(|(_, _, parent)| parent)
                    .collect(),
            })
        })
        .collect())
}

pub async fn list_foreign_keys(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<Vec<ForeignKeyInfo>, String> {
    let database = database.to_string();
    let table = table.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| list_foreign_keys_on_conn(conn, &database, &table))
        .await
        .map_err(|e| format!("SQLite 外键查询任务失败: {}", e))?
}

pub(super) fn list_foreign_keys_on_conn(
    conn: &rusqlite::Connection,
    database: &str,
    table: &str,
) -> Result<Vec<ForeignKeyInfo>, String> {
    validate_sqlite_object_name("数据库名", database)?;
    validate_sqlite_object_name("表名", table)?;
    let sql = format!(
        "SELECT m.name AS table_name,
                fk.id,
                fk.seq,
                COALESCE(parent.name, fk.\"table\") AS referenced_table,
                fk.\"from\" AS column_name,
                fk.\"to\" AS referenced_column,
                fk.on_update,
                fk.on_delete
         FROM {}.sqlite_schema AS m
         JOIN pragma_foreign_key_list(m.name, ?1) AS fk
         {}
         WHERE m.type = 'table'
         ORDER BY m.name, fk.id, fk.seq",
        sqlite_id(database),
        join_parent_table_sql(database)
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("查询 SQLite 外键失败: {}", e))?;
    let mut rows = stmt
        .query([database])
        .map_err(|e| format!("查询 SQLite 外键失败: {}", e))?;
    let mut map: BTreeMap<(String, i64), SqliteForeignKeyAgg> = BTreeMap::new();

    while let Some(row) = rows
        .next()
        .map_err(|e| format!("读取 SQLite 外键失败: {}", e))?
    {
        let table_name: String = row.get("table_name").unwrap_or_default();
        let id: i64 = row.get("id").unwrap_or(0);
        let seq: i64 = row.get("seq").unwrap_or(0);
        let referenced_table_name: String = row.get("referenced_table").unwrap_or_default();
        let column_name: String = row.get("column_name").unwrap_or_default();
        let referenced_column: String = row.get("referenced_column").unwrap_or_default();
        let update_rule: String = row.get("on_update").unwrap_or_default();
        let delete_rule: String = row.get("on_delete").unwrap_or_default();
        map.entry((table_name.clone(), id))
            .and_modify(|agg| {
                agg.columns
                    .push((seq, column_name.clone(), referenced_column.clone()));
            })
            .or_insert_with(|| SqliteForeignKeyAgg {
                id,
                table_name,
                referenced_table_name,
                columns: vec![(seq, column_name, referenced_column)],
                update_rule,
                delete_rule,
            });
    }

    let mut result = Vec::new();
    for mut agg in map.into_values() {
        let direction = if agg.table_name.eq_ignore_ascii_case(table) {
            "outgoing"
        } else if agg.referenced_table_name.eq_ignore_ascii_case(table) {
            "incoming"
        } else {
            continue;
        };
        agg.columns.sort_by_key(|(seq, _, _)| *seq);
        result.push(ForeignKeyInfo {
            constraint_name: format!("fk_{}_{}", agg.table_name, agg.id),
            direction: direction.to_string(),
            table_schema: database.to_string(),
            table_name: agg.table_name,
            column_names: agg
                .columns
                .iter()
                .map(|(_, column, _)| column.clone())
                .collect(),
            referenced_table_schema: database.to_string(),
            referenced_table_name: agg.referenced_table_name,
            referenced_column_names: agg
                .columns
                .iter()
                .map(|(_, _, column)| column.clone())
                .collect(),
            update_rule: agg.update_rule,
            delete_rule: agg.delete_rule,
        });
    }

    result.sort_by(|a, b| {
        a.direction
            .cmp(&b.direction)
            .then_with(|| a.constraint_name.cmp(&b.constraint_name))
    });
    Ok(result)
}
