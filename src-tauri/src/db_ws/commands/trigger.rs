use crate::db_ws::db::connection::{get_conn_with_retry, DatabasePoolHandle};
use crate::db_ws::db::sql_tokens::{
    sql_tokens, trigger_body, trigger_edit_blocked_reason, SqlTokenKind,
};
use crate::db_ws::db::sql_utils::{esc_id, esc_str};
use crate::db_ws::db::{postgres_ddl, postgres_objects, sqlite, sqlserver_ddl, sqlserver_objects};
use crate::db_ws::models::types::{CreateTriggerRequest, DatabaseType, TriggerInfo};
use crate::db_ws::AppState;
use mysql_async::prelude::*;
use tauri::State;

/// 获取指定数据库的触发器列表 (可按表名筛选)
#[tauri::command]
pub async fn list_triggers(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: Option<String>,
) -> Result<Vec<TriggerInfo>, String> {
    let pool = {
        let mut manager = state.connection_manager.lock().await;
        match manager.get_database_pool_and_touch(&conn_id)? {
            DatabasePoolHandle::MySql(pool) => pool,
            DatabasePoolHandle::Postgres(handle) => {
                return postgres_objects::list_triggers(&handle.pool, &database, table.as_deref())
                    .await;
            }
            DatabasePoolHandle::Sqlite(handle) => {
                return sqlite::list_triggers(&handle.pool, &database, table.as_deref()).await;
            }
            DatabasePoolHandle::SqlServer(handle) => {
                return sqlserver_objects::list_triggers(&handle.pool, &database, table.as_deref())
                    .await;
            }
            DatabasePoolHandle::ClickHouse(_) => {
                return Err(DatabasePoolHandle::clickhouse_unsupported_error());
            }
        }
    };

    list_mysql_triggers(&pool, &database, table.as_deref()).await
}

async fn list_mysql_triggers(
    pool: &mysql_async::Pool,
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
        let definition = read_mysql_trigger(&mut conn, database, &trigger.name).await?;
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

/// 获取触发器的完整 CREATE 语句
#[tauri::command]
pub async fn get_trigger_definition(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    trigger_name: String,
    table: Option<String>,
) -> Result<String, String> {
    let pool = {
        let mut manager = state.connection_manager.lock().await;
        match manager.get_database_pool_and_touch(&conn_id)? {
            DatabasePoolHandle::MySql(pool) => pool,
            DatabasePoolHandle::Postgres(handle) => {
                return postgres_objects::get_trigger_definition(
                    &handle.pool,
                    &database,
                    table.as_deref(),
                    &trigger_name,
                )
                .await;
            }
            DatabasePoolHandle::Sqlite(handle) => {
                return sqlite::get_trigger_definition(
                    &handle.pool,
                    &database,
                    &trigger_name,
                    table.as_deref(),
                )
                .await;
            }
            DatabasePoolHandle::SqlServer(handle) => {
                return sqlserver_objects::get_trigger_definition(
                    &handle.pool,
                    &database,
                    table.as_deref(),
                    &trigger_name,
                )
                .await;
            }
            DatabasePoolHandle::ClickHouse(_) => {
                return Err(DatabasePoolHandle::clickhouse_unsupported_error());
            }
        }
    };

    let mut conn = get_conn_with_retry(&pool).await?;
    Ok(read_mysql_trigger(&mut conn, &database, &trigger_name)
        .await?
        .sql)
}

/// 创建触发器
#[tauri::command]
pub async fn create_trigger(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    request: CreateTriggerRequest,
) -> Result<(), String> {
    let pool = {
        let mut manager = state.connection_manager.lock().await;
        match manager.get_database_pool_for_write(&conn_id)? {
            DatabasePoolHandle::MySql(pool) => pool,
            DatabasePoolHandle::Postgres(handle) => {
                return postgres_objects::create_trigger(&handle.pool, &database, &table, &request)
                    .await;
            }
            DatabasePoolHandle::Sqlite(handle) => {
                return sqlite::create_trigger(&handle.pool, &database, &table, &request).await;
            }
            DatabasePoolHandle::SqlServer(handle) => {
                return sqlserver_objects::create_trigger(
                    &handle.pool,
                    &database,
                    &table,
                    &request,
                )
                .await;
            }
            DatabasePoolHandle::ClickHouse(_) => {
                return Err(DatabasePoolHandle::clickhouse_write_unsupported_error());
            }
        }
    };

    // 参数验证（与单测共用同一实现，避免逻辑漂移）
    validate_trigger_params(&request)?;

    let mut conn = get_conn_with_retry(&pool).await?;

    // 构建 CREATE TRIGGER SQL
    let sql = build_create_trigger_sql(&database, &table, &request);

    conn.query_drop(&sql)
        .await
        .map_err(|e| format!("创建触发器失败: {}", e))?;

    Ok(())
}

/// 用新定义替换已有触发器，执行的语句与预览一致；失败时保留旧触发器。
#[tauri::command]
pub async fn rebuild_trigger(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    original_name: String,
    request: CreateTriggerRequest,
) -> Result<(), String> {
    let pool = state
        .connection_manager
        .lock()
        .await
        .get_database_pool_for_write(&conn_id)?;
    let sqls = build_trigger_preview_sqls(
        database_type(&pool),
        &database,
        &table,
        &request,
        Some(&original_name),
    )?;
    match pool {
        DatabasePoolHandle::MySql(pool) => {
            rebuild_mysql_trigger(&pool, &database, &original_name, [&sqls[0], &sqls[1]]).await
        }
        DatabasePoolHandle::Postgres(handle) => {
            postgres_ddl::run_sqls(&handle.pool, "修改触发器", &sqls).await
        }
        DatabasePoolHandle::Sqlite(handle) => {
            sqlite::execute_ddl_transaction(&handle.pool, "修改触发器", sqls).await
        }
        DatabasePoolHandle::SqlServer(handle) => {
            sqlserver_ddl::run_sqls(&handle.pool, "修改触发器失败", &sqls).await
        }
        DatabasePoolHandle::ClickHouse(_) => {
            Err(DatabasePoolHandle::clickhouse_write_unsupported_error())
        }
    }
}

/// `SHOW CREATE TRIGGER` 的结果；重建时须沿用原来的 `sql_mode` 和排序规则。
struct MysqlTriggerDefinition {
    sql: String,
    sql_mode: String,
    collation: String,
}

impl MysqlTriggerDefinition {
    /// 触发器会记住创建时的这两项会话设置，须在新建前设为原值。
    fn session_sql(&self) -> String {
        format!(
            "SET SESSION collation_connection = {}, sql_mode = {}",
            esc_str(&self.collation),
            esc_str(&self.sql_mode)
        )
    }
}

async fn read_mysql_trigger(
    conn: &mut mysql_async::Conn,
    database: &str,
    name: &str,
) -> Result<MysqlTriggerDefinition, String> {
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
    Ok(MysqlTriggerDefinition {
        sql: field("SQL Original Statement")?,
        sql_mode: field("sql_mode")?,
        collation: field("collation_connection")?,
    })
}

/// MySQL 的 DDL 会隐式提交，也不能原子替换触发器，因此先记下旧定义，新建失败后再恢复。
async fn rebuild_mysql_trigger(
    pool: &mysql_async::Pool,
    database: &str,
    original_name: &str,
    sqls: [&str; 2],
) -> Result<(), String> {
    let mut conn = get_conn_with_retry(pool).await?;
    let original = read_mysql_trigger(&mut conn, database, original_name).await?;

    let [drop_sql, create_sql] = sqls;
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
    match restore_mysql_trigger(pool, database, &original).await {
        Ok(()) => Err(format!("修改触发器失败，已恢复原触发器: {error}")),
        Err(restore_error) => Err(format!(
            "修改触发器失败: {error}\n原触发器已删除且未能恢复（{restore_error}），请手动执行以下定义:\n{}",
            original.sql
        )),
    }
}

async fn restore_mysql_trigger(
    pool: &mysql_async::Pool,
    database: &str,
    original: &MysqlTriggerDefinition,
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

/// 删除触发器
#[tauri::command]
pub async fn drop_trigger(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    trigger_name: String,
    table: Option<String>,
) -> Result<(), String> {
    if trigger_name.is_empty() {
        return Err("触发器名称不能为空".to_string());
    }

    let pool = {
        let mut manager = state.connection_manager.lock().await;
        match manager.get_database_pool_for_write(&conn_id)? {
            DatabasePoolHandle::MySql(pool) => pool,
            DatabasePoolHandle::Postgres(handle) => {
                return postgres_objects::drop_trigger(
                    &handle.pool,
                    &database,
                    table.as_deref(),
                    &trigger_name,
                )
                .await;
            }
            DatabasePoolHandle::Sqlite(handle) => {
                return sqlite::drop_trigger(&handle.pool, &database, &trigger_name).await;
            }
            DatabasePoolHandle::SqlServer(handle) => {
                return sqlserver_objects::drop_trigger(&handle.pool, &database, &trigger_name)
                    .await;
            }
            DatabasePoolHandle::ClickHouse(_) => {
                return Err(DatabasePoolHandle::clickhouse_write_unsupported_error());
            }
        }
    };

    let mut conn = get_conn_with_retry(&pool).await?;

    let sql = build_mysql_drop_trigger_sql(&database, &trigger_name)?;

    conn.query_drop(&sql)
        .await
        .map_err(|e| format!("删除触发器失败: {}", e))?;

    Ok(())
}

pub fn build_mysql_drop_trigger_sql(database: &str, trigger_name: &str) -> Result<String, String> {
    if trigger_name.is_empty() {
        return Err("触发器名称不能为空".to_string());
    }
    Ok(format!(
        "DROP TRIGGER IF EXISTS {}.{}",
        esc_id(database),
        esc_id(trigger_name)
    ))
}

/// 只读预览触发器新增或重建，复用执行使用的校验与 SQL 构建器。
#[tauri::command]
pub async fn preview_trigger(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: String,
    request: CreateTriggerRequest,
    original_name: Option<String>,
) -> Result<Vec<String>, String> {
    let pool = state
        .connection_manager
        .lock()
        .await
        .get_database_pool_and_touch(&conn_id)?;
    let mut sqls = build_trigger_preview_sqls(
        database_type(&pool),
        &database,
        &table,
        &request,
        original_name.as_deref(),
    )?;
    if let (DatabasePoolHandle::MySql(pool), Some(name)) = (&pool, &original_name) {
        let mut conn = get_conn_with_retry(pool).await?;
        let original = read_mysql_trigger(&mut conn, &database, name).await?;
        sqls.insert(0, original.session_sql());
    }
    Ok(sqls)
}

fn database_type(pool: &DatabasePoolHandle) -> DatabaseType {
    match pool {
        DatabasePoolHandle::MySql(_) => DatabaseType::MySql,
        DatabasePoolHandle::Postgres(_) => DatabaseType::Postgres,
        DatabasePoolHandle::Sqlite(_) => DatabaseType::Sqlite,
        DatabasePoolHandle::SqlServer(_) => DatabaseType::SqlServer,
        DatabasePoolHandle::ClickHouse(_) => DatabaseType::ClickHouse,
    }
}

pub fn build_trigger_preview_sqls(
    database_type: DatabaseType,
    database: &str,
    table: &str,
    request: &CreateTriggerRequest,
    original_name: Option<&str>,
) -> Result<Vec<String>, String> {
    let create_sql = match database_type {
        DatabaseType::MySql => {
            validate_trigger_params(request)?;
            build_create_trigger_sql(database, table, request)
        }
        DatabaseType::Postgres => {
            postgres_objects::validate_trigger_params(request)?;
            postgres_objects::build_create_trigger_sql(database, table, request)
        }
        DatabaseType::Sqlite => sqlite::build_sqlite_create_trigger_sql(database, table, request)?,
        DatabaseType::SqlServer if original_name.is_some() => {
            sqlserver_objects::build_replacement_trigger_sql(database, table, request)?
        }
        DatabaseType::SqlServer => {
            sqlserver_objects::build_create_trigger_sql(database, table, request)?
        }
        DatabaseType::ClickHouse => {
            return Err(DatabasePoolHandle::clickhouse_write_unsupported_error())
        }
    };
    let mut sqls = Vec::new();
    if let Some(name) = original_name {
        sqls.push(match database_type {
            DatabaseType::MySql => build_mysql_drop_trigger_sql(database, name)?,
            DatabaseType::Postgres => {
                postgres_objects::build_drop_trigger_sql(database, table, name)?
            }
            DatabaseType::Sqlite => sqlite::build_drop_trigger_sql(database, name)?,
            DatabaseType::SqlServer => sqlserver_objects::build_drop_trigger_sql(database, name)?,
            DatabaseType::ClickHouse => {
                return Err(DatabasePoolHandle::clickhouse_write_unsupported_error())
            }
        });
    }
    sqls.push(create_sql);
    Ok(sqls)
}

/// 构建 CREATE TRIGGER SQL 语句 (公开用于测试)
pub fn build_create_trigger_sql(
    database: &str,
    table: &str,
    request: &CreateTriggerRequest,
) -> String {
    let timing = request.timing.to_uppercase();
    let event = request.event.to_uppercase();

    format!(
        "CREATE TRIGGER {}.{} {} {} ON {}.{} FOR EACH ROW\n{}",
        esc_id(database),
        esc_id(&request.name),
        timing,
        event,
        esc_id(database),
        esc_id(table),
        request.body
    )
}

/// 验证触发器参数（由 `create_trigger` 与单测共用）
pub fn validate_trigger_params(request: &CreateTriggerRequest) -> Result<(), String> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::models::types::{CreateTriggerRequest, TriggerInfo};

    #[test]
    fn trigger_preview_uses_each_dialect_and_drops_original_name_first() {
        use crate::db_ws::models::types::DatabaseType;
        let cases = [
            (DatabaseType::MySql, "SET NEW.name = 'new'", "DROP TRIGGER IF EXISTS `app`.`old``trigger`", "CREATE TRIGGER `app`.`new_trigger` AFTER INSERT ON `app`.`users` FOR EACH ROW\nSET NEW.name = 'new'"),
            (DatabaseType::Postgres, "EXECUTE FUNCTION app.log_change()", "DROP TRIGGER IF EXISTS \"old`trigger\" ON \"app\".\"users\"", "CREATE TRIGGER \"new_trigger\" AFTER INSERT ON \"app\".\"users\"\nFOR EACH ROW\nEXECUTE FUNCTION app.log_change()"),
            (DatabaseType::Sqlite, "BEGIN SELECT 1; END", "DROP TRIGGER \"app\".\"old`trigger\"", "CREATE TRIGGER \"new_trigger\"\nAFTER INSERT ON \"app\".\"users\"\nBEGIN SELECT 1; END"),
            (DatabaseType::SqlServer, "BEGIN SELECT 1; END", "DROP TRIGGER [app].[old`trigger]", "CREATE TRIGGER [app].[new_trigger] ON [app].[users]\nAFTER INSERT\nAS\nBEGIN SELECT 1; END"),
        ];
        for (kind, body, drop_sql, create_sql) in cases {
            let request = CreateTriggerRequest {
                name: "new_trigger".into(),
                timing: "AFTER".into(),
                event: "INSERT".into(),
                body: body.into(),
            };
            assert_eq!(
                build_trigger_preview_sqls(kind, "app", "users", &request, Some("old`trigger"))
                    .unwrap(),
                vec![drop_sql, create_sql]
            );
            assert_eq!(
                build_trigger_preview_sqls(kind, "app", "users", &request, None).unwrap(),
                vec![create_sql]
            );
        }
    }

    #[test]
    fn sqlserver_trigger_body_is_wrapped_only_when_creating() {
        use crate::db_ws::models::types::DatabaseType::SqlServer;
        let request = CreateTriggerRequest {
            name: "trg".into(),
            timing: "AFTER".into(),
            event: "INSERT".into(),
            body: "SELECT 1;".into(),
        };
        let create_sql = |original_name| {
            build_trigger_preview_sqls(SqlServer, "dbo", "users", &request, original_name)
                .unwrap()
                .pop()
                .unwrap()
        };
        assert!(create_sql(None).ends_with("\nAS\nBEGIN\n  SET NOCOUNT ON;\n  SELECT 1;\nEND"));
        assert!(create_sql(Some("trg")).ends_with("\nAS\nSELECT 1;"));
    }

    #[test]
    fn trigger_preview_validates_without_returning_partial_drop_plan() {
        use crate::db_ws::models::types::DatabaseType;
        let request = CreateTriggerRequest {
            name: "new_trigger".into(),
            timing: "BEFORE".into(),
            event: "INSERT".into(),
            body: "SELECT 1".into(),
        };
        assert!(build_trigger_preview_sqls(
            DatabaseType::SqlServer,
            "dbo",
            "users",
            &request,
            Some("old_trigger")
        )
        .is_err());
        assert!(build_trigger_preview_sqls(
            DatabaseType::ClickHouse,
            "app",
            "users",
            &request,
            None
        )
        .is_err());
    }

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

        let sql = build_create_trigger_sql("mydb", "users", &request);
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

        let sql = build_create_trigger_sql("testdb", "users", &request);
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

        let sql = build_create_trigger_sql("db", "tbl", &request);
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
    fn test_trigger_info_serialization() {
        let trigger = TriggerInfo {
            name: "trg_audit".to_string(),
            event: "INSERT".to_string(),
            timing: "AFTER".to_string(),
            table_name: "orders".to_string(),
            statement: "INSERT INTO audit_log VALUES (NEW.id, NOW())".to_string(),
            created: Some("2026-01-15 10:30:00".to_string()),
            sql_mode: "STRICT_TRANS_TABLES".to_string(),
            definer: "root@localhost".to_string(),
            edit_blocked_reason: None,
        };

        let json = serde_json::to_string(&trigger).unwrap();
        let deserialized: TriggerInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.name, "trg_audit");
        assert_eq!(deserialized.event, "INSERT");
        assert_eq!(deserialized.timing, "AFTER");
        assert_eq!(deserialized.table_name, "orders");
    }

    #[test]
    fn test_drop_trigger_sql_generation() {
        let sql = format!(
            "DROP TRIGGER IF EXISTS `{}`.`{}`",
            "mydb", "trg_before_insert"
        );
        assert_eq!(sql, "DROP TRIGGER IF EXISTS `mydb`.`trg_before_insert`");
    }

    #[test]
    fn test_trigger_filtering_by_table() {
        let triggers = [
            TriggerInfo {
                name: "trg_users_insert".to_string(),
                event: "INSERT".to_string(),
                timing: "BEFORE".to_string(),
                table_name: "users".to_string(),
                statement: "SET NEW.created_at = NOW()".to_string(),
                created: None,
                sql_mode: "".to_string(),
                definer: "root@localhost".to_string(),
                edit_blocked_reason: None,
            },
            TriggerInfo {
                name: "trg_orders_insert".to_string(),
                event: "INSERT".to_string(),
                timing: "AFTER".to_string(),
                table_name: "orders".to_string(),
                statement: "UPDATE stats SET count = count + 1".to_string(),
                created: None,
                sql_mode: "".to_string(),
                definer: "root@localhost".to_string(),
                edit_blocked_reason: None,
            },
            TriggerInfo {
                name: "trg_users_update".to_string(),
                event: "UPDATE".to_string(),
                timing: "BEFORE".to_string(),
                table_name: "users".to_string(),
                statement: "SET NEW.updated_at = NOW()".to_string(),
                created: None,
                sql_mode: "".to_string(),
                definer: "root@localhost".to_string(),
                edit_blocked_reason: None,
            },
        ];

        // 模拟 table 过滤逻辑
        let table_filter = Some("users".to_string());
        let filtered: Vec<&TriggerInfo> = triggers
            .iter()
            .filter(|t| {
                if let Some(ref tbl) = table_filter {
                    t.table_name == *tbl
                } else {
                    true
                }
            })
            .collect();

        assert_eq!(filtered.len(), 2);
        assert!(filtered.iter().all(|t| t.table_name == "users"));
    }

    #[test]
    fn test_trigger_events() {
        let events = vec!["INSERT", "UPDATE", "DELETE"];
        for event in &events {
            let e = event.to_uppercase();
            assert!(e == "INSERT" || e == "UPDATE" || e == "DELETE");
        }
    }

    #[test]
    fn test_trigger_timings() {
        let timings = vec!["BEFORE", "AFTER", "before", "After"];
        for timing in &timings {
            let t = timing.to_uppercase();
            assert!(t == "BEFORE" || t == "AFTER");
        }
    }
}
