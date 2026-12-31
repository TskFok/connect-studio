//! 写入系统剪贴板。
//!
//! macOS 的 `NSPasteboard` 不是线程安全的，而 WebKit 会在主线程写入剪贴板。
//! 剪贴板插件自带的命令在 tokio 工作线程写入，两者同时发生时会访问已释放的对象，使进程崩溃。
//! 因此前端只能通过这里的命令写入，由它切换到主线程执行；不要向前端开放插件自带的写入权限。

use tauri::{AppHandle, Runtime};
use tauri_plugin_clipboard_manager::ClipboardExt;

/// 把文本写入系统剪贴板。
#[tauri::command]
pub(crate) async fn write_clipboard_text(app: AppHandle, text: String) -> Result<(), String> {
    let handle = app.clone();
    run_on_main_thread(&app, move || handle.clipboard().write_text(text))
        .await?
        .map_err(|error| format!("写入剪贴板失败：{error}"))
}

/// 在主线程执行 `task` 并等待其结果。
async fn run_on_main_thread<R: Runtime, T: Send + 'static>(
    app: &AppHandle<R>,
    task: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = sender.send(task());
    })
    .map_err(|error| format!("无法切换到主线程：{error}"))?;
    receiver
        .await
        .map_err(|_| "主线程未执行任务，应用可能正在退出".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;

    #[test]
    fn task_runs_on_main_thread_and_returns_its_result() {
        let app = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .expect("MockRuntime 初始化失败");
        // MockRuntime 在最后一个窗口销毁后才退出事件循环。
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .expect("创建窗口失败");
        let handle = app.handle().clone();
        let main_thread = thread::current().id();
        let (sender, receiver) = mpsc::channel();

        // 事件循环运行后再从其他线程调用，否则 MockRuntime 会在调用线程直接执行任务。
        app.run_return(move |_, event| {
            if !matches!(event, tauri::RunEvent::Ready) {
                return;
            }
            let (handle, window, sender) = (handle.clone(), window.clone(), sender.clone());
            thread::spawn(move || {
                let caller = thread::current().id();
                let executed_on =
                    tauri::async_runtime::block_on(run_on_main_thread(&handle, || {
                        thread::current().id()
                    }));
                sender.send((caller, executed_on)).unwrap();
                window.destroy().unwrap();
            });
        });

        let (caller, executed_on) = receiver.recv().unwrap();
        assert_ne!(caller, main_thread);
        assert_eq!(executed_on, Ok(main_thread));
    }
}
