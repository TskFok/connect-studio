use crate::shared::local_paths::LocalPathGrants;
use crate::terminal::models::{RemoteDirSnapshot, SftpSessionIdRequest, SftpTransferRequest};
use crate::terminal::ssh::manager::SessionManager;
use tauri::State;

#[tauri::command]
pub async fn sftp_get_remote_pwd(
    manager: State<'_, SessionManager>,
    request: SftpSessionIdRequest,
) -> Result<String, String> {
    manager.sftp_get_remote_pwd(&request.session_id).await
}

#[tauri::command]
pub async fn sftp_list_remote_dir(
    manager: State<'_, SessionManager>,
    request: SftpSessionIdRequest,
) -> Result<RemoteDirSnapshot, String> {
    manager.sftp_list_remote_dir(&request.session_id).await
}

#[tauri::command]
pub async fn sftp_upload(
    manager: State<'_, SessionManager>,
    grants: State<'_, LocalPathGrants>,
    request: SftpTransferRequest,
) -> Result<(), String> {
    // 只上传经 `local_pick_open_file` 选择的文件。
    let local = grants.require_read_file(&request.local_path)?;
    if !local.is_file() {
        return Err("本地路径不是已存在的文件".to_string());
    }
    manager
        .sftp_upload(
            &request.session_id,
            &request.remote_base_dir,
            &request.remote_name,
            &local,
        )
        .await
}

#[tauri::command]
pub async fn sftp_download(
    manager: State<'_, SessionManager>,
    grants: State<'_, LocalPathGrants>,
    request: SftpTransferRequest,
) -> Result<(), String> {
    // 只写入经 `local_pick_save_path` 选择的路径；授权规范化时已确认父目录存在。
    let local = grants.take_save_file(&request.local_path)?;
    manager
        .sftp_download(
            &request.session_id,
            &request.remote_base_dir,
            &request.remote_name,
            &local,
        )
        .await
}
