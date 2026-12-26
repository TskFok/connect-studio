//! MySQL 库/表/列 DDL：语句构建供预览与执行共用。

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::mysql_column_definition::{is_one_token, merge_column_definition};
use crate::db_ws::db::mysql_metadata::{
    fetch_primary_keys, get_table_definition, get_table_structure,
};
use crate::db_ws::db::sql_utils::{esc_id, esc_str, validate_engine_name};
use crate::db_ws::models::types::{
    AddColumnRequest, AlterColumnPlacement, AlterColumnRequest, CreateTableRequest,
};
use mysql_async::prelude::*;
use mysql_async::{Conn, Pool};

const ER_SP_DOES_NOT_EXIST: u16 = 1305;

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

/// 用户填写的默认值对应的子句。`NULL`、BIT 列的位值、函数调用、加括号的表达式和带单引号的字面量
/// 按 SQL 写入，其余视为文本并加上引号。
pub(super) fn build_default_clause(column_type: &str, default: &str) -> String {
    let value = default.trim();
    let is_sql = value.eq_ignore_ascii_case("NULL")
        || (is_column_type(column_type, &["bit"]) && is_bit_value(value))
        || (is_datetime_type(column_type) && starts_with_current_timestamp(value))
        || (value.starts_with(['\'', '(']) && is_one_token(value));
    if is_sql {
        format!("DEFAULT {value}")
    } else if is_function_call(value) {
        // MySQL 8.0 要求表达式带括号，MariaDB 两种写法都接受。
        format!("DEFAULT ({value})")
    } else {
        format!("DEFAULT {}", esc_str(default))
    }
}

/// 列类型的名称（不含长度和修饰符）是否为 `names` 之一。
pub(super) fn is_column_type(column_type: &str, names: &[&str]) -> bool {
    let name = column_type
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or_default();
    names.iter().any(|other| name.eq_ignore_ascii_case(other))
}

/// 这两种类型的当前时间默认值不加括号，MySQL 5.7 才能接受。
pub(super) fn is_datetime_type(column_type: &str) -> bool {
    is_column_type(column_type, &["datetime", "timestamp"])
}

/// 之后可能还有精度或 `ON UPDATE`，时间列上不会是文本。
fn starts_with_current_timestamp(value: &str) -> bool {
    let upper = value.to_ascii_uppercase();
    ["CURRENT_TIMESTAMP", "LOCALTIMESTAMP", "LOCALTIME", "NOW("]
        .iter()
        .any(|name| upper.starts_with(name))
}

/// 函数调用，或不带括号也能调用的当前时间函数。
fn is_function_call(value: &str) -> bool {
    let name_end = value
        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | '`')))
        .unwrap_or(value.len());
    let (name, arguments) = value.split_at(name_end);
    if arguments.is_empty() {
        return [
            "CURRENT_TIMESTAMP",
            "CURRENT_DATE",
            "CURRENT_TIME",
            "LOCALTIMESTAMP",
            "LOCALTIME",
        ]
        .iter()
        .any(|function| name.eq_ignore_ascii_case(function));
    }
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && arguments.starts_with('(')
        && is_one_token(arguments)
}

/// `b'101'` 或十进制整数。加引号后会变成字符串，BIT 列不接受。
pub(super) fn is_bit_value(value: &str) -> bool {
    let upper = value.to_ascii_uppercase();
    match upper
        .strip_prefix("B'")
        .and_then(|bits| bits.strip_suffix('\''))
    {
        Some(bits) => bits.chars().all(|c| matches!(c, '0' | '1')),
        None => !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()),
    }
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

    if let Some(default) = default_value {
        parts.push(build_default_clause(column_type, default));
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

/// 完整的修改列语句：第一条改列定义，主键有变化时再加一条主键语句。预览和执行共用。
///
/// `definition` 是修改后的完整列定义，见 [`merge_column_definition`]。
pub fn build_alter_column_sqls(
    database: &str,
    table: &str,
    request: &AlterColumnRequest,
    definition: &str,
    current_pk_columns: &[String],
) -> Vec<String> {
    let position_sql = match &request.column_placement {
        None => String::new(),
        Some(AlterColumnPlacement::First) => " FIRST".to_string(),
        Some(AlterColumnPlacement::After { column }) => format!(" AFTER {}", esc_id(column)),
    };

    let query = if request.old_name != request.new_name {
        format!(
            "ALTER TABLE {}.{} CHANGE COLUMN {} {} {}{}",
            esc_id(database),
            esc_id(table),
            esc_id(&request.old_name),
            esc_id(&request.new_name),
            definition,
            position_sql
        )
    } else {
        format!(
            "ALTER TABLE {}.{} MODIFY COLUMN {} {}{}",
            esc_id(database),
            esc_id(table),
            esc_id(&request.old_name),
            definition,
            position_sql
        )
    };

    let mut sqls = vec![query];
    if let Some(is_primary) = request.is_primary {
        let mut target_pk_columns: Vec<String> = current_pk_columns
            .iter()
            .map(|c| {
                if c == &request.old_name {
                    request.new_name.clone()
                } else {
                    c.clone()
                }
            })
            .collect();

        if is_primary {
            if !target_pk_columns.iter().any(|c| c == &request.new_name) {
                target_pk_columns.push(request.new_name.clone());
            }
        } else {
            target_pk_columns.retain(|c| c != &request.old_name && c != &request.new_name);
        }

        let pk_changed = if is_primary {
            !current_pk_columns.iter().any(|c| c == &request.old_name)
        } else {
            current_pk_columns.iter().any(|c| c == &request.old_name)
        };

        if pk_changed {
            let pk_query = if target_pk_columns.is_empty() {
                format!(
                    "ALTER TABLE {}.{} DROP PRIMARY KEY",
                    esc_id(database),
                    esc_id(table)
                )
            } else if current_pk_columns.is_empty() {
                format!(
                    "ALTER TABLE {}.{} ADD PRIMARY KEY ({})",
                    esc_id(database),
                    esc_id(table),
                    target_pk_columns
                        .iter()
                        .map(|c| esc_id(c))
                        .collect::<Vec<String>>()
                        .join(", ")
                )
            } else {
                format!(
                    "ALTER TABLE {}.{} DROP PRIMARY KEY, ADD PRIMARY KEY ({})",
                    esc_id(database),
                    esc_id(table),
                    target_pk_columns
                        .iter()
                        .map(|c| esc_id(c))
                        .collect::<Vec<String>>()
                        .join(", ")
                )
            };

            sqls.push(pk_query);
        }
    }

    sqls
}

pub fn build_add_column_sql(database: &str, table: &str, request: &AddColumnRequest) -> String {
    let col_def = build_column_definition(
        &request.column_type,
        request.nullable,
        &request.default_value,
        &request.extra,
        &request.comment,
    );

    let position = match &request.after_column {
        Some(after) => format!(" AFTER {}", esc_id(after)),
        None => String::new(),
    };

    format!(
        "ALTER TABLE {}.{} ADD COLUMN {} {}{}",
        esc_id(database),
        esc_id(table),
        esc_id(&request.name),
        col_def,
        position
    )
}

pub fn build_drop_column_sql(database: &str, table: &str, column: &str) -> String {
    format!(
        "ALTER TABLE {}.{} DROP COLUMN {}",
        esc_id(database),
        esc_id(table),
        esc_id(column)
    )
}

pub(super) async fn run_sql(pool: &Pool, sql: String, context: &str) -> Result<(), String> {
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

/// 列出重命名无法迁移的对象，如 `1 个视图`。`RENAME TABLE` 不能跨库移动视图和带触发器的表，
/// 存储过程、函数和事件则会随旧库一起被删除。
fn describe_unmovable_objects(counts: [(u64, &str); 4]) -> Option<String> {
    let found: Vec<String> = counts
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, kind)| format!("{count} 个{kind}"))
        .collect();
    (!found.is_empty()).then(|| found.join("、"))
}

/// 确认库中只有表。权限不足而看不到的对象同样会被删除，因此无法确认时也返回错误。
async fn ensure_only_tables(conn: &mut Conn, database: &str) -> Result<(), String> {
    let unconfirmed = |kind: &str, e: mysql_async::Error| {
        format!("无法确认数据库 '{database}' 中是否有{kind}，已取消重命名，未做任何修改: {e}")
    };
    let schema = esc_str(database);
    let (views, triggers, routines): (u64, u64, u64) = conn
        .query_first(format!(
            "SELECT \
             (SELECT COUNT(*) FROM INFORMATION_SCHEMA.TABLES \
              WHERE TABLE_SCHEMA = {schema} AND TABLE_TYPE = 'VIEW'), \
             (SELECT COUNT(*) FROM INFORMATION_SCHEMA.TRIGGERS WHERE TRIGGER_SCHEMA = {schema}), \
             (SELECT COUNT(*) FROM INFORMATION_SCHEMA.ROUTINES WHERE ROUTINE_SCHEMA = {schema})"
        ))
        .await
        .map_err(|e| unconfirmed("视图、触发器或例程", e))?
        .unwrap_or_default();
    // 缺少 EVENT 权限时 `SHOW EVENTS` 会报错，而 INFORMATION_SCHEMA 只会返回空结果。
    let events: Vec<mysql_async::Row> = conn
        .query(format!("SHOW EVENTS FROM {}", esc_id(database)))
        .await
        .map_err(|e| unconfirmed("事件", e))?;

    if let Some(objects) = describe_unmovable_objects([
        (views, "视图"),
        (triggers, "触发器"),
        (routines, "存储过程或函数"),
        (events.len() as u64, "事件"),
    ]) {
        return Err(format!(
            "数据库 '{database}' 中有{objects}，重命名只能迁移表，已取消且未做任何修改。\
             请先备份并删除这些对象，重命名后再在新库中重建。"
        ));
    }

    // 没有例程权限时上面的数量也是 0。调用不存在的函数可以区分：有权限报“不存在”，否则报拒绝执行。
    match conn
        .query_drop(format!("SELECT {}.`rename_probe`()", esc_id(database)))
        .await
    {
        Err(mysql_async::Error::Server(e)) if e.code == ER_SP_DOES_NOT_EXIST => Ok(()),
        Err(e) => Err(unconfirmed("存储过程或函数", e)),
        Ok(()) => Err(format!(
            "数据库 '{database}' 中有存储函数，已取消重命名，未做任何修改。"
        )),
    }
}

/// 迁移表失败后删除本次新建的库，返回是否已删除。仅在服务器明确报错且新库中没有表时删除：
/// 连接中断时迁移可能仍在服务器上执行，旧版本回退部分迁移也可能失败。
async fn drop_new_database_if_empty(
    conn: &mut Conn,
    new_name: &str,
    error: &mysql_async::Error,
) -> bool {
    if !matches!(error, mysql_async::Error::Server(_)) {
        return false;
    }
    let tables: Result<Option<u64>, _> = conn
        .query_first(format!(
            "SELECT COUNT(*) FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA = {}",
            esc_str(new_name)
        ))
        .await;
    matches!(tables, Ok(Some(0)))
        && conn
            .query_drop(build_drop_database_sql(new_name))
            .await
            .is_ok()
}

/// 重命名数据库：确认库中只有表 -> 创建新库 -> 迁移所有表 -> 删除旧库。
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
    ensure_only_tables(&mut conn, old_name).await?;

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
        if let Err(e) = conn.query_drop(&sql).await {
            let outcome = if drop_new_database_if_empty(&mut conn, new_name, &e).await {
                on_committed(new_name);
                "原数据库未改变，新建的数据库已删除。".to_string()
            } else {
                format!("新数据库 '{new_name}' 可能已部分迁移，请手动检查。")
            };
            return Err(format!(
                "迁移 {} 张表失败: {e}。{outcome}",
                table_names.len()
            ));
        }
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

pub async fn add_column(
    pool: &Pool,
    database: &str,
    table: &str,
    request: &AddColumnRequest,
) -> Result<(), String> {
    run_sql(
        pool,
        build_add_column_sql(database, table, request),
        "新增列失败",
    )
    .await
}

/// 只读取元数据，不执行 DDL；实际执行复用这份计划。
pub async fn preview_alter_column(
    pool: &Pool,
    database: &str,
    table: &str,
    request: &AlterColumnRequest,
) -> Result<Vec<String>, String> {
    let columns = get_table_structure(pool, database, table).await?;
    let current = columns
        .iter()
        .find(|column| column.name == request.old_name)
        .ok_or_else(|| format!("列 `{}` 不存在", request.old_name))?;
    let create_table = get_table_definition(pool, database, table).await?;
    let definition = merge_column_definition(&create_table, current, request)?;
    let primary_key = fetch_primary_keys(pool, database, table).await?;
    Ok(build_alter_column_sqls(
        database,
        table,
        request,
        &definition,
        &primary_key,
    ))
}

/// 修改列定义，必要时再调整主键。
///
/// MySQL DDL 不可回滚：列定义提交后立即调用 `on_committed`，使主键语句失败时调用方也已清理
/// 过期的元数据缓存。
pub async fn alter_column(
    pool: &Pool,
    database: &str,
    table: &str,
    request: &AlterColumnRequest,
    on_committed: &(dyn Fn() + Send + Sync),
) -> Result<(), String> {
    let sqls = preview_alter_column(pool, database, table, request).await?;
    let mut conn = get_conn_with_retry(pool).await?;
    conn.query_drop(&sqls[0])
        .await
        .map_err(|e| format!("修改列失败: {}", e))?;
    on_committed();

    if let Some(pk_sql) = sqls.get(1) {
        conn.query_drop(pk_sql)
            .await
            .map_err(|e| format!("修改主键失败: {}", e))?;
    }
    Ok(())
}

pub async fn drop_column(
    pool: &Pool,
    database: &str,
    table: &str,
    column: &str,
) -> Result<(), String> {
    run_sql(
        pool,
        build_drop_column_sql(database, table, column),
        "删除列失败",
    )
    .await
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
    fn unmovable_objects_list_only_kinds_that_exist() {
        let counts = |views, triggers, routines, events| {
            describe_unmovable_objects([
                (views, "视图"),
                (triggers, "触发器"),
                (routines, "存储过程或函数"),
                (events, "事件"),
            ])
        };
        assert_eq!(counts(0, 0, 0, 0), None);
        assert_eq!(counts(0, 0, 2, 0).as_deref(), Some("2 个存储过程或函数"));
        assert_eq!(counts(1, 0, 0, 3).as_deref(), Some("1 个视图、3 个事件"));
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
    fn bit_default_is_written_as_bit_value_only_for_bit_columns() {
        for (column_type, default, expected) in [
            ("bit(1)", "b'1'", "DEFAULT b'1'"),
            ("BIT(8)", "5", "DEFAULT 5"),
            ("bit(1)", "b'2'", "DEFAULT 'b''2'''"),
            ("varchar(8)", "b'1'", "DEFAULT 'b''1'''"),
            ("int", "5", "DEFAULT '5'"),
        ] {
            assert_eq!(build_default_clause(column_type, default), expected);
        }
    }

    #[test]
    fn expression_defaults_are_written_as_sql_and_text_stays_quoted() {
        for (column_type, default, expected) in [
            ("varchar(36)", "(uuid())", "DEFAULT (uuid())"),
            ("varchar(36)", "uuid()", "DEFAULT (uuid())"),
            (
                "varchar(9)",
                "concat('a)', '\\'')",
                "DEFAULT (concat('a)', '\\''))",
            ),
            ("json", " json_array() ", "DEFAULT (json_array())"),
            // 时间列上的当前时间不加括号，5.7 才能接受。
            ("datetime", "NOW()", "DEFAULT NOW()"),
            ("DATETIME(3)", "now(3)", "DEFAULT now(3)"),
            ("timestamp", "LOCALTIMESTAMP", "DEFAULT LOCALTIMESTAMP"),
            ("varchar(30)", "NOW()", "DEFAULT (NOW())"),
            ("date", "CURRENT_DATE", "DEFAULT (CURRENT_DATE)"),
            // 带单引号的字面量按 SQL 写入，可用来表示形如函数调用的文本。
            ("varchar(9)", "'uuid()'", "DEFAULT 'uuid()'"),
            ("varchar(9)", "'it''s'", "DEFAULT 'it''s'"),
            ("varchar(9)", "", "DEFAULT ''"),
        ] {
            assert_eq!(build_default_clause(column_type, default), expected);
        }
        for text in [
            "guest",
            "it's",
            "foo (bar)",
            "f(x) y",
            "'x",
            "'a' b",
            "'a\\'",
            "f(",
            "f((a)",
            "(a) or (b)",
            "1(a)",
            "\"a\"",
            "NOW",
            "CURRENT_TIMESTAMP is now",
        ] {
            assert_eq!(
                build_default_clause("varchar(50)", text),
                format!("DEFAULT {}", esc_str(text))
            );
        }
    }

    /// 新增列和建表时填写的默认值在插入行时的实际取值。
    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
    async fn mysql_live_expression_defaults_take_effect() {
        let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
        let pool = Pool::new(mysql_async::Opts::from_url(&url).unwrap());
        let mut conn = pool.get_conn().await.unwrap();
        let version: String = conn.query_first("SELECT VERSION()").await.unwrap().unwrap();
        let database = "ddl_expression_defaults";
        create_database(&pool, database, "utf8mb4", "utf8mb4_unicode_ci")
            .await
            .unwrap();
        let mut columns = vec![
            ("at", "datetime(3)", "NOW(3)", "at > '2020-01-01'"),
            ("txt", "varchar(20)", "guest", "txt = 'guest'"),
            ("quoted", "varchar(20)", "'uuid()'", "quoted = 'uuid()'"),
            ("flag", "bit(4)", "b'101'", "flag = 5"),
        ];
        // MySQL 8.0.13 之前没有表达式默认值。
        if !version.starts_with("5.7") {
            columns.extend([
                ("uid", "varchar(36)", "(uuid())", "length(uid) = 36"),
                ("uid2", "varchar(36)", "uuid()", "length(uid2) = 36"),
                ("made", "varchar(30)", "NOW()", "made LIKE '20%'"),
                ("day", "date", "CURRENT_DATE", "day = CURRENT_DATE"),
                ("low", "varchar(9)", "lower('A)')", "low = 'a)'"),
            ]);
        }
        let id = CreateTableColumnDef {
            name: "id".into(),
            column_type: "int".into(),
            nullable: false,
            default_value: None,
            extra: String::new(),
            comment: String::new(),
        };
        let table = |name: &str, columns| CreateTableRequest {
            table_name: name.into(),
            columns,
            primary_keys: vec!["id".into()],
            engine: String::new(),
            order_by: None,
            comment: String::new(),
        };
        let definitions =
            columns
                .iter()
                .map(|(name, column_type, default, _)| CreateTableColumnDef {
                    name: name.to_string(),
                    column_type: column_type.to_string(),
                    nullable: true,
                    default_value: Some(default.to_string()),
                    ..id.clone()
                });
        let created = table(
            "created",
            [id.clone()].into_iter().chain(definitions).collect(),
        );
        create_table(&pool, database, &created).await.unwrap();
        create_table(&pool, database, &table("added", vec![id]))
            .await
            .unwrap();
        // 开启 binlog 的 MySQL 8.0 建表时接受 uuid()，但拒绝新增这样的列（错误 1674）。
        let addable = |default: &str| {
            version.contains("MariaDB") || !default.contains("uuid()") || default.starts_with('\'')
        };
        for (name, column_type, default, _) in columns.iter().filter(|c| addable(c.2)) {
            let request = AddColumnRequest {
                name: name.to_string(),
                column_type: column_type.to_string(),
                nullable: true,
                default_value: Some(default.to_string()),
                extra: String::new(),
                comment: String::new(),
                after_column: None,
            };
            add_column(&pool, database, "added", &request)
                .await
                .unwrap();
        }
        for name in ["created", "added"] {
            conn.query_drop(format!("INSERT INTO {database}.{name} (id) VALUES (1)"))
                .await
                .unwrap();
            for (column, _, default, check) in &columns {
                if name == "added" && !addable(default) {
                    continue;
                }
                let holds: Option<bool> = conn
                    .query_first(format!("SELECT {check} FROM {database}.{name}"))
                    .await
                    .unwrap();
                assert_eq!(holds, Some(true), "{name}.{column}");
            }
        }
        drop_database(&pool, database).await.unwrap();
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

    fn alter_request(old_name: &str, new_name: &str) -> AlterColumnRequest {
        AlterColumnRequest {
            old_name: old_name.into(),
            new_name: new_name.into(),
            column_type: "varchar(128)".into(),
            nullable: false,
            default_value: None,
            extra: String::new(),
            comment: "用户名".into(),
            is_primary: Some(false),
            column_placement: None,
        }
    }

    fn alter_sqls(
        database: &str,
        table: &str,
        request: &AlterColumnRequest,
        primary_key: &[String],
    ) -> Vec<String> {
        let definition = build_column_definition(
            &request.column_type,
            request.nullable,
            &request.default_value,
            &request.extra,
            &request.comment,
        );
        build_alter_column_sqls(database, table, request, &definition, primary_key)
    }

    #[test]
    fn alter_column_sqls_modify_in_place_with_optional_position() {
        let mut request = alter_request("name", "name");
        let base = "ALTER TABLE `myapp`.`users` MODIFY COLUMN `name` varchar(128) NOT NULL COMMENT '用户名'";
        for (placement, suffix) in [
            (None, ""),
            (Some(AlterColumnPlacement::First), " FIRST"),
            (
                Some(AlterColumnPlacement::After {
                    column: "a`b".into(),
                }),
                " AFTER `a``b`",
            ),
        ] {
            request.column_placement = placement;
            assert_eq!(
                alter_sqls("myapp", "users", &request, &["id".into()]),
                [format!("{base}{suffix}")]
            );
        }
    }

    #[test]
    fn alter_column_sqls_use_change_column_when_renaming() {
        let request = AlterColumnRequest {
            nullable: true,
            default_value: Some("guest".into()),
            comment: String::new(),
            is_primary: None,
            ..alter_request("username", "user_name")
        };
        assert_eq!(
            alter_sqls("myapp", "users", &request, &[]),
            ["ALTER TABLE `myapp`.`users` CHANGE COLUMN `username` `user_name` varchar(128) NULL DEFAULT 'guest'"]
        );
    }

    #[test]
    fn alter_column_sqls_add_extend_or_drop_primary_key() {
        let mut request = alter_request("id", "id");
        for (is_primary, current, expected) in [
            (true, vec![], "ADD PRIMARY KEY (`id`)"),
            (
                true,
                vec!["tenant".to_string()],
                "DROP PRIMARY KEY, ADD PRIMARY KEY (`tenant`, `id`)",
            ),
            (false, vec!["id".to_string()], "DROP PRIMARY KEY"),
        ] {
            request.is_primary = Some(is_primary);
            let sqls = alter_sqls("myapp", "users", &request, &current);
            assert_eq!(sqls.len(), 2);
            assert_eq!(sqls[1], format!("ALTER TABLE `myapp`.`users` {expected}"));
        }
    }

    #[test]
    fn add_column_sql_supports_position_and_default() {
        let mut request = AddColumnRequest {
            name: "email".into(),
            column_type: "varchar(255)".into(),
            nullable: true,
            default_value: None,
            extra: String::new(),
            comment: "邮箱".into(),
            after_column: Some("user`name".into()),
        };
        assert_eq!(
            build_add_column_sql("myapp", "users", &request),
            "ALTER TABLE `myapp`.`users` ADD COLUMN `email` varchar(255) NULL COMMENT '邮箱' AFTER `user``name`"
        );
        request = AddColumnRequest {
            name: "created_at".into(),
            column_type: "datetime".into(),
            nullable: false,
            default_value: Some("CURRENT_TIMESTAMP".into()),
            extra: String::new(),
            comment: "创建时间".into(),
            after_column: None,
        };
        assert_eq!(
            build_add_column_sql("myapp", "users", &request),
            "ALTER TABLE `myapp`.`users` ADD COLUMN `created_at` datetime NOT NULL DEFAULT CURRENT_TIMESTAMP COMMENT '创建时间'"
        );
    }

    #[test]
    fn drop_column_sql_escapes_names() {
        assert_eq!(
            build_drop_column_sql("myapp", "users", "old`field"),
            "ALTER TABLE `myapp`.`users` DROP COLUMN `old``field`"
        );
    }

    #[test]
    fn alter_column_sqls_preserve_rename_default_comment_position_and_primary_key_change() {
        let request = AlterColumnRequest {
            old_name: "id".into(),
            new_name: "user`id".into(),
            column_type: "bigint".into(),
            nullable: false,
            default_value: Some("0".into()),
            extra: String::new(),
            comment: "用户编号".into(),
            is_primary: Some(false),
            column_placement: Some(AlterColumnPlacement::First),
        };
        let sqls = alter_sqls("app", "users", &request, &["tenant".into(), "id".into()]);
        assert_eq!(sqls, vec![
            "ALTER TABLE `app`.`users` CHANGE COLUMN `id` `user``id` bigint NOT NULL DEFAULT '0' COMMENT '用户编号' FIRST",
            "ALTER TABLE `app`.`users` DROP PRIMARY KEY, ADD PRIMARY KEY (`tenant`)",
        ]);
    }

    #[test]
    fn alter_column_sqls_only_rename_an_existing_primary_key_without_rebuilding_it() {
        let request = AlterColumnRequest {
            old_name: "id".into(),
            new_name: "user_id".into(),
            column_type: "bigint".into(),
            nullable: false,
            default_value: None,
            extra: String::new(),
            comment: String::new(),
            is_primary: Some(true),
            column_placement: None,
        };
        assert_eq!(
            alter_sqls("app", "users", &request, &["id".into()]).len(),
            1
        );
    }
}
