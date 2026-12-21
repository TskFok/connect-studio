//! 本机路径授权。WebView 不持有文件系统权限，也不能凭一个字符串让 Rust 读写任意本机路径：
//!
//! - 保存/打开/目录路径由 Rust 弹出的系统对话框选择，选中后登记到本次运行的授权表；
//! - 读写命令只接受已登记的路径。保存授权一次性使用，打开与目录授权在本次运行内有效；
//! - 确需前端回传未经对话框选择的路径时（如文件传输面板中浏览到的目录），
//!   由调用方在原生确认框中让用户放行后再登记。
//!
//! 授权只保存在内存中，应用重启后失效。
use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use tauri::{AppHandle, Runtime, State};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, MessageDialogButtons, MessageDialogKind};

#[derive(Default)]
pub struct LocalPathGrants {
    inner: Mutex<Grants>,
}

#[derive(Default)]
struct Grants {
    read_files: HashSet<PathBuf>,
    save_files: HashSet<PathBuf>,
    read_dirs: HashSet<PathBuf>,
    write_dirs: HashSet<PathBuf>,
    /// 只覆盖目录本身的直接子项，不含更深层子目录。
    write_dirs_exact: HashSet<PathBuf>,
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("本地路径为空".into());
    }
    std::fs::canonicalize(path).map_err(|e| format!("无法访问本地路径 {}：{e}", path.display()))
}

/// 保存目标可能尚不存在：规范化父目录，再拼回单个普通文件名。
fn canonical_target(path: &Path) -> Result<PathBuf, String> {
    let name = match path.components().next_back() {
        Some(Component::Normal(name)) => name.to_owned(),
        _ => return Err(format!("无效的本地保存路径：{}", path.display())),
    };
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => return Err(format!("无效的本地保存路径：{}", path.display())),
    };
    Ok(canonical(parent)?.join(name))
}

fn covered(dirs: &HashSet<PathBuf>, path: &Path) -> bool {
    path.ancestors().any(|ancestor| dirs.contains(ancestor))
}

impl LocalPathGrants {
    fn lock(&self) -> Result<MutexGuard<'_, Grants>, String> {
        self.inner
            .lock()
            .map_err(|_| "本地路径授权状态不可用".to_owned())
    }

    pub(crate) fn grant_read_file(&self, path: &Path) -> Result<PathBuf, String> {
        let resolved = canonical(path)?;
        self.lock()?.read_files.insert(resolved.clone());
        Ok(resolved)
    }

    pub(crate) fn grant_save_file(&self, path: &Path) -> Result<PathBuf, String> {
        let resolved = canonical_target(path)?;
        self.lock()?.save_files.insert(resolved.clone());
        Ok(resolved)
    }

    /// 目录授权覆盖其全部子路径。
    pub(crate) fn grant_dir(
        &self,
        path: &Path,
        read: bool,
        write: bool,
    ) -> Result<PathBuf, String> {
        let resolved = canonical(path)?;
        if !resolved.is_dir() {
            return Err(format!("不是目录：{}", resolved.display()));
        }
        let mut grants = self.lock()?;
        if read {
            grants.read_dirs.insert(resolved.clone());
        }
        if write {
            grants.write_dirs.insert(resolved.clone());
        }
        Ok(resolved)
    }

    /// 仅允许向该目录写入直接子项（用于原生确认放行的下载目录）。
    pub(crate) fn grant_write_dir_exact(&self, path: &Path) -> Result<PathBuf, String> {
        let resolved = canonical(path)?;
        if !resolved.is_dir() {
            return Err(format!("不是目录：{}", resolved.display()));
        }
        self.lock()?.write_dirs_exact.insert(resolved.clone());
        Ok(resolved)
    }

    /// 返回规范化后的路径；调用方应使用返回值进行读取。
    pub(crate) fn require_read_file(&self, path: &str) -> Result<PathBuf, String> {
        let resolved = canonical(Path::new(path))?;
        let grants = self.lock()?;
        if grants.read_files.contains(&resolved) || covered(&grants.read_dirs, &resolved) {
            Ok(resolved)
        } else {
            Err(format!(
                "未授权读取本地文件：{path}，请通过文件选择对话框重新选择"
            ))
        }
    }

    pub(crate) fn read_file_granted(&self, path: &Path) -> Result<bool, String> {
        let grants = self.lock()?;
        Ok(grants.read_files.contains(path) || covered(&grants.read_dirs, path))
    }

    /// 领取一次性保存授权；领取后同一路径需重新经对话框选择。
    pub(crate) fn take_save_file(&self, path: &str) -> Result<PathBuf, String> {
        let resolved = canonical_target(Path::new(path))?;
        if self.lock()?.save_files.remove(&resolved) {
            Ok(resolved)
        } else {
            Err(format!(
                "未授权写入本地文件：{path}，请通过保存对话框重新选择"
            ))
        }
    }

    pub(crate) fn require_write_dir(&self, path: &str) -> Result<PathBuf, String> {
        let resolved = canonical(Path::new(path))?;
        if !self.write_dir_granted(&resolved)? {
            return Err(format!("未授权写入本地目录：{path}"));
        }
        Ok(resolved)
    }

    pub(crate) fn write_dir_granted(&self, path: &Path) -> Result<bool, String> {
        let grants = self.lock()?;
        Ok(grants.write_dirs_exact.contains(path) || covered(&grants.write_dirs, path))
    }
}

#[derive(Deserialize)]
pub(crate) struct DialogFilter {
    name: String,
    extensions: Vec<String>,
}

pub(crate) fn with_filters<R: Runtime>(
    mut dialog: FileDialogBuilder<R>,
    title: Option<String>,
    filters: Vec<DialogFilter>,
) -> FileDialogBuilder<R> {
    if let Some(title) = title {
        dialog = dialog.set_title(title);
    }
    for filter in filters {
        let extensions: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
        dialog = dialog.add_filter(filter.name, &extensions);
    }
    dialog
}

/// 对话框与文件 IO 都会阻塞，放到阻塞线程池执行。
pub(crate) async fn blocking<T: Send + 'static>(
    op: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(op)
        .await
        .map_err(|_| "文件操作被中断".to_owned())?
}

/// 在原生确认框中请求用户放行；前端无法伪造该交互。
pub(crate) fn confirm_native<R: Runtime>(
    app: &AppHandle<R>,
    title: &str,
    message: String,
    ok_label: &str,
) -> bool {
    app.dialog()
        .message(message)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            ok_label.into(),
            "取消".into(),
        ))
        .blocking_show()
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct PickPathOptions {
    title: Option<String>,
    /// 仅取文件名部分作为默认文件名，不能借此指定目录。
    default_name: Option<String>,
    filters: Vec<DialogFilter>,
}

fn path_string(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

/// 弹出保存对话框并登记一次性写入授权；用户取消时返回 `None`。
#[tauri::command]
pub(crate) async fn local_pick_save_path(
    app: AppHandle,
    grants: State<'_, LocalPathGrants>,
    options: Option<PickPathOptions>,
) -> Result<Option<String>, String> {
    let options = options.unwrap_or_default();
    let picked = blocking(move || {
        let mut dialog = with_filters(app.dialog().file(), options.title, options.filters);
        if let Some(name) = options
            .default_name
            .as_deref()
            .and_then(|name| Path::new(name).file_name())
        {
            dialog = dialog.set_file_name(name.to_string_lossy());
        }
        match dialog.blocking_save_file() {
            Some(path) => path.into_path().map(Some).map_err(|e| e.to_string()),
            None => Ok(None),
        }
    })
    .await?;
    let Some(path) = picked else {
        return Ok(None);
    };
    grants.grant_save_file(&path)?;
    Ok(Some(path_string(path)))
}

/// 弹出打开对话框并登记读取授权；用户取消时返回 `None`。
#[tauri::command]
pub(crate) async fn local_pick_open_file(
    app: AppHandle,
    grants: State<'_, LocalPathGrants>,
    options: Option<PickPathOptions>,
) -> Result<Option<String>, String> {
    let options = options.unwrap_or_default();
    let picked = blocking(move || {
        match with_filters(app.dialog().file(), options.title, options.filters).blocking_pick_file()
        {
            Some(path) => path.into_path().map(Some).map_err(|e| e.to_string()),
            None => Ok(None),
        }
    })
    .await?;
    let Some(path) = picked else {
        return Ok(None);
    };
    grants.grant_read_file(&path)?;
    Ok(Some(path_string(path)))
}

/// 弹出目录对话框，登记该目录及其子路径的读写授权；用户取消时返回 `None`。
#[tauri::command]
pub(crate) async fn local_pick_directory(
    app: AppHandle,
    grants: State<'_, LocalPathGrants>,
    options: Option<PickPathOptions>,
) -> Result<Option<String>, String> {
    let title = options.unwrap_or_default().title;
    let picked = blocking(move || {
        let mut dialog = app.dialog().file();
        if let Some(title) = title {
            dialog = dialog.set_title(title);
        }
        match dialog.blocking_pick_folder() {
            Some(path) => path.into_path().map(Some).map_err(|e| e.to_string()),
            None => Ok(None),
        }
    })
    .await?;
    let Some(path) = picked else {
        return Ok(None);
    };
    grants.grant_dir(&path, true, true)?;
    Ok(Some(path_string(path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn s(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn ungranted_paths_are_rejected() {
        let dir = temp();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "a").unwrap();
        let grants = LocalPathGrants::default();
        assert!(grants.require_read_file(&s(&file)).is_err());
        assert!(grants.take_save_file(&s(&file)).is_err());
        assert!(grants.require_write_dir(&s(dir.path())).is_err());
        assert!(grants.require_read_file("").is_err());
    }

    #[test]
    fn read_grant_matches_canonical_path_only() {
        let dir = temp();
        let file = dir.path().join("a.txt");
        let other = dir.path().join("b.txt");
        std::fs::write(&file, "a").unwrap();
        std::fs::write(&other, "b").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let grants = LocalPathGrants::default();
        grants.grant_read_file(&file).unwrap();
        let dotted = dir.path().join("sub").join("..").join("a.txt");
        assert_eq!(
            grants.require_read_file(&s(&dotted)).unwrap(),
            std::fs::canonicalize(&file).unwrap()
        );
        // 授权可重复使用，但不会扩散到同目录其他文件。
        assert!(grants.require_read_file(&s(&file)).is_ok());
        assert!(grants.require_read_file(&s(&other)).is_err());
    }

    #[test]
    fn save_grant_is_single_use_and_allows_new_files() {
        let dir = temp();
        let target = dir.path().join("新建 导出.sql");
        let grants = LocalPathGrants::default();
        grants.grant_save_file(&target).unwrap();
        assert!(grants.require_read_file(&s(&target)).is_err());
        let resolved = grants.take_save_file(&s(&target)).unwrap();
        assert_eq!(resolved.file_name().unwrap(), "新建 导出.sql");
        assert!(grants.take_save_file(&s(&target)).is_err());
    }

    #[test]
    fn save_grant_rejects_parent_traversal_names() {
        let dir = temp();
        let grants = LocalPathGrants::default();
        assert!(grants.grant_save_file(&dir.path().join("..")).is_err());
        assert!(grants.grant_save_file(Path::new("relative.txt")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_save_target_resolves_through_parent() {
        let dir = temp();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let grants = LocalPathGrants::default();
        grants.grant_save_file(&link.join("out.txt")).unwrap();
        assert!(grants.take_save_file(&s(&real.join("out.txt"))).is_ok());
    }

    #[test]
    fn directory_grants_cover_descendants_by_access_kind() {
        let dir = temp();
        let nested = dir.path().join("a").join("b");
        std::fs::create_dir_all(&nested).unwrap();
        let file = nested.join("f.txt");
        std::fs::write(&file, "f").unwrap();
        let grants = LocalPathGrants::default();
        grants.grant_dir(dir.path(), false, true).unwrap();
        assert!(grants.require_write_dir(&s(&nested)).is_ok());
        assert!(grants.require_read_file(&s(&file)).is_err());
        grants.grant_dir(dir.path(), true, false).unwrap();
        assert!(grants.require_read_file(&s(&file)).is_ok());
        let sibling = temp();
        assert!(grants.require_write_dir(&s(sibling.path())).is_err());
        assert!(grants.grant_dir(&file, true, true).is_err());
    }

    #[test]
    fn exact_directory_write_grant_excludes_subdirectories() {
        let dir = temp();
        let nested = dir.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        let grants = LocalPathGrants::default();
        grants.grant_write_dir_exact(dir.path()).unwrap();
        assert!(grants.require_write_dir(&s(dir.path())).is_ok());
        assert!(grants.require_write_dir(&s(&nested)).is_err());
        assert!(grants.require_read_file(&s(&nested)).is_err());
    }
}
