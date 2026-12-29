//! 私密文件读写。两组操作的保护方式不同，不能互相替换：
//!
//! | | `store`：应用自己的数据文件 | `open`：日志、任务文件与导出文件 |
//! | --- | --- | --- |
//! | Unix 权限 | 按路径设为 0600 / 0700 | 创建时即为 0600，再按已打开的句柄收紧 |
//! | macOS ACL | 清除，读写前都会重新收紧 | 不处理 |
//! | Windows ACL | 只允许所有者访问，不继承上级目录 | 不处理，沿用上级目录 |
//! | 写入 | 临时文件落盘后原子替换，并清理中断写入留下的临时文件 | 清空后写入或追加；导出由调用方用 `persist` 替换 |
//! | 符号链接 | 操作前检查，拒绝链接与非普通文件 | 打开时不跟随链接，再按句柄拒绝非普通文件，也不会阻塞在 FIFO 上；导出目标在创建临时文件前检查 |
//! | 文件锁 | 独立的锁文件；临时文件在写入期间加锁 | 无，由调用方负责 |
//! | 上级目录 | 自动创建 | 必须已存在 |
//!
//! `set_secure_dir_permissions` 与 `set_secure_file_permissions` 只调整 Unix 权限，并跟随符号链接。

#[cfg(target_os = "macos")]
mod macos_permissions;
mod open;
mod store;
#[cfg(windows)]
mod windows_permissions;

pub(crate) use open::{
    append_secure_file, create_secure_file, set_secure_dir_permissions,
    set_secure_file_permissions, stage_file_replacement,
};
pub(crate) use store::{
    lock_private_file, open_private_file, prepare_private_dir_and_files, read_private_file,
    write_private_file,
};

use std::path::Path;

/// 文件所在目录；只有文件名时为当前目录。
fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
