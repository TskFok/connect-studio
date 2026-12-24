//! MySQL 触发器：元数据查询和 DDL 构建、执行；语句构建供预览与执行共用。

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::mysql_ddl::run_sql;
use crate::db_ws::db::sql_tokens::{
    sql_tokens, trigger_body, trigger_edit_blocked_reason, SqlTokenKind,
};
use crate::db_ws::db::sql_utils::{esc_id, esc_str};
use crate::db_ws::models::types::{CreateTriggerRequest, TriggerInfo};
use mysql_async::prelude::*;
use mysql_async::Pool;

/// 获取触发器列表 (可按表名筛选)，并标出编辑表单无法表达的定义。
pub async fn list_triggers(
    pool: &Pool,
    database: &str,
    table: Option<&str>,
) -> Result<Vec<TriggerInfo>, String> {
    let mut conn = get_conn_with_retry(pool).await?;
    let sql = format!(
        "SELECT t.TRIGGER_NAME, t.EVENT_MANIPULATION, t.ACTION_TIMING, t.EVENT_OBJECT_TABLE, \
                t.CREATED, t.DEFINER, CURRENT_USER(), \
                t.DATABASE_COLLATION <> s.DEFAULT_COLLATION_NAME \
         FROM information_schema.TRIGGERS t \
         JOIN information_schema.SCHEMATA s ON s.SCHEMA_NAME = t.TRIGGER_SCHEMA \
         WHERE t.TRIGGER_SCHEMA = {} \
         ORDER BY t.EVENT_OBJECT_TABLE, t.EVENT_MANIPULATION, t.ACTION_TIMING, t.ACTION_ORDER",
        esc_str(database)
    );
    let rows = conn
        .query_map(
            sql,
            |(name, event, timing, table_name, created, definer, user, other_collation)| {
                let trigger = TriggerInfo {
                    name,
                    event,
                    timing,
                    table_name,
                    statement: String::new(),
                    created,
                    sql_mode: String::new(),
                    definer,
                    edit_blocked_reason: None,
                };
                let user: String = user;
                let other_collation: bool = other_collation;
                (trigger, user, other_collation)
            },
        )
        .await
        .map_err(|e| format!("查询触发器列表失败: {}", e))?;

    let mut triggers = Vec::new();
    let mut rows = rows.into_iter().peekable();
    while let Some((mut trigger, user, other_collation)) = rows.next() {
        if table.is_some_and(|table| table != trigger.table_name) {
            continue;
        }
        // 重建后的触发器总是排在同一时机和事件的最后。
        let runs_before_others = rows.peek().is_some_and(|(next, ..)| {
            (&next.table_name, &next.event, &next.timing)
                == (&trigger.table_name, &trigger.event, &trigger.timing)
        });
        // `ACTION_STATEMENT` 会丢掉字符串的转义和字符集前缀，语句体须取自原始定义。
        let definition = read_trigger(&mut conn, database, &trigger.name).await?;
        let body = mysql_trigger_body(&definition.sql);
        let unsupported: Vec<_> = [
            (body.is_none(), "无法识别的定义"),
            // 指定他人为定义者需要额外权限；缺少权限时新建和恢复都会失败。
            (trigger.definer != user, "定义者不是当前用户"),
            (runs_before_others, "先于其他触发器执行的顺序"),
            // 决定局部变量的排序规则，只能通过修改数据库来指定。
            (other_collation, "与数据库当前设置不同的默认排序规则"),
        ]
        .into_iter()
        .filter_map(|(present, feature)| present.then_some(feature))
        .collect();
        trigger.edit_blocked_reason = trigger_edit_blocked_reason(&unsupported);
        trigger.statement = body.unwrap_or(definition.sql);
        trigger.sql_mode = definition.sql_mode;
        triggers.push(trigger);
    }
    Ok(triggers)
}

/// 从 `SHOW CREATE TRIGGER` 的原始定义中取出 `FOR EACH ROW` 之后的语句体。
/// 服务器保存定义时已去掉 `FOLLOWS`/`PRECEDES`。
fn mysql_trigger_body(sql: &str) -> Option<String> {
    let mut tokens = sql_tokens(sql, false).filter(|token| token.kind != SqlTokenKind::Comment);
    // `FOR` 是保留字，不会是未加引号的名称。词法扫描不识别 `#` 注释，头部含有时不解析。
    tokens
        .find(|token| token.is("FOR") || token.text.starts_with('#'))
        .filter(|token| token.is("FOR"))?;
    tokens.next().filter(|token| token.is("EACH"))?;
    let row = tokens.next().filter(|token| token.is("ROW"))?;
    Some(trigger_body(sql, row.end, false))
}

/// 校验并构建 CREATE TRIGGER 语句。
pub fn build_create_trigger_sql(
    database: &str,
    table: &str,
    request: &CreateTriggerRequest,
) -> Result<String, String> {
    validate_trigger_params(request)?;
    let timing = request.timing.to_uppercase();
    let event = request.event.to_uppercase();

    Ok(format!(
        "CREATE TRIGGER {}.{} {} {} ON {}.{} FOR EACH ROW\n{}",
        esc_id(database),
        esc_id(&request.name),
        timing,
        event,
        esc_id(database),
        esc_id(table),
        request.body
    ))
}

fn validate_trigger_params(request: &CreateTriggerRequest) -> Result<(), String> {
    if request.name.is_empty() {
        return Err("触发器名称不能为空".to_string());
    }
    if request.body.is_empty() {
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

pub fn build_drop_trigger_sql(database: &str, trigger_name: &str) -> Result<String, String> {
    if trigger_name.is_empty() {
        return Err("触发器名称不能为空".to_string());
    }
    Ok(format!(
        "DROP TRIGGER IF EXISTS {}.{}",
        esc_id(database),
        esc_id(trigger_name)
    ))
}

/// 重建执行的 DROP 与 CREATE；先完成 CREATE 校验。
fn build_rebuild_trigger_sqls(
    database: &str,
    table: &str,
    original_name: &str,
    request: &CreateTriggerRequest,
) -> Result<[String; 2], String> {
    let create_sql = build_create_trigger_sql(database, table, request)?;
    Ok([build_drop_trigger_sql(database, original_name)?, create_sql])
}

/// 重建预览：与 `rebuild_trigger` 执行的语句一致，包含沿用原触发器会话设置的语句。
pub async fn preview_rebuild_trigger(
    pool: &Pool,
    database: &str,
    table: &str,
    original_name: &str,
    request: &CreateTriggerRequest,
) -> Result<Vec<String>, String> {
    let [drop_sql, create_sql] =
        build_rebuild_trigger_sqls(database, table, original_name, request)?;
    let mut conn = get_conn_with_retry(pool).await?;
    let original = read_trigger(&mut conn, database, original_name).await?;
    Ok(vec![original.session_sql(), drop_sql, create_sql])
}

/// 获取触发器的完整 CREATE 语句。
pub async fn get_trigger_definition(
    pool: &Pool,
    database: &str,
    trigger_name: &str,
) -> Result<String, String> {
    let mut conn = get_conn_with_retry(pool).await?;
    Ok(read_trigger(&mut conn, database, trigger_name).await?.sql)
}

/// 创建触发器。
pub async fn create_trigger(
    pool: &Pool,
    database: &str,
    table: &str,
    request: &CreateTriggerRequest,
) -> Result<(), String> {
    let sql = build_create_trigger_sql(database, table, request)?;
    run_sql(pool, sql, "创建触发器失败").await
}

/// 删除触发器。
pub async fn drop_trigger(pool: &Pool, database: &str, trigger_name: &str) -> Result<(), String> {
    let sql = build_drop_trigger_sql(database, trigger_name)?;
    run_sql(pool, sql, "删除触发器失败").await
}

/// `SHOW CREATE TRIGGER` 的结果；重建时须沿用原来的 `sql_mode` 和排序规则。
struct TriggerDefinition {
    sql: String,
    sql_mode: String,
    collation: String,
}

impl TriggerDefinition {
    /// 触发器会记住创建时的这两项会话设置，须在新建前设为原值。
    fn session_sql(&self) -> String {
        format!(
            "SET SESSION collation_connection = {}, sql_mode = {}",
            esc_str(&self.collation),
            esc_str(&self.sql_mode)
        )
    }
}

async fn read_trigger(
    conn: &mut mysql_async::Conn,
    database: &str,
    name: &str,
) -> Result<TriggerDefinition, String> {
    let row: Option<mysql_async::Row> = conn
        .query_first(format!(
            "SHOW CREATE TRIGGER {}.{}",
            esc_id(database),
            esc_id(name)
        ))
        .await
        .map_err(|e| format!("查询触发器定义失败: {}", e))?;
    let field = |column: &str| {
        row.as_ref()
            .and_then(|row| row.get::<Option<String>, _>(column).flatten())
            .ok_or_else(|| format!("无法读取触发器 '{name}' 的定义"))
    };
    Ok(TriggerDefinition {
        sql: field("SQL Original Statement")?,
        sql_mode: field("sql_mode")?,
        collation: field("collation_connection")?,
    })
}

/// MySQL 的 DDL 会隐式提交，也不能原子替换触发器，因此先记下旧定义，新建失败后再恢复。
pub async fn rebuild_trigger(
    pool: &Pool,
    database: &str,
    table: &str,
    original_name: &str,
    request: &CreateTriggerRequest,
) -> Result<(), String> {
    let [drop_sql, create_sql] =
        build_rebuild_trigger_sqls(database, table, original_name, request)?;
    let mut conn = get_conn_with_retry(pool).await?;
    let original = read_trigger(&mut conn, database, original_name).await?;

    let mut dropped = conn.query_drop(original.session_sql()).await;
    if dropped.is_ok() {
        dropped = conn.query_drop(drop_sql).await;
    }
    let created = match &dropped {
        Ok(()) => conn.query_drop(create_sql).await,
        Err(_) => Ok(()),
    };
    // 会话设置已改变，关闭连接而不还回连接池；连接数上限为 1 时恢复操作也才能取得连接。
    let _ = conn.disconnect().await;
    dropped.map_err(|e| format!("修改触发器失败: {e}"))?;
    let Err(error) = created else {
        return Ok(());
    };
    match restore_trigger(pool, database, &original).await {
        Ok(()) => Err(format!("修改触发器失败，已恢复原触发器: {error}")),
        Err(restore_error) => Err(format!(
            "修改触发器失败: {error}\n原触发器已删除且未能恢复（{restore_error}），请手动执行以下定义:\n{}",
            original.sql
        )),
    }
}

async fn restore_trigger(
    pool: &Pool,
    database: &str,
    original: &TriggerDefinition,
) -> Result<(), String> {
    let mut conn = get_conn_with_retry(pool).await?;
    let mut result = Ok(());
    for sql in [
        // 原定义中的表名可能不带库名。
        format!("USE {}", esc_id(database)),
        original.session_sql(),
        original.sql.clone(),
    ] {
        result = conn.query_drop(sql).await.map_err(|e| e.to_string());
        if result.is_err() {
            break;
        }
    }
    // 会话设置已改变，关闭连接而不还回连接池。
    let _ = conn.disconnect().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysql_trigger_body_starts_after_for_each_row() {
        assert_eq!(
            mysql_trigger_body("CREATE DEFINER=`FOR`@`%` trigger `for each row` before insert on `a``b`\nfor  EACH row SET @x = 'it''s \\\\ FOR EACH ROW'"),
            Some("SET @x = 'it''s \\\\ FOR EACH ROW'".to_string())
        );
        assert_eq!(
            mysql_trigger_body("CREATE TRIGGER t /* FOR EACH ROW */ AFTER INSERT ON x -- it's\nFOR EACH ROW BEGIN END"),
            Some("/* FOR EACH ROW */\n-- it's\nBEGIN END".to_string())
        );
        assert_eq!(
            mysql_trigger_body(
                "CREATE TRIGGER t AFTER INSERT ON x # for each row\nFOR EACH ROW BEGIN END"
            ),
            None
        );
    }

    #[test]
    fn test_build_create_trigger_sql_simple() {
        let request = CreateTriggerRequest {
            name: "trg_before_insert".to_string(),
            timing: "BEFORE".to_string(),
            event: "INSERT".to_string(),
            body: "SET NEW.created_at = NOW()".to_string(),
        };

        let sql = build_create_trigger_sql("mydb", "users", &request).unwrap();
        assert!(sql.contains("CREATE TRIGGER `mydb`.`trg_before_insert`"));
        assert!(sql.contains("BEFORE INSERT"));
        assert!(sql.contains("ON `mydb`.`users`"));
        assert!(sql.contains("FOR EACH ROW"));
        assert!(sql.contains("SET NEW.created_at = NOW()"));
    }

    #[test]
    fn test_build_create_trigger_sql_with_begin_end() {
        let request = CreateTriggerRequest {
            name: "trg_after_update".to_string(),
            timing: "AFTER".to_string(),
            event: "UPDATE".to_string(),
            body: "BEGIN\n  INSERT INTO audit_log (table_name, action, record_id, changed_at)\n  VALUES ('users', 'UPDATE', OLD.id, NOW());\nEND".to_string(),
        };

        let sql = build_create_trigger_sql("testdb", "users", &request).unwrap();
        assert!(sql.contains("AFTER UPDATE"));
        assert!(sql.contains("ON `testdb`.`users`"));
        assert!(sql.contains("BEGIN"));
        assert!(sql.contains("INSERT INTO audit_log"));
        assert!(sql.contains("END"));
    }

    #[test]
    fn test_build_create_trigger_sql_case_insensitive() {
        let request = CreateTriggerRequest {
            name: "trg_test".to_string(),
            timing: "before".to_string(),
            event: "delete".to_string(),
            body: "SET @old_id = OLD.id".to_string(),
        };

        let sql = build_create_trigger_sql("db", "tbl", &request).unwrap();
        assert!(sql.contains("BEFORE DELETE"));
    }

    #[test]
    fn test_validate_trigger_params_valid() {
        let request = CreateTriggerRequest {
            name: "trg_test".to_string(),
            timing: "BEFORE".to_string(),
            event: "INSERT".to_string(),
            body: "SET NEW.updated_at = NOW()".to_string(),
        };

        assert!(validate_trigger_params(&request).is_ok());
    }

    #[test]
    fn test_validate_trigger_params_empty_name() {
        let request = CreateTriggerRequest {
            name: "".to_string(),
            timing: "BEFORE".to_string(),
            event: "INSERT".to_string(),
            body: "SET NEW.updated_at = NOW()".to_string(),
        };

        let result = validate_trigger_params(&request);
        assert!(result.is_err());
        assert_eq!(result.unwrap_err(), "触发器名称不能为空");
    }

    #[test]
    fn test_validate_trigger_params_empty_body() {
        let request = CreateTriggerRequest {
            name: "trg_test".to_string(),
            timing: "BEFORE".to_string(),
            event: "INSERT".to_string(),
            body: "".to_string(),
        };

        let result = validate_trigger_params(&request);
        assert!(result.is_err());
        assert_eq!(result.unwrap_err(), "触发器语句体不能为空");
    }

    #[test]
    fn test_validate_trigger_params_invalid_timing() {
        let request = CreateTriggerRequest {
            name: "trg_test".to_string(),
            timing: "DURING".to_string(),
            event: "INSERT".to_string(),
            body: "SET NEW.id = 1".to_string(),
        };

        let result = validate_trigger_params(&request);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("BEFORE 或 AFTER"));
    }

    #[test]
    fn test_validate_trigger_params_invalid_event() {
        let request = CreateTriggerRequest {
            name: "trg_test".to_string(),
            timing: "BEFORE".to_string(),
            event: "SELECT".to_string(),
            body: "SET NEW.id = 1".to_string(),
        };

        let result = validate_trigger_params(&request);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("INSERT、UPDATE 或 DELETE"));
    }

    #[test]
    fn test_validate_trigger_params_case_insensitive() {
        // 小写也应有效
        let request = CreateTriggerRequest {
            name: "trg_test".to_string(),
            timing: "after".to_string(),
            event: "update".to_string(),
            body: "SET NEW.updated_at = NOW()".to_string(),
        };

        assert!(validate_trigger_params(&request).is_ok());
    }

    #[test]
    fn rebuild_drops_the_original_name_and_validates_first() {
        let mut request = CreateTriggerRequest {
            name: "new_trigger".into(),
            timing: "AFTER".into(),
            event: "INSERT".into(),
            body: "SET @x = 1".into(),
        };
        assert_eq!(
            build_rebuild_trigger_sqls("app", "users", "old`trigger", &request).unwrap(),
            [
                "DROP TRIGGER IF EXISTS `app`.`old``trigger`",
                "CREATE TRIGGER `app`.`new_trigger` AFTER INSERT ON `app`.`users` FOR EACH ROW\nSET @x = 1",
            ]
        );
        assert_eq!(
            build_rebuild_trigger_sqls("app", "users", "", &request),
            Err("触发器名称不能为空".to_string())
        );
        request.body.clear();
        assert_eq!(
            build_rebuild_trigger_sqls("app", "users", "", &request),
            Err("触发器语句体不能为空".to_string())
        );
    }
}
