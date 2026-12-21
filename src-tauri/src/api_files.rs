//! 接口工作台的本地文件读写。前端不持有文件系统权限：
//! 保存与导入的路径只能由用户在 Rust 弹出的系统对话框中选择；
//! 请求体引用的本地文件需经对话框选择或原生确认授权后才能读取。
use crate::api_store::{self, ApiStore};
use crate::db_ws::util::secure_fs::stage_file_replacement;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Deserialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use tauri::{ipc::Response, AppHandle, State};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, MessageDialogButtons, MessageDialogKind};

/// 请求体文件读入内存后整体发送，过大文件会拖垮 WebView。
const MAX_REQUEST_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_IMPORT_TEXT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
pub(crate) struct DialogFilter {
    name: String,
    extensions: Vec<String>,
}

fn with_filters(
    mut dialog: FileDialogBuilder<tauri::Wry>,
    title: Option<String>,
    filters: Vec<DialogFilter>,
) -> FileDialogBuilder<tauri::Wry> {
    if let Some(title) = title {
        dialog = dialog.set_title(title);
    }
    for filter in filters {
        let extensions: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
        dialog = dialog.add_filter(filter.name, &extensions);
    }
    dialog
}

async fn blocking<T: Send + 'static>(
    op: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(op)
        .await
        .map_err(|_| "文件操作被中断".to_owned())?
}

fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = stage_file_replacement(path).map_err(|e| format!("创建临时文件失败：{e}"))?;
    file.write_all(bytes)
        .map_err(|e| format!("写入文件失败：{e}"))?;
    file.persist(path)
        .map_err(|e| format!("保存文件失败：{}", e.error))?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveFileRequest {
    title: Option<String>,
    default_name: Option<String>,
    #[serde(default)]
    filters: Vec<DialogFilter>,
    text: Option<String>,
    base64: Option<String>,
}

/// 弹出保存对话框并写入内容；用户取消时返回 `None`。
#[tauri::command]
pub(crate) async fn api_save_file(
    app: AppHandle,
    request: SaveFileRequest,
) -> Result<Option<String>, String> {
    let bytes = match (request.text, request.base64) {
        (Some(text), None) => text.into_bytes(),
        (None, Some(data)) => STANDARD.decode(data).map_err(|_| "保存内容编码无效")?,
        _ => return Err("保存内容无效".into()),
    };
    blocking(move || {
        let mut dialog = with_filters(app.dialog().file(), request.title, request.filters);
        if let Some(name) = request.default_name {
            dialog = dialog.set_file_name(name);
        }
        let Some(path) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let path = path.into_path().map_err(|e| e.to_string())?;
        write_atomically(&path, &bytes)?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
}

/// 弹出打开对话框并以 UTF-8 读取文本；用户取消时返回 `None`。
#[tauri::command]
pub(crate) async fn api_open_text_file(
    app: AppHandle,
    title: Option<String>,
    filters: Vec<DialogFilter>,
) -> Result<Option<String>, String> {
    blocking(move || {
        let Some(path) = with_filters(app.dialog().file(), title, filters).blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = path.into_path().map_err(|e| e.to_string())?;
        let size = std::fs::metadata(&path)
            .map_err(|e| format!("读取文件失败：{e}"))?
            .len();
        if size > MAX_IMPORT_TEXT_BYTES {
            return Err("文件过大，无法导入".into());
        }
        std::fs::read_to_string(&path)
            .map(Some)
            .map_err(|e| format!("读取文件失败：{e}"))
    })
    .await
}

fn canonical(path: &str) -> Result<PathBuf, String> {
    if path.trim().is_empty() {
        return Err("文件路径为空".into());
    }
    std::fs::canonicalize(path).map_err(|e| format!("无法访问文件 {path}：{e}"))
}

/// 用户在对话框中选中的文件直接授权，供请求体读取。
#[tauri::command]
pub(crate) async fn api_pick_request_files(
    app: AppHandle,
    store: State<'_, ApiStore>,
    multiple: bool,
) -> Result<Vec<String>, String> {
    let store = store.inner().clone();
    blocking(move || {
        let dialog = app.dialog().file();
        let picked = if multiple {
            dialog.blocking_pick_files().unwrap_or_default()
        } else {
            dialog.blocking_pick_file().into_iter().collect()
        };
        let paths = picked
            .into_iter()
            .map(|path| path.into_path().map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        let granted = paths
            .iter()
            .map(|path| {
                canonical(&path.to_string_lossy()).map(|p| p.to_string_lossy().into_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        api_store::grant_files(&store, &granted)?;
        Ok(paths
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect())
    })
    .await
}

/// 读取请求体文件。未授权的路径（手动输入、导入或旧版本保存的）先由用户在原生对话框中确认。
#[tauri::command]
pub(crate) async fn api_read_request_file(
    app: AppHandle,
    store: State<'_, ApiStore>,
    path: String,
) -> Result<Response, String> {
    let store = store.inner().clone();
    blocking(move || {
        let resolved = canonical(&path)?;
        let key = resolved.to_string_lossy().into_owned();
        if !api_store::file_granted(&store, &key)? {
            let allowed = app
                .dialog()
                .message(format!("接口请求需要读取本地文件并作为请求体发送：\n\n{key}\n\n仅在你信任当前请求时允许。"))
                .title("允许读取文件？")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom("允许读取".into(), "取消".into()))
                .blocking_show();
            if !allowed {
                return Err(format!("未授权读取文件：{path}"));
            }
            api_store::grant_files(&store, std::slice::from_ref(&key))?;
        }
        let metadata = std::fs::metadata(&resolved).map_err(|e| format!("读取文件失败：{e}"))?;
        if !metadata.is_file() {
            return Err(format!("不是文件：{path}"));
        }
        if metadata.len() > MAX_REQUEST_FILE_BYTES {
            return Err(format!("文件超过 256 MB，无法作为请求体发送：{path}"));
        }
        std::fs::read(&resolved)
            .map(Response::new)
            .map_err(|e| format!("读取文件失败：{e}"))
    })
    .await
}
