//! ClickHouse 库/表 DDL：语句构建供预览与执行共用。

use crate::db_ws::db::clickhouse::{clickhouse_id, clickhouse_str, clickhouse_table_ref};
use crate::db_ws::db::sql_utils::{validate_column_type, validate_engine_name};
use crate::db_ws::models::types::{CreateTableColumnDef, CreateTableRequest, DatabaseType};
use clickhouse_rs::Client;

fn validate_database_name_for_drop(database: &str) -> Result<(), String> {
    let db = database.trim();
    if db.is_empty() {
        return Err("数据库名称不能为空".to_string());
    }
    let lower = db.to_lowercase();
    if matches!(lower.as_str(), "system" | "information_schema") {
        return Err(format!("禁止删除系统库 `{}`", db));
    }
    Ok(())
}

pub fn build_create_database_sql(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("数据库名称不能为空".to_string());
    }
    Ok(format!("CREATE DATABASE {}", clickhouse_id(name)))
}

pub fn build_drop_database_sql(database: &str) -> Result<String, String> {
    validate_database_name_for_drop(database)?;
    Ok(format!("DROP DATABASE {}", clickhouse_id(database.trim())))
}

pub fn build_rename_database_sql(old_name: &str, new_name: &str) -> Result<String, String> {
    let old_name = old_name.trim();
    let new_name = new_name.trim();
    if old_name.is_empty() || new_name.is_empty() {
        return Err("数据库名称不能为空".to_string());
    }
    Ok(format!(
        "RENAME DATABASE {} TO {}",
        clickhouse_id(old_name),
        clickhouse_id(new_name)
    ))
}

pub fn build_rename_table_sql(
    database: &str,
    old_name: &str,
    new_name: &str,
) -> Result<String, String> {
    let old_name = old_name.trim();
    let new_name = new_name.trim();
    if old_name.is_empty() || new_name.is_empty() {
        return Err("表名不能为空".to_string());
    }
    Ok(format!(
        "RENAME TABLE {} TO {}",
        clickhouse_table_ref(database, old_name),
        clickhouse_table_ref(database, new_name)
    ))
}

pub fn build_drop_table_sql(database: &str, table: &str) -> Result<String, String> {
    let table = table.trim();
    if table.is_empty() {
        return Err("表名不能为空".to_string());
    }
    Ok(format!(
        "DROP TABLE {}",
        clickhouse_table_ref(database, table)
    ))
}

pub fn build_truncate_table_sql(database: &str, table: &str) -> Result<String, String> {
    let table = table.trim();
    if table.is_empty() {
        return Err("表名不能为空".to_string());
    }
    Ok(format!(
        "TRUNCATE TABLE {}",
        clickhouse_table_ref(database, table)
    ))
}

fn nullable_column_type(column_type: &str, nullable: bool) -> String {
    let trimmed = column_type.trim();
    if !nullable {
        return trimmed.to_string();
    }
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.starts_with("Nullable(") || compact.starts_with("LowCardinality(Nullable(") {
        return trimmed.to_string();
    }
    if compact.starts_with("LowCardinality(") && trimmed.ends_with(')') {
        let Some(open) = trimmed.find('(') else {
            return format!("Nullable({})", trimmed);
        };
        let inner = &trimmed[open + 1..trimmed.len() - 1];
        return format!("LowCardinality(Nullable({}))", inner.trim());
    }
    format!("Nullable({})", trimmed)
}

fn build_column_definition(col: &CreateTableColumnDef) -> Result<String, String> {
    validate_column_type(DatabaseType::ClickHouse, &col.column_type)?;
    if !col.extra.trim().is_empty() {
        return Err("ClickHouse 暂不支持列 extra 属性".to_string());
    }

    let mut parts = vec![
        clickhouse_id(&col.name),
        nullable_column_type(&col.column_type, col.nullable),
    ];

    if let Some(default_value) = col.default_value.as_deref() {
        let default_value = default_value.trim();
        if !default_value.is_empty() {
            validate_column_type(DatabaseType::ClickHouse, default_value)
                .map_err(|_| "列默认值包含非法字符".to_string())?;
            parts.push(format!("DEFAULT {}", default_value));
        }
    }

    if !col.comment.trim().is_empty() {
        parts.push(format!("COMMENT {}", clickhouse_str(col.comment.trim())));
    }

    Ok(parts.join(" "))
}

pub fn build_create_table_sql(
    database: &str,
    request: &CreateTableRequest,
) -> Result<String, String> {
    if request.columns.is_empty() {
        return Err("至少需要定义一个列".to_string());
    }

    let engine = if request.engine.trim().is_empty() {
        "MergeTree"
    } else {
        request.engine.trim()
    };
    validate_engine_name(engine)?;

    let column_defs = request
        .columns
        .iter()
        .map(build_column_definition)
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|definition| format!("  {}", definition))
        .collect::<Vec<_>>();

    let order_by = match request.order_by.as_ref() {
        Some(columns) if !columns.is_empty() => {
            let cols = columns
                .iter()
                .map(|column| column.trim())
                .filter(|column| !column.is_empty())
                .map(clickhouse_id)
                .collect::<Vec<_>>();
            if cols.is_empty() {
                "tuple()".to_string()
            } else {
                format!("({})", cols.join(", "))
            }
        }
        _ => "tuple()".to_string(),
    };

    let comment_clause = if request.comment.trim().is_empty() {
        String::new()
    } else {
        format!(" COMMENT {}", clickhouse_str(request.comment.trim()))
    };

    Ok(format!(
        "CREATE TABLE {} (\n{}\n) ENGINE = {} ORDER BY {}{}",
        clickhouse_table_ref(database, &request.table_name),
        column_defs.join(",\n"),
        engine,
        order_by,
        comment_clause
    ))
}

async fn run_sql(client: &Client, sql: String, context: &str) -> Result<(), String> {
    client
        .query_raw(&sql)
        .execute()
        .await
        .map_err(|e| format!("{}: {}", context, e))
}

pub async fn create_database(client: &Client, name: &str) -> Result<(), String> {
    run_sql(client, build_create_database_sql(name)?, "创建数据库失败").await
}

pub async fn drop_database(client: &Client, database: &str) -> Result<(), String> {
    run_sql(client, build_drop_database_sql(database)?, "删除数据库失败").await
}

pub async fn rename_database(client: &Client, old: &str, new: &str) -> Result<(), String> {
    run_sql(
        client,
        build_rename_database_sql(old, new)?,
        "重命名数据库失败，当前 ClickHouse 版本可能不支持 RENAME DATABASE",
    )
    .await
}

pub async fn create_table(
    client: &Client,
    database: &str,
    request: &CreateTableRequest,
) -> Result<(), String> {
    run_sql(
        client,
        build_create_table_sql(database, request)?,
        "新建表失败",
    )
    .await
}

pub async fn drop_table(client: &Client, database: &str, table: &str) -> Result<(), String> {
    run_sql(client, build_drop_table_sql(database, table)?, "删除表失败").await
}

pub async fn truncate_table(client: &Client, database: &str, table: &str) -> Result<(), String> {
    run_sql(
        client,
        build_truncate_table_sql(database, table)?,
        "清空表失败",
    )
    .await
}

pub async fn rename_table(
    client: &Client,
    database: &str,
    old: &str,
    new: &str,
) -> Result<(), String> {
    run_sql(
        client,
        build_rename_table_sql(database, old, new)?,
        "重命名表失败",
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clickhouse_database_and_table_ddl_sql_format() {
        assert_eq!(
            build_create_database_sql("analytics").unwrap(),
            "CREATE DATABASE `analytics`"
        );
        assert_eq!(
            build_drop_database_sql("analytics").unwrap(),
            "DROP DATABASE `analytics`"
        );
        assert!(build_drop_database_sql("system").is_err());
        assert_eq!(
            build_rename_database_sql("old_db", "new_db").unwrap(),
            "RENAME DATABASE `old_db` TO `new_db`"
        );
        assert_eq!(
            build_rename_table_sql("analytics", "old", "new").unwrap(),
            "RENAME TABLE `analytics`.`old` TO `analytics`.`new`"
        );
        assert_eq!(
            build_drop_table_sql("analytics", "events").unwrap(),
            "DROP TABLE `analytics`.`events`"
        );
        assert_eq!(
            build_truncate_table_sql("analytics", "events").unwrap(),
            "TRUNCATE TABLE `analytics`.`events`"
        );
    }

    #[test]
    fn test_clickhouse_create_table_defaults_to_mergetree_tuple_order() {
        let request = CreateTableRequest {
            table_name: "events".to_string(),
            columns: vec![
                CreateTableColumnDef {
                    name: "id".to_string(),
                    column_type: "UInt64".to_string(),
                    nullable: false,
                    default_value: None,
                    extra: "".to_string(),
                    comment: "identifier".to_string(),
                },
                CreateTableColumnDef {
                    name: "payload".to_string(),
                    column_type: "String".to_string(),
                    nullable: true,
                    default_value: None,
                    extra: "".to_string(),
                    comment: "".to_string(),
                },
            ],
            primary_keys: vec!["id".to_string()],
            engine: "MergeTree".to_string(),
            order_by: None,
            comment: "event facts".to_string(),
        };

        let sql = build_create_table_sql("analytics", &request).unwrap();

        assert_eq!(
            sql,
            "CREATE TABLE `analytics`.`events` (\n  `id` UInt64 COMMENT 'identifier',\n  `payload` Nullable(String)\n) ENGINE = MergeTree ORDER BY tuple() COMMENT 'event facts'"
        );
    }

    #[test]
    fn test_clickhouse_create_table_uses_explicit_order_by_columns() {
        let request = CreateTableRequest {
            table_name: "events".to_string(),
            columns: vec![
                CreateTableColumnDef {
                    name: "tenant_id".to_string(),
                    column_type: "String".to_string(),
                    nullable: false,
                    default_value: None,
                    extra: "".to_string(),
                    comment: "".to_string(),
                },
                CreateTableColumnDef {
                    name: "created_at".to_string(),
                    column_type: "DateTime".to_string(),
                    nullable: false,
                    default_value: Some("now()".to_string()),
                    extra: "".to_string(),
                    comment: "".to_string(),
                },
            ],
            primary_keys: vec![],
            engine: "ReplacingMergeTree".to_string(),
            order_by: Some(vec!["tenant_id".to_string(), "created_at".to_string()]),
            comment: "".to_string(),
        };

        let sql = build_create_table_sql("analytics", &request).unwrap();

        assert_eq!(
            sql,
            "CREATE TABLE `analytics`.`events` (\n  `tenant_id` String,\n  `created_at` DateTime DEFAULT now()\n) ENGINE = ReplacingMergeTree ORDER BY (`tenant_id`, `created_at`)"
        );
    }

    #[test]
    fn create_table_accepts_enum_values_and_rejects_escaping_the_column_definition() {
        let mut request = CreateTableRequest {
            table_name: "events".to_string(),
            columns: vec![CreateTableColumnDef {
                name: "status".to_string(),
                column_type: "Enum8('a' = 1, 'b' = 2)".to_string(),
                nullable: true,
                default_value: Some("'a'".to_string()),
                extra: String::new(),
                comment: String::new(),
            }],
            primary_keys: vec![],
            engine: String::new(),
            order_by: None,
            comment: String::new(),
        };
        assert_eq!(
            build_create_table_sql("analytics", &request).unwrap(),
            "CREATE TABLE `analytics`.`events` (\n  `status` Nullable(Enum8('a' = 1, 'b' = 2)) DEFAULT 'a'\n) ENGINE = MergeTree ORDER BY tuple()"
        );
        for default_value in [
            "1; DROP TABLE t",
            "1) ENGINE = Memory AS SELECT (1",
            "1, b Int32",
        ] {
            request.columns[0].default_value = Some(default_value.to_string());
            assert_eq!(
                build_create_table_sql("analytics", &request),
                Err("列默认值包含非法字符".to_string()),
                "{default_value}"
            );
        }
    }
}
