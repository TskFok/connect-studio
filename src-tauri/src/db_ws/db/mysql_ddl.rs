//! MySQL 库/表 DDL：语句构建供预览与执行共用。

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::sql_utils::{esc_id, esc_str, validate_engine_name};
use crate::db_ws::models::types::CreateTableRequest;
use mysql_async::prelude::*;
use mysql_async::Pool;

/// 校验是否允许删除该数据库（禁止系统库）
fn validate_drop_database_name(database: &str) -> Result<(), String> {
    let db = database.trim();
    if db.is_empty() {
        return Err("数据库名称不能为空".to_string());
    }
    let lower = db.to_lowercase();
    if matches!(
        lower.as_str(),
        "mysql" | "information_schema" | "performance_schema" | "sys"
    ) {
        return Err(format!("禁止删除系统库 `{}`", db));
    }
    Ok(())
}

pub fn build_create_database_sql(name: &str, character_set: &str, collation: &str) -> String {
    format!(
        "CREATE DATABASE {} CHARACTER SET = {} COLLATE = {}",
        esc_id(name),
        esc_str(character_set),
        esc_str(collation)
    )
}

pub fn build_alter_database_charset_sql(
    database: &str,
    character_set: &str,
    collation: &str,
) -> String {
    format!(
        "ALTER DATABASE {} CHARACTER SET = {} COLLATE = {}",
        esc_id(database),
        esc_str(character_set),
        esc_str(collation)
    )
}

pub fn build_drop_database_sql(database: &str) -> String {
    format!("DROP DATABASE {}", esc_id(database))
}

fn build_rename_database_tables_sql(
    old_name: &str,
    new_name: &str,
    table_names: &[String],
) -> Option<String> {
    if table_names.is_empty() {
        return None;
    }

    let parts: Vec<String> = table_names
        .iter()
        .map(|table_name| {
            format!(
                "{}.{} TO {}.{}",
                esc_id(old_name),
                esc_id(table_name),
                esc_id(new_name),
                esc_id(table_name)
            )
        })
        .collect();
    Some(format!("RENAME TABLE {}", parts.join(", ")))
}

/// 构建列定义 SQL 片段 (不含列名)
/// 例如: `varchar(255) NOT NULL DEFAULT '0' COMMENT '状态'`
pub fn build_column_definition(
    column_type: &str,
    nullable: bool,
    default_value: &Option<String>,
    extra: &str,
    comment: &str,
) -> String {
    let mut parts = vec![column_type.to_string()];

    if nullable {
        parts.push("NULL".to_string());
    } else {
        parts.push("NOT NULL".to_string());
    }

    if let Some(ref default) = default_value {
        let upper = default.trim().to_uppercase();
        if upper == "CURRENT_TIMESTAMP" || upper == "NULL" || upper.starts_with("CURRENT_TIMESTAMP")
        {
            parts.push(format!("DEFAULT {}", default));
        } else {
            parts.push(format!("DEFAULT {}", esc_str(default)));
        }
    }

    if !extra.is_empty() {
        parts.push(extra.to_string());
    }

    if !comment.is_empty() {
        parts.push(format!("COMMENT {}", esc_str(comment)));
    }

    parts.join(" ")
}

pub fn build_create_table_sql(
    database: &str,
    request: &CreateTableRequest,
) -> Result<String, String> {
    if !request.engine.is_empty() {
        validate_engine_name(&request.engine)?;
    }

    // 构建列定义
    let col_defs: Vec<String> = request
        .columns
        .iter()
        .map(|col| {
            let def = build_column_definition(
                &col.column_type,
                col.nullable,
                &col.default_value,
                &col.extra,
                &col.comment,
            );
            format!("  {} {}", esc_id(&col.name), def)
        })
        .collect();

    let mut parts = col_defs;

    // 添加主键
    if !request.primary_keys.is_empty() {
        let pk_cols: Vec<String> = request.primary_keys.iter().map(|k| esc_id(k)).collect();
        parts.push(format!("  PRIMARY KEY ({})", pk_cols.join(", ")));
    }

    let engine_clause = if request.engine.is_empty() {
        String::new()
    } else {
        format!(" ENGINE={}", request.engine)
    };

    let comment_clause = if request.comment.is_empty() {
        String::new()
    } else {
        format!(" COMMENT={}", esc_str(&request.comment))
    };

    let query = format!(
        "CREATE TABLE {}.{} (\n{}\n){}{}",
        esc_id(database),
        esc_id(&request.table_name),
        parts.join(",\n"),
        engine_clause,
        comment_clause
    );

    Ok(query)
}

pub fn build_drop_table_sql(database: &str, table: &str) -> String {
    format!("DROP TABLE {}.{}", esc_id(database), esc_id(table))
}

pub fn build_truncate_table_sql(database: &str, table: &str) -> String {
    format!("TRUNCATE TABLE {}.{}", esc_id(database), esc_id(table))
}

pub fn build_rename_table_sql(database: &str, old: &str, new: &str) -> String {
    format!(
        "ALTER TABLE {}.{} RENAME TO {}.{}",
        esc_id(database),
        esc_id(old),
        esc_id(database),
        esc_id(new)
    )
}

pub fn build_alter_table_engine_sql(
    database: &str,
    table: &str,
    engine: &str,
) -> Result<String, String> {
    validate_engine_name(engine)?;
    Ok(format!(
        "ALTER TABLE {}.{} ENGINE = {}",
        esc_id(database),
        esc_id(table),
        engine
    ))
}

async fn run_sql(pool: &Pool, sql: String, context: &str) -> Result<(), String> {
    let mut conn = get_conn_with_retry(pool).await?;
    conn.query_drop(&sql)
        .await
        .map_err(|e| format!("{}: {}", context, e))
}

pub async fn create_database(
    pool: &Pool,
    name: &str,
    character_set: &str,
    collation: &str,
) -> Result<(), String> {
    let sql = build_create_database_sql(name, character_set, collation);
    run_sql(pool, sql, "创建数据库失败").await
}

pub async fn alter_database_charset(
    pool: &Pool,
    database: &str,
    character_set: &str,
    collation: &str,
) -> Result<(), String> {
    let sql = build_alter_database_charset_sql(database, character_set, collation);
    run_sql(pool, sql, "修改数据库字符集失败").await
}

pub async fn drop_database(pool: &Pool, database: &str) -> Result<(), String> {
    validate_drop_database_name(database)?;
    run_sql(
        pool,
        build_drop_database_sql(database.trim()),
        "删除数据库失败",
    )
    .await
}

/// 重命名数据库：创建新库 -> 迁移所有表 -> 删除旧库。
///
/// MySQL DDL 不可回滚，后续步骤失败时已提交的步骤仍然生效；每一步提交后都会用受影响的库名调用
/// `on_committed`，由调用方据此清理元数据缓存。
pub async fn rename_database(
    pool: &Pool,
    old_name: &str,
    new_name: &str,
    character_set: &str,
    collation: &str,
    on_committed: &(dyn Fn(&str) + Send + Sync),
) -> Result<(), String> {
    let mut conn = get_conn_with_retry(pool).await?;

    // 1. 创建新数据库 (使用指定的字符集)
    conn.query_drop(build_create_database_sql(
        new_name,
        character_set,
        collation,
    ))
    .await
    .map_err(|e| format!("创建新数据库失败: {}", e))?;
    on_committed(new_name);

    // 2. 获取旧库中所有表名
    let table_names: Vec<String> = conn
        .query(format!(
            "SELECT TABLE_NAME FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA = {}",
            esc_str(old_name)
        ))
        .await
        .map_err(|e| format!("获取表列表失败: {}", e))?;

    // 3. 一次性迁移到新库，避免在循环中执行 SQL
    if let Some(sql) = build_rename_database_tables_sql(old_name, new_name, &table_names) {
        conn.query_drop(&sql).await.map_err(|e| {
            format!(
                "迁移 {} 张表失败: {}。新数据库 '{}' 可能已部分迁移，请手动检查。",
                table_names.len(),
                e,
                new_name
            )
        })?;
        on_committed(old_name);
        on_committed(new_name);
    }

    // 4. 删除旧库
    conn.query_drop(build_drop_database_sql(old_name))
        .await
        .map_err(|e| format!("删除旧数据库失败: {}", e))
}

pub async fn create_table(
    pool: &Pool,
    database: &str,
    request: &CreateTableRequest,
) -> Result<(), String> {
    run_sql(
        pool,
        build_create_table_sql(database, request)?,
        "新建表失败",
    )
    .await
}

pub async fn drop_table(pool: &Pool, database: &str, table: &str) -> Result<(), String> {
    run_sql(pool, build_drop_table_sql(database, table), "删除表失败").await
}

pub async fn truncate_table(pool: &Pool, database: &str, table: &str) -> Result<(), String> {
    run_sql(
        pool,
        build_truncate_table_sql(database, table),
        "清空表失败",
    )
    .await
}

pub async fn rename_table(pool: &Pool, database: &str, old: &str, new: &str) -> Result<(), String> {
    if new.trim().is_empty() {
        return Err("表名不能为空".to_string());
    }
    if old == new {
        return Ok(());
    }
    run_sql(
        pool,
        build_rename_table_sql(database, old, new),
        "重命名表失败",
    )
    .await
}

pub async fn alter_table_engine(
    pool: &Pool,
    database: &str,
    table: &str,
    engine: &str,
) -> Result<(), String> {
    let sql = build_alter_table_engine_sql(database, table, engine)?;
    run_sql(pool, sql, "修改表引擎失败").await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::models::types::CreateTableColumnDef;

    #[test]
    fn database_sqls_escape_names_and_literals() {
        assert_eq!(
            build_create_database_sql("new`db", "utf8mb4", "utf8mb4_unicode_ci"),
            "CREATE DATABASE `new``db` CHARACTER SET = 'utf8mb4' COLLATE = 'utf8mb4_unicode_ci'"
        );
        assert_eq!(
            build_alter_database_charset_sql("myapp", "utf8mb4", "utf8mb4_general_ci"),
            "ALTER DATABASE `myapp` CHARACTER SET = 'utf8mb4' COLLATE = 'utf8mb4_general_ci'"
        );
        assert_eq!(build_drop_database_sql("a`b"), "DROP DATABASE `a``b`");
    }

    #[test]
    fn table_sqls_escape_names_and_validate_engine() {
        assert_eq!(
            build_drop_table_sql("myapp", "old`table"),
            "DROP TABLE `myapp`.`old``table`"
        );
        assert_eq!(
            build_truncate_table_sql("myapp", "logs"),
            "TRUNCATE TABLE `myapp`.`logs`"
        );
        assert_eq!(
            build_rename_table_sql("myapp", "users", "members"),
            "ALTER TABLE `myapp`.`users` RENAME TO `myapp`.`members`"
        );
        assert_eq!(
            build_alter_table_engine_sql("myapp", "users", "InnoDB").unwrap(),
            "ALTER TABLE `myapp`.`users` ENGINE = InnoDB"
        );
        assert!(build_alter_table_engine_sql("myapp", "users", "InnoDB; DROP").is_err());
    }

    #[test]
    fn test_build_rename_database_tables_sql_empty() {
        let tables: Vec<String> = vec![];
        assert_eq!(
            build_rename_database_tables_sql("old_db", "new_db", &tables),
            None
        );
    }

    #[test]
    fn test_build_rename_database_tables_sql_batches_all_tables() {
        let tables = vec!["users".to_string(), "orders".to_string()];
        assert_eq!(
            build_rename_database_tables_sql("old_db", "new_db", &tables),
            Some(
                "RENAME TABLE `old_db`.`users` TO `new_db`.`users`, `old_db`.`orders` TO `new_db`.`orders`"
                    .to_string()
            )
        );
    }

    #[test]
    fn test_build_rename_database_tables_sql_escapes_backticks() {
        let tables = vec!["we`ird".to_string()];
        assert_eq!(
            build_rename_database_tables_sql("old`db", "new`db", &tables),
            Some("RENAME TABLE `old``db`.`we``ird` TO `new``db`.`we``ird`".to_string())
        );
    }

    #[test]
    fn test_validate_drop_database_rejects_system() {
        assert!(validate_drop_database_name("mysql").is_err());
        assert!(validate_drop_database_name("INFORMATION_SCHEMA").is_err());
        assert!(validate_drop_database_name("").is_err());
        assert!(validate_drop_database_name("my_app").is_ok());
    }

    #[test]
    fn test_build_column_definition_basic() {
        let def = build_column_definition("varchar(255)", true, &None, "", "");
        assert_eq!(def, "varchar(255) NULL");
    }

    #[test]
    fn test_build_column_definition_not_null() {
        let def = build_column_definition("int", false, &None, "", "");
        assert_eq!(def, "int NOT NULL");
    }

    #[test]
    fn test_build_column_definition_with_default() {
        let def = build_column_definition("tinyint", false, &Some("1".to_string()), "", "");
        assert_eq!(def, "tinyint NOT NULL DEFAULT '1'");
    }

    #[test]
    fn test_build_column_definition_with_current_timestamp() {
        let def = build_column_definition(
            "datetime",
            false,
            &Some("CURRENT_TIMESTAMP".to_string()),
            "",
            "",
        );
        assert_eq!(def, "datetime NOT NULL DEFAULT CURRENT_TIMESTAMP");
    }

    #[test]
    fn test_build_column_definition_with_null_default() {
        let def = build_column_definition("varchar(100)", true, &Some("NULL".to_string()), "", "");
        assert_eq!(def, "varchar(100) NULL DEFAULT NULL");
    }

    #[test]
    fn test_build_column_definition_with_auto_increment() {
        let def =
            build_column_definition("bigint unsigned", false, &None, "auto_increment", "主键");
        assert_eq!(
            def,
            "bigint unsigned NOT NULL auto_increment COMMENT '主键'"
        );
    }

    #[test]
    fn test_build_column_definition_full() {
        let def = build_column_definition(
            "varchar(255)",
            false,
            &Some("unknown".to_string()),
            "",
            "用户名",
        );
        assert_eq!(
            def,
            "varchar(255) NOT NULL DEFAULT 'unknown' COMMENT '用户名'"
        );
    }

    #[test]
    fn test_build_column_definition_comment_with_quote() {
        let def = build_column_definition("varchar(50)", true, &None, "", "it's a test");
        assert_eq!(def, "varchar(50) NULL COMMENT 'it''s a test'");
    }

    #[test]
    fn test_build_column_definition_preserves_backslash_double_quote() {
        let def = build_column_definition(
            "varchar(50)",
            true,
            &Some("default\\\"value".to_string()),
            "",
            "comment\\\"value",
        );
        assert_eq!(
            def,
            "varchar(50) NULL DEFAULT 'default\\\\\"value' COMMENT 'comment\\\\\"value'"
        );
    }

    #[test]
    fn test_create_table_sql_basic() {
        let request = CreateTableRequest {
            table_name: "users".to_string(),
            columns: vec![
                CreateTableColumnDef {
                    name: "id".to_string(),
                    column_type: "bigint unsigned".to_string(),
                    nullable: false,
                    default_value: None,
                    extra: "auto_increment".to_string(),
                    comment: "主键".to_string(),
                },
                CreateTableColumnDef {
                    name: "name".to_string(),
                    column_type: "varchar(100)".to_string(),
                    nullable: false,
                    default_value: Some("".to_string()),
                    extra: "".to_string(),
                    comment: "用户名".to_string(),
                },
            ],
            primary_keys: vec!["id".to_string()],
            engine: "InnoDB".to_string(),
            order_by: None,
            comment: "用户表".to_string(),
        };

        assert_eq!(
            build_create_table_sql("myapp", &request).unwrap(),
            "CREATE TABLE `myapp`.`users` (\n  `id` bigint unsigned NOT NULL auto_increment COMMENT '主键',\n  `name` varchar(100) NOT NULL DEFAULT '' COMMENT '用户名',\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB COMMENT='用户表'"
        );
    }

    #[test]
    fn test_create_table_sql_no_pk_no_comment() {
        let request = CreateTableRequest {
            table_name: "logs".to_string(),
            columns: vec![CreateTableColumnDef {
                name: "msg".to_string(),
                column_type: "text".to_string(),
                nullable: true,
                default_value: None,
                extra: "".to_string(),
                comment: "".to_string(),
            }],
            primary_keys: vec![],
            engine: "MyISAM".to_string(),
            order_by: None,
            comment: "".to_string(),
        };

        assert_eq!(
            build_create_table_sql("testdb", &request).unwrap(),
            "CREATE TABLE `testdb`.`logs` (\n  `msg` text NULL\n) ENGINE=MyISAM"
        );
    }

    #[test]
    fn test_create_table_sql_multiple_pk() {
        let request = CreateTableRequest {
            table_name: "order_items".to_string(),
            columns: vec![
                CreateTableColumnDef {
                    name: "order_id".to_string(),
                    column_type: "bigint".to_string(),
                    nullable: false,
                    default_value: None,
                    extra: "".to_string(),
                    comment: "".to_string(),
                },
                CreateTableColumnDef {
                    name: "item_id".to_string(),
                    column_type: "bigint".to_string(),
                    nullable: false,
                    default_value: None,
                    extra: "".to_string(),
                    comment: "".to_string(),
                },
            ],
            primary_keys: vec!["order_id".to_string(), "item_id".to_string()],
            engine: "InnoDB".to_string(),
            order_by: None,
            comment: "".to_string(),
        };

        assert_eq!(
            build_create_table_sql("myapp", &request).unwrap(),
            "CREATE TABLE `myapp`.`order_items` (\n  `order_id` bigint NOT NULL,\n  `item_id` bigint NOT NULL,\n  PRIMARY KEY (`order_id`, `item_id`)\n) ENGINE=InnoDB"
        );
    }
}
