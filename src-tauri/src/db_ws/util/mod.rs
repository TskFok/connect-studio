use std::io::ErrorKind;

pub mod secure_fs;

/// 在系统错误前说明正在做什么，并对常见原因给出提示。
pub fn format_fs_err(context: &str, e: std::io::Error) -> String {
    let hint = match e.kind() {
        ErrorKind::PermissionDenied => "（权限不足，请检查文件或目录是否可读写）",
        ErrorKind::NotFound => "（路径不存在或父目录缺失）",
        ErrorKind::AlreadyExists => "（目标已存在）",
        _ => "",
    };
    format!("{}{}: {}", context, hint, e)
}
