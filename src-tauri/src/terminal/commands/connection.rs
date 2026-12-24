use crate::terminal::db::{self, Database};
use crate::terminal::models::*;
use tauri::{AppHandle, State};

/// 数据库、Redis、ES 工作台也用它列出可复用的 SSH 主机，因此终端库不可用时要说明原因。
#[tauri::command]
pub fn list_connection_summaries(app: AppHandle) -> Result<Vec<ConnectionSummary>, String> {
    let db = db::require_database(&app)?;
    let conn = db.0.lock();
    db::connection::list_summaries(&conn).map_err(|error| {
        log::error!("读取终端 SSH 主机列表失败: {error}");
        "读取终端 SSH 主机列表失败，请稍后重试。".to_string()
    })
}

#[tauri::command]
pub fn get_connection(
    db: State<'_, Database>,
    id: String,
) -> Result<Option<ConnectionInfo>, String> {
    let conn = db.0.lock();
    db::connection::get_by_id(&conn, &id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_connection(
    db: State<'_, Database>,
    request: CreateConnectionRequest,
) -> Result<ConnectionInfo, String> {
    let conn = db.0.lock();
    db::connection::create(&conn, &request).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_connection(
    db: State<'_, Database>,
    request: UpdateConnectionRequest,
) -> Result<(), String> {
    let conn = db.0.lock();
    db::connection::update(&conn, &request).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn reorder_connections(
    db: State<'_, Database>,
    request: ReorderConnectionsRequest,
) -> Result<(), String> {
    let conn = db.0.lock();
    db::connection::reorder(&conn, request.group_id.as_deref(), &request.connection_ids)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_connection(db: State<'_, Database>, id: String) -> Result<(), String> {
    let conn = db.0.lock();
    db::connection::delete(&conn, &id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_groups(db: State<'_, Database>) -> Result<Vec<ConnectionGroup>, String> {
    let conn = db.0.lock();
    db::group::list_all(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_group(
    db: State<'_, Database>,
    request: CreateGroupRequest,
) -> Result<ConnectionGroup, String> {
    let conn = db.0.lock();
    db::group::create(&conn, &request).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_group(db: State<'_, Database>, request: UpdateGroupRequest) -> Result<(), String> {
    let conn = db.0.lock();
    db::group::update(&conn, &request).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn reorder_groups(
    db: State<'_, Database>,
    request: ReorderGroupsRequest,
) -> Result<(), String> {
    let conn = db.0.lock();
    db::group::reorder(&conn, &request.group_ids).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_group(db: State<'_, Database>, id: String) -> Result<(), String> {
    let conn = db.0.lock();
    db::group::delete(&conn, &id).map_err(|e| e.to_string())
}
