use crate::redis_ws::{
    error::AppError,
    persistence::analysis_history::{AnalysisHistorySummary, SaveAnalysisInput, SavedAnalysis},
};

#[derive(serde::Deserialize, specta::Type)]
pub struct AnalysisHistoryScope {
    pub connection_id: String,
    pub database: u8,
}

#[derive(serde::Deserialize, specta::Type)]
pub struct AnalysisHistoryItemInput {
    pub connection_id: String,
    pub database: u8,
    pub id: String,
}

#[tauri::command]
pub async fn list_analysis_history(
    app: tauri::AppHandle,
    input: AnalysisHistoryScope,
) -> Result<Vec<AnalysisHistorySummary>, AppError> {
    super::with_local_data(app, move |state| {
        state
            .analysis_history
            .list(&input.connection_id, input.database)
    })
    .await
}

#[tauri::command]
pub async fn save_analysis_history(
    app: tauri::AppHandle,
    input: SaveAnalysisInput,
) -> Result<AnalysisHistorySummary, AppError> {
    super::with_local_data(app, move |state| state.analysis_history.save(input)).await
}

#[tauri::command]
pub async fn get_analysis_history(
    app: tauri::AppHandle,
    input: AnalysisHistoryItemInput,
) -> Result<SavedAnalysis, AppError> {
    super::with_local_data(app, move |state| {
        state
            .analysis_history
            .get(&input.connection_id, input.database, &input.id)
    })
    .await
}

#[tauri::command]
pub async fn delete_analysis_history(
    app: tauri::AppHandle,
    input: AnalysisHistoryItemInput,
) -> Result<(), AppError> {
    super::with_local_data(app, move |state| {
        state
            .analysis_history
            .delete(&input.connection_id, input.database, &input.id)
    })
    .await
}
