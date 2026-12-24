use crate::terminal::db;
use crate::terminal::models::*;
use tauri::AppHandle;

/// 数据库、Redis、ES 工作台也用它列出可复用的 SSH 主机，因此终端库不可用时要说明原因。
#[tauri::command]
pub async fn list_connection_summaries(app: AppHandle) -> Result<Vec<ConnectionSummary>, String> {
    db::with_database(app, move |db| {
        let conn = db.0.lock();
        db::connection::list_summaries(&conn).map_err(|error| {
            log::error!("读取终端 SSH 主机列表失败: {error}");
            "读取终端 SSH 主机列表失败，请稍后重试。".to_string()
        })
    })
    .await
}

#[tauri::command]
pub async fn get_connection(app: AppHandle, id: String) -> Result<Option<ConnectionInfo>, String> {
    db::with_database(app, move |db| {
        let conn = db.0.lock();
        db::connection::get_by_id(&conn, &id).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn create_connection(
    app: AppHandle,
    request: CreateConnectionRequest,
) -> Result<ConnectionInfo, String> {
    db::with_database(app, move |db| {
        let conn = db.0.lock();
        db::connection::create(&conn, &request).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn update_connection(
    app: AppHandle,
    request: UpdateConnectionRequest,
) -> Result<(), String> {
    db::with_database(app, move |db| {
        let conn = db.0.lock();
        db::connection::update(&conn, &request).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn reorder_connections(
    app: AppHandle,
    request: ReorderConnectionsRequest,
) -> Result<(), String> {
    db::with_database(app, move |db| {
        let conn = db.0.lock();
        db::connection::reorder(&conn, request.group_id.as_deref(), &request.connection_ids)
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn delete_connection(app: AppHandle, id: String) -> Result<(), String> {
    db::with_database(app, move |db| {
        let conn = db.0.lock();
        db::connection::delete(&conn, &id).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn list_groups(app: AppHandle) -> Result<Vec<ConnectionGroup>, String> {
    db::with_database(app, move |db| {
        let conn = db.0.lock();
        db::group::list_all(&conn).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn create_group(
    app: AppHandle,
    request: CreateGroupRequest,
) -> Result<ConnectionGroup, String> {
    db::with_database(app, move |db| {
        let conn = db.0.lock();
        db::group::create(&conn, &request).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn update_group(app: AppHandle, request: UpdateGroupRequest) -> Result<(), String> {
    db::with_database(app, move |db| {
        let conn = db.0.lock();
        db::group::update(&conn, &request).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn reorder_groups(app: AppHandle, request: ReorderGroupsRequest) -> Result<(), String> {
    db::with_database(app, move |db| {
        let conn = db.0.lock();
        db::group::reorder(&conn, &request.group_ids).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn delete_group(app: AppHandle, id: String) -> Result<(), String> {
    db::with_database(app, move |db| {
        let conn = db.0.lock();
        db::group::delete(&conn, &id).map_err(|e| e.to_string())
    })
    .await
}
