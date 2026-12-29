use log::{Level, Record};
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static GLOBAL: Mutex<Option<DiagnosticSink>> = Mutex::new(None);
/// 默认关闭：仅在为 true 时写入缓冲并转发 `diagnostic-log` 事件。
static CAPTURE_ENABLED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticLogEntry {
    pub id: u64,
    pub timestamp_ms: i64,
    pub level: String,
    pub target: String,
    pub message: String,
}

pub struct DiagnosticBuffer {
    cap: usize,
    entries: Mutex<VecDeque<DiagnosticLogEntry>>,
}

impl DiagnosticBuffer {
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            entries: Mutex::new(VecDeque::with_capacity(cap.min(512))),
        }
    }

    pub fn push(&self, level: Level, target: &str, message: String, app: Option<&AppHandle>) {
        let entry = DiagnosticLogEntry {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            timestamp_ms: now_ms(),
            level: level.as_str().to_string(),
            target: target.to_string(),
            message,
        };
        {
            let mut g = self.entries.lock();
            if g.len() >= self.cap {
                g.pop_front();
            }
            g.push_back(entry.clone());
        }
        if let Some(app) = app {
            let _ = app.emit("diagnostic-log", &entry);
        }
    }

    pub fn snapshot(&self) -> Vec<DiagnosticLogEntry> {
        self.entries.lock().iter().cloned().collect()
    }

    pub fn clear(&self) {
        self.entries.lock().clear();
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 是否正在收集诊断日志（供前端展示状态）。
pub fn capture_enabled() -> bool {
    CAPTURE_ENABLED.load(Ordering::SeqCst)
}

/// 运行时开关：关闭时会清空缓冲；开启时可顺带记一条事件。
pub fn set_capture_enabled(on: bool, app: Option<&AppHandle>) {
    CAPTURE_ENABLED.store(on, Ordering::SeqCst);
    if !on {
        buffer_clear();
    } else if let Some(app) = app {
        let msg = "诊断日志收集已开启".to_string();
        if let Some(buf) = global_buffer() {
            buf.push(Level::Info, "sshx.event.app", msg, Some(app));
        }
    }
}

/// 写入诊断缓冲（不经由 `log` 宏，避免与全局 Logger 循环）
pub fn record_event(app: Option<&AppHandle>, category: &str, message: impl Into<String>) {
    if !capture_enabled() {
        return;
    }
    let msg = message.into();
    if let Some(buf) = global_buffer() {
        buf.push(Level::Info, &format!("sshx.event.{category}"), msg, app);
    }
}

fn global_buffer() -> Option<Arc<DiagnosticBuffer>> {
    GLOBAL.lock().as_ref().map(|sink| sink.buffer.clone())
}

/// 绑定诊断缓冲与窗口事件出口，并注册为全局 logger 的接收者。
/// 在此之前产生的日志只写 stderr 和文件，不进入诊断缓冲。
pub fn init(app: &AppHandle, cap: usize, capture_on: bool) {
    CAPTURE_ENABLED.store(capture_on, Ordering::SeqCst);
    *GLOBAL.lock() = Some(DiagnosticSink {
        buffer: Arc::new(DiagnosticBuffer::new(cap)),
        app: app.clone(),
    });
    crate::shared::logging::register_receiver(capture_log);

    if capture_on {
        record_event(Some(app), "app", "诊断日志已初始化（收集已开启）");
    }
}

pub fn buffer_snapshot() -> Vec<DiagnosticLogEntry> {
    global_buffer().map(|b| b.snapshot()).unwrap_or_default()
}

pub fn buffer_clear() {
    if let Some(buf) = global_buffer() {
        buf.clear();
    }
}

#[derive(Clone)]
struct DiagnosticSink {
    buffer: Arc<DiagnosticBuffer>,
    app: AppHandle,
}

/// 日志接收者：收集开启且 target 符合规则时写入诊断缓冲并推送给前端。
fn capture_log(record: &Record) {
    if !capture_enabled() || !should_capture(record.level(), record.target()) {
        return;
    }
    // 先克隆出 sink 再写入，推送事件时不持有全局锁。
    let Some(sink) = GLOBAL.lock().clone() else {
        return;
    };
    sink.buffer.push(
        record.level(),
        record.target(),
        record.args().to_string(),
        Some(&sink.app),
    );
}

fn should_capture(level: Level, target: &str) -> bool {
    if crate::shared::logging::is_app_target(target) {
        return true;
    }
    // 依赖的详细日志可能包含认证数据，仅记录 Warn 和 Error。
    (target.contains("russh") || target.contains("portable_pty")) && level <= Level::Warn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependency_errors_and_warnings_are_captured() {
        for target in ["russh::client::encrypted", "portable_pty::cmdbuilder"] {
            for level in [Level::Error, Level::Warn] {
                assert!(should_capture(level, target), "{target} {level}");
            }
        }
    }

    #[test]
    fn verbose_dependency_logs_are_not_captured() {
        for target in ["russh::client::encrypted", "portable_pty::cmdbuilder"] {
            for level in [Level::Info, Level::Debug, Level::Trace] {
                assert!(!should_capture(level, target), "{target} {level}");
            }
        }
    }

    #[test]
    fn application_logs_remain_eligible_at_all_levels() {
        for target in [
            env!("CARGO_CRATE_NAME"),
            concat!(env!("CARGO_CRATE_NAME"), "::terminal::commands::ssh"),
        ] {
            for level in [
                Level::Error,
                Level::Warn,
                Level::Info,
                Level::Debug,
                Level::Trace,
            ] {
                assert!(should_capture(level, target), "{target} {level}");
            }
        }
    }

    #[test]
    fn unrelated_dependency_logs_are_not_captured() {
        for level in [
            Level::Error,
            Level::Warn,
            Level::Info,
            Level::Debug,
            Level::Trace,
        ] {
            assert!(!should_capture(level, "unrelated_dependency"));
        }
    }

    #[test]
    fn record_event_skips_when_capture_disabled() {
        CAPTURE_ENABLED.store(false, Ordering::SeqCst);
        assert!(!capture_enabled());
        record_event(None, "t", "ignored"); // 无全局 buffer 也应安全早退
    }

    #[test]
    fn buffer_respects_cap() {
        let b = DiagnosticBuffer::new(3);
        b.push(Level::Info, "t", "a".into(), None);
        b.push(Level::Info, "t", "b".into(), None);
        b.push(Level::Info, "t", "c".into(), None);
        b.push(Level::Warn, "t", "d".into(), None);
        let s = b.snapshot();
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].message, "b");
        assert_eq!(s[2].message, "d");
    }

    #[test]
    fn clear_empties() {
        let b = DiagnosticBuffer::new(10);
        b.push(Level::Error, "t", "x".into(), None);
        b.clear();
        assert!(b.snapshot().is_empty());
    }
}
