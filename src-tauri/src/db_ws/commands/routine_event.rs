use crate::db_ws::models::types::{EventInfo, RoutineInfo};
use crate::db_ws::AppState;
use tauri::State;

/// 列出指定库中的存储过程与/或函数
#[tauri::command]
pub async fn list_routines(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    routine_type: Option<String>,
) -> Result<Vec<RoutineInfo>, String> {
    if database.is_empty() {
        return Err("数据库名不能为空".to_string());
    }

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter
        .list_routines(&database, routine_type.as_deref())
        .await
}

/// SHOW CREATE PROCEDURE / FUNCTION 的 DDL
#[tauri::command]
pub async fn get_routine_definition(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    routine_name: String,
    routine_type: String,
    identity_arguments: Option<String>,
) -> Result<String, String> {
    if routine_name.trim().is_empty() {
        return Err("例程名称不能为空".to_string());
    }

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter
        .routine_definition(
            &database,
            &routine_name,
            &routine_type,
            identity_arguments.as_deref(),
        )
        .await
}

#[tauri::command]
pub async fn drop_routine(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    routine_name: String,
    routine_type: String,
    identity_arguments: Option<String>,
) -> Result<(), String> {
    if routine_name.trim().is_empty() {
        return Err("例程名称不能为空".to_string());
    }

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter
        .drop_routine(
            &database,
            &routine_name,
            &routine_type,
            identity_arguments.as_deref(),
        )
        .await
}

/// 列出事件（SHOW EVENTS）
#[tauri::command]
pub async fn list_events(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
) -> Result<Vec<EventInfo>, String> {
    if database.is_empty() {
        return Err("数据库名不能为空".to_string());
    }

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.list_events(&database).await
}

#[tauri::command]
pub async fn get_event_definition(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    event_name: String,
) -> Result<String, String> {
    if event_name.trim().is_empty() {
        return Err("事件名称不能为空".to_string());
    }

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_and_touch(&conn_id)?;
    adapter.event_definition(&database, &event_name).await
}

#[tauri::command]
pub async fn drop_event(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    event_name: String,
) -> Result<(), String> {
    if event_name.trim().is_empty() {
        return Err("事件名称不能为空".to_string());
    }

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter.drop_event(&database, &event_name).await
}

/// 启用或禁用事件
#[tauri::command]
pub async fn set_event_enabled(
    state: State<'_, AppState>,
    conn_id: String,
    database: String,
    event_name: String,
    enabled: bool,
) -> Result<(), String> {
    if event_name.trim().is_empty() {
        return Err("事件名称不能为空".to_string());
    }

    let adapter = state
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&conn_id)?;
    adapter
        .set_event_enabled(&database, &event_name, enabled)
        .await
}
