//! MySQL 存储过程、函数与定时事件的查询和管理。

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::mysql_ddl::run_sql;
use crate::db_ws::db::sql_utils::esc_id;
use crate::db_ws::models::types::{EventInfo, RoutineInfo};
use mysql_async::prelude::*;
use mysql_async::{Conn, Pool};

/// 列出指定库中的存储过程与/或函数。
pub async fn list_routines(
    pool: &Pool,
    database: &str,
    routine_type: Option<&str>,
) -> Result<Vec<RoutineInfo>, String> {
    let mut conn = get_conn_with_retry(pool).await?;

    // 带参数的查询走二进制协议，时间列不转成文本就无法按字符串读取。
    let rows: Vec<mysql_async::Row> = match routine_type.map(|s| s.trim().to_uppercase()) {
        Some(ref t) if t == "PROCEDURE" || t == "FUNCTION" => conn
            .exec(
                r#"
SELECT ROUTINE_NAME, ROUTINE_TYPE, DATA_TYPE, SECURITY_TYPE, DEFINER, ROUTINE_COMMENT,
       CAST(CREATED AS CHAR) AS CREATED, CAST(LAST_ALTERED AS CHAR) AS LAST_ALTERED
FROM information_schema.ROUTINES
WHERE ROUTINE_SCHEMA = ? AND ROUTINE_TYPE = ?
ORDER BY ROUTINE_TYPE, ROUTINE_NAME
"#,
                (database, t.clone()),
            )
            .await
            .map_err(|e| format!("查询例程列表失败: {}", e))?,
        None => conn
            .exec(
                r#"
SELECT ROUTINE_NAME, ROUTINE_TYPE, DATA_TYPE, SECURITY_TYPE, DEFINER, ROUTINE_COMMENT,
       CAST(CREATED AS CHAR) AS CREATED, CAST(LAST_ALTERED AS CHAR) AS LAST_ALTERED
FROM information_schema.ROUTINES
WHERE ROUTINE_SCHEMA = ?
ORDER BY ROUTINE_TYPE, ROUTINE_NAME
"#,
                (database,),
            )
            .await
            .map_err(|e| format!("查询例程列表失败: {}", e))?,
        Some(t) => {
            return Err(format!(
                "routine_type 仅支持 PROCEDURE、FUNCTION 或留空，收到: {}",
                t
            ));
        }
    };

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(RoutineInfo {
            name: row
                .get::<Option<String>, _>("ROUTINE_NAME")
                .flatten()
                .unwrap_or_default(),
            routine_type: row
                .get::<Option<String>, _>("ROUTINE_TYPE")
                .flatten()
                .unwrap_or_default(),
            data_type: row.get::<Option<String>, _>("DATA_TYPE").flatten(),
            definer: row
                .get::<Option<String>, _>("DEFINER")
                .flatten()
                .unwrap_or_default(),
            security_type: row
                .get::<Option<String>, _>("SECURITY_TYPE")
                .flatten()
                .unwrap_or_default(),
            routine_comment: row
                .get::<Option<String>, _>("ROUTINE_COMMENT")
                .flatten()
                .unwrap_or_default(),
            created: row.get::<Option<String>, _>("CREATED").flatten(),
            last_altered: row.get::<Option<String>, _>("LAST_ALTERED").flatten(),
            identity_arguments: None,
        });
    }

    Ok(out)
}

fn routine_kind_upper(s: &str) -> Result<String, String> {
    let u = s.to_uppercase();
    if u == "PROCEDURE" || u == "FUNCTION" {
        Ok(u)
    } else {
        Err("例程类型必须为 PROCEDURE 或 FUNCTION".to_string())
    }
}

/// SHOW CREATE PROCEDURE / FUNCTION 的 DDL。
pub async fn get_routine_definition(
    pool: &Pool,
    database: &str,
    routine_name: &str,
    routine_type: &str,
) -> Result<String, String> {
    let kind = routine_kind_upper(routine_type)?;
    let mut conn = get_conn_with_retry(pool).await?;
    let program = show_create_program(&mut conn, database, &kind, routine_name.trim()).await?;
    Ok(program.ddl)
}

/// `SHOW CREATE` 给出的例程、触发器或事件。`ddl` 须在 `sql_mode` 下解析，行为才与原来一致。
/// 只有事件带 `time_zone`：`ddl` 中的时间按它显示，新建时则按会话时区解析并记录。
pub(super) struct MysqlStoredProgram {
    pub ddl: String,
    pub sql_mode: String,
    pub time_zone: Option<String>,
}

/// `kind` 为 `PROCEDURE`、`FUNCTION`、`TRIGGER` 或 `EVENT`。
pub(super) async fn show_create_program(
    conn: &mut Conn,
    database: &str,
    kind: &str,
    name: &str,
) -> Result<MysqlStoredProgram, String> {
    let (label, column) = match kind {
        "PROCEDURE" => ("例程", "Create Procedure"),
        "FUNCTION" => ("例程", "Create Function"),
        "TRIGGER" => ("触发器", "SQL Original Statement"),
        "EVENT" => ("事件", "Create Event"),
        _ => return Err(format!("不支持的对象类型: {kind}")),
    };
    let q = format!("SHOW CREATE {kind} {}.{}", esc_id(database), esc_id(name));
    let row: Option<mysql_async::Row> = conn
        .query_first(q)
        .await
        .map_err(|e| format!("获取{label} `{name}` 的定义失败: {e}"))?;
    let row = row.ok_or_else(|| format!("{label} '{name}' 不存在"))?;
    let field = |column: &str| row.get::<Option<String>, _>(column).flatten();

    // 能看到例程但无权查看其内容时，定义列为 NULL。
    let ddl = field(column).filter(|s| !s.is_empty()).ok_or_else(|| {
        format!("当前账号无权查看{label} `{name}` 的定义，请改用其创建者或有权查看的账号")
    })?;
    let sql_mode =
        field("sql_mode").ok_or_else(|| format!("无法读取{label} `{name}` 的 sql_mode"))?;
    let time_zone = field("time_zone");
    if kind == "EVENT" && time_zone.is_none() {
        return Err(format!("无法读取事件 `{name}` 的时区"));
    }
    Ok(MysqlStoredProgram {
        ddl,
        sql_mode,
        time_zone,
    })
}

/// 删除存储过程或函数。
pub async fn drop_routine(
    pool: &Pool,
    database: &str,
    routine_name: &str,
    routine_type: &str,
) -> Result<(), String> {
    let kind = routine_kind_upper(routine_type)?;
    let sql = if kind == "PROCEDURE" {
        format!(
            "DROP PROCEDURE IF EXISTS {}.{}",
            esc_id(database),
            esc_id(routine_name.trim())
        )
    } else {
        format!(
            "DROP FUNCTION IF EXISTS {}.{}",
            esc_id(database),
            esc_id(routine_name.trim())
        )
    };
    run_sql(pool, sql, "删除例程失败").await
}

fn event_string(row: &mysql_async::Row, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(v) = row.get::<Option<String>, _>(*k).flatten() {
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

/// 列出事件（SHOW EVENTS）。
pub async fn list_events(pool: &Pool, database: &str) -> Result<Vec<EventInfo>, String> {
    let mut conn = get_conn_with_retry(pool).await?;

    let q = format!("SHOW EVENTS FROM {}", esc_id(database));
    let rows: Vec<mysql_async::Row> = conn
        .query(&q)
        .await
        .map_err(|e| format!("列出事件失败: {}", e))?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let originator = event_string(&row, &["Originator"]).or_else(|| {
            row.get::<Option<i64>, _>("Originator")
                .flatten()
                .map(|i| i.to_string())
        });

        out.push(EventInfo {
            name: event_string(&row, &["Name"]).unwrap_or_default(),
            definer: event_string(&row, &["Definer"]).unwrap_or_default(),
            time_zone: event_string(&row, &["Time zone", "timezone"]).unwrap_or_default(),
            event_type: event_string(&row, &["Type"]).unwrap_or_default(),
            execute_at: event_string(&row, &["Execute at"]),
            interval_value: event_string(&row, &["Interval value"]),
            interval_field: event_string(&row, &["Interval field"]),
            starts: event_string(&row, &["Starts"]),
            ends: event_string(&row, &["Ends"]),
            status: event_string(&row, &["Status"]).unwrap_or_default(),
            originator,
            character_set_client: event_string(&row, &["character_set_client"]).unwrap_or_default(),
            collation_connection: event_string(&row, &["collation_connection"]).unwrap_or_default(),
            database_collation: event_string(&row, &["Database Collation", "database_collation"])
                .unwrap_or_default(),
        });
    }

    Ok(out)
}

/// SHOW CREATE EVENT 的 DDL。
pub async fn get_event_definition(
    pool: &Pool,
    database: &str,
    event_name: &str,
) -> Result<String, String> {
    let mut conn = get_conn_with_retry(pool).await?;

    let q = format!(
        "SHOW CREATE EVENT {}.{}",
        esc_id(database),
        esc_id(event_name.trim())
    );
    let rows: Vec<mysql_async::Row> = conn
        .query(&q)
        .await
        .map_err(|e| format!("获取事件定义失败: {}", e))?;

    let row = rows
        .first()
        .ok_or_else(|| format!("事件 '{}' 不存在", event_name.trim()))?;

    row.get::<Option<String>, _>("Create Event")
        .flatten()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "服务端未返回 DDL".to_string())
}

/// 删除事件。
pub async fn drop_event(pool: &Pool, database: &str, event_name: &str) -> Result<(), String> {
    let sql = format!(
        "DROP EVENT IF EXISTS {}.{}",
        esc_id(database),
        esc_id(event_name.trim())
    );
    run_sql(pool, sql, "删除事件失败").await
}

/// 启用或禁用事件。
pub async fn set_event_enabled(
    pool: &Pool,
    database: &str,
    event_name: &str,
    enabled: bool,
) -> Result<(), String> {
    let action = if enabled { "ENABLE" } else { "DISABLE" };
    let sql = format!(
        "ALTER EVENT {}.{} {}",
        esc_id(database),
        esc_id(event_name.trim()),
        action
    );
    run_sql(pool, sql, "修改事件状态失败").await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_routine_kind_upper() {
        assert_eq!(routine_kind_upper("procedure").unwrap(), "PROCEDURE");
        assert_eq!(routine_kind_upper("FUNCTION").unwrap(), "FUNCTION");
        assert!(routine_kind_upper("VIEW").is_err());
    }
}
