use crate::local_paths::{blocking, confirm_native, LocalPathGrants};
use crate::terminal::commands::transfer_progress::ProgressGate;
use crate::terminal::commands::transfer_targets::validate_file_name;
use crate::terminal::db::{file_transfer, Database};
use crate::terminal::models::{
    FileTransferCancelRequest, FileTransferDirection, FileTransferDownloadRequest,
    FileTransferHistory, FileTransferListHistoryRequest, FileTransferListLocalDirRequest,
    FileTransferListRemoteDirRequest, FileTransferProgressPayload, FileTransferStatus,
    FileTransferUploadRequest, LocalDirSnapshot, LocalFileEntry, RemoteDirSnapshot,
};
use crate::terminal::ssh::manager::SessionManager;
use crate::terminal::ssh::path_secure::{
    join_remote_relative, validate_remote_abs_path_for_exec, validate_remote_relative,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

const FILE_TRANSFER_PROGRESS_EVENT: &str = "file-transfer-progress";
const TRANSFER_CANCELLED_MESSAGE: &str = "传输已中断";

#[derive(Clone)]
pub struct TransferCancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl TransferCancellationToken {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }
}

struct RegisteredTransfer<'a> {
    manager: &'a TransferCancellationManager,
    id: String,
    token: TransferCancellationToken,
}

impl RegisteredTransfer<'_> {
    fn check_cancelled(&self) -> Result<(), String> {
        if self.token.is_cancelled() {
            Err(TRANSFER_CANCELLED_MESSAGE.to_string())
        } else {
            Ok(())
        }
    }

    fn flag(&self) -> Arc<AtomicBool> {
        self.token.flag()
    }
}

impl Drop for RegisteredTransfer<'_> {
    fn drop(&mut self) {
        let _ = self.manager.unregister(&self.id);
    }
}

pub struct TransferCancellationManager {
    transfers: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl TransferCancellationManager {
    pub fn new() -> Self {
        Self {
            transfers: Mutex::new(HashMap::new()),
        }
    }

    pub fn register(&self, transfer_id: &str) -> Result<TransferCancellationToken, String> {
        validate_transfer_id(transfer_id)?;
        let mut transfers = self.transfers.lock().map_err(|e| e.to_string())?;
        if transfers.contains_key(transfer_id) {
            return Err("传输任务已在运行".to_string());
        }

        let cancelled = Arc::new(AtomicBool::new(false));
        transfers.insert(transfer_id.to_string(), Arc::clone(&cancelled));
        Ok(TransferCancellationToken { cancelled })
    }

    fn register_scoped(&self, transfer_id: &str) -> Result<RegisteredTransfer<'_>, String> {
        let token = self.register(transfer_id)?;
        Ok(RegisteredTransfer {
            manager: self,
            id: transfer_id.to_string(),
            token,
        })
    }

    pub fn cancel(&self, transfer_id: &str) -> Result<bool, String> {
        validate_transfer_id(transfer_id)?;
        let transfers = self.transfers.lock().map_err(|e| e.to_string())?;
        let Some(cancelled) = transfers.get(transfer_id) else {
            return Ok(false);
        };
        cancelled.store(true, Ordering::SeqCst);
        Ok(true)
    }

    pub fn unregister(&self, transfer_id: &str) -> Result<(), String> {
        let mut transfers = self.transfers.lock().map_err(|e| e.to_string())?;
        transfers.remove(transfer_id);
        Ok(())
    }
}

impl Default for TransferCancellationManager {
    fn default() -> Self {
        Self::new()
    }
}

#[tauri::command]
pub async fn file_transfer_list_local_dir(
    request: FileTransferListLocalDirRequest,
) -> Result<LocalDirSnapshot, String> {
    run_local_directory_task(move || {
        let dir = match request.path {
            Some(path) if !path.trim().is_empty() => PathBuf::from(path),
            _ => default_local_dir(),
        };
        list_local_dir(dir)
    })
    .await
}

async fn run_local_directory_task<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|e| format!("本地目录任务异常: {e}"))?
}

/// 原生确认框中最多列出的文件数，其余以计数概括。
const AUTHORIZE_LIST_LIMIT: usize = 10;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferAuthorizeLocalRequest {
    direction: FileTransferDirection,
    local_dir: String,
    #[serde(default)]
    file_names: Vec<String>,
}

enum LocalAuthorization {
    Granted,
    Upload(Vec<PathBuf>),
    Download(PathBuf),
}

fn pending_local_authorization(
    grants: &LocalPathGrants,
    request: &FileTransferAuthorizeLocalRequest,
) -> Result<LocalAuthorization, String> {
    let dir = PathBuf::from(&request.local_dir)
        .canonicalize()
        .map_err(|e| format!("无法访问本地目录: {e}"))?;
    if !dir.is_dir() {
        return Err("本地路径不是目录".to_string());
    }
    match request.direction {
        FileTransferDirection::Download => Ok(if grants.write_dir_granted(&dir)? {
            LocalAuthorization::Granted
        } else {
            LocalAuthorization::Download(dir)
        }),
        FileTransferDirection::Upload => {
            if request.file_names.is_empty() || request.file_names.len() > 10_000 {
                return Err("上传文件数量无效".to_string());
            }
            let mut pending = Vec::new();
            for name in &request.file_names {
                validate_file_name(name)?;
                // 规范化后再判断：指向其他位置的符号链接按真实路径展示和授权。
                let path = dir
                    .join(name)
                    .canonicalize()
                    .map_err(|e| format!("无法访问本地文件 {name}: {e}"))?;
                if !grants.read_file_granted(&path)? {
                    pending.push(path);
                }
            }
            Ok(if pending.is_empty() {
                LocalAuthorization::Granted
            } else {
                LocalAuthorization::Upload(pending)
            })
        }
    }
}

fn upload_confirmation_message(paths: &[PathBuf]) -> String {
    let mut lines: Vec<String> = paths
        .iter()
        .take(AUTHORIZE_LIST_LIMIT)
        .map(|path| path.display().to_string())
        .collect();
    if paths.len() > AUTHORIZE_LIST_LIMIT {
        lines.push(format!("……等共 {} 个文件", paths.len()));
    }
    format!(
        "将读取以下本地文件并上传到远程服务器：\n\n{}\n\n仅在这是你本人发起的上传时允许。",
        lines.join("\n")
    )
}

/// 文件传输面板中的本地目录由前端浏览得到，未经 Rust 对话框选择，传输前须由用户在原生确认框中放行：
/// 上传只放行本批文件；下载只放行目标目录本身（不含子目录）在本次运行内的写入。
/// 经 `local_pick_directory` 选择的目录及其子目录无需再次确认。已授权或用户放行时返回 `true`。
#[tauri::command]
pub async fn file_transfer_authorize_local(
    app: AppHandle,
    grants: State<'_, LocalPathGrants>,
    request: FileTransferAuthorizeLocalRequest,
) -> Result<bool, String> {
    let pending = pending_local_authorization(&grants, &request)?;
    let (title, message, ok_label) = match &pending {
        LocalAuthorization::Granted => return Ok(true),
        LocalAuthorization::Upload(paths) => (
            "允许上传本地文件？",
            upload_confirmation_message(paths),
            "允许上传",
        ),
        LocalAuthorization::Download(dir) => (
            "允许下载到本地目录？",
            format!(
                "将把远程文件写入本地目录：\n\n{}\n\n允许后，本次运行期间下载到该目录（不含子目录）不再询问。",
                dir.display()
            ),
            "允许下载",
        ),
    };
    let allowed = blocking(move || Ok(confirm_native(&app, title, message, ok_label))).await?;
    if !allowed {
        return Ok(false);
    }
    match pending {
        LocalAuthorization::Granted => {}
        LocalAuthorization::Upload(paths) => {
            for path in paths {
                grants.grant_read_file(&path)?;
            }
        }
        LocalAuthorization::Download(dir) => {
            grants.grant_write_dir_exact(&dir)?;
        }
    }
    Ok(true)
}

#[tauri::command]
pub async fn file_transfer_list_remote_dir(
    manager: State<'_, SessionManager>,
    request: FileTransferListRemoteDirRequest,
) -> Result<RemoteDirSnapshot, String> {
    manager
        .sftp_list_remote_dir_at(&request.session_id, &request.path)
        .await
}

#[tauri::command]
pub async fn file_transfer_upload(
    app: AppHandle,
    db: State<'_, Database>,
    manager: State<'_, SessionManager>,
    cancellations: State<'_, TransferCancellationManager>,
    grants: State<'_, LocalPathGrants>,
    request: FileTransferUploadRequest,
) -> Result<(), String> {
    validate_transfer_id(&request.transfer_id)?;
    // 只上传经对话框选择或 `file_transfer_authorize_local` 放行的文件。
    let local = grants.require_read_file(&request.local_path)?;
    let transfer = cancellations.register_scoped(&request.transfer_id)?;
    if !local.is_file() {
        return Err("本地路径不是已存在的文件".to_string());
    }
    let metadata = local
        .metadata()
        .map_err(|e| format!("读取本地文件信息失败: {e}"))?;
    let total_bytes = metadata.len();
    let file_name = local
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| "无法解析本地文件名".to_string())?
        .to_string();
    validate_remote_relative(&file_name)?;

    let local_dir = local
        .parent()
        .and_then(|p| p.to_str())
        .unwrap_or("")
        .to_string();
    let remote_dir = validate_remote_abs_path_for_exec(&request.remote_dir)?;
    let remote_path = join_remote_relative(&remote_dir, &file_name)?;

    if !request.overwrite {
        transfer.check_cancelled()?;
        let exists = manager
            .sftp_remote_path_exists(&request.session_id, &remote_path)
            .await;
        transfer.check_cancelled()?;
        if exists? {
            return Err("远程已存在同名文件，请确认覆盖后重试".to_string());
        }
    }

    transfer.check_cancelled()?;
    let started_at = file_transfer::current_time_millis();
    insert_running_history(
        &db,
        file_transfer::NewTransferHistory {
            id: request.transfer_id.clone(),
            connection_id: request.connection_id.clone(),
            direction: FileTransferDirection::Upload,
            local_path: request.local_path.clone(),
            local_dir,
            remote_path,
            remote_dir: remote_dir.clone(),
            file_name: file_name.clone(),
            total_bytes,
            started_at,
        },
    )?;

    let started = Instant::now();
    emit_progress(
        &app,
        &request.transfer_id,
        FileTransferDirection::Upload,
        0,
        total_bytes,
        0,
        FileTransferStatus::Running,
        None,
    );

    let progress_app = app.clone();
    let progress_id = request.transfer_id.clone();
    let progress_started = started;
    let mut progress_gate = ProgressGate::new(Duration::from_millis(100));
    let result = manager
        .sftp_upload_with_progress(
            &request.session_id,
            &remote_dir,
            &file_name,
            &local,
            total_bytes,
            transfer.flag(),
            move |bytes| {
                if progress_gate.should_emit_running(Instant::now()) {
                    emit_running_progress(
                        &progress_app,
                        &progress_id,
                        FileTransferDirection::Upload,
                        bytes,
                        total_bytes,
                        progress_started,
                    );
                }
            },
        )
        .await;

    finish_transfer(
        &app,
        &db,
        &request.transfer_id,
        FileTransferDirection::Upload,
        total_bytes,
        started_at,
        started,
        result,
    )
}

#[tauri::command]
pub async fn file_transfer_download(
    app: AppHandle,
    db: State<'_, Database>,
    manager: State<'_, SessionManager>,
    cancellations: State<'_, TransferCancellationManager>,
    grants: State<'_, LocalPathGrants>,
    request: FileTransferDownloadRequest,
) -> Result<(), String> {
    validate_transfer_id(&request.transfer_id)?;
    // 只写入经对话框选择或 `file_transfer_authorize_local` 放行的目录。
    let local_dir_path = grants.require_write_dir(&request.local_dir)?;
    let transfer = cancellations.register_scoped(&request.transfer_id)?;
    let remote_path = validate_remote_abs_path_for_exec(&request.remote_path)?;
    let (remote_dir, file_name) = split_remote_file_path(&remote_path)?;
    validate_remote_relative(&file_name)?;

    if !local_dir_path.is_dir() {
        return Err("本地保存目录不存在".to_string());
    }
    let local_path = local_dir_path.join(&file_name);
    validate_local_download_target(&local_path, request.overwrite)?;

    transfer.check_cancelled()?;
    let total_bytes_result = manager
        .sftp_remote_file_size(&request.session_id, &remote_path)
        .await;
    transfer.check_cancelled()?;
    let total_bytes = total_bytes_result?;
    let local_dir = local_dir_path
        .to_str()
        .ok_or_else(|| "本地保存目录不是有效 UTF-8 路径".to_string())?
        .to_string();
    let local_path_str = local_path
        .to_str()
        .ok_or_else(|| "本地保存路径不是有效 UTF-8 路径".to_string())?
        .to_string();

    transfer.check_cancelled()?;
    let started_at = file_transfer::current_time_millis();
    insert_running_history(
        &db,
        file_transfer::NewTransferHistory {
            id: request.transfer_id.clone(),
            connection_id: request.connection_id.clone(),
            direction: FileTransferDirection::Download,
            local_path: local_path_str.clone(),
            local_dir,
            remote_path: remote_path.clone(),
            remote_dir: remote_dir.clone(),
            file_name: file_name.clone(),
            total_bytes,
            started_at,
        },
    )?;

    let started = Instant::now();
    emit_progress(
        &app,
        &request.transfer_id,
        FileTransferDirection::Download,
        0,
        total_bytes,
        0,
        FileTransferStatus::Running,
        None,
    );

    let progress_app = app.clone();
    let progress_id = request.transfer_id.clone();
    let progress_started = started;
    let mut progress_gate = ProgressGate::new(Duration::from_millis(100));
    let result = manager
        .sftp_download_with_progress(
            &request.session_id,
            &remote_dir,
            &file_name,
            &local_path,
            total_bytes,
            transfer.flag(),
            move |bytes| {
                if progress_gate.should_emit_running(Instant::now()) {
                    emit_running_progress(
                        &progress_app,
                        &progress_id,
                        FileTransferDirection::Download,
                        bytes,
                        total_bytes,
                        progress_started,
                    );
                }
            },
        )
        .await;

    finish_transfer(
        &app,
        &db,
        &request.transfer_id,
        FileTransferDirection::Download,
        total_bytes,
        started_at,
        started,
        result,
    )
}

#[tauri::command]
pub async fn file_transfer_cancel(
    cancellations: State<'_, TransferCancellationManager>,
    request: FileTransferCancelRequest,
) -> Result<(), String> {
    validate_transfer_id(&request.transfer_id)?;
    let _ = cancellations.cancel(&request.transfer_id)?;
    Ok(())
}

#[tauri::command]
pub async fn file_transfer_list_history(
    db: State<'_, Database>,
    request: FileTransferListHistoryRequest,
) -> Result<Vec<FileTransferHistory>, String> {
    let limit = request.limit.unwrap_or(100).clamp(1, 500);
    let conn = db.0.lock().map_err(|e| e.to_string())?;
    file_transfer::list_for_connection(&conn, &request.connection_id, limit)
        .map_err(|e| e.to_string())
}

fn insert_running_history(
    db: &State<'_, Database>,
    item: file_transfer::NewTransferHistory,
) -> Result<(), String> {
    let conn = db.0.lock().map_err(|e| e.to_string())?;
    file_transfer::insert_running(&conn, &item).map_err(|e| e.to_string())
}

fn settle_terminal_result(
    result: Result<(), String>,
    changed: bool,
    emit_first_terminal: impl FnOnce(&Result<(), String>),
) -> Result<(), String> {
    if changed {
        emit_first_terminal(&result);
    }
    result
}

fn finish_transfer(
    app: &AppHandle,
    db: &State<'_, Database>,
    transfer_id: &str,
    direction: FileTransferDirection,
    total_bytes: u64,
    started_at: i64,
    started: Instant,
    result: Result<(), String>,
) -> Result<(), String> {
    let duration_ms = started.elapsed().as_millis().max(1) as i64;
    let ended_at = started_at + duration_ms;
    let average_speed_bps = ((total_bytes as u128 * 1000) / duration_ms.max(1) as u128) as u64;

    let changed = {
        let conn = db.0.lock().map_err(|e| e.to_string())?;
        match &result {
            Ok(()) => file_transfer::mark_success(
                &conn,
                transfer_id,
                ended_at,
                duration_ms,
                average_speed_bps,
            ),
            Err(err) => file_transfer::mark_failed(
                &conn,
                transfer_id,
                ended_at,
                duration_ms,
                average_speed_bps,
                err,
            ),
        }
        .map_err(|e| e.to_string())?
    };
    settle_terminal_result(result, changed, |outcome| match outcome {
        Ok(()) => emit_progress(
            app,
            transfer_id,
            direction,
            total_bytes,
            total_bytes,
            average_speed_bps,
            FileTransferStatus::Success,
            None,
        ),
        Err(err) => emit_progress(
            app,
            transfer_id,
            direction,
            0,
            total_bytes,
            0,
            FileTransferStatus::Failed,
            Some(err.clone()),
        ),
    })
}

fn emit_running_progress(
    app: &AppHandle,
    transfer_id: &str,
    direction: FileTransferDirection,
    bytes_transferred: u64,
    total_bytes: u64,
    started: Instant,
) {
    let elapsed_ms = started.elapsed().as_millis().max(1) as u64;
    let speed_bps = bytes_transferred.saturating_mul(1000) / elapsed_ms;
    emit_progress(
        app,
        transfer_id,
        direction,
        bytes_transferred,
        total_bytes,
        speed_bps,
        FileTransferStatus::Running,
        None,
    );
}

fn emit_progress(
    app: &AppHandle,
    transfer_id: &str,
    direction: FileTransferDirection,
    bytes_transferred: u64,
    total_bytes: u64,
    speed_bps: u64,
    status: FileTransferStatus,
    message: Option<String>,
) {
    let payload = build_progress_payload(
        transfer_id,
        direction,
        bytes_transferred,
        total_bytes,
        speed_bps,
        status,
        message,
    );
    let _ = app.emit(FILE_TRANSFER_PROGRESS_EVENT, payload);
}

fn build_progress_payload(
    transfer_id: &str,
    direction: FileTransferDirection,
    bytes_transferred: u64,
    total_bytes: u64,
    speed_bps: u64,
    status: FileTransferStatus,
    message: Option<String>,
) -> FileTransferProgressPayload {
    let progress = if total_bytes == 0 {
        if matches!(status, FileTransferStatus::Success) {
            100.0
        } else {
            0.0
        }
    } else {
        ((bytes_transferred.min(total_bytes) as f64 / total_bytes as f64) * 100.0).clamp(0.0, 100.0)
    };
    FileTransferProgressPayload {
        transfer_id: transfer_id.to_string(),
        direction,
        bytes_transferred: bytes_transferred.min(total_bytes),
        total_bytes,
        speed_bps,
        progress,
        status,
        message,
    }
}

fn list_local_dir(dir: PathBuf) -> Result<LocalDirSnapshot, String> {
    let canonical = dir
        .canonicalize()
        .map_err(|e| format!("无法打开本地目录: {e}"))?;
    if !canonical.is_dir() {
        return Err("本地路径不是目录".to_string());
    }

    let mut entries = Vec::new();
    let read_dir = std::fs::read_dir(&canonical).map_err(|e| format!("读取本地目录失败: {e}"))?;
    for item in read_dir {
        let item = item.map_err(|e| format!("读取本地目录项失败: {e}"))?;
        let path = item.path();
        let metadata = match item.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let name = item.file_name().to_string_lossy().to_string();
        if name.is_empty() {
            continue;
        }
        let modified_at = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs() as i64);
        entries.push(LocalFileEntry {
            name,
            path: path.to_string_lossy().to_string(),
            is_directory: metadata.is_dir(),
            size: if metadata.is_file() {
                Some(metadata.len())
            } else {
                None
            },
            modified_at,
        });
    }
    entries.sort_by(|a, b| {
        b.is_directory
            .cmp(&a.is_directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(LocalDirSnapshot {
        cwd: canonical.to_string_lossy().to_string(),
        parent: canonical.parent().map(|p| p.to_string_lossy().to_string()),
        entries,
    })
}

fn default_local_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

fn validate_transfer_id(id: &str) -> Result<(), String> {
    if id.trim().is_empty() || id.contains('\0') || id.contains('\n') {
        return Err("无效的传输任务 ID".to_string());
    }
    Ok(())
}

fn split_remote_file_path(remote_path: &str) -> Result<(String, String), String> {
    let path = validate_remote_abs_path_for_exec(remote_path)?;
    let (dir, name) = path
        .rsplit_once('/')
        .ok_or_else(|| "无效的远程文件路径".to_string())?;
    if dir.is_empty() || name.is_empty() {
        return Err("无效的远程文件路径".to_string());
    }
    Ok((dir.to_string(), name.to_string()))
}

fn validate_local_download_target(path: &Path, overwrite: bool) -> Result<(), String> {
    let link_metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Windows 也可能把普通文件下的子路径报告为 NotFound，需确认父目录有效。
            let parent = path
                .parent()
                .ok_or_else(|| "无效的本地目标路径".to_string())?;
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            if !parent.is_dir() {
                return Err("本地保存路径不是可访问的目录".to_string());
            }
            return Ok(());
        }
        Err(_) => return Err("无法读取本地目标信息".to_string()),
    };
    let metadata = if link_metadata.file_type().is_symlink() {
        std::fs::metadata(path).map_err(|_| "本地目标符号链接无效或不可访问".to_string())?
    } else {
        link_metadata
    };
    if !metadata.is_file() {
        return Err("本地目标不是普通文件".to_string());
    }
    if !overwrite {
        return Err("本地已存在同名文件，请确认覆盖后重试".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn authorize_request(
        direction: FileTransferDirection,
        dir: &Path,
        names: &[&str],
    ) -> FileTransferAuthorizeLocalRequest {
        FileTransferAuthorizeLocalRequest {
            direction,
            local_dir: dir.to_string_lossy().into_owned(),
            file_names: names.iter().map(|name| (*name).to_string()).collect(),
        }
    }

    #[test]
    fn upload_authorization_lists_only_ungranted_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        std::fs::write(dir.path().join("b.txt"), "b").unwrap();
        let grants = LocalPathGrants::default();
        grants.grant_read_file(&dir.path().join("a.txt")).unwrap();
        let request = authorize_request(
            FileTransferDirection::Upload,
            dir.path(),
            &["a.txt", "b.txt"],
        );
        let LocalAuthorization::Upload(pending) =
            pending_local_authorization(&grants, &request).unwrap()
        else {
            panic!("expected pending upload");
        };
        assert_eq!(pending.len(), 1);
        assert!(pending[0].ends_with("b.txt"));
        grants.grant_read_file(&pending[0]).unwrap();
        assert!(matches!(
            pending_local_authorization(&grants, &request).unwrap(),
            LocalAuthorization::Granted
        ));
        for bad in [&["../a.txt"][..], &[][..], &["missing.txt"][..]] {
            let request = authorize_request(FileTransferDirection::Upload, dir.path(), bad);
            assert!(pending_local_authorization(&grants, &request).is_err());
        }
    }

    #[test]
    fn download_authorization_requires_directory_grant() {
        let dir = tempfile::tempdir().unwrap();
        let grants = LocalPathGrants::default();
        let request = authorize_request(FileTransferDirection::Download, dir.path(), &[]);
        assert!(matches!(
            pending_local_authorization(&grants, &request).unwrap(),
            LocalAuthorization::Download(_)
        ));
        grants.grant_write_dir_exact(dir.path()).unwrap();
        assert!(matches!(
            pending_local_authorization(&grants, &request).unwrap(),
            LocalAuthorization::Granted
        ));
    }

    #[test]
    fn upload_confirmation_message_truncates_long_lists() {
        let paths: Vec<PathBuf> = (0..12)
            .map(|i| PathBuf::from(format!("/tmp/{i}")))
            .collect();
        let message = upload_confirmation_message(&paths);
        assert!(message.contains("/tmp/9"));
        assert!(!message.contains("/tmp/10"));
        assert!(message.contains("共 12 个文件"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn file_transfer_list_local_dir_does_not_block_runtime() {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker = tokio::spawn(run_local_directory_task(move || {
            let _ = entered_tx.send(());
            // 超时仅作测试失败时的安全网；正常由异步运行时释放。
            release_rx
                .recv_timeout(Duration::from_secs(2))
                .map_err(|e| e.to_string())?;
            Ok(())
        }));
        tokio::time::timeout(Duration::from_millis(500), entered_rx)
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(release_tx.send(()).is_ok(), "目录扫描阻塞了运行时");
        assert!(worker.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn file_transfer_list_local_dir_keeps_sorting_and_errors() {
        let root = std::env::temp_dir().join(format!("sshx-list-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("z-dir")).unwrap();
        std::fs::write(root.join("b.txt"), b"abc").unwrap();
        std::fs::write(root.join("A.txt"), b"a").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("missing"), root.join("dangling")).unwrap();
        let expected = list_local_dir(root.clone()).unwrap();
        let result = file_transfer_list_local_dir(FileTransferListLocalDirRequest {
            path: Some(root.to_string_lossy().to_string()),
        })
        .await
        .unwrap();
        assert_eq!(
            result.entries.iter().map(|e| &e.name).collect::<Vec<_>>(),
            expected.entries.iter().map(|e| &e.name).collect::<Vec<_>>()
        );
        assert_eq!(result.entries[0].name, "z-dir");
        assert_eq!(result.entries[1].name, "A.txt");
        assert_eq!(result.entries[2].size, Some(3));
        assert!(
            file_transfer_list_local_dir(FileTransferListLocalDirRequest {
                path: Some(root.join("missing").to_string_lossy().to_string()),
            })
            .await
            .unwrap_err()
            .contains("无法打开本地目录")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn short_transfer_can_report_success_after_running_is_throttled() {
        let start = Instant::now();
        let mut gate = ProgressGate::new(Duration::from_millis(100));
        assert!(gate.should_emit_running(start));
        assert!(!gate.should_emit_running(start + Duration::from_millis(50)));

        let terminal = build_progress_payload(
            "short",
            FileTransferDirection::Upload,
            5,
            5,
            100,
            FileTransferStatus::Success,
            None,
        );
        assert!(matches!(terminal.status, FileTransferStatus::Success));
        assert_eq!(terminal.progress, 100.0);
        assert_eq!(terminal.bytes_transferred, 5);
    }

    #[test]
    fn zero_byte_success_reports_complete() {
        let terminal = build_progress_payload(
            "empty",
            FileTransferDirection::Download,
            0,
            0,
            0,
            FileTransferStatus::Success,
            None,
        );
        assert!(matches!(terminal.status, FileTransferStatus::Success));
        assert_eq!(terminal.progress, 100.0);
        assert_eq!(terminal.bytes_transferred, 0);
    }

    #[test]
    fn cancelled_transfer_failure_preserves_error_message() {
        let terminal = build_progress_payload(
            "cancelled",
            FileTransferDirection::Download,
            0,
            100,
            0,
            FileTransferStatus::Failed,
            Some("用户取消传输".to_string()),
        );
        assert!(matches!(terminal.status, FileTransferStatus::Failed));
        assert_eq!(terminal.progress, 0.0);
        assert_eq!(terminal.message.as_deref(), Some("用户取消传输"));
    }

    #[test]
    fn duplicate_terminal_suppresses_event_but_preserves_transfer_error() {
        let mut emitted = 0;
        let error = "传输已中断".to_string();
        let result = settle_terminal_result(Err(error.clone()), false, |_| emitted += 1);
        assert_eq!(result, Err(error.clone()));
        assert_eq!(emitted, 0);

        let result = settle_terminal_result(Err(error.clone()), true, |_| emitted += 1);
        assert_eq!(result, Err(error));
        assert_eq!(emitted, 1);
        assert!(settle_terminal_result(Ok(()), false, |_| emitted += 1).is_ok());
        assert_eq!(emitted, 1);
    }

    #[test]
    fn split_remote_file_path_rejects_relative_and_root() {
        assert!(split_remote_file_path("relative.txt").is_err());
        assert!(split_remote_file_path("/").is_err());
        assert_eq!(
            split_remote_file_path("/home/u/a.txt").unwrap(),
            ("/home/u".to_string(), "a.txt".to_string())
        );
    }

    #[test]
    fn download_target_requires_real_missing_or_regular_file() {
        let root =
            std::env::temp_dir().join(format!("sshx-download-target-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let absent = root.join("absent");
        assert!(validate_local_download_target(&absent, false).is_ok());
        let regular = root.join("regular");
        std::fs::write(&regular, b"old").unwrap();
        assert!(validate_local_download_target(&regular, false).is_err());
        assert!(validate_local_download_target(&regular, true).is_ok());
        let directory = root.join("directory");
        std::fs::create_dir(&directory).unwrap();
        assert!(validate_local_download_target(&directory, true).is_err());
        // 普通文件下的子路径不可作为下载目标，无论平台返回哪种错误。
        assert!(validate_local_download_target(&regular.join("child"), true).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn download_target_requires_existing_parent_directory() {
        let root =
            std::env::temp_dir().join(format!("sshx-download-parent-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let regular = root.join("regular");
        std::fs::write(&regular, b"old").unwrap();
        for overwrite in [false, true] {
            assert!(validate_local_download_target(&root.join("new"), overwrite).is_ok());
            assert!(
                validate_local_download_target(&root.join("missing/child"), overwrite).is_err()
            );
            assert!(validate_local_download_target(&regular.join("child"), overwrite).is_err());
            assert!(
                validate_local_download_target(&regular.join("missing/child"), overwrite).is_err()
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn download_target_accepts_missing_file_in_current_directory() {
        let relative = PathBuf::from(format!("sshx-download-relative-{}", uuid::Uuid::new_v4()));
        assert!(validate_local_download_target(&relative, false).is_ok());
        assert!(validate_local_download_target(&relative, true).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn download_target_preserves_valid_symlink_but_rejects_broken_symlink() {
        use std::os::unix::fs::symlink;
        let root =
            std::env::temp_dir().join(format!("sshx-download-link-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let regular = root.join("regular");
        std::fs::write(&regular, b"old").unwrap();
        let valid = root.join("valid-link");
        symlink(&regular, &valid).unwrap();
        assert!(validate_local_download_target(&valid, false).is_err());
        assert!(validate_local_download_target(&valid, true).is_ok());
        let broken = root.join("broken-link");
        symlink(root.join("missing-outside"), &broken).unwrap();
        assert!(validate_local_download_target(&broken, false).is_err());
        assert!(validate_local_download_target(&broken, true).is_err());
        let directory_link = root.join("directory-link");
        symlink(&root, &directory_link).unwrap();
        assert!(validate_local_download_target(&directory_link.join("new"), false).is_ok());
        assert!(validate_local_download_target(&directory_link.join("new"), true).is_ok());
        assert!(validate_local_download_target(&broken.join("child"), false).is_err());
        assert!(validate_local_download_target(&broken.join("child"), true).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn transfer_cancellation_manager_marks_registered_transfer_cancelled() {
        let manager = TransferCancellationManager::new();
        let token = manager.register("transfer-1").unwrap();

        assert!(!token.is_cancelled());
        assert!(manager.cancel("transfer-1").unwrap());
        assert!(token.is_cancelled());

        manager.unregister("transfer-1").unwrap();
        assert!(!manager.cancel("transfer-1").unwrap());
    }

    #[test]
    fn transfer_cancellation_manager_rejects_duplicate_running_transfer() {
        let manager = TransferCancellationManager::new();
        let token = manager.register("transfer-1").unwrap();

        assert!(manager.register("transfer-1").is_err());
        assert!(manager.cancel("transfer-1").unwrap());
        assert!(token.is_cancelled(), "重复注册不能替换原任务的取消令牌");
    }

    #[test]
    fn transfer_cancellation_manager_isolates_ids_and_reused_id() {
        let manager = TransferCancellationManager::new();
        let first = manager.register("transfer-a").unwrap();
        let other = manager.register("transfer-b").unwrap();

        assert!(manager.cancel("transfer-a").unwrap());
        assert!(manager.cancel("transfer-a").unwrap());
        assert!(first.is_cancelled());
        assert!(!other.is_cancelled(), "取消 transfer-a 不得影响 transfer-b");

        manager.unregister("transfer-a").unwrap();
        manager.unregister("transfer-a").unwrap();
        assert!(!manager.cancel("transfer-a").unwrap());
        let replacement = manager.register("transfer-a").unwrap();
        assert!(!replacement.is_cancelled(), "重新注册必须使用新令牌");
        assert!(first.is_cancelled(), "旧令牌不能被重置");
        assert!(manager.cancel("transfer-a").unwrap());
        assert!(replacement.is_cancelled());
        assert!(!other.is_cancelled(), "重用 ID 后仍不得影响其他任务");
    }

    #[tokio::test]
    async fn scoped_transfer_keeps_cancellation_during_preflight_and_unregisters_on_exit() {
        let manager = TransferCancellationManager::new();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
        let transfer = manager.register_scoped("preflight").unwrap();
        {
            let preflight = async {
                entered_tx.send(()).unwrap();
                resume_rx.await.unwrap();
                transfer.check_cancelled()
            };
            tokio::pin!(preflight);
            tokio::select! {
                result = &mut preflight => panic!("预检不应提前结束: {result:?}"),
                result = entered_rx => result.unwrap(),
            }
            assert!(manager.cancel("preflight").unwrap());
            resume_tx.send(()).unwrap();
            assert_eq!(preflight.await.unwrap_err(), "传输已中断");
        }
        drop(transfer);
        assert!(!manager.cancel("preflight").unwrap());
    }

    #[test]
    fn scoped_transfer_unregisters_after_early_error() {
        let manager = TransferCancellationManager::new();
        let result = (|| -> Result<(), String> {
            let _transfer = manager.register_scoped("invalid-path")?;
            Err("本地路径不是已存在的文件".into())
        })();
        assert!(result.is_err());
        assert!(!manager.cancel("invalid-path").unwrap());
    }

    #[test]
    fn transfer_history_keeps_separate_terminal_rows_for_ids() {
        let conn = crate::terminal::db::create_test_db();
        conn.execute(
            "INSERT INTO connections (
                id, name, host, port, username, auth_type, created_at, updated_at
            ) VALUES ('c1', 'Conn', 'example.com', 22, 'user', 'password', 1, 1)",
            [],
        )
        .unwrap();
        let item = |id: &str, started_at| file_transfer::NewTransferHistory {
            id: id.to_string(),
            connection_id: "c1".to_string(),
            direction: FileTransferDirection::Download,
            local_path: "/tmp/file.bin".to_string(),
            local_dir: "/tmp".to_string(),
            remote_path: "/remote/file.bin".to_string(),
            remote_dir: "/remote".to_string(),
            file_name: "file.bin".to_string(),
            total_bytes: 128,
            started_at,
        };
        file_transfer::insert_running(&conn, &item("cancelled", 10)).unwrap();
        file_transfer::insert_running(&conn, &item("completed", 11)).unwrap();
        file_transfer::insert_running(&conn, &item("still-running", 12)).unwrap();

        file_transfer::mark_failed(&conn, "cancelled", 20, 10, 0, "传输已中断").unwrap();
        file_transfer::mark_success(&conn, "completed", 21, 10, 12_800).unwrap();
        assert!(
            file_transfer::insert_running(&conn, &item("cancelled", 13)).is_err(),
            "已完成的 ID 不能再插入第二条历史"
        );

        // 一次查询核对所有 ID 的终态；不在任务遍历中查询 SQL。
        let history = file_transfer::list_for_connection(&conn, "c1", 10).unwrap();
        assert_eq!(history.len(), 3);
        let cancelled = history.iter().find(|row| row.id == "cancelled").unwrap();
        assert!(matches!(cancelled.status, FileTransferStatus::Failed));
        assert_eq!(cancelled.error_message.as_deref(), Some("传输已中断"));
        assert_eq!(cancelled.ended_at, Some(20));
        let completed = history.iter().find(|row| row.id == "completed").unwrap();
        assert!(matches!(completed.status, FileTransferStatus::Success));
        assert_eq!(completed.error_message, None);
        assert_eq!(completed.ended_at, Some(21));
        let untouched = history
            .iter()
            .find(|row| row.id == "still-running")
            .unwrap();
        assert!(matches!(untouched.status, FileTransferStatus::Running));
        assert_eq!(untouched.ended_at, None);
    }
}
