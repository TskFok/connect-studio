//! 滚动日志文件：当前文件为 `connect-studio.log`，历史文件为 `connect-studio.1.log` 起，数字越大越旧。
//!
//! 每次写入都重新打开文件。日志量很小，这样不必维护句柄：多个应用实例同时运行，
//! 或日志在运行期间被用户删除、被其他实例滚动时，都会写入当前文件。

use crate::db_ws::util::secure_fs::{
    append_secure_file, create_secure_file, set_secure_dir_permissions,
};
use parking_lot::ReentrantMutex;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// 单个文件上限与文件总数（含当前文件），总占用不超过 10 MiB。
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_FILES: usize = 5;

pub(super) struct RollingFile {
    dir: PathBuf,
    max_file_bytes: u64,
    max_files: usize,
    /// 可重入：持锁线程发生 panic 时，panic 钩子仍要在同一线程写入。
    lock: ReentrantMutex<()>,
}

impl RollingFile {
    pub(super) fn new(dir: PathBuf) -> Self {
        Self::with_limits(dir, MAX_FILE_BYTES, MAX_FILES)
    }

    fn with_limits(dir: PathBuf, max_file_bytes: u64, max_files: usize) -> Self {
        Self {
            dir,
            max_file_bytes,
            max_files,
            lock: ReentrantMutex::new(()),
        }
    }

    #[cfg(test)]
    pub(super) fn with_lock(&self, body: impl FnOnce()) {
        let _guard = self.lock.lock();
        body();
    }

    pub(super) fn dir(&self) -> &Path {
        &self.dir
    }

    /// 创建仅当前用户可访问的日志目录；已存在时收紧权限。
    pub(super) fn ensure_dir(&self) -> Result<(), String> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&self.dir)
            .map_err(|error| format!("无法创建日志目录 {}：{error}", self.dir.display()))?;
        set_secure_dir_permissions(&self.dir)
    }

    /// 追加一条日志，超出大小时先滚动。失败时直接丢弃：日志不能影响业务，也不能再记日志。
    /// `sync` 要求返回前落到磁盘，用于进程可能随即终止的场景。
    pub(super) fn append(&self, entry: &str, sync: bool) {
        let _guard = self.lock.lock();
        let _ = self.try_append(entry.as_bytes(), sync);
    }

    fn try_append(&self, entry: &[u8], sync: bool) -> Result<(), String> {
        let mut file = self.open_current()?;
        let size = file.metadata().map_err(|error| error.to_string())?.len();
        if size > 0 && size + entry.len() as u64 > self.max_file_bytes {
            drop(file);
            self.rotate()?;
            file = self.open_current()?;
        }
        file.write_all(entry).map_err(|error| error.to_string())?;
        if sync {
            file.sync_all().map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    fn open_current(&self) -> Result<fs::File, String> {
        append_secure_file(&self.path(0)).or_else(|_| {
            // 目录可能尚未创建，或在运行期间被删除。
            self.ensure_dir()?;
            append_secure_file(&self.path(0))
        })
    }

    fn rotate(&self) -> Result<(), String> {
        let oldest = self.max_files.saturating_sub(1);
        let mut moved = false;
        for index in (0..oldest).rev() {
            moved = fs::rename(self.path(index), self.path(index + 1)).is_ok();
        }
        // 当前文件无法改名（如 Windows 上被其他程序占用）时清空它，保证总占用有上限。
        if !moved {
            create_secure_file(&self.path(0))?;
        }
        Ok(())
    }

    fn path(&self, index: usize) -> PathBuf {
        self.dir.join(match index {
            0 => "connect-studio.log".to_owned(),
            _ => format!("connect-studio.{index}.log"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(file: &RollingFile, index: usize) -> String {
        fs::read_to_string(file.path(index)).unwrap_or_default()
    }

    #[test]
    fn rotation_keeps_newest_entries_within_total_limit() {
        let temp = tempfile::tempdir().unwrap();
        let file = RollingFile::with_limits(temp.path().join("logs"), 100, 3);
        for index in 0..200 {
            file.append(&format!("entry-{index:03}\n"), false);
            let sizes: Vec<u64> = fs::read_dir(file.dir())
                .unwrap()
                .map(|entry| entry.unwrap().metadata().unwrap().len())
                .collect();
            assert!(sizes.len() <= 3, "文件数超限: {sizes:?}");
            assert!(sizes.iter().all(|size| *size <= 100), "{sizes:?}");
        }
        // 每个文件容纳 10 条；最新的在当前文件，历史文件依次更旧，期间没有丢失或重复。
        let kept: String = (0..3).rev().map(|index| read(&file, index)).collect();
        let expected: String = (170..200).map(|i| format!("entry-{i:03}\n")).collect();
        assert_eq!(kept, expected);
    }

    #[test]
    fn default_limits_cap_total_size() {
        assert_eq!(MAX_FILE_BYTES * MAX_FILES as u64, 10 * 1024 * 1024);
        assert!(super::super::MAX_MESSAGE_BYTES as u64 * 2 < MAX_FILE_BYTES);
    }

    #[test]
    fn current_file_is_truncated_when_it_cannot_be_renamed() {
        let temp = tempfile::tempdir().unwrap();
        let file = RollingFile::with_limits(temp.path().to_owned(), 20, 2);
        // 目标位置是非空目录，改名必然失败。
        fs::create_dir_all(file.path(1).join("occupied")).unwrap();
        file.append("0123456789abcdef\n", false);
        file.append("next\n", false);
        assert_eq!(read(&file, 0), "next\n");
    }

    #[test]
    fn deleted_directory_is_recreated() {
        let temp = tempfile::tempdir().unwrap();
        let file = RollingFile::new(temp.path().join("logs"));
        file.append("before\n", false);
        fs::remove_dir_all(file.dir()).unwrap();
        file.append("after\n", true);
        assert_eq!(read(&file, 0), "after\n");
    }

    #[test]
    fn write_failure_is_ignored() {
        let temp = tempfile::tempdir().unwrap();
        let blocker = temp.path().join("not-a-directory");
        fs::write(&blocker, "原内容").unwrap();
        for dir in [blocker.clone(), blocker.join("logs")] {
            let file = RollingFile::new(dir);
            file.append("丢弃\n", false);
            file.append("丢弃\n", true);
            assert!(file.ensure_dir().is_err());
        }
        assert_eq!(fs::read_to_string(&blocker).unwrap(), "原内容");
    }

    #[test]
    fn concurrent_writes_keep_entries_intact() {
        let temp = tempfile::tempdir().unwrap();
        let file = RollingFile::with_limits(temp.path().to_owned(), 64 * 1024, 2);
        std::thread::scope(|scope| {
            for thread in 0..4 {
                let file = &file;
                scope.spawn(move || {
                    for index in 0..50 {
                        file.append(&format!("{thread}-{index}\n"), false);
                    }
                });
            }
        });
        let mut lines: Vec<String> = read(&file, 0).lines().map(str::to_owned).collect();
        lines.sort();
        let mut expected: Vec<String> = (0..4)
            .flat_map(|thread| (0..50).map(move |index| format!("{thread}-{index}")))
            .collect();
        expected.sort();
        assert_eq!(lines, expected);
    }

    #[cfg(unix)]
    #[test]
    fn directory_and_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let set = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };

        let temp = tempfile::tempdir().unwrap();
        let file = RollingFile::with_limits(temp.path().join("a/logs"), 10, 2);
        file.append("123456789\n", false);
        file.append("123456789\n", false);
        assert_eq!(mode(file.dir()), 0o700);
        assert_eq!(mode(&file.path(0)), 0o600);
        assert_eq!(mode(&file.path(1)), 0o600);

        // 已存在且权限过宽时收紧。
        set(file.dir(), 0o755);
        set(&file.path(0), 0o644);
        file.ensure_dir().unwrap();
        file.append("1\n", false);
        assert_eq!(mode(file.dir()), 0o700);
        assert_eq!(mode(&file.path(0)), 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_log_file_is_not_followed() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target");
        fs::write(&target, "原内容").unwrap();
        let file = RollingFile::new(temp.path().to_owned());
        std::os::unix::fs::symlink(&target, file.path(0)).unwrap();
        file.append("不应写入\n", false);
        assert_eq!(fs::read_to_string(&target).unwrap(), "原内容");
    }
}
