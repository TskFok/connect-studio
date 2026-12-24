use crate::redis_ws::{
    domain::{
        filter_history_entry, ClearCommandHistoryInput, CommandDefinition, CommandExecutionItem,
        CommandHistoryDocument, CommandHistoryEntry, CommandResult, DeleteCommandHistoryInput,
        ExecuteCommandInput, ExecuteCommandsInput, SaveCommandHistoryInput,
    },
    error::AppError,
    persistence::JsonDocumentStore,
    redis::RedisOperations,
    AppState,
};

static HISTORY_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

#[tauri::command]
pub async fn execute_command(
    state: tauri::State<'_, AppState>,
    input: ExecuteCommandInput,
) -> Result<CommandResult, AppError> {
    state
        .redis
        .execute_command(&input.connection_id, &input.command)
        .await
}

#[tauri::command]
pub async fn execute_commands(
    state: tauri::State<'_, AppState>,
    input: ExecuteCommandsInput,
) -> Result<Vec<CommandExecutionItem>, AppError> {
    state.redis.execute_commands(input).await
}

#[tauri::command]
pub fn get_command_catalog(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<CommandDefinition>, AppError> {
    Ok(state.redis.command_catalog())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn list_command_history(
    app: tauri::AppHandle,
    connection_id: String,
) -> Result<Vec<CommandHistoryEntry>, AppError> {
    super::with_local_data(app, move |state| {
        if connection_id.trim().is_empty() {
            return Err(AppError::InvalidConnection);
        }

        let store = history_store(state);
        let _guard = HISTORY_LOCK.lock();
        let document = load_sanitized_history(&store)?;
        let mut entries = document
            .entries
            .iter()
            .filter(|entry| entry.connection_id == connection_id)
            .filter_map(filter_history_entry)
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| right.created_at.cmp(&left.created_at));
        entries.truncate(100);
        Ok(entries)
    })
    .await
}

#[tauri::command]
pub async fn save_command_history(
    app: tauri::AppHandle,
    input: SaveCommandHistoryInput,
) -> Result<(), AppError> {
    super::with_local_data(app, move |state| {
        input.validate()?;
        let _guard = HISTORY_LOCK.lock();
        let store = history_store(state);
        let mut document = load_sanitized_history(&store)?;
        document
            .entries
            .retain(|entry| entry.connection_id != input.connection_id);
        document
            .entries
            .extend(input.entries.iter().filter_map(filter_history_entry));
        document.entries.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.command.cmp(&left.command))
        });
        store.save(&document)
    })
    .await
}

#[tauri::command]
pub async fn delete_command_history(
    app: tauri::AppHandle,
    input: DeleteCommandHistoryInput,
) -> Result<(), AppError> {
    super::with_local_data(app, move |state| {
        let _guard = HISTORY_LOCK.lock();
        let store = history_store(state);
        let mut document = load_sanitized_history(&store)?;
        document.delete_entry(&input)?;
        store.save(&document)
    })
    .await
}

#[tauri::command]
pub async fn clear_command_history(
    app: tauri::AppHandle,
    input: ClearCommandHistoryInput,
) -> Result<(), AppError> {
    super::with_local_data(app, move |state| {
        let _guard = HISTORY_LOCK.lock();
        let store = history_store(state);
        let mut document = load_sanitized_history(&store)?;
        document.clear_connection(&input)?;
        store.save(&document)
    })
    .await
}

fn load_sanitized_history(store: &JsonDocumentStore) -> Result<CommandHistoryDocument, AppError> {
    let mut document = store.load_or_default::<CommandHistoryDocument>()?;
    let original = document.clone();
    document.sanitize();
    if document != original {
        store.save(&document)?;
    }
    Ok(document)
}

fn history_store(state: &AppState) -> JsonDocumentStore {
    JsonDocumentStore::new(state.data_dir.join("workbench-history.json"))
}
