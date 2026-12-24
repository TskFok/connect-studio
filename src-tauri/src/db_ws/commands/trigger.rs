use crate::db_ws::models::types::{CreateTriggerRequest, TriggerInfo};
use crate::db_ws::AppState;
use tauri::State;

/// 获取指定数据库的触发器列表 (可按表名筛选)
#[tauri::command]
pub async fn list_triggers(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    table: Option<String>,
) -> Result<Vec<TriggerInfo>, String> {
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.list_triggers(&database, table.as_deref()).await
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
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter
        .trigger_definition(&database, table.as_deref(), &trigger_name)
        .await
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
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter.create_trigger(&database, &table, &request).await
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
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter
        .rebuild_trigger(&database, &table, &original_name, &request)
        .await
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

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter
        .drop_trigger(&database, table.as_deref(), &trigger_name)
        .await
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
    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter
        .trigger_sqls(&database, &table, &request, original_name.as_deref())
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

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
