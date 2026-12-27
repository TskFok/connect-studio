//! ClickHouse 导出：元数据与数据块加载、脚本生成。

use crate::db_ws::db::clickhouse;
use crate::db_ws::db::table_query::QueryCancellation;
use std::time::Instant;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ClickHouseExportRelationKind {
    Table,
    View,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClickHouseExportRelation {
    pub(super) name: String,
    pub(super) relation_kind: ClickHouseExportRelationKind,
    pub(super) ddl: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClickHouseExportMetadata {
    pub(super) database: String,
    pub(super) tables: Vec<ClickHouseExportRelation>,
    pub(super) views: Vec<ClickHouseExportRelation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClickHouseExportDataBlock {
    pub(super) table: String,
    pub(super) rows_sql: String,
    pub(super) row_count: u64,
}

#[derive(Debug, serde::Deserialize, specta::Type)]
pub(super) struct ClickHouseExportTableRow {
    pub(super) name: String,
    pub(super) object_type: String,
    pub(super) create_table_query: String,
}

pub(super) fn build_clickhouse_export_metadata_sql(table_only: bool) -> String {
    let table_filter = if table_only {
        "AND name = ? AND engine NOT IN ('View', 'MaterializedView', 'LiveView')"
    } else {
        ""
    };
    format!(
        "SELECT name, \
            CASE WHEN engine IN ('View', 'MaterializedView', 'LiveView') \
                 THEN 'VIEW' ELSE 'TABLE' END AS object_type, \
            create_table_query \
     FROM system.tables \
     WHERE database = ? \
       AND engine != 'Dictionary' \
       {table_filter} \
     ORDER BY object_type, name"
    )
}

pub(super) async fn fetch_clickhouse_json_each_rows<T>(
    query: clickhouse_rs::query::Query,
    context: &str,
) -> Result<Vec<T>, String>
where
    T: serde::de::DeserializeOwned,
{
    let mut cursor = query
        .fetch_bytes("JSONEachRow")
        .map_err(|e| format!("{}: {}", context, e))?;
    let bytes = cursor
        .collect()
        .await
        .map_err(|e| format!("{}: {}", context, e))?;
    let text = std::str::from_utf8(bytes.as_ref())
        .map_err(|e| format!("{}: ClickHouse 返回了非 UTF-8 JSONEachRow: {}", context, e))?;
    clickhouse::parse_json_each_rows(text).map_err(|e| format!("{}: {}", context, e))
}

pub(super) async fn load_clickhouse_export_metadata(
    client: &clickhouse_rs::Client,
    database: &str,
    table: Option<&str>,
) -> Result<ClickHouseExportMetadata, String> {
    let sql = build_clickhouse_export_metadata_sql(table.is_some());
    let query = client.query(&sql).bind(database);
    let query = match table {
        Some(table) => query.bind(table),
        None => query,
    };
    let rows: Vec<ClickHouseExportTableRow> =
        fetch_clickhouse_json_each_rows(query, "读取 ClickHouse 导出元数据失败").await?;

    let mut tables = Vec::new();
    let mut views = Vec::new();
    for row in rows {
        if row.create_table_query.trim().is_empty() {
            continue;
        }
        let relation_kind = if row.object_type.eq_ignore_ascii_case("VIEW") {
            ClickHouseExportRelationKind::View
        } else {
            ClickHouseExportRelationKind::Table
        };
        let relation = ClickHouseExportRelation {
            name: row.name,
            relation_kind: relation_kind.clone(),
            ddl: row.create_table_query,
        };
        match relation_kind {
            ClickHouseExportRelationKind::Table => tables.push(relation),
            ClickHouseExportRelationKind::View => views.push(relation),
        }
    }

    Ok(ClickHouseExportMetadata {
        database: database.to_string(),
        tables,
        views,
    })
}

pub(super) fn count_clickhouse_values_rows(
    rows_sql: &str,
    token: &QueryCancellation,
) -> Result<u64, String> {
    let chars = rows_sql.as_bytes();
    let mut count = 0u64;
    let mut depth = 0usize;
    let mut in_single = false;
    let mut escaped = false;
    let mut i = 0usize;
    let mut next_check = 0;

    while i < chars.len() {
        if i >= next_check {
            token.check()?;
            next_check = i + 64 * 1024;
        }
        let c = chars[i];
        if in_single {
            if escaped {
                escaped = false;
                i += 1;
                continue;
            }
            if c == b'\\' {
                escaped = true;
                i += 1;
                continue;
            }
            if c == b'\'' {
                if chars.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }

        if c == b'\'' {
            in_single = true;
            i += 1;
            continue;
        }
        if c == b'(' {
            if depth == 0 {
                count += 1;
            }
            depth += 1;
        } else if c == b')' && depth > 0 {
            depth -= 1;
        }
        i += 1;
    }

    Ok(count)
}

pub(super) async fn fetch_clickhouse_values_rows(
    client: &clickhouse_rs::Client,
    sql: &str,
    context: &str,
) -> Result<String, String> {
    let mut cursor = client
        .query_raw(sql)
        .with_setting("wait_end_of_query", "1")
        .fetch_bytes("Values")
        .map_err(|e| format!("{}: {}", context, e))?;
    let bytes = cursor
        .collect()
        .await
        .map_err(|e| format!("{}: {}", context, e))?;
    std::str::from_utf8(bytes.as_ref())
        .map(str::to_string)
        .map_err(|e| format!("{}: ClickHouse 返回了非 UTF-8 Values: {}", context, e))
}

pub(super) async fn load_clickhouse_export_data_block(
    client: &clickhouse_rs::Client,
    database: &str,
    table: &str,
    max_rows: u64,
    token: &QueryCancellation,
) -> Result<ClickHouseExportDataBlock, String> {
    token.check()?;
    let sql = format!(
        "SELECT * FROM {} LIMIT {}",
        clickhouse::clickhouse_table_ref(database, table),
        max_rows
    );
    let rows_sql = token
        .run(fetch_clickhouse_values_rows(
            client,
            &sql,
            &format!("导出 ClickHouse 表 `{}` 数据失败", table),
        ))
        .await?;
    token.check()?;
    Ok(ClickHouseExportDataBlock {
        table: table.to_string(),
        row_count: count_clickhouse_values_rows(&rows_sql, token)?,
        rows_sql,
    })
}

/// 按表导出数据是用户显式选择的业务循环；元数据仍由 `system.tables` 一次性读取。
pub(super) async fn load_clickhouse_export_data_blocks(
    client: &clickhouse_rs::Client,
    metadata: &ClickHouseExportMetadata,
    progress_offset: u32,
    total_steps: u32,
    options: SqlExportOptions<'_>,
) -> Result<(Vec<ClickHouseExportDataBlock>, u64), String> {
    let mut blocks = Vec::new();
    let mut insert_rows = 0u64;

    for (idx, table) in metadata.tables.iter().enumerate() {
        let block = load_clickhouse_export_data_block(
            client,
            &metadata.database,
            &table.name,
            options.max_rows,
            options.token,
        )
        .await?;
        if block.row_count > 0 {
            insert_rows += block.row_count;
            blocks.push(block);
        }
        (options.progress)(progress_offset + idx as u32 + 1, total_steps.max(1));
    }

    Ok((blocks, insert_rows))
}

pub(super) fn push_clickhouse_relations_script(
    out: &mut String,
    relations: &[ClickHouseExportRelation],
) {
    for relation in relations {
        out.push('\n');
        match relation.relation_kind {
            ClickHouseExportRelationKind::Table => {
                out.push_str(&format!("/* table `{}` */\n", relation.name));
            }
            ClickHouseExportRelationKind::View => {
                out.push_str(&format!("/* view `{}` */\n", relation.name));
            }
        }
        out.push_str(&ensure_semicolon(&relation.ddl));
        out.push('\n');
    }
}

pub(super) fn build_clickhouse_export_script(
    metadata: &ClickHouseExportMetadata,
    data_blocks: &[ClickHouseExportDataBlock],
    include_data: bool,
    max_rows: u64,
    token: &QueryCancellation,
) -> Result<String, String> {
    token.check()?;
    let mut out = String::new();
    out.push_str("-- DB Connect ClickHouse export\n");
    out.push_str(&format!(
        "-- Source database: {} | include_data: {} | max_rows_per_table: {}\n",
        metadata.database, include_data, max_rows
    ));
    out.push_str("-- ClickHouse 首版不导出触发器、外键、例程或事件。\n");
    out.push_str(&format!(
        "CREATE DATABASE IF NOT EXISTS {};\n",
        clickhouse::clickhouse_id(&metadata.database)
    ));
    out.push_str(&format!(
        "USE {};\n",
        clickhouse::clickhouse_id(&metadata.database)
    ));

    push_clickhouse_relations_script(&mut out, &metadata.tables);
    push_clickhouse_relations_script(&mut out, &metadata.views);

    if include_data {
        out.push_str("\n/* Data */\n");
        out.push_str(
            "-- ClickHouse data export is a per-table business loop using SELECT ... FORMAT Values; metadata is not queried in this loop.\n",
        );
        for block in data_blocks {
            token.check()?;
            if block.rows_sql.trim().is_empty() {
                continue;
            }
            out.push('\n');
            out.push_str(&format!(
                "/* `{}` rows: {} */\n",
                block.table, block.row_count
            ));
            out.push_str(&format!(
                "INSERT INTO {} FORMAT Values\n",
                clickhouse::clickhouse_table_ref(&metadata.database, &block.table)
            ));
            out.push_str(block.rows_sql.trim_end());
            out.push_str("\n;\n");
        }
    }

    Ok(out)
}

pub async fn export(
    client: &clickhouse_rs::Client,
    options: SqlExportOptions<'_>,
    file: SqlExportFile,
) -> Result<SqlExportSummary, String> {
    let start = Instant::now();
    let SqlExportOptions {
        token,
        database,
        table,
        include_data,
        max_rows,
        progress,
    } = options;
    let metadata = token
        .run(load_clickhouse_export_metadata(client, database, table))
        .await?;
    ensure_export_table_exists(table, !metadata.tables.is_empty())?;
    token.check()?;
    let metadata_steps = metadata.tables.len() + metadata.views.len();
    let data_steps = if include_data {
        metadata.tables.len()
    } else {
        0
    };
    let total_steps_u32 = (metadata_steps + data_steps).max(1) as u32;
    progress(0, total_steps_u32);

    let (data_blocks, insert_rows) = if !include_data {
        (Vec::new(), 0)
    } else if let Some(table) = table {
        let block =
            load_clickhouse_export_data_block(client, database, table, max_rows, token).await?;
        let row_count = block.row_count;
        (vec![block], row_count)
    } else {
        load_clickhouse_export_data_blocks(
            client,
            &metadata,
            metadata_steps as u32,
            total_steps_u32,
            options,
        )
        .await?
    };
    let script =
        build_clickhouse_export_script(&metadata, &data_blocks, include_data, max_rows, token)?;
    write_export_script(file, &script, token)?;

    progress(total_steps_u32, total_steps_u32);

    Ok(SqlExportSummary {
        tables_exported: metadata.tables.len() as u32,
        views_exported: metadata.views.len() as u32,
        routines_exported: 0,
        triggers_exported: 0,
        events_exported: 0,
        insert_rows,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod question_mark_tests {
    /// 表名中的 `?` 不是占位符，导出必须能走到发送请求这一步。
    #[tokio::test]
    async fn clickhouse_export_reads_tables_named_with_question_marks() {
        let client = clickhouse_rs::Client::default().with_url("http://127.0.0.1:1");
        let error =
            super::fetch_clickhouse_values_rows(&client, "SELECT * FROM `d`.`t?`", "导出失败")
                .await
                .unwrap_err();
        assert!(!error.contains("unbound query argument"), "{error}");
    }
}
