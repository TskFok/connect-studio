use crate::redis_ws::{
    domain::AppSettings, error::AppError, persistence::JsonDocumentStore, AppState,
};

#[tauri::command]
pub async fn get_app_settings(app: tauri::AppHandle) -> Result<AppSettings, AppError> {
    super::with_local_data(app, get_app_settings_inner).await
}

#[tauri::command]
pub async fn save_app_settings(
    app: tauri::AppHandle,
    settings: AppSettings,
) -> Result<AppSettings, AppError> {
    super::with_local_data(app, move |state| save_app_settings_inner(state, settings)).await
}

pub fn get_app_settings_inner(state: &AppState) -> Result<AppSettings, AppError> {
    settings_store(state).load_or_default::<AppSettings>()
}

pub fn save_app_settings_inner(
    state: &AppState,
    settings: AppSettings,
) -> Result<AppSettings, AppError> {
    settings.validate()?;
    settings_store(state).save(&settings)?;
    Ok(settings)
}

fn settings_store(state: &AppState) -> JsonDocumentStore {
    JsonDocumentStore::new(state.data_dir.join("settings.json"))
}
