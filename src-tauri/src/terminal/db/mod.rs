pub mod connection;
pub(crate) mod credentials;
pub mod file_transfer;
pub mod group;
pub mod migration;

use parking_lot::Mutex;
use rusqlite::Connection;
use std::path::Path;
use tauri::{AppHandle, Manager, Runtime, State};

use crate::master_key::MasterKeyProvider;

pub struct Database(pub Mutex<Connection>);

/// 终端工作台启动失败时，其他工作台读取 SSH 主机统一给出的原因，可直接展示给用户。
pub(crate) const DATABASE_UNAVAILABLE: &str =
    "终端工作台未能启动，无法读取 SSH 主机。请解决启动问题并重新启动后再试。";

/// 取终端库。终端工作台启动失败时终端库没有登记，供其他工作台调用的入口须经此处取用，
/// 不能用 `State<Database>` 参数，否则前端只会收到 Tauri 的英文技术错误。
pub(crate) fn require_database<R: Runtime>(
    app: &AppHandle<R>,
) -> Result<State<'_, Database>, &'static str> {
    app.try_state().ok_or(DATABASE_UNAVAILABLE)
}

pub fn open_database(
    app_dir: &Path,
    master_key: &MasterKeyProvider,
) -> Result<Connection, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(app_dir).map_err(|e| format!("创建应用数据目录失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(app_dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("设置应用数据目录权限失败: {e}"))?;
    }
    let db_path = app_dir.join("terminal.db");

    let conn = Connection::open(&db_path).map_err(|e| format!("打开终端数据库失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&db_path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("设置终端数据库权限失败: {e}"))?;
    }
    conn.busy_timeout(std::time::Duration::from_secs(30))?;
    migration::run_migrations(&conn).map_err(|e| format!("初始化终端数据库失败: {e}"))?;
    credentials::initialize(&conn, master_key)?;
    Ok(conn)
}

#[cfg(test)]
pub fn create_test_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    migration::run_migrations(&conn).unwrap();
    credentials::initialize_test(&conn);
    conn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unregistered_database_reports_reason_instead_of_empty() {
        let app = tauri::test::mock_app();
        assert_eq!(
            require_database(app.handle()).err(),
            Some(DATABASE_UNAVAILABLE)
        );

        app.manage(Database(Mutex::new(create_test_db())));
        let db = require_database(app.handle()).unwrap();
        assert!(connection::list_summaries(&db.0.lock()).unwrap().is_empty());
    }
}
