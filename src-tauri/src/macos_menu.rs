//! macOS 应用菜单：让 Cmd+Q 与关闭窗口走同一套保存和确认流程。
//!
//! 默认的“退出”菜单项直接调用 `terminate:`，既不触发窗口关闭事件，
//! 也不触发可拦截的 `ExitRequested`，会跳过 ES 落盘和数据任务确认。

use tauri::menu::{Menu, MenuEvent, MenuItem};
use tauri::{AppHandle, Manager, Runtime};

const QUIT_ID: &str = "app-quit";

/// 沿用 Tauri 默认菜单，仅替换应用菜单末尾的系统“退出”项。
pub(super) fn build<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let menu = Menu::default(app)?;
    let items = menu.items()?;
    let Some(app_menu) = items.first().and_then(|item| item.as_submenu()) else {
        return Ok(menu);
    };
    let items = app_menu.items()?;
    let Some(system_quit) = items.last().and_then(|item| item.as_predefined_menuitem()) else {
        return Ok(menu);
    };
    let quit = MenuItem::with_id(app, QUIT_ID, system_quit.text()?, true, Some("Cmd+Q"))?;
    app_menu.remove(system_quit)?;
    app_menu.append(&quit)?;
    Ok(menu)
}

pub(super) fn handle_event<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
    if event.id() != QUIT_ID {
        return;
    }
    // 主窗口是唯一窗口，关闭后应用随之退出。
    match app.get_webview_window("main") {
        Some(window) => {
            if let Err(error) = window.close() {
                log::error!("退出应用时请求关闭窗口失败: {error}");
            }
        }
        None => app.exit(0),
    }
}
