//! 触发器的查询、创建与删除。

use crate::db_ws::db::sql_utils::sqlite_id;
use crate::db_ws::models::types::{CreateTriggerRequest, TriggerInfo};
use deadpool_sqlite::Pool;
use rusqlite::OptionalExtension;

use super::*;

pub fn parse_sqlite_trigger_timing_event(sql: &str) -> (String, String) {
    let tokens = sql
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .map(|token| token.trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']'))
        .filter(|token| !token.is_empty())
        .map(str::to_uppercase)
        .collect::<Vec<_>>();
    for pair in tokens.windows(2) {
        let timing = pair[0].as_str();
        let event = pair[1].as_str();
        if (timing == "BEFORE" || timing == "AFTER")
            && (event == "INSERT" || event == "UPDATE" || event == "DELETE")
        {
            return (timing.to_string(), event.to_string());
        }
    }
    (String::new(), String::new())
}

pub async fn list_triggers(
    pool: &Pool,
    database: &str,
    table: Option<&str>,
) -> Result<Vec<TriggerInfo>, String> {
    let database = database.to_string();
    let table = table.map(str::to_string);
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| list_triggers_on_conn(conn, &database, table.as_deref()))
        .await
        .map_err(|e| format!("SQLite 触发器查询任务失败: {}", e))?
}

pub(super) fn list_triggers_on_conn(
    conn: &rusqlite::Connection,
    database: &str,
    table: Option<&str>,
) -> Result<Vec<TriggerInfo>, String> {
    validate_sqlite_object_name("数据库名", database)?;
    let sql = format!(
        "SELECT name, tbl_name, sql
         FROM {}.sqlite_schema
         WHERE type = 'trigger'
         ORDER BY name",
        sqlite_id(database)
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("查询 SQLite 触发器失败: {}", e))?;
    let rows = stmt
        .query_map([], |row| {
            let name: String = row.get("name")?;
            let table_name: String = row.get("tbl_name")?;
            let definition: String = row.get::<_, Option<String>>("sql")?.unwrap_or_default();
            let (timing, event) = parse_sqlite_trigger_timing_event(&definition);
            Ok(TriggerInfo {
                name,
                event,
                timing,
                table_name,
                statement: definition,
                created: None,
                sql_mode: String::new(),
                definer: String::new(),
            })
        })
        .map_err(|e| format!("查询 SQLite 触发器失败: {}", e))?;

    let mut triggers = Vec::new();
    for row in rows {
        let trigger = row.map_err(|e| format!("读取 SQLite 触发器失败: {}", e))?;
        if table.is_none_or(|table| trigger.table_name == table) {
            triggers.push(trigger);
        }
    }
    Ok(triggers)
}

pub async fn get_trigger_definition(
    pool: &Pool,
    database: &str,
    trigger_name: &str,
    table: Option<&str>,
) -> Result<String, String> {
    validate_sqlite_object_name("触发器名称", trigger_name)?;
    let database = database.to_string();
    let trigger_name = trigger_name.to_string();
    let table = table.map(str::to_string);
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 连接失败: {}", e))?;
    conn.interact(move |conn| {
        let sql = format!(
            "SELECT sql
             FROM {}.sqlite_schema
             WHERE type = 'trigger'
               AND name = ?1
               AND (?2 IS NULL OR tbl_name = ?2)",
            sqlite_id(&database)
        );
        conn.query_row(&sql, (&trigger_name, table.as_deref()), |row| {
            row.get::<_, Option<String>>(0)
        })
        .optional()
        .map_err(|e| format!("查询 SQLite 触发器定义失败: {}", e))?
        .flatten()
        .ok_or_else(|| format!("触发器 '{}' 不存在", trigger_name))
    })
    .await
    .map_err(|e| format!("SQLite 触发器定义任务失败: {}", e))?
}

pub(super) fn validate_sqlite_trigger_request(
    request: &CreateTriggerRequest,
) -> Result<(), String> {
    validate_sqlite_object_name("触发器名称", &request.name)?;
    if request.body.trim().is_empty() {
        return Err("触发器语句体不能为空".to_string());
    }
    let timing = request.timing.to_uppercase();
    if timing != "BEFORE" && timing != "AFTER" {
        return Err("触发器时机必须为 BEFORE 或 AFTER".to_string());
    }
    let event = request.event.to_uppercase();
    if event != "INSERT" && event != "UPDATE" && event != "DELETE" {
        return Err("触发器事件必须为 INSERT、UPDATE 或 DELETE".to_string());
    }
    Ok(())
}

pub fn build_sqlite_create_trigger_sql(
    database: &str,
    table: &str,
    request: &CreateTriggerRequest,
) -> Result<String, String> {
    validate_sqlite_object_name("数据库名", database)?;
    validate_sqlite_object_name("表名", table)?;
    validate_sqlite_trigger_request(request)?;
    Ok(format!(
        "CREATE TRIGGER {}\n{} {} ON {}\n{}",
        sqlite_id(&request.name),
        request.timing.to_uppercase(),
        request.event.to_uppercase(),
        sqlite_qualified_id(database, table),
        request.body.trim()
    ))
}

pub async fn create_trigger(
    pool: &Pool,
    database: &str,
    table: &str,
    request: &CreateTriggerRequest,
) -> Result<(), String> {
    let sql = build_sqlite_create_trigger_sql(database, table, request)?;
    execute_table_ddl(pool, "创建触发器", database, table, sql).await
}

pub async fn drop_trigger(pool: &Pool, database: &str, trigger_name: &str) -> Result<(), String> {
    let sql = build_drop_trigger_sql(database, trigger_name)?;
    execute_ddl(pool, "删除触发器", sql).await
}

pub fn build_drop_trigger_sql(database: &str, trigger_name: &str) -> Result<String, String> {
    validate_sqlite_object_name("数据库名", database)?;
    validate_sqlite_object_name("触发器名称", trigger_name)?;
    Ok(format!(
        "DROP TRIGGER {}",
        sqlite_qualified_id(database, trigger_name)
    ))
}
