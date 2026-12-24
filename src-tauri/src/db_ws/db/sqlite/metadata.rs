//! 库表列表、表结构与索引。

use crate::db_ws::db::metadata_batch::{group_tables, normalize_databases};
use crate::db_ws::db::sql_utils::sqlite_id;
use crate::db_ws::models::types::{
    ColumnInfo, CreateIndexRequest, DatabaseTableList, IndexColumnInfo, IndexInfo, TableInfo,
};
use deadpool_sqlite::Pool;
use std::collections::HashMap;

use super::*;

pub async fn list_tables(pool: &Pool, database: &str) -> Result<Vec<TableInfo>, String> {
    let mut groups = list_tables_batch(pool, &[database.to_string()]).await?;
    Ok(groups.remove(0).tables)
}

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
             WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%'",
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
        let mut stmt = conn
            .prepare(
                "SELECT name, \
                        type, \
                        \"notnull\", \
                        dflt_value, \
                        pk, \
                        hidden \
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
    let mut stmt = conn
        .prepare(
            "SELECT il.name AS index_name,
                    il.\"unique\" AS unique_flag,
                    il.origin,
                    il.partial,
                    ix.seqno,
                    ix.cid,
                    ix.name AS column_name,
                    ix.\"desc\" AS desc_flag,
                    ix.coll
             FROM pragma_index_list(?1, ?2) AS il
             LEFT JOIN pragma_index_xinfo(il.name, ?2) AS ix
             ORDER BY il.seq, ix.seqno",
        )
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

        let cid: Option<i64> = row.get("cid").unwrap_or(None);
        let column_name: Option<String> = row.get("column_name").unwrap_or(None);
        if cid.unwrap_or(-1) < 0 {
            continue;
        }
        let Some(column_name) = column_name else {
            continue;
        };
        let seqno: Option<i64> = row.get("seqno").unwrap_or(None);
        let desc_flag: Option<i64> = row.get("desc_flag").unwrap_or(None);
        indexes[pos].columns.push(IndexColumnInfo {
            column_name,
            seq_in_index: seqno.unwrap_or(0).saturating_add(1) as u32,
            collation: Some(if desc_flag.unwrap_or(0) != 0 {
                "D".to_string()
            } else {
                "A".to_string()
            }),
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

pub fn build_sqlite_create_index_sql(
    database: &str,
    table: &str,
    request: &CreateIndexRequest,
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
    let columns = request
        .columns
        .iter()
        .map(|column| {
            validate_sqlite_object_name("列名", &column.column_name)?;
            let order = match column.order.as_deref().map(str::to_uppercase) {
                Some(order) if order == "DESC" => "DESC",
                _ => "ASC",
            };
            Ok(format!("{} {}", sqlite_id(&column.column_name), order))
        })
        .collect::<Result<Vec<_>, String>>()?;

    Ok(format!(
        "{} {} ON {} ({})",
        index_kind,
        sqlite_qualified_id(database, &request.index_name),
        sqlite_id(table),
        columns.join(", ")
    ))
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

/// 部分索引的 `WHERE` 条件；普通索引或索引不存在时返回 `None`。
pub async fn index_predicate(
    pool: &Pool,
    database: &str,
    index_name: &str,
) -> Result<Option<String>, String> {
    let sql = format!(
        "SELECT sql FROM {}.sqlite_schema WHERE type = 'index' AND name = ?1",
        sqlite_id(database)
    );
    let index_name = index_name.to_string();
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    let definition = conn
        .interact(move |conn| {
            conn.query_row(&sql, [&index_name], |row| row.get::<_, Option<String>>(0))
                .optional()
        })
        .await
        .map_err(|e| format!("SQLite 索引定义任务失败: {}", e))?
        .map_err(|e| format!("查询 SQLite 索引定义失败: {}", e))?
        .flatten();
    Ok(definition.and_then(|sql| parse_index_predicate(&sql).map(str::to_string)))
}

/// SQLite 只保存建索引原文，条件是引号、注释和括号之外的 `WHERE` 之后的全部内容。
pub(super) fn parse_index_predicate(sql: &str) -> Option<&str> {
    let bytes = sql.as_bytes();
    // 从 `from` 起查找结束标记，返回其后的位置。
    let after = |from: usize, end: &str| {
        sql.get(from..)
            .and_then(|rest| rest.find(end))
            .map_or(sql.len(), |offset| from + offset + end.len())
    };
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80;
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        i = match bytes[i] {
            // 成对的引号转义等同于两段相邻的引用。
            b'\'' => after(i + 1, "'"),
            b'"' => after(i + 1, "\""),
            b'`' => after(i + 1, "`"),
            b'[' => after(i + 1, "]"),
            b'-' if bytes.get(i + 1) == Some(&b'-') => after(i + 2, "\n"),
            b'/' if bytes.get(i + 1) == Some(&b'*') => after(i + 2, "*/"),
            b'(' => {
                depth += 1;
                i + 1
            }
            b')' => {
                depth = depth.saturating_sub(1);
                i + 1
            }
            byte if is_word(byte) => {
                let length = bytes[i..].iter().take_while(|b| is_word(**b)).count();
                let end = i + length;
                if depth == 0 && sql[i..end].eq_ignore_ascii_case("WHERE") {
                    return Some(sql[end..].trim());
                }
                end
            }
            _ => i + 1,
        };
    }
    None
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
