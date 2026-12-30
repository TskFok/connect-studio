use crate::db_ws::crypto;
use crate::db_ws::db::connection::{ConnectionManager, DisconnectMode};
use crate::db_ws::db::connection_change::ConnectionChange;
use crate::db_ws::models::types::{
    ConnectionConfig, ConnectionGroup, ConnectionInput, SavedConnection, TestResult,
};
use crate::db_ws::AppState;
#[cfg(not(unix))]
use crate::shared::private_files::set_secure_file_permissions;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use tauri::{AppHandle, Runtime, State};

/// 存储文件格式：版本 2 为加密格式
#[derive(Debug, Serialize, Deserialize, specta::Type)]
struct StorageFile {
    version: u32,
    data: String, // version 2: base64 加密的 JSON
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub(in crate::db_ws) struct ConnectionStorageData {
    #[serde(default)]
    pub connections: Vec<ConnectionConfig>,
    #[serde(default)]
    pub groups: Vec<ConnectionGroup>,
}

fn parse_connection_storage_json(content: &str) -> Result<ConnectionStorageData, String> {
    if let Ok(connections) = serde_json::from_str::<Vec<ConnectionConfig>>(content) {
        return Ok(ConnectionStorageData {
            connections,
            groups: Vec::new(),
        });
    }
    serde_json::from_str::<ConnectionStorageData>(content)
        .map_err(|e| format!("解析配置失败: {}", e))
}

/// 获取连接配置文件路径
fn get_connections_file<R: Runtime>(app: &AppHandle<R>) -> Result<std::path::PathBuf, String> {
    let data_dir = crate::db_ws::db_data_dir(app)?;
    Ok(data_dir.join("connections.json"))
}

fn load_connection_storage_from_path_with<D, E, W>(
    file_path: &Path,
    decrypt: D,
    encrypt: E,
    replace_file: W,
) -> Result<ConnectionStorageData, String>
where
    D: Fn(&str) -> Result<Vec<u8>, String>,
    E: Fn(&[u8]) -> Result<String, String>,
    W: Fn(&Path, &[u8]) -> Result<(), String>,
{
    if !file_path.exists() {
        return Ok(ConnectionStorageData {
            connections: Vec::new(),
            groups: Vec::new(),
        });
    }

    let content =
        std::fs::read_to_string(file_path).map_err(|e| format!("读取配置文件失败: {}", e))?;
    let content = content.trim();

    if content.is_empty() {
        return Ok(ConnectionStorageData {
            connections: Vec::new(),
            groups: Vec::new(),
        });
    }

    let value =
        serde_json::from_str::<Value>(content).map_err(|e| format!("解析配置文件失败: {}", e))?;
    let (looks_encrypted, is_legacy) = match &value {
        Value::Array(_) => (false, true),
        Value::Object(object) => {
            let has_nonlegacy_version = match object.get("version") {
                None => false,
                Some(Value::Number(version)) if version.as_u64() == Some(1) => false,
                Some(_) => true,
            };
            (
                object.contains_key("data") || has_nonlegacy_version,
                object.contains_key("connections") || object.contains_key("groups"),
            )
        }
        _ => (false, false),
    };

    if looks_encrypted {
        let storage = serde_json::from_value::<StorageFile>(value)
            .map_err(|e| format!("解析配置文件失败: {}", e))?;
        if storage.version != 2 {
            return Err(format!("不支持的配置文件版本: {}", storage.version));
        }

        let decrypted = decrypt(&storage.data)?;
        let decrypted_str =
            String::from_utf8(decrypted).map_err(|e| format!("解密数据编码错误: {}", e))?;
        return parse_connection_storage_json(&decrypted_str);
    }
    if !is_legacy {
        return Err("配置文件格式不正确".to_string());
    }

    // 兼容旧版明文格式 (version 1)
    let legacy =
        parse_connection_storage_json(content).map_err(|e| format!("解析配置文件失败: {}", e))?;
    let plaintext = serde_json::to_vec(&legacy).map_err(|e| format!("序列化配置失败: {}", e))?;
    let encrypted = encrypt(&plaintext)?;
    let migrated = StorageFile {
        version: 2,
        data: encrypted,
    };
    let migrated_content =
        serde_json::to_vec_pretty(&migrated).map_err(|e| format!("序列化存储文件失败: {}", e))?;
    replace_file(file_path, &migrated_content)?;
    Ok(legacy)
}

fn atomic_replace_file(path: &Path, content: &[u8]) -> Result<(), String> {
    atomic_replace_file_with(path, content, |from, to| std::fs::rename(from, to))
}

fn atomic_replace_file_with<R>(path: &Path, content: &[u8], rename: R) -> Result<(), String>
where
    R: Fn(&Path, &Path) -> std::io::Result<()>,
{
    let parent = path
        .parent()
        .ok_or_else(|| "配置文件路径缺少父目录".to_string())?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "配置文件名无效".to_string())?;
    let temp_path = parent.join(format!(".{}.{}.tmp", file_name, uuid::Uuid::new_v4()));
    atomic_replace_file_at_temp_with(path, &temp_path, content, rename)
}

fn atomic_replace_file_at_temp_with<R>(
    path: &Path,
    temp_path: &Path,
    content: &[u8],
    rename: R,
) -> Result<(), String>
where
    R: Fn(&Path, &Path) -> std::io::Result<()>,
{
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut temp_file = options
        .open(temp_path)
        .map_err(|e| format!("创建临时配置文件失败: {}", e))?;
    let write_result = (|| -> Result<(), String> {
        #[cfg(not(unix))]
        set_secure_file_permissions(temp_path)?;
        temp_file
            .write_all(content)
            .map_err(|e| format!("写入临时配置文件失败: {}", e))?;
        temp_file
            .sync_all()
            .map_err(|e| format!("同步临时配置文件失败: {}", e))?;
        drop(temp_file);

        // std::fs::rename 在 Windows 使用替换现有文件的语义，目标与临时文件位于同一目录。
        rename(temp_path, path).map_err(|e| format!("替换配置文件失败: {}", e))?;
        Ok(())
    })();

    if write_result.is_err() {
        let _ = std::fs::remove_file(temp_path);
    }
    write_result
}

/// 从文件加载已保存的连接配置（内部使用，返回解密后的完整配置）
static CONNECTION_STORAGE_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

pub(in crate::db_ws) fn lock_connection_storage() -> parking_lot::MutexGuard<'static, ()> {
    CONNECTION_STORAGE_LOCK.lock()
}

pub(in crate::db_ws) fn load_connection_storage_internal<R: Runtime>(
    app: &AppHandle<R>,
) -> Result<ConnectionStorageData, String> {
    let file_path = get_connections_file(app)?;
    load_connection_storage_from_path_with(
        &file_path,
        crypto::decrypt,
        crypto::encrypt,
        atomic_replace_file,
    )
}

pub(crate) fn load_saved_connections_internal<R: Runtime>(
    app: &AppHandle<R>,
) -> Result<Vec<ConnectionConfig>, String> {
    Ok(load_connection_storage_internal(app)?.connections)
}

/// 保存连接配置到文件（加密存储）
pub(in crate::db_ws) fn save_connection_storage_to_file<R: Runtime>(
    app: &AppHandle<R>,
    storage_data: &ConnectionStorageData,
) -> Result<(), String> {
    let file_path = get_connections_file(app)?;
    let json = serde_json::to_vec(storage_data).map_err(|e| format!("序列化配置失败: {}", e))?;
    let encrypted = crypto::encrypt(&json)?;
    let storage = StorageFile {
        version: 2,
        data: encrypted,
    };
    let content =
        serde_json::to_string_pretty(&storage).map_err(|e| format!("序列化存储文件失败: {}", e))?;
    atomic_replace_file(&file_path, content.as_bytes())
}

fn save_connections_to_file(
    app: &AppHandle,
    connections: Vec<ConnectionConfig>,
) -> Result<(), String> {
    let mut storage = load_connection_storage_internal(app)?;
    storage.connections = connections;
    save_connection_storage_to_file(app, &storage)
}

fn find_group_index(storage: &ConnectionStorageData, id: &str) -> Option<usize> {
    storage.groups.iter().position(|g| g.id == id)
}

fn validate_group_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("分组名称不能为空".to_string());
    }
    Ok(trimmed.to_string())
}

fn create_group_in_storage(
    storage: &mut ConnectionStorageData,
    name: String,
) -> Result<ConnectionGroup, String> {
    let name = validate_group_name(&name)?;
    let group = ConnectionGroup {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        collapsed: false,
    };
    storage.groups.insert(0, group.clone());
    Ok(group)
}

fn rename_group_in_storage(
    storage: &mut ConnectionStorageData,
    id: &str,
    name: String,
) -> Result<(), String> {
    let name = validate_group_name(&name)?;
    let index = find_group_index(storage, id).ok_or_else(|| "连接分组不存在".to_string())?;
    storage.groups[index].name = name;
    Ok(())
}

fn delete_group_from_storage(storage: &mut ConnectionStorageData, id: &str) -> Result<(), String> {
    let index = find_group_index(storage, id).ok_or_else(|| "连接分组不存在".to_string())?;
    storage.groups.remove(index);
    for conn in storage.connections.iter_mut() {
        if conn.group_id.as_deref() == Some(id) {
            conn.group_id = None;
        }
    }
    Ok(())
}

fn set_group_collapsed_in_storage(
    storage: &mut ConnectionStorageData,
    id: &str,
    collapsed: bool,
) -> Result<(), String> {
    let index = find_group_index(storage, id).ok_or_else(|| "连接分组不存在".to_string())?;
    storage.groups[index].collapsed = collapsed;
    Ok(())
}

fn reorder_groups_in_storage(
    storage: &mut ConnectionStorageData,
    ordered_ids: Vec<String>,
) -> Result<(), String> {
    if ordered_ids.is_empty() {
        return Ok(());
    }

    let id_set: std::collections::HashSet<&str> = ordered_ids.iter().map(|s| s.as_str()).collect();
    let mut reordered: Vec<ConnectionGroup> = Vec::with_capacity(storage.groups.len());
    for id in &ordered_ids {
        if let Some(group) = storage.groups.iter().find(|g| g.id == *id) {
            reordered.push(group.clone());
        }
    }
    for group in storage.groups.iter() {
        if !id_set.contains(group.id.as_str()) {
            reordered.push(group.clone());
        }
    }
    storage.groups = reordered;
    Ok(())
}

fn move_connection_to_group_in_storage(
    storage: &mut ConnectionStorageData,
    connection_id: &str,
    group_id: Option<String>,
    ordered_ids: Vec<String>,
) -> Result<(), String> {
    if let Some(ref id) = group_id {
        if find_group_index(storage, id).is_none() {
            return Err("连接分组不存在".to_string());
        }
    }
    let mut moved = false;
    for conn in storage.connections.iter_mut() {
        if conn.id.as_deref() == Some(connection_id) {
            conn.group_id = group_id.clone();
            moved = true;
            break;
        }
    }
    if !moved {
        return Err("连接配置不存在".to_string());
    }

    if ordered_ids.is_empty() {
        return Ok(());
    }

    let id_set: std::collections::HashSet<&str> = ordered_ids.iter().map(|s| s.as_str()).collect();
    let mut reordered: Vec<ConnectionConfig> = Vec::with_capacity(storage.connections.len());
    for id in &ordered_ids {
        if let Some(conn) = storage
            .connections
            .iter()
            .find(|c| c.id.as_deref() == Some(id))
        {
            reordered.push(conn.clone());
        }
    }
    for conn in storage.connections.iter() {
        if let Some(ref id) = conn.id {
            if !id_set.contains(id.as_str()) {
                reordered.push(conn.clone());
            }
        } else {
            reordered.push(conn.clone());
        }
    }
    storage.connections = reordered;
    Ok(())
}

/// 清除当前 SSH 服务器在本应用中保存的主机密钥，不接触用户私钥或系统 known_hosts。
#[tauri::command]
pub async fn clear_ssh_known_host(host: String, port: u16) -> Result<bool, String> {
    crate::db_ws::db::ssh_tunnel::clear_known_host(host, port).await
}

fn find_saved<'a>(
    connections: &'a [ConnectionConfig],
    id: &str,
) -> Result<&'a ConnectionConfig, String> {
    connections
        .iter()
        .find(|config| config.id.as_deref() == Some(id))
        .ok_or_else(|| "连接配置不存在，可能已被删除".to_string())
}

/// 还原前端提交的配置，保存与测试共用。带 ID 的配置必须已保存。
fn resolve_input(
    connections: &[ConnectionConfig],
    input: ConnectionInput,
) -> Result<ConnectionConfig, String> {
    let saved = match input.id.as_deref() {
        Some(id) => Some(find_saved(connections, id)?),
        None => None,
    };
    input.resolve(saved)
}

/// 测试数据库连接；沿用的凭据从已保存的配置中读取
#[tauri::command]
pub async fn db_test_connection<R: Runtime>(
    app: AppHandle<R>,
    config: ConnectionInput,
) -> Result<TestResult, String> {
    let connections = match config.id {
        Some(_) => load_saved_connections_internal(&app)?,
        None => Vec::new(),
    };
    let config = resolve_input(&connections, config)?;
    match ConnectionManager::test_connection(&config).await {
        Ok(latency_ms) => Ok(TestResult {
            success: true,
            message: format!("连接成功! 延迟: {}ms", latency_ms),
            latency_ms,
        }),
        Err(e) => Ok(TestResult {
            success: false,
            message: format!("连接失败: {}", e),
            latency_ms: 0,
        }),
    }
}

/// 新建立的连接
#[derive(Clone, Serialize, specta::Type)]
#[serde(rename = "DbOpenedConnection")]
pub struct OpenedConnection {
    pub conn_id: String,
    /// 建立连接所用的配置
    pub config: SavedConnection,
}

/// 按已保存连接的 ID 建立数据库连接
#[tauri::command]
pub async fn connect<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    id: String,
) -> Result<OpenedConnection, String> {
    let config = find_saved(&load_saved_connections_internal(&app)?, &id)?.clone();
    // 慢速 I/O（SSH 隧道、建池、SELECT 1 测试）在锁外完成，避免阻塞其它连接的所有命令
    let (conn_id, active) = ConnectionManager::prepare_connection(config.clone()).await?;
    let mut manager = state.connection_manager.lock().await;
    manager.register(conn_id.clone(), active);
    Ok(OpenedConnection {
        conn_id,
        config: config.into(),
    })
}

/// 按已保存的配置更新连接的结果
#[derive(Clone, Serialize, specta::Type)]
#[serde(rename = "DbReconnectResult")]
pub struct ReconnectResult {
    /// 已保存的配置；`reconnected` 为 false 且有差异时尚未生效
    pub config: SavedConnection,
    /// 原连接与已保存配置的差异
    pub change: ConnectionChange,
    pub reconnected: bool,
}

/// 已保存的配置与连接不一致时，按新配置重建连接并保留连接 ID；失败时原连接继续可用。
///
/// 比较与重连使用同一次读取的配置。新配置指向另一份数据时，
/// 仅在 `allow_target_change` 为 true 时重连。
#[tauri::command]
pub async fn reconnect<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    conn_id: String,
    allow_target_change: bool,
) -> Result<ReconnectResult, String> {
    let manager = &state.connection_manager;
    let active = manager.lock().await.active_config(&conn_id).cloned();
    let active = active.ok_or_else(|| "原连接已断开，请重新连接".to_string())?;
    let id = active.id.as_deref().unwrap_or_default();
    let saved = find_saved(&load_saved_connections_internal(&app)?, id)?.clone();
    let change = ConnectionChange::between(&active, &saved);
    let reconnected = match change {
        ConnectionChange::None => false,
        ConnectionChange::Target => allow_target_change,
        ConnectionChange::ReadOnly | ConnectionChange::Settings => true,
    };
    if reconnected {
        ConnectionManager::reconnect_managed(manager, &conn_id, saved.clone()).await?;
    }
    Ok(ReconnectResult {
        config: saved.into(),
        change,
        reconnected,
    })
}

/// 断开数据库连接
#[tauri::command]
pub async fn disconnect(state: State<'_, AppState>, conn_id: String) -> Result<(), String> {
    ConnectionManager::disconnect_managed(
        &state.connection_manager,
        &conn_id,
        DisconnectMode::Normal,
    )
    .await
    .map(|_| ())
}

/// 探测连接是否仍然可用（带超时，SELECT 1）。
/// 用于屏幕休眠 / 网络切换后恢复时检查连接是否已被对端掐断。
/// 返回 true 表示存活；false 表示已失效或不存在。
#[tauri::command]
pub async fn ping_connection(state: State<'_, AppState>, conn_id: String) -> Result<bool, String> {
    // 仅在锁内克隆连接池引用，带超时的 SELECT 1 探测在锁外执行，避免长时间持锁阻塞其它命令
    let adapter = state
        .connection_manager
        .lock()
        .await
        .adapter_for_ping(&conn_id);
    match adapter {
        Some(adapter) => Ok(adapter.ping().await),
        None => Ok(false),
    }
}

/// 强制清理连接（不报错地移除，尽力关闭底层资源）。
/// 用于连接已被对端 / 中间设备 / 系统休眠掐断、常规 disconnect 可能卡住的场景。
#[tauri::command]
pub async fn force_disconnect(state: State<'_, AppState>, conn_id: String) -> Result<(), String> {
    ConnectionManager::disconnect_managed(
        &state.connection_manager,
        &conn_id,
        DisconnectMode::Force,
    )
    .await
    .map(|_| ())
}

/// 检查空闲超时并断开连接，减少凭据驻留时间
/// 若连接空闲超过 idle_timeout_secs 秒则断开，返回 true；否则返回 false
#[tauri::command]
pub async fn check_idle_disconnect(
    state: State<'_, AppState>,
    conn_id: String,
    idle_timeout_secs: u64,
) -> Result<bool, String> {
    ConnectionManager::disconnect_managed(
        &state.connection_manager,
        &conn_id,
        DisconnectMode::Idle(idle_timeout_secs),
    )
    .await
}

/// 返回写入存储的配置，其中 ID 必有值。
fn save_connection_in_storage(
    storage: &mut ConnectionStorageData,
    input: ConnectionInput,
) -> Result<ConnectionConfig, String> {
    let mut config = resolve_input(&storage.connections, input)?;
    let existing = storage
        .connections
        .iter_mut()
        .find(|saved| config.id.is_some() && saved.id == config.id);
    if let Some(existing) = existing {
        if config.group_id.is_none() {
            config.group_id = existing.group_id.clone();
        }
        *existing = config.clone();
    } else {
        config.id = Some(uuid::Uuid::new_v4().to_string());
        storage.connections.push(config.clone());
    }
    Ok(config)
}

/// 保存连接配置的结果
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename = "DbSaveConnectionResult")]
pub struct SaveConnectionResult {
    pub id: String,
    /// 该配置已有打开的连接，且重连后新设置才会生效
    pub needs_reconnect: bool,
}

/// 保存连接配置；不带 ID 时新建
#[tauri::command]
pub async fn db_save_connection<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    config: ConnectionInput,
) -> Result<SaveConnectionResult, String> {
    let saved = {
        let _lock = lock_connection_storage();
        let mut storage = load_connection_storage_internal(&app)?;
        let saved = save_connection_in_storage(&mut storage, config)?;
        save_connection_storage_to_file(&app, &storage)?;
        saved
    };
    let id = saved.id.clone().unwrap_or_default();
    let manager = state.connection_manager.lock().await;
    let needs_reconnect = manager
        .connection_ids_for_saved(&id)
        .iter()
        .filter_map(|conn_id| manager.active_config(conn_id))
        .any(|active| ConnectionChange::between(active, &saved) != ConnectionChange::None);
    Ok(SaveConnectionResult {
        id,
        needs_reconnect,
    })
}

/// 获取所有已保存的连接配置（凭据只返回是否已保存）
#[tauri::command]
pub async fn list_saved_connections<R: Runtime>(
    app: AppHandle<R>,
) -> Result<Vec<SavedConnection>, String> {
    let connections = load_saved_connections_internal(&app)?;
    Ok(connections.into_iter().map(Into::into).collect())
}

/// 获取连接分组
#[tauri::command]
pub async fn list_connection_groups(app: AppHandle) -> Result<Vec<ConnectionGroup>, String> {
    Ok(load_connection_storage_internal(&app)?.groups)
}

/// 创建连接分组
#[tauri::command]
pub async fn create_connection_group(
    app: AppHandle,
    name: String,
) -> Result<ConnectionGroup, String> {
    let _lock = lock_connection_storage();
    let mut storage = load_connection_storage_internal(&app)?;
    let group = create_group_in_storage(&mut storage, name)?;
    save_connection_storage_to_file(&app, &storage)?;
    Ok(group)
}

/// 重命名连接分组
#[tauri::command]
pub async fn rename_connection_group(
    app: AppHandle,
    id: String,
    name: String,
) -> Result<(), String> {
    let _lock = lock_connection_storage();
    let mut storage = load_connection_storage_internal(&app)?;
    rename_group_in_storage(&mut storage, &id, name)?;
    save_connection_storage_to_file(&app, &storage)?;
    Ok(())
}

/// 删除连接分组；组内连接回到未分组
#[tauri::command]
pub async fn delete_connection_group(app: AppHandle, id: String) -> Result<(), String> {
    let _lock = lock_connection_storage();
    let mut storage = load_connection_storage_internal(&app)?;
    delete_group_from_storage(&mut storage, &id)?;
    save_connection_storage_to_file(&app, &storage)?;
    Ok(())
}

/// 设置连接分组折叠状态
#[tauri::command]
pub async fn set_connection_group_collapsed(
    app: AppHandle,
    id: String,
    collapsed: bool,
) -> Result<(), String> {
    let _lock = lock_connection_storage();
    let mut storage = load_connection_storage_internal(&app)?;
    set_group_collapsed_in_storage(&mut storage, &id, collapsed)?;
    save_connection_storage_to_file(&app, &storage)?;
    Ok(())
}

/// 按指定顺序重新排列连接分组
#[tauri::command]
pub async fn reorder_connection_groups(app: AppHandle, ids: Vec<String>) -> Result<(), String> {
    let _lock = lock_connection_storage();
    let mut storage = load_connection_storage_internal(&app)?;
    reorder_groups_in_storage(&mut storage, ids)?;
    save_connection_storage_to_file(&app, &storage)?;
    Ok(())
}

/// 移动连接到分组并保存新的全局连接顺序
#[tauri::command]
pub async fn move_connection_to_group(
    app: AppHandle,
    connection_id: String,
    group_id: Option<String>,
    ordered_ids: Vec<String>,
) -> Result<(), String> {
    let _lock = lock_connection_storage();
    let mut storage = load_connection_storage_internal(&app)?;
    move_connection_to_group_in_storage(&mut storage, &connection_id, group_id, ordered_ids)?;
    save_connection_storage_to_file(&app, &storage)?;
    Ok(())
}

/// 删除已保存的连接配置
#[tauri::command]
pub async fn delete_saved_connection(app: AppHandle, id: String) -> Result<(), String> {
    let _lock = lock_connection_storage();
    let mut connections = load_saved_connections_internal(&app)?;
    connections.retain(|c| c.id.as_deref() != Some(&id));
    save_connections_to_file(&app, connections)?;
    Ok(())
}

/// 按指定顺序重新排列连接（用于自定义显示顺序）
#[tauri::command]
pub async fn db_reorder_connections(app: AppHandle, ids: Vec<String>) -> Result<(), String> {
    let _lock = lock_connection_storage();
    let connections = load_saved_connections_internal(&app)?;
    if ids.is_empty() {
        return Ok(());
    }
    let id_set: std::collections::HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
    let mut reordered: Vec<ConnectionConfig> = Vec::with_capacity(connections.len());
    for id in &ids {
        if let Some(conn) = connections.iter().find(|c| c.id.as_deref() == Some(id)) {
            reordered.push(conn.clone());
        }
    }
    for conn in connections.iter() {
        if let Some(ref id) = conn.id {
            if !id_set.contains(id.as_str()) {
                reordered.push(conn.clone());
            }
        }
    }
    save_connections_to_file(&app, reordered)?;
    Ok(())
}

#[cfg(test)]
#[path = "connection_credential_tests.rs"]
mod credential_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::models::types::DatabaseType;
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
    use std::fs;

    fn test_connection_config(id: Option<&str>, group_id: Option<&str>) -> ConnectionConfig {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": "Local",
            "host": "localhost",
            "port": 3306,
            "username": "root",
            "group_id": group_id,
        }))
        .unwrap()
    }

    /// 不带凭据的提交。
    fn test_input(id: Option<&str>, group_id: Option<&str>) -> ConnectionInput {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": "Local",
            "host": "localhost",
            "port": 3306,
            "username": "root",
            "password": {"action": "clear"},
            "ssl_pkcs12_password": {"action": "clear"},
            "group_id": group_id,
        }))
        .unwrap()
    }

    #[test]
    fn save_connection_without_group_keeps_existing_group_and_position() {
        let mut storage = ConnectionStorageData {
            connections: vec![
                test_connection_config(Some("first"), None),
                test_connection_config(Some("edited"), None),
                test_connection_config(Some("last"), None),
            ],
            groups: vec![],
        };
        let group = create_group_in_storage(&mut storage, "Servers".to_string()).unwrap();
        storage.connections[1].group_id = Some(group.id.clone());
        let mut edited = test_input(Some("edited"), None);
        edited.name = "Renamed".to_string();

        save_connection_in_storage(&mut storage, edited).unwrap();

        let ids: Vec<_> = storage
            .connections
            .iter()
            .map(|c| c.id.as_deref())
            .collect();
        assert_eq!(ids, [Some("first"), Some("edited"), Some("last")]);
        assert_eq!(storage.connections[1].name, "Renamed");
        assert_eq!(storage.connections[1].group_id, Some(group.id));
    }

    #[test]
    fn save_connection_with_explicit_group_replaces_existing_group() {
        let mut storage = ConnectionStorageData {
            connections: vec![],
            groups: vec![],
        };
        let original = create_group_in_storage(&mut storage, "Original".to_string()).unwrap();
        let target = create_group_in_storage(&mut storage, "Target".to_string()).unwrap();
        storage
            .connections
            .push(test_connection_config(Some("edited"), Some(&original.id)));

        save_connection_in_storage(&mut storage, test_input(Some("edited"), Some(&target.id)))
            .unwrap();

        assert_eq!(storage.connections.len(), 1);
        assert_eq!(storage.connections[0].group_id, Some(target.id));
    }

    #[test]
    fn save_new_connection_appends_with_generated_id_and_no_group() {
        let mut storage = ConnectionStorageData {
            connections: vec![test_connection_config(Some("existing"), None)],
            groups: vec![],
        };

        let returned = save_connection_in_storage(&mut storage, test_input(None, None)).unwrap();

        assert_eq!(storage.connections.len(), 2);
        assert_eq!(storage.connections[0].id.as_deref(), Some("existing"));
        let saved = &storage.connections[1];
        assert_eq!(returned.id, saved.id);
        assert!(uuid::Uuid::parse_str(saved.id.as_deref().unwrap()).is_ok());
        assert_eq!(saved.group_id, None);
    }

    #[test]
    fn save_new_connection_keeps_the_requested_group() {
        let mut storage = ConnectionStorageData {
            connections: vec![],
            groups: vec![],
        };
        let group = create_group_in_storage(&mut storage, "Servers".to_string()).unwrap();

        save_connection_in_storage(&mut storage, test_input(None, Some(&group.id))).unwrap();

        assert_eq!(storage.connections[0].group_id, Some(group.id));
    }

    #[test]
    fn test_parse_connection_storage_accepts_legacy_array() {
        let json = r#"[{
            "id": "conn-1",
            "name": "Local",
            "host": "localhost",
            "port": 3306,
            "username": "root",
            "password": null,
            "database": null,
            "ssh": null
        }]"#;

        let storage = parse_connection_storage_json(json).expect("legacy array should parse");

        assert_eq!(storage.connections.len(), 1);
        assert_eq!(storage.connections[0].id.as_deref(), Some("conn-1"));
        assert!(storage.connections[0].group_id.is_none());
        assert!(storage.groups.is_empty());
    }

    #[test]
    fn legacy_storage_is_migrated_atomically_without_losing_connections_or_groups() {
        let dir = std::env::temp_dir().join(format!(
            "db-connect-legacy-migration-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("connections.json");
        let legacy = r#"{
            "version": 1,
            "connections": [
                {
                    "id": "conn-1",
                    "name": "Local",
                    "host": "localhost",
                    "port": 3306,
                    "username": "root",
                    "password": "secret-1",
                    "database": "app",
                    "ssh": null,
                    "group_id": "group-1"
                },
                {
                    "id": "conn-2",
                    "database_type": "postgres",
                    "name": "Remote",
                    "host": "db.example.com",
                    "port": 5432,
                    "username": "admin",
                    "password": "secret-2",
                    "database": "analytics",
                    "ssh": null,
                    "group_id": "group-2"
                }
            ],
            "groups": [
                { "id": "group-1", "name": "开发", "collapsed": false },
                { "id": "group-2", "name": "生产", "collapsed": true }
            ]
        }"#;
        fs::write(&path, legacy).unwrap();

        let loaded = load_connection_storage_from_path_with(
            &path,
            |_| panic!("legacy storage must not be decrypted"),
            |plaintext| Ok(BASE64.encode(plaintext)),
            atomic_replace_file,
        )
        .expect("legacy storage should migrate");

        assert_eq!(loaded.connections.len(), 2);
        assert_eq!(loaded.groups.len(), 2);
        assert_eq!(loaded.connections[0].password.as_deref(), Some("secret-1"));
        assert_eq!(loaded.connections[1].group_id.as_deref(), Some("group-2"));
        assert_eq!(loaded.groups[1].name, "生产");

        let migrated: StorageFile =
            serde_json::from_slice(&fs::read(&path).unwrap()).expect("file should be version 2");
        assert_eq!(migrated.version, 2);
        let persisted_plaintext = BASE64.decode(migrated.data).unwrap();
        let persisted: ConnectionStorageData = serde_json::from_slice(&persisted_plaintext)
            .expect("encrypted payload should be complete");
        assert_eq!(persisted.connections.len(), 2);
        assert_eq!(persisted.groups.len(), 2);
        assert_eq!(
            persisted.connections[1].password.as_deref(),
            Some("secret-2")
        );
        assert!(!String::from_utf8(fs::read(&path).unwrap())
            .unwrap()
            .contains("secret-1"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn legacy_storage_encryption_failure_keeps_original_plaintext_unchanged() {
        let dir = std::env::temp_dir().join(format!(
            "db-connect-legacy-encrypt-failure-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("connections.json");
        let legacy = r#"{
            "connections": [],
            "groups": [{ "id": "group-1", "name": "开发", "collapsed": false }]
        }"#;
        fs::write(&path, legacy).unwrap();

        let result = load_connection_storage_from_path_with(
            &path,
            |_| panic!("legacy storage must not be decrypted"),
            |_| Err("测试加密失败".to_string()),
            |_, _| panic!("failed encryption must not write"),
        );

        assert_eq!(result.unwrap_err(), "测试加密失败");
        assert_eq!(fs::read_to_string(&path).unwrap(), legacy);

        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn legacy_storage_replace_failure_keeps_original_plaintext_and_cleans_temp_file() {
        let dir = std::env::temp_dir().join(format!(
            "db-connect-legacy-write-failure-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("connections.json");
        let legacy = r#"{
            "connections": [],
            "groups": [{ "id": "group-1", "name": "开发", "collapsed": false }]
        }"#;
        fs::write(&path, legacy).unwrap();

        let result = load_connection_storage_from_path_with(
            &path,
            |_| panic!("legacy storage must not be decrypted"),
            |plaintext| Ok(BASE64.encode(plaintext)),
            |path, content| {
                atomic_replace_file_with(path, content, |_, _| {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "测试替换失败",
                    ))
                })
            },
        );

        assert!(result.unwrap_err().contains("测试替换失败"));
        assert_eq!(fs::read_to_string(&path).unwrap(), legacy);
        let entries: Vec<_> = fs::read_dir(&dir).unwrap().collect();
        assert_eq!(
            entries.len(),
            1,
            "failed replacement should clean temp file"
        );

        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn version_2_storage_is_read_without_reencrypting_or_rewriting() {
        let dir = std::env::temp_dir().join(format!(
            "db-connect-version-2-read-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("connections.json");
        let current = r#"{"version":2,"data":"existing-ciphertext"}"#;
        fs::write(&path, current).unwrap();
        let plaintext = r#"{
            "connections": [],
            "groups": [{ "id": "group-1", "name": "开发", "collapsed": true }]
        }"#;

        let loaded = load_connection_storage_from_path_with(
            &path,
            |ciphertext| {
                assert_eq!(ciphertext, "existing-ciphertext");
                Ok(plaintext.as_bytes().to_vec())
            },
            |_| panic!("version 2 storage must not be re-encrypted"),
            |_, _| panic!("version 2 storage must not be rewritten"),
        )
        .expect("version 2 storage should load");

        assert_eq!(loaded.groups.len(), 1);
        assert_eq!(loaded.groups[0].id, "group-1");
        assert_eq!(fs::read_to_string(&path).unwrap(), current);

        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn unknown_encrypted_storage_version_is_rejected_without_rewriting() {
        let dir = std::env::temp_dir().join(format!(
            "db-connect-unknown-storage-version-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("connections.json");
        let unsupported =
            r#"{"version":3,"data":"future-ciphertext","connections":[],"groups":[]}"#;
        fs::write(&path, unsupported).unwrap();

        let result = load_connection_storage_from_path_with(
            &path,
            |_| panic!("unsupported storage must not be decrypted"),
            |_| panic!("unsupported storage must not be encrypted"),
            |_, _| panic!("unsupported storage must not be rewritten"),
        );

        assert!(result.unwrap_err().contains("版本"));
        assert_eq!(fs::read_to_string(&path).unwrap(), unsupported);

        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn malformed_version_2_storage_is_rejected_without_rewriting() {
        let dir = std::env::temp_dir().join(format!(
            "db-connect-malformed-storage-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("connections.json");
        let malformed = r#"{"version":2,"groups":[]}"#;
        fs::write(&path, malformed).unwrap();

        let result = load_connection_storage_from_path_with(
            &path,
            |_| panic!("malformed storage must not be decrypted"),
            |_| panic!("malformed storage must not be encrypted"),
            |_, _| panic!("malformed storage must not be rewritten"),
        );

        assert!(result.unwrap_err().contains("配置文件"));
        assert_eq!(fs::read_to_string(&path).unwrap(), malformed);

        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn atomic_replace_create_new_collision_does_not_delete_existing_temp_file() {
        let dir = std::env::temp_dir().join(format!(
            "db-connect-temp-collision-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("connections.json");
        let temp_path = dir.join("occupied.tmp");
        fs::write(&path, "original").unwrap();
        fs::write(&temp_path, "belongs to another writer").unwrap();

        let result = atomic_replace_file_at_temp_with(&path, &temp_path, b"replacement", |_, _| {
            panic!("create_new collision must not attempt rename")
        });

        assert!(result.unwrap_err().contains("创建临时配置文件失败"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        assert_eq!(
            fs::read_to_string(&temp_path).unwrap(),
            "belongs to another writer"
        );

        fs::remove_file(&temp_path).unwrap();
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn test_delete_group_keeps_connections_and_moves_them_to_ungrouped() {
        let mut storage = ConnectionStorageData {
            groups: vec![ConnectionGroup {
                id: "group-1".to_string(),
                name: "Dev".to_string(),
                collapsed: false,
            }],
            connections: vec![ConnectionConfig {
                id: Some("conn-1".to_string()),
                database_type: DatabaseType::MySql,
                name: "Local".to_string(),
                host: "localhost".to_string(),
                port: 3306,
                username: "root".to_string(),
                password: None,
                database: None,
                sqlite_path: None,
                ssh: None,
                ssl_mode: None,
                ssl_ca_path: None,
                ssl_pkcs12_path: None,
                ssl_pkcs12_password: None,
                ssl_tls_hostname: None,
                client_charset: None,
                session_init_commands: None,
                read_only: None,
                skip_dangerous_sql_confirm: None,
                group_id: Some("group-1".to_string()),
            }],
        };

        delete_group_from_storage(&mut storage, "group-1").expect("group should delete");

        assert!(storage.groups.is_empty());
        assert_eq!(storage.connections.len(), 1);
        assert!(storage.connections[0].group_id.is_none());
    }

    #[test]
    fn test_create_group_inserts_new_group_at_top() {
        let mut storage = ConnectionStorageData {
            groups: vec![ConnectionGroup {
                id: "group-1".to_string(),
                name: "Dev".to_string(),
                collapsed: false,
            }],
            connections: vec![],
        };

        let group =
            create_group_in_storage(&mut storage, "Prod".to_string()).expect("group should create");

        assert_eq!(storage.groups[0].id, group.id);
        assert_eq!(storage.groups[0].name, "Prod");
        assert_eq!(storage.groups[1].id, "group-1");
    }

    #[test]
    fn test_reorder_groups_keeps_missing_groups_after_ordered_ids() {
        let mut storage = ConnectionStorageData {
            groups: vec![
                ConnectionGroup {
                    id: "group-1".to_string(),
                    name: "Dev".to_string(),
                    collapsed: false,
                },
                ConnectionGroup {
                    id: "group-2".to_string(),
                    name: "Stage".to_string(),
                    collapsed: false,
                },
                ConnectionGroup {
                    id: "group-3".to_string(),
                    name: "Prod".to_string(),
                    collapsed: true,
                },
            ],
            connections: vec![],
        };

        reorder_groups_in_storage(
            &mut storage,
            vec!["group-3".to_string(), "group-1".to_string()],
        )
        .expect("groups should reorder");

        let ids: Vec<&str> = storage
            .groups
            .iter()
            .map(|group| group.id.as_str())
            .collect();
        assert_eq!(ids, vec!["group-3", "group-1", "group-2"]);
    }
}
