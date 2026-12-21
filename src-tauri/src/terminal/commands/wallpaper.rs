//! 终端壁纸存放在应用数据目录下的专用文件夹，资源协议只对该文件夹开放，
//! 前端无法借 `convertFileSrc` 读取其他本机文件。
use crate::terminal::db::Database;
use rusqlite::{Connection, OptionalExtension};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

/// 必须与 `tauri.conf.json` 中 `assetProtocol.scope` 的目录保持一致。
const WALLPAPER_DIR: &str = "terminal-wallpapers";
const MAX_WALLPAPER_BYTES: u64 = 50 * 1024 * 1024;
const SETTING_KEY: &str = "terminal_dynamic_wallpaper_path";

fn wallpaper_dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|_| "无法定位应用数据目录")?
        .join(WALLPAPER_DIR))
}

/// 按文件头判定图片类型，扩展名由内容决定，避免把任意文件伪装成壁纸。
fn image_extension(header: &[u8]) -> Option<&'static str> {
    if header.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if header.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if header.starts_with(b"GIF87a") || header.starts_with(b"GIF89a") {
        Some("gif")
    } else if header.len() >= 12 && header.starts_with(b"RIFF") && &header[8..12] == b"WEBP" {
        Some("webp")
    } else if header.starts_with(b"BM") {
        Some("bmp")
    } else {
        None
    }
}

/// 校验并复制图片到壁纸目录，返回新路径。
fn import_wallpaper(source: &Path, dir: &Path) -> Result<PathBuf, String> {
    let metadata = fs::metadata(source).map_err(|e| format!("读取壁纸失败：{e}"))?;
    if !metadata.is_file() || metadata.len() > MAX_WALLPAPER_BYTES {
        return Err("壁纸必须是 50 MB 以内的图片文件".into());
    }
    let mut header = [0u8; 12];
    let read = fs::File::open(source)
        .and_then(|mut file| file.read(&mut header))
        .map_err(|e| format!("读取壁纸失败：{e}"))?;
    let extension = image_extension(&header[..read]).ok_or("不支持的图片格式")?;
    fs::create_dir_all(dir).map_err(|e| format!("创建壁纸目录失败：{e}"))?;
    let target = dir.join(format!("wallpaper-{}.{extension}", uuid::Uuid::new_v4()));
    fs::copy(source, &target).map_err(|e| format!("复制壁纸失败：{e}"))?;
    Ok(target)
}

/// 删除壁纸目录中当前设置以外的旧文件。
fn remove_stale(dir: &Path, keep: &str) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && path.to_string_lossy() != keep {
            let _ = fs::remove_file(path);
        }
    }
}

fn read_setting(conn: &Connection) -> String {
    conn.query_row(
        "SELECT value FROM settings WHERE key = ?1",
        [SETTING_KEY],
        |row| row.get(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or_default()
}

/// 启动时把旧版本保存在任意位置的壁纸迁入专用目录，并清理不再使用的副本。
fn migrate(conn: &Connection, dir: &Path) {
    let current = read_setting(conn);
    let mut keep = current.clone();
    if !current.is_empty() && !Path::new(&current).starts_with(dir) {
        if let Ok(copied) = import_wallpaper(Path::new(&current), dir) {
            let copied = copied.to_string_lossy().into_owned();
            if conn
                .execute(
                    "UPDATE settings SET value = ?1 WHERE key = ?2",
                    [&copied, SETTING_KEY],
                )
                .is_ok()
            {
                keep = copied;
            }
        }
    }
    remove_stale(dir, &keep);
}

pub(crate) fn migrate_legacy_wallpaper(app: &AppHandle) {
    let (Ok(dir), Some(db)) = (wallpaper_dir(app), app.try_state::<Database>()) else {
        return;
    };
    let Ok(conn) = db.0.lock() else {
        return;
    };
    migrate(&conn, &dir);
}

/// 弹出图片选择框，把选中的图片复制进壁纸目录；用户取消时返回 `None`。
/// 旧壁纸留到下一次启动再清理，避免新设置保存失败时丢失当前壁纸。
#[tauri::command]
pub async fn pick_terminal_wallpaper(app: AppHandle) -> Result<Option<String>, String> {
    let dir = wallpaper_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = app
            .dialog()
            .file()
            .add_filter("Image", &["png", "jpg", "jpeg", "webp", "gif", "bmp"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let source = path.into_path().map_err(|e| e.to_string())?;
        Ok(Some(
            import_wallpaper(&source, &dir)?
                .to_string_lossy()
                .into_owned(),
        ))
    })
    .await
    .map_err(|_| "选择壁纸被中断".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_images_by_content() {
        assert_eq!(image_extension(b"\x89PNG\r\n\x1a\nxxxx"), Some("png"));
        assert_eq!(image_extension(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(image_extension(b"RIFF\0\0\0\0WEBP"), Some("webp"));
        assert_eq!(image_extension(b"-----BEGIN OPENSSH"), None);
    }

    #[test]
    fn migrates_legacy_wallpaper_and_rejects_non_images() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(WALLPAPER_DIR);
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();

        let secret = tmp.path().join("id_rsa");
        fs::write(&secret, "-----BEGIN OPENSSH PRIVATE KEY-----").unwrap();
        conn.execute(
            "INSERT INTO settings VALUES (?1, ?2)",
            [SETTING_KEY, &secret.to_string_lossy()],
        )
        .unwrap();
        migrate(&conn, &dir);
        assert_eq!(read_setting(&conn), secret.to_string_lossy());
        assert!(fs::read_dir(&dir).map_or(true, |mut d| d.next().is_none()));

        let image = tmp.path().join("bg.png");
        fs::write(&image, b"\x89PNG\r\n\x1a\nrest").unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("stale.png"), b"old").unwrap();
        conn.execute("UPDATE settings SET value = ?1", [&image.to_string_lossy()])
            .unwrap();
        migrate(&conn, &dir);
        let migrated = read_setting(&conn);
        assert!(Path::new(&migrated).starts_with(&dir));
        assert!(migrated.ends_with(".png"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
}
