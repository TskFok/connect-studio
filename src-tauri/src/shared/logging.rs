//! 全局日志：进程内唯一的 `log` 实现。
//!
//! - 写到 stderr，开发构建记录 Debug 及以上，发布构建记录 Info 及以上；
//! - 脱敏后写入应用日志目录下的滚动文件，panic 也会写入（见 [`install_panic_hook`]）；
//! - 依赖库只保留 Warn 及以上，避免详细日志刷屏或带出认证数据；
//! - 同时转发给已注册的接收者（见 [`register_receiver`]），诊断面板由此收集日志。
//!
//! 业务代码统一使用 `log::{error, warn, info, debug}!`，不要直接 `println!`/`eprintln!`。
//! 日志文件会长期保留，也可能被用户发给他人：脱敏只能兜底，不要记录凭据、SQL、
//! 命令输出、请求内容或服务器返回的原文；这类排查信息只能进入诊断面板的内存缓冲。

mod file;
mod redact;

use file::RollingFile;
use log::{Level, LevelFilter, Log, Metadata, Record};
use std::backtrace::Backtrace;
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::PathBuf;
use std::sync::OnceLock;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// 本 crate 的日志 target 前缀（`module_path!()` 的首段）。
const APP_TARGET: &str = env!("CARGO_CRATE_NAME");

const MAX_LEVEL: LevelFilter = if cfg!(debug_assertions) {
    LevelFilter::Debug
} else {
    LevelFilter::Info
};

/// 单条日志正文上限，避免异常内容挤掉其余日志。
const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// 不写入文件的依赖库。tiberius 把 SQL Server 的错误消息原样记为 Error，
/// 其中可能包含查询中的数据（如唯一键冲突的键值）；同样的错误已返回给界面。
const FILE_EXCLUDED_CRATES: [&str; 1] = ["tiberius"];

static LOGGER: AppLogger = AppLogger;
static LOG_FILE: OnceLock<RollingFile> = OnceLock::new();
static RECEIVER: OnceLock<fn(&Record)> = OnceLock::new();

/// 安装全局 logger 和 panic 钩子。应在 `run()` 最开始调用；重复调用或已有 logger 时静默忽略。
/// `log_dir` 为 `None` 时只写 stderr。
pub fn init(log_dir: Option<PathBuf>) {
    if log::set_logger(&LOGGER).is_err() {
        return;
    }
    if let Some(dir) = log_dir {
        let _ = LOG_FILE.set(RollingFile::new(dir));
    }
    log::set_max_level(MAX_LEVEL);
    install_panic_hook();
    log::info!(
        "Connect Studio {} 启动（{} {}，进程 {}）",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::process::id()
    );
}

/// 注册日志接收者，此后按全局级别放行的每条日志都会转交给它，内容未经脱敏。
///
/// 注册之前的日志只写 stderr 和文件。接收者在记录日志的线程上同步执行，不能再记日志；
/// 只能注册一个，重复注册时保留原有的。
pub(crate) fn register_receiver(receiver: fn(&Record)) {
    let _ = RECEIVER.set(receiver);
}

/// 应用日志目录，与 Tauri 的 `app_log_dir` 相同。
/// 日志需要早于 `AppHandle` 可用，因此不能通过 Tauri 获取。
pub fn app_log_dir(identifier: &str) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some(dirs::home_dir()?.join("Library/Logs").join(identifier))
    } else {
        Some(dirs::data_local_dir()?.join(identifier).join("logs"))
    }
}

/// 在系统文件管理器中打开日志目录。目录由后端固定，不接受前端传入路径。
#[tauri::command]
pub(crate) async fn open_log_directory() -> Result<(), String> {
    let file = LOG_FILE
        .get()
        .ok_or("无法确定日志目录，本次运行没有保存日志文件")?;
    file.ensure_dir()?;
    tauri_plugin_opener::open_path(file.dir(), None::<&str>)
        .map_err(|error| format!("打开日志目录 {} 失败：{error}", file.dir().display()))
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

fn is_file_excluded(target: &str) -> bool {
    let root = target.split("::").next().unwrap_or(target);
    FILE_EXCLUDED_CRATES.contains(&root)
}

fn timestamp() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default()
}

/// 日志文件的唯一写入口，保证内容都经过脱敏。
fn write_to_file(level: Level, target: &str, message: &str, sync: bool) {
    if let Some(file) = LOG_FILE.get() {
        file.append(&file_entry(&timestamp(), level, target, message), sync);
    }
}

/// 续行缩进，使每条日志的开头可以辨认，正文也无法伪造出新的日志条目。
fn file_entry(timestamp: &str, level: Level, target: &str, message: &str) -> String {
    let mut message = redact::redact(message);
    if message.len() > MAX_MESSAGE_BYTES {
        message.truncate(message.floor_char_boundary(MAX_MESSAGE_BYTES));
        message.push_str("…（内容过长，已截断）");
    }
    let message = message.trim_end().replace('\n', "\n    ");
    format!("[{timestamp} {level:<5} {target}] {message}\n")
}

/// 把 panic 写入日志文件，再执行原有钩子（默认输出到 stderr）。
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log_panic(info);
        previous(info);
    }));
}

/// 直接写文件而不经过 `log` 宏：诊断缓冲的锁不可重入，发生 panic 的线程可能正持有它。
fn log_panic(info: &PanicHookInfo) {
    let payload = info.payload();
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("（无文本消息）");
    let location = info
        .location()
        .map_or_else(|| "未知位置".to_owned(), ToString::to_string);
    let thread = std::thread::current();
    let thread = thread.name().unwrap_or("未命名");
    // backtrace 单独写入：即使解析符号时进程终止，消息和位置也已落盘。
    write_to_file(
        Level::Error,
        APP_TARGET,
        &format!("线程 {thread} 发生 panic，位于 {location}\n{message}"),
        true,
    );
    write_to_file(
        Level::Error,
        APP_TARGET,
        &format!("panic backtrace:\n{}", Backtrace::force_capture()),
        true,
    );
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
        let message = record.args().to_string();
        // stderr 不可写（如无控制台的 GUI 进程）时直接丢弃，日志不能反过来影响业务。
        let _ = writeln!(
            std::io::stderr().lock(),
            "[{} {:<5} {}] {message}",
            timestamp(),
            record.level(),
            record.target(),
        );
        if !is_file_excluded(record.target()) {
            write_to_file(record.level(), record.target(), &message, false);
        }
        if let Some(receiver) = RECEIVER.get() {
            receiver(record);
        }
    }

    fn flush(&self) {
        let _ = std::io::stderr().flush();
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const LOG_DIR_ENV: &str = "CONNECT_STUDIO_TEST_LOG_DIR";

    pub struct IsolatedRun {
        pub success: bool,
        pub log: String,
        pub stderr: String,
    }

    /// 在独立进程中执行 `body`，日志写入临时目录，避免给其他测试安装全局 logger 和 panic 钩子。
    ///
    /// `test` 为调用方测试的完整名称。子进程重新运行该测试并执行 `body` 后返回 `None`；
    /// 父进程返回子进程的结果。超时视为死锁。
    pub fn run_isolated(test: &str, body: impl FnOnce()) -> Option<IsolatedRun> {
        if let Some(dir) = std::env::var_os(LOG_DIR_ENV) {
            super::init(Some(dir.into()));
            body();
            return None;
        }
        let temp = tempfile::tempdir().unwrap();
        let log_dir = temp.path().join("logs");
        let stderr_path = temp.path().join("stderr");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env(LOG_DIR_ENV, &log_dir)
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&stderr_path).unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("子进程 {test} 超时，可能发生死锁");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let read = |path: &Path| {
            String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned()
        };
        Some(IsolatedRun {
            success: status.success(),
            log: read(&log_dir.join("connect-studio.log")),
            stderr: read(&stderr_path),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::run_isolated;
    use super::*;

    struct PanicsOnDisplay;

    impl std::fmt::Display for PanicsOnDisplay {
        fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            panic!("格式化日志时 panic")
        }
    }

    #[test]
    fn log_dir_matches_tauri() {
        use tauri::Manager;
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        *context.config_mut() =
            serde_json::from_str(include_str!("../../tauri.conf.json")).expect("解析 Tauri 配置");
        let identifier = context.config().identifier.clone();
        assert_eq!(identifier, "com.connectstudio.desktop");
        // 只比较路径，不创建窗口。
        context.config_mut().app.windows.clear();
        let app = tauri::test::mock_builder().build(context).unwrap();
        assert_eq!(
            app_log_dir(&identifier),
            Some(app.path().app_log_dir().unwrap())
        );
    }

    #[test]
    fn file_entries_are_redacted_indented_and_bounded() {
        let entry = file_entry("T", Level::Warn, "a::b", "password=hunter2\n[伪造]\n");
        assert_eq!(entry, "[T WARN  a::b] password=[REDACTED]\n    [伪造]\n");

        let entry = file_entry("T", Level::Info, "t", &"密".repeat(MAX_MESSAGE_BYTES));
        assert!(entry.len() < MAX_MESSAGE_BYTES + 100);
        assert!(entry.ends_with("已截断）\n"));
    }

    #[test]
    fn records_reach_file_with_existing_filters() {
        let Some(run) = run_isolated(
            "shared::logging::tests::records_reach_file_with_existing_filters",
            || {
                log::error!("连接失败 redis://:hunter2@10.0.0.1:6379");
                log::warn!(target: "russh::client", "依赖警告");
                log::info!(target: "russh::client", "依赖详情");
                log::error!(target: "tiberius::tds::stream::token", "键值 (alice)");
            },
        ) else {
            return;
        };
        assert!(run.success, "{}", run.stderr);
        assert!(run.log.contains(concat!(
            "Connect Studio ",
            env!("CARGO_PKG_VERSION"),
            " 启动"
        )));
        assert!(
            run.log.contains("连接失败 redis://10.0.0.1:6379"),
            "{}",
            run.log
        );
        assert!(run.log.contains("依赖警告"));
        assert!(!run.log.contains("依赖详情"));
        assert!(!run.log.contains("alice"));
        // stderr 保持原有输出。
        assert!(run.stderr.contains("键值 (alice)"));
        assert!(run.stderr.contains("依赖警告"));
    }

    #[test]
    fn receiver_gets_every_accepted_record_after_registration() {
        static RECEIVED: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
        let Some(run) = run_isolated(
            "shared::logging::tests::receiver_gets_every_accepted_record_after_registration",
            || {
                log::info!("注册之前");
                register_receiver(|record| RECEIVED.lock().push(record.args().to_string()));
                register_receiver(|_| panic!("不应替换已注册的接收者"));
                log::info!("注册之后 password=hunter2");
                log::info!(target: "russh::client", "依赖详情");
                // 不写入文件的依赖日志仍会转交，由接收者自行筛选。
                log::error!(target: "tiberius::tds::stream::token", "键值");
                assert_eq!(*RECEIVED.lock(), ["注册之后 password=hunter2", "键值"]);
            },
        ) else {
            return;
        };
        assert!(run.success, "{}", run.stderr);
        assert!(run.log.contains("注册之前"), "{}", run.log);
        assert!(!run.log.contains("hunter2"), "{}", run.log);
    }

    #[test]
    fn panic_is_written_to_file_and_default_hook_still_runs() {
        let Some(run) = run_isolated(
            "shared::logging::tests::panic_is_written_to_file_and_default_hook_still_runs",
            || {
                std::thread::Builder::new()
                    .name("worker-7".into())
                    .spawn(|| panic!("无法连接 https://user:hunter2@host/ token={}", "hunter3"))
                    .unwrap()
                    .join()
                    .unwrap_err();
                // 进程随后立即终止，不做任何清理。
                std::process::abort();
            },
        ) else {
            return;
        };
        assert!(!run.success);
        assert!(
            run.log.contains("线程 worker-7 发生 panic，位于 "),
            "{}",
            run.log
        );
        // 位置中的源文件名和行号不能被误当作敏感字段。
        assert!(run.log.contains("logging.rs:"), "{}", run.log);
        assert!(
            run.log.contains("无法连接 https://host/ token=[REDACTED]"),
            "{}",
            run.log
        );
        assert!(run.log.contains("panic backtrace:\n"), "{}", run.log);
        assert!(!run.log.contains("hunter"), "{}", run.log);
        assert!(run.stderr.contains("panicked at"), "{}", run.stderr);
    }

    #[test]
    fn panic_while_holding_log_locks_does_not_deadlock() {
        let Some(run) = run_isolated(
            "shared::logging::tests::panic_while_holding_log_locks_does_not_deadlock",
            || {
                let caught = std::panic::catch_unwind(|| log::error!("{PanicsOnDisplay}"));
                assert!(caught.is_err());
                LOG_FILE.get().unwrap().with_lock(|| {
                    let _stderr = std::io::stderr().lock();
                    let caught = std::panic::catch_unwind(|| panic!("持锁时 panic"));
                    assert!(caught.is_err());
                });
                log::info!("仍可继续写入");
            },
        ) else {
            return;
        };
        assert!(run.success, "{}", run.stderr);
        for expected in ["格式化日志时 panic", "持锁时 panic", "仍可继续写入"] {
            assert!(run.log.contains(expected), "{}", run.log);
        }
    }

    #[test]
    fn tauri_build_failure_reaches_file() {
        let Some(run) = run_isolated(
            "shared::logging::tests::tauri_build_failure_reaches_file",
            || {
                let broken = tauri::plugin::Builder::<tauri::test::MockRuntime>::new("broken")
                    .setup(|_, _| Err("插件初始化失败".into()))
                    .build();
                tauri::test::mock_builder()
                    .plugin(broken)
                    .build(tauri::test::mock_context(tauri::test::noop_assets()))
                    .expect("error while building Connect Studio");
            },
        ) else {
            return;
        };
        assert!(!run.success);
        assert!(
            run.log.contains("error while building Connect Studio"),
            "{}",
            run.log
        );
        assert!(run.log.contains("插件初始化失败"), "{}", run.log);
    }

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
