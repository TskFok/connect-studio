//! 库表列表、表结构与索引。

use crate::db_ws::db::metadata_batch::{group_tables, normalize_databases};
use crate::db_ws::db::sql_tokens::{sql_tokens, SqlToken, SqlTokenKind};
use crate::db_ws::db::sql_utils::sqlite_id;
use crate::db_ws::models::types::{
    ColumnInfo, CreateIndexRequest, DatabaseTableList, IndexColumnInfo, IndexInfo, TableInfo,
};
use deadpool_sqlite::Pool;
use std::collections::HashMap;

use super::*;

pub async fn list_tables_batch(
    pool: &Pool,
    databases: &[String],
) -> Result<Vec<DatabaseTableList>, String> {
    let databases = normalize_databases(databases)?;
    if databases.is_empty() {
        return Ok(Vec::new());
    }
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| {
        // 仅在内存中拼接各分支；所有 attached 别名均在当前物理连接解析。
        let branches = databases
            .iter()
            .enumerate()
            .map(|(index, database)| {
                format!(
                    "SELECT {} AS request_order, name, type \
             FROM {}.sqlite_schema \
             WHERE type IN ('table', 'view') AND lower(name) NOT GLOB 'sqlite_*'",
                    index,
                    sqlite_id(database)
                )
            })
            .collect::<Vec<_>>();
        let sql = format!(
            "{} ORDER BY request_order, name",
            branches.join(" UNION ALL ")
        );
        let mut statement = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| {
                let index: u32 = row.get("request_order")?;
                let object_type: String = row.get("type")?;
                Ok((
                    databases[index as usize].clone(),
                    TableInfo {
                        name: row.get("name")?,
                        table_type: if object_type == "view" {
                            "VIEW"
                        } else {
                            "TABLE"
                        }
                        .to_string(),
                        engine: (object_type == "table").then(|| "SQLite".to_string()),
                        rows: None,
                        data_length: None,
                        index_length: None,
                        comment: String::new(),
                    },
                ))
            })
            .map_err(|e| e.to_string())?;
        let rows = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        group_tables(&databases, rows)
    })
    .await
    .map_err(|e| format!("SQLite 查询任务失败: {}", e))?
}

pub async fn get_table_structure(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>, String> {
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    let database = database.to_string();
    let table = table.to_string();

    conn.interact(move |conn| {
        // SQLite 为主键建立索引，唯独 rowid 别名不需要。据此判断可避免解析建表原文，
        // 也涵盖 `INTEGER PRIMARY KEY DESC` 和 `WITHOUT ROWID` 这两种不是别名的情况。
        let mut stmt = conn
            .prepare(
                "SELECT name, \
                        type, \
                        \"notnull\", \
                        dflt_value, \
                        pk, \
                        hidden, \
                        pk > 0 AND NOT EXISTS ( \
                            SELECT 1 FROM pragma_index_list(?1, ?2) WHERE origin = 'pk' \
                        ) AS rowid_alias \
                 FROM pragma_table_xinfo(?1, ?2) \
                 ORDER BY cid",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([table.as_str(), database.as_str()], |row| {
                let notnull: i64 = row.get("notnull")?;
                let pk: i64 = row.get("pk")?;
                let hidden: i64 = row.get("hidden")?;
                Ok(ColumnInfo {
                    name: row.get("name")?,
                    column_type: row.get("type")?,
                    nullable: notnull == 0 && pk == 0,
                    key: if pk > 0 {
                        "PRI".to_string()
                    } else {
                        String::new()
                    },
                    default_value: row.get("dflt_value")?,
                    extra: if hidden != 0 {
                        "generated".to_string()
                    } else if row.get("rowid_alias")? {
                        // 不用 `auto_increment`：结构对比以它表示声明了 AUTOINCREMENT。
                        "rowid".to_string()
                    } else {
                        String::new()
                    },
                    comment: String::new(),
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    })
    .await
    .map_err(|e| format!("SQLite 查询任务失败: {}", e))?
}

pub(super) fn sqlite_qualified_id(schema: &str, name: &str) -> String {
    format!("{}.{}", sqlite_id(schema), sqlite_id(name))
}

pub async fn list_indexes(
    pool: &Pool,
    database: &str,
    table: &str,
) -> Result<Vec<IndexInfo>, String> {
    let database = database.to_string();
    let table = table.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| list_indexes_on_conn(conn, &database, &table))
        .await
        .map_err(|e| format!("SQLite 索引查询任务失败: {}", e))?
}

pub(super) fn list_indexes_on_conn(
    conn: &rusqlite::Connection,
    database: &str,
    table: &str,
) -> Result<Vec<IndexInfo>, String> {
    // `key = 0` 的是 SQLite 自动附加的 rowid 或主键列，不是键列。
    let mut stmt = conn
        .prepare(&format!(
            "SELECT il.name AS index_name,
                    il.\"unique\" AS unique_flag,
                    il.origin,
                    il.partial,
                    ix.seqno,
                    ix.name AS column_name,
                    ix.\"desc\" AS desc_flag,
                    schema.sql AS definition
             FROM pragma_index_list(?1, ?2) AS il
             LEFT JOIN pragma_index_xinfo(il.name, ?2) AS ix ON ix.key = 1
             LEFT JOIN {}.sqlite_schema AS schema
                    ON schema.type = 'index' AND schema.name = il.name
             ORDER BY il.seq, ix.seqno",
            sqlite_id(database)
        ))
        .map_err(|e| format!("查询 SQLite 索引失败: {}", e))?;
    let mut rows = stmt
        .query([table, database])
        .map_err(|e| format!("查询 SQLite 索引失败: {}", e))?;
    let mut indexes: Vec<IndexInfo> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();

    while let Some(row) = rows
        .next()
        .map_err(|e| format!("读取 SQLite 索引失败: {}", e))?
    {
        let name: String = row
            .get("index_name")
            .map_err(|e| format!("读取 SQLite 索引名称失败: {}", e))?;
        let unique_flag: i64 = row.get("unique_flag").unwrap_or(0);
        let origin: String = row.get("origin").unwrap_or_default();
        let partial: i64 = row.get("partial").unwrap_or(0);
        let pos = if let Some(pos) = positions.get(&name).copied() {
            pos
        } else {
            let pos = indexes.len();
            positions.insert(name.clone(), pos);
            indexes.push(IndexInfo {
                name: name.clone(),
                unique: unique_flag != 0,
                index_type: "BTREE".to_string(),
                columns: Vec::new(),
                is_primary: origin == "pk",
                comment: if partial != 0 {
                    "partial".to_string()
                } else {
                    String::new()
                },
            });
            pos
        };

        let seqno: Option<i64> = row.get("seqno").unwrap_or(None);
        let Some(seqno) = seqno else {
            continue;
        };
        let descending = row.get::<_, i64>("desc_flag").unwrap_or(0) != 0;
        let column_name: Option<String> = row.get("column_name").unwrap_or(None);
        let column_name = match column_name {
            Some(column_name) => column_name,
            None => {
                let definition: Option<String> = row.get("definition").unwrap_or(None);
                definition
                    .as_deref()
                    .and_then(|sql| index_key_expression(sql, seqno as usize, descending))
                    .ok_or_else(|| format!("无法读取 SQLite 索引 '{}' 的表达式", name))?
                    .to_string()
            }
        };
        indexes[pos].columns.push(IndexColumnInfo {
            column_name,
            seq_in_index: seqno.saturating_add(1) as u32,
            collation: Some(if descending { "D" } else { "A" }.to_string()),
            sub_part: None,
        });
    }

    for index in &mut indexes {
        index.columns.sort_by_key(|column| column.seq_in_index);
    }
    Ok(indexes)
}

pub(super) fn validate_sqlite_object_name(kind: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{}不能为空", kind));
    }
    Ok(())
}

/// 编辑请求无法完整表达、重建时须从原索引保留的内容。
#[derive(Debug, Default)]
struct OriginalIndex {
    keys: Vec<OriginalKey>,
    /// 部分索引的 `WHERE` 条件。
    predicate: Option<String>,
}

/// 原索引的一个键列。
#[derive(Debug)]
struct OriginalKey {
    /// `list_indexes` 返回的列名；表达式列为表达式本身。
    name: String,
    is_expression: bool,
    /// 显式指定的排序规则；表达式的排序规则已包含在表达式中。
    collation: Option<String>,
}

pub fn build_sqlite_create_index_sql(
    database: &str,
    table: &str,
    request: &CreateIndexRequest,
) -> Result<String, String> {
    build_index_sql(database, table, request, &OriginalIndex::default())
}

fn build_index_sql(
    database: &str,
    table: &str,
    request: &CreateIndexRequest,
    original: &OriginalIndex,
) -> Result<String, String> {
    validate_sqlite_object_name("数据库名", database)?;
    validate_sqlite_object_name("表名", table)?;
    validate_sqlite_object_name("索引名称", &request.index_name)?;
    if request.columns.is_empty() {
        return Err("至少需要选择一列".to_string());
    }

    let index_kind = match request.index_type.to_uppercase().as_str() {
        "UNIQUE" => "CREATE UNIQUE INDEX",
        "FULLTEXT" | "SPATIAL" => {
            return Err("SQLite 暂不支持通过当前入口创建 FULLTEXT 或 SPATIAL 索引".to_string());
        }
        _ => "CREATE INDEX",
    };
    // 同一列可以用不同的排序规则多次出现，依次对应。
    let mut original_keys: Vec<&OriginalKey> = original.keys.iter().collect();
    let columns = request
        .columns
        .iter()
        .map(|column| {
            validate_sqlite_object_name("列名", &column.column_name)?;
            let order = match column.order.as_deref().map(str::to_uppercase) {
                Some(order) if order == "DESC" => "DESC",
                _ => "ASC",
            };
            let key = original_keys
                .iter()
                .position(|key| key.name == column.column_name)
                .map(|position| original_keys.remove(position));
            let mut sql = match key {
                Some(key) if key.is_expression => key.name.clone(),
                _ => sqlite_id(&column.column_name),
            };
            if let Some(collation) = key.and_then(|key| key.collation.as_deref()) {
                sql.push_str(&format!(" COLLATE {}", sqlite_id(collation)));
            }
            Ok(format!("{} {}", sql, order))
        })
        .collect::<Result<Vec<_>, String>>()?;

    let mut sql = format!(
        "{} {} ON {} ({})",
        index_kind,
        sqlite_qualified_id(database, &request.index_name),
        sqlite_id(table),
        columns.join(", ")
    );
    if let Some(predicate) = &original.predicate {
        sql.push_str(&format!(" WHERE {predicate}"));
    }
    Ok(sql)
}

pub async fn create_index(
    pool: &Pool,
    database: &str,
    table: &str,
    request: &CreateIndexRequest,
) -> Result<(), String> {
    let sql = build_sqlite_create_index_sql(database, table, request)?;
    execute_table_ddl(pool, "创建索引", database, table, sql).await
}

/// 约束维护的索引没有定义原文，也没有需要保留的内容。
async fn load_original_index(
    pool: &Pool,
    database: &str,
    index_name: &str,
) -> Result<OriginalIndex, String> {
    let database = database.to_string();
    let index_name = index_name.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| {
        let definition = conn
            .query_row(
                &format!(
                    "SELECT sql FROM {}.sqlite_schema WHERE type = 'index' AND name = ?1",
                    sqlite_id(&database)
                ),
                [&index_name],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        let Some(definition) = definition else {
            return Ok(OriginalIndex::default());
        };
        let mut stmt = conn.prepare(
            "SELECT name, \"desc\", coll FROM pragma_index_xinfo(?1, ?2)
             WHERE key = 1 ORDER BY seqno",
        )?;
        let columns = stmt
            .query_map([&index_name, &database], |row| {
                Ok((row.get(0)?, row.get::<_, i64>(1)? != 0, row.get(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(OriginalIndex {
            keys: parse_original_keys(&definition, columns),
            predicate: parse_index_predicate(&definition).map(str::to_string),
        })
    })
    .await
    .map_err(|e| format!("SQLite 索引定义任务失败: {}", e))?
    .map_err(|e: rusqlite::Error| format!("查询 SQLite 索引定义失败: {}", e))
}

/// `columns` 为各键列的列名（表达式列没有）、是否降序和实际排序规则。
fn parse_original_keys(
    definition: &str,
    columns: Vec<(Option<String>, bool, String)>,
) -> Vec<OriginalKey> {
    index_key_definitions(definition)
        .into_iter()
        .zip(columns)
        .map(|(key, (column, descending, collation))| OriginalKey {
            is_expression: column.is_none(),
            collation: (column.is_some() && sql_tokens(key, false).any(|t| t.is("COLLATE")))
                .then_some(collation),
            name: column.unwrap_or_else(|| strip_key_order(key, descending).to_string()),
        })
        .collect()
}

/// 第 `position` 个键列的表达式原文，不含排序方向。
fn index_key_expression(definition: &str, position: usize, descending: bool) -> Option<&str> {
    let key = *index_key_definitions(definition).get(position)?;
    Some(strip_key_order(key, descending))
}

/// 建索引原文中各键列的定义，也用于拆分建表原文中的字段和约束。
pub(in crate::db_ws::db) fn index_key_definitions(sql: &str) -> Vec<&str> {
    let mut tokens = sql_tokens(sql, false);
    let mut keys = Vec::new();
    let Some(open) = tokens.find(|token| token.is("(")) else {
        return keys;
    };
    let mut start = open.end;
    let mut depth = 0usize;
    for token in tokens {
        match token.text {
            "(" => depth += 1,
            ")" if depth > 0 => depth -= 1,
            "," | ")" if depth == 0 => {
                keys.push(&sql[start..token.end - 1]);
                start = token.end;
                if token.is(")") {
                    break;
                }
            }
            _ => {}
        }
    }
    keys
}

/// 去掉键列定义末尾的排序方向和首尾注释；行注释留在末尾会吞掉后面的语句。
pub(super) fn strip_key_order(key: &str, descending: bool) -> &str {
    let mut tokens: Vec<SqlToken> = sql_tokens(key, false)
        .filter(|token| token.kind != SqlTokenKind::Comment)
        .collect();
    // `desc` 和 `asc` 也可以是列名，因此至少留下一个词。
    let order = if descending { "DESC" } else { "ASC" };
    if tokens.len() > 1 {
        tokens.pop_if(|token| token.is(order));
    }
    match (tokens.first(), tokens.last()) {
        (Some(first), Some(last)) => &key[first.end - first.text.len()..last.end],
        _ => key,
    }
}

/// SQLite 只保存建索引原文，条件是引号、注释和括号之外的 `WHERE` 之后的全部内容。
pub(super) fn parse_index_predicate(sql: &str) -> Option<&str> {
    let mut depth = 0usize;
    for token in sql_tokens(sql, false) {
        if token.is("(") {
            depth += 1;
        } else if token.is(")") {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && token.is("WHERE") {
            return Some(sql[token.end..].trim());
        }
    }
    None
}

/// 重建索引的语句。请求无法表达的内容取自原索引，见 [`OriginalIndex`]。
pub async fn rebuild_index_sqls(
    pool: &Pool,
    database: &str,
    table: &str,
    original_name: &str,
    request: &CreateIndexRequest,
) -> Result<Vec<String>, String> {
    build_sqlite_create_index_sql(database, table, request)?;
    let drop_sql = build_drop_index_sql(database, original_name)?;
    let original = load_original_index(pool, database, original_name).await?;
    let create_sql = build_index_sql(database, table, request, &original)?;
    Ok(vec![drop_sql, create_sql])
}

pub async fn delete_index(pool: &Pool, database: &str, index_name: &str) -> Result<(), String> {
    let sql = build_drop_index_sql(database, index_name)?;
    execute_ddl(pool, "删除索引", sql).await
}

pub fn build_drop_index_sql(database: &str, index_name: &str) -> Result<String, String> {
    validate_sqlite_object_name("数据库名", database)?;
    validate_sqlite_object_name("索引名称", index_name)?;
    Ok(format!(
        "DROP INDEX {}",
        sqlite_qualified_id(database, index_name)
    ))
}
