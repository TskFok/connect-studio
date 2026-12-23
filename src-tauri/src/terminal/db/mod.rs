pub mod connection;
pub(crate) mod credentials;
pub mod file_transfer;
pub mod group;
pub mod migration;

use parking_lot::Mutex;
use rusqlite::Connection;
use std::path::Path;

use crate::master_key::MasterKeyProvider;

pub struct Database(pub Mutex<Connection>);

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
