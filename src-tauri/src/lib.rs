use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct AppInfo {
    pub name: &'static str,
    pub version: &'static str,
}

/// Placeholder command verifying Rust <-> TypeScript IPC wiring.
/// Additional SSH, database, and API backend commands will be added here.
#[tauri::command]
fn get_app_info() -> AppInfo {
    AppInfo {
        name: "Connect Studio",
        version: env!("CARGO_PKG_VERSION"),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![get_app_info])
        .run(tauri::generate_context!())
        .expect("error while running Connect Studio");
}
