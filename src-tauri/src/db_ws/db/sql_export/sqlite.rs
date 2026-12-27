//! SQLite 导出。

use crate::db_ws::db::sqlite;
use deadpool_sqlite::Pool;
use std::time::Instant;

use super::*;

/// 每次读取都由 `interact_cancellable` 等待阻塞线程退出，因此不能用 select! 丢弃整个导出。
pub async fn export(
    pool: &Pool,
    options: SqlExportOptions<'_>,
    file: SqlExportFile,
) -> Result<SqlExportSummary, String> {
    let start = Instant::now();
    let SqlExportOptions {
        token,
        database: schema,
        table,
        include_data,
        max_rows,
        progress,
    } = options;
    let mut metadata = sqlite::load_export_metadata(pool, schema, table, token).await?;
    ensure_export_table_exists(table, !metadata.tables.is_empty())?;
    let metadata_steps = metadata.objects.len();
    let data_steps = if include_data {
        metadata.tables.len()
    } else {
        0
    };
    let total_steps_u32 = (metadata_steps + data_steps).max(1) as u32;
    progress(0, total_steps_u32);

    let (inserts, insert_rows) = if include_data {
        sqlite::load_export_insert_batches(pool, schema, &metadata.tables, max_rows, token).await?
    } else {
        // 内容表没有数据，无需重建索引。
        metadata.rebuild.clear();
        (Vec::new(), 0)
    };
    let script = sqlite::build_export_script(&metadata, &inserts, token)?;
    write_export_script(file, &script, token)?;

    progress(total_steps_u32, total_steps_u32);

    Ok(SqlExportSummary {
        tables_exported: metadata
            .objects
            .iter()
            .filter(|object| object.object_type == "table")
            .count() as u32,
        views_exported: metadata
            .objects
            .iter()
            .filter(|object| object.object_type == "view")
            .count() as u32,
        routines_exported: 0,
        triggers_exported: metadata
            .objects
            .iter()
            .filter(|object| object.object_type == "trigger")
            .count() as u32,
        events_exported: 0,
        insert_rows,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}
