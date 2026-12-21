//! 全局日志：进程内唯一的 `log` 实现。
//!
//! - 写到 stderr，开发构建记录 Debug 及以上，发布构建记录 Info 及以上；
//! - 依赖库只保留 Warn 及以上，避免详细日志刷屏或带出认证数据；
//! - 诊断面板开启收集时，同时转发给 [`crate::terminal::diagnostic`] 缓冲。
//!
//! 业务代码统一使用 `log::{error, warn, info, debug}!`，不要直接 `println!`/`eprintln!`。

use log::{Level, LevelFilter, Log, Metadata, Record};
use std::io::Write;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// 本 crate 的日志 target 前缀（`module_path!()` 的首段）。
const APP_TARGET: &str = env!("CARGO_CRATE_NAME");

const MAX_LEVEL: LevelFilter = if cfg!(debug_assertions) {
    LevelFilter::Debug
} else {
    LevelFilter::Info
};

static LOGGER: AppLogger = AppLogger;

/// 安装全局 logger。应在 `run()` 最开始调用；重复调用或已有 logger 时静默忽略。
pub fn init() {
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(MAX_LEVEL);
    }
}

/// 是否为本应用自身的日志 target。
pub(crate) fn is_app_target(target: &str) -> bool {
    target
        .strip_prefix(APP_TARGET)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

/// 本应用的日志按全局级别放行，依赖库只放行 Warn 及以上。
fn accepts(level: Level, target: &str) -> bool {
    level <= MAX_LEVEL && (is_app_target(target) || level <= Level::Warn)
}

struct AppLogger;

impl Log for AppLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        accepts(metadata.level(), metadata.target())
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let timestamp = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_default();
        // stderr 不可写（如无控制台的 GUI 进程）时直接丢弃，日志不能反过来影响业务。
        let _ = writeln!(
            std::io::stderr().lock(),
            "[{timestamp} {:<5} {}] {}",
            record.level(),
            record.target(),
            record.args()
        );
        crate::terminal::diagnostic::capture_log(record);
    }

    fn flush(&self) {
        let _ = std::io::stderr().flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_target_matches_crate_and_submodules_only() {
        assert!(is_app_target(APP_TARGET));
        assert!(is_app_target(&format!("{APP_TARGET}::terminal::ssh")));
        assert!(!is_app_target(&format!("{APP_TARGET}_other")));
        assert!(!is_app_target("russh::client"));
    }

    #[test]
    fn dependencies_are_limited_to_warnings() {
        assert!(accepts(Level::Warn, "russh::client"));
        assert!(accepts(Level::Error, "tokio_postgres::connection"));
        assert!(!accepts(Level::Info, "russh::client"));
        assert!(!accepts(Level::Debug, "tokio_postgres::connection"));
    }

    #[test]
    fn app_logs_follow_global_level() {
        let target = format!("{APP_TARGET}::db_ws");
        assert!(accepts(Level::Info, &target));
        assert_eq!(
            accepts(Level::Debug, &target),
            cfg!(debug_assertions),
            "Debug 只在开发构建中记录"
        );
        assert!(!accepts(Level::Trace, &target));
    }
}
