use crate::db_ws::util::secure_fs::stage_file_replacement;
use crate::shared::local_paths::blocking;
use std::io::Write;
use std::path::Path;
use tauri::AppHandle;

const TABLE_COLUMN_SETTINGS_FILE: &str = "table-column-settings.json";

/// 获取表列设置文件路径
fn get_table_column_settings_file(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    let data_dir = crate::db_ws::db_data_dir(app)?;
    Ok(data_dir.join(TABLE_COLUMN_SETTINGS_FILE))
}

/// 获取表列设置（zustand persist 格式的 JSON 字符串）
#[tauri::command]
pub async fn get_table_column_settings(app: AppHandle) -> Result<Option<String>, String> {
    blocking(move || read_settings(&get_table_column_settings_file(&app)?)).await
}

/// 保存表列设置。命令在线程池中执行，不保证先后；调用方须等上一次写入完成再发起下一次。
#[tauri::command]
pub async fn save_table_column_settings(app: AppHandle, value: String) -> Result<(), String> {
    blocking(move || write_settings(&get_table_column_settings_file(&app)?, &value)).await
}

/// 删除表列设置（用于 clearStorage）
#[tauri::command]
pub async fn delete_table_column_settings(app: AppHandle) -> Result<(), String> {
    blocking(move || {
        let file_path = get_table_column_settings_file(&app)?;
        if file_path.exists() {
            std::fs::remove_file(&file_path).map_err(|e| format!("删除列设置失败: {}", e))?;
        }
        Ok(())
    })
    .await
}

fn read_settings(file_path: &Path) -> Result<Option<String>, String> {
    if !file_path.exists() {
        return Ok(None);
    }

    let content =
        std::fs::read_to_string(file_path).map_err(|e| format!("读取列设置失败: {}", e))?;
    let content = content.trim();

    if content.is_empty() {
        return Ok(None);
    }

    Ok(Some(content.to_string()))
}

/// 整体替换设置文件：写入不再占用主线程，应用可能在写入中途退出，不能留下截断的内容。
fn write_settings(file_path: &Path, value: &str) -> Result<(), String> {
    let mut file =
        stage_file_replacement(file_path).map_err(|e| format!("写入列设置失败: {}", e))?;
    file.write_all(value.as_bytes())
        .map_err(|e| format!("写入列设置失败: {}", e))?;
    file.persist(file_path)
        .map_err(|e| format!("写入列设置失败: {}", e.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_file_name() {
        assert_eq!(TABLE_COLUMN_SETTINGS_FILE, "table-column-settings.json");
    }

    #[test]
    fn saved_settings_replace_the_previous_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(TABLE_COLUMN_SETTINGS_FILE);
        assert_eq!(read_settings(&path).unwrap(), None);

        write_settings(&path, "{\"settings\":{\"很长的旧内容\":1}}").unwrap();
        write_settings(&path, "{}").unwrap();

        assert_eq!(read_settings(&path).unwrap().as_deref(), Some("{}"));
        // 不残留临时文件。
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
