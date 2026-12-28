//! ClickHouse 导出：元数据与数据块加载、脚本生成。

use crate::db_ws::db::clickhouse;
use crate::db_ws::db::table_query::QueryCancellation;
use std::collections::HashSet;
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
    pub(super) data: ClickHouseExportData,
}

/// 一个对象的数据如何导出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ClickHouseExportData {
    /// 数据写入该对象名下。
    Rows,
    /// 视图没有自己的数据：普通视图，以及写入 `TO` 目标表的物化视图。
    None,
    /// 数据属于其他表或外部系统，只导出结构；附带引擎名称。
    StructureOnly(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClickHouseExportMetadata {
    pub(super) database: String,
    pub(super) tables: Vec<ClickHouseExportRelation>,
    pub(super) views: Vec<ClickHouseExportRelation>,
}

impl ClickHouseExportMetadata {
    fn relations_with_rows(&self) -> impl Iterator<Item = &ClickHouseExportRelation> {
        self.tables
            .iter()
            .chain(&self.views)
            .filter(|relation| relation.data == ClickHouseExportData::Rows)
    }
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
    pub(super) uuid: String,
    pub(super) engine: String,
    pub(super) engine_full: String,
    pub(super) create_table_query: String,
    pub(super) as_select: String,
}

/// 读取会消费上游的消息，任何情况下都不导出数据。
const STREAMING_ENGINES: &[&str] = &[
    "Kafka",
    "RabbitMQ",
    "NATS",
    "FileLog",
    "S3Queue",
    "AzureQueue",
];

/// 读写都转到其他表或外部系统，或读到的内容是临时生成的。
/// `system.tables.has_own_data` 只表示是否占用磁盘（Distributed 为 1，Memory 为 0），不能用来判断。
/// 未列出的引擎按保存数据处理，避免漏掉数据。
const PROXY_ENGINES: &[&str] = &[
    "Distributed",
    "Merge",
    "Buffer",
    "Alias",
    "Loop",
    "MySQL",
    "PostgreSQL",
    "MaterializedPostgreSQL",
    "ExternalDistributed",
    "MongoDB",
    "Redis",
    "SQLite",
    "ODBC",
    "JDBC",
    "YTsaurus",
    "ArrowFlight",
    "S3",
    "GCS",
    "OSS",
    "COSN",
    "HDFS",
    "Hive",
    "AzureBlobStorage",
    "URL",
    "Hudi",
    "Iceberg",
    "IcebergS3",
    "IcebergAzure",
    "IcebergHDFS",
    "IcebergLocal",
    "DeltaLake",
    "DeltaLakeS3",
    "DeltaLakeAzure",
    "DeltaLakeLocal",
    "Executable",
    "ExecutablePool",
    "GenerateRandom",
    "FuzzJSON",
    "FuzzQuery",
];

const NIL_UUID: &str = "00000000-0000-0000-0000-000000000000";

/// 不带 `TO` 的物化视图保存数据的内部表；`Ordinary` 库的对象没有 UUID，按视图名命名。
fn clickhouse_inner_table_name(view: &ClickHouseExportTableRow) -> String {
    if view.uuid.is_empty() || view.uuid == NIL_UUID {
        format!(".inner.{}", view.name)
    } else {
        format!(".inner_id.{}", view.uuid)
    }
}

/// `create_table_query` 中限定名的各种写法：服务器只在需要时加反引号。
fn clickhouse_qualified_names(database: &str, name: &str) -> [String; 4] {
    let quote = |id: &str| format!("`{}`", id.replace('\\', "\\\\").replace('`', "\\`"));
    let (quoted_database, quoted_name) = (quote(database), quote(name));
    [
        format!("{database}.{name}"),
        format!("{database}.{quoted_name}"),
        format!("{quoted_database}.{name}"),
        format!("{quoted_database}.{quoted_name}"),
    ]
}

/// 可刷新物化视图创建后会立即刷新一次，`APPEND` 模式下会重复写入目标表。
/// `EMPTY` 跳过这一次，之后仍按原计划刷新；`system.tables` 的定义不保留它，这里补上。
fn skip_clickhouse_initial_refresh(database: &str, row: &ClickHouseExportTableRow) -> String {
    let ddl = &row.create_table_query;
    let refreshable = ddl
        .strip_prefix("CREATE MATERIALIZED VIEW ")
        .is_some_and(|rest| {
            clickhouse_qualified_names(database, &row.name)
                .iter()
                .filter_map(|name| rest.strip_prefix(name.as_str()))
                .any(|rest| rest.starts_with(" REFRESH "))
        });
    let clause = ddl
        .rfind(&row.as_select)
        .filter(|_| refreshable && !row.as_select.is_empty())
        .and_then(|select| ddl[..select].rfind(" AS "));
    let Some(mut position) = clause else {
        return ddl.clone();
    };
    // `EMPTY` 须在 `DEFINER = ... SQL SECURITY ...` 之前。
    for keyword in [" SQL SECURITY ", " DEFINER = "] {
        if let Some(start) = ddl[..position].rfind(keyword) {
            if !ddl[start + keyword.len()..position].contains(' ') {
                position = start;
            }
        }
    }
    format!("{} EMPTY{}", &ddl[..position], &ddl[position..])
}

/// 物化视图创建时，来源、关联和目标都必须已存在；而且先写入一个视图的数据再创建读取它的视图，
/// 才不会触发后者重复写入。因此被引用的视图排在前面。
fn sort_clickhouse_views(
    database: &str,
    views: Vec<ClickHouseExportRelation>,
) -> Vec<ClickHouseExportRelation> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let names: Vec<_> = views
        .iter()
        .map(|view| clickhouse_qualified_names(database, &view.name))
        .collect();
    let references: Vec<Vec<usize>> = views
        .iter()
        .enumerate()
        .map(|(index, view)| {
            let mentions = |name: &String| {
                view.ddl.match_indices(name.as_str()).any(|(start, _)| {
                    let before = view.ddl[..start].chars().next_back();
                    let after = view.ddl[start + name.len()..].chars().next();
                    !before.is_some_and(|c| is_word(c) || c == '.') && !after.is_some_and(is_word)
                })
            };
            (0..views.len())
                .filter(|&other| other != index && names[other].iter().any(mentions))
                .collect()
        })
        .collect();
    let mut views: Vec<_> = views.into_iter().map(Some).collect();
    references_first(&references)
        .into_iter()
        .filter_map(|index| views[index].take())
        .collect()
}

pub(super) fn build_clickhouse_export_metadata(
    database: &str,
    table: Option<&str>,
    rows: Vec<ClickHouseExportTableRow>,
) -> ClickHouseExportMetadata {
    let is_view = |row: &ClickHouseExportTableRow| row.object_type.eq_ignore_ascii_case("VIEW");
    let names: HashSet<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    // 内部表随视图一起重建，数据写入视图名下。
    let inner_tables: HashSet<String> = rows
        .iter()
        .filter(|row| row.engine == "MaterializedView")
        .map(clickhouse_inner_table_name)
        .filter(|name| names.contains(name.as_str()))
        .collect();

    // 可刷新视图正在刷新时另有一张临时表，刷新结束就消失。
    let refresh_tables: HashSet<String> = rows
        .iter()
        .filter(|row| row.engine == "MaterializedView")
        .map(|row| format!(".tmp{}", clickhouse_inner_table_name(row)))
        .collect();

    let mut tables = Vec::new();
    let mut views = Vec::new();
    for row in &rows {
        if row.create_table_query.trim().is_empty()
            || inner_tables.contains(&row.name)
            || refresh_tables.contains(&row.name)
        {
            continue;
        }
        let (relation_kind, data) = if is_view(row) {
            let has_rows = row.engine == "MaterializedView"
                && inner_tables.contains(&clickhouse_inner_table_name(row));
            let data = if has_rows {
                ClickHouseExportData::Rows
            } else {
                ClickHouseExportData::None
            };
            (ClickHouseExportRelationKind::View, data)
        } else {
            let engine = row.engine.as_str();
            // 由表函数创建的表没有引擎定义，读写都由表函数转到别处。
            let proxy = PROXY_ENGINES.contains(&engine) || row.engine_full.is_empty();
            // 单表导出时用户明确要这张表的数据，且脚本中没有底层表，不会重复。
            let structure_only = STREAMING_ENGINES.contains(&engine) || (proxy && table.is_none());
            let data = if structure_only {
                ClickHouseExportData::StructureOnly(row.engine.clone())
            } else {
                ClickHouseExportData::Rows
            };
            (ClickHouseExportRelationKind::Table, data)
        };
        let relation = ClickHouseExportRelation {
            name: row.name.clone(),
            relation_kind: relation_kind.clone(),
            ddl: skip_clickhouse_initial_refresh(database, row),
            data,
        };
        match relation_kind {
            ClickHouseExportRelationKind::Table => tables.push(relation),
            ClickHouseExportRelationKind::View => views.push(relation),
        }
    }

    ClickHouseExportMetadata {
        database: database.to_string(),
        tables,
        views: sort_clickhouse_views(database, views),
    }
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
            toString(uuid) AS uuid, engine, engine_full, create_table_query, as_select \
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

    Ok(build_clickhouse_export_metadata(database, table, rows))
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

    for (idx, table) in metadata.relations_with_rows().enumerate() {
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

fn push_clickhouse_relation_script(out: &mut String, relation: &ClickHouseExportRelation) {
    let kind = match relation.relation_kind {
        ClickHouseExportRelationKind::Table => "table",
        ClickHouseExportRelationKind::View => "view",
    };
    out.push_str(&format!("\n/* {kind} `{}` */\n", relation.name));
    out.push_str(&ensure_semicolon(&relation.ddl));
    out.push('\n');
}

fn push_clickhouse_data_script(
    out: &mut String,
    database: &str,
    block: &ClickHouseExportDataBlock,
) {
    if block.rows_sql.trim().is_empty() {
        return;
    }
    out.push_str(&format!(
        "\n/* `{}` rows: {} */\n",
        block.table, block.row_count
    ));
    out.push_str(&format!(
        "INSERT INTO {} FORMAT Values\n",
        clickhouse::clickhouse_table_ref(database, &block.table)
    ));
    out.push_str(block.rows_sql.trim_end());
    out.push_str("\n;\n");
}

/// 视图在表数据之后创建：物化视图已存在时，写入来源表会触发它再写一遍目标表。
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

    for table in &metadata.tables {
        push_clickhouse_relation_script(&mut out, table);
    }

    if include_data {
        out.push_str("\n/* Data */\n");
        out.push_str(
            "-- ClickHouse data export is a per-table business loop using SELECT ... FORMAT Values; metadata is not queried in this loop.\n",
        );
        for table in &metadata.tables {
            if let ClickHouseExportData::StructureOnly(engine) = &table.data {
                out.push_str(&format!(
                    "/* `{}` 的 {engine} 引擎自身不保存数据，只导出结构{} */\n",
                    table.name,
                    if engine == "Buffer" {
                        "；缓冲区中尚未写入目标表的行不在脚本中，可先执行 OPTIMIZE TABLE 再导出"
                    } else {
                        ""
                    }
                ));
            }
        }
    }
    let block_of = |relation: &ClickHouseExportRelation| {
        data_blocks
            .iter()
            .find(|block| include_data && block.table == relation.name)
    };
    for block in metadata.tables.iter().filter_map(block_of) {
        token.check()?;
        push_clickhouse_data_script(&mut out, &metadata.database, block);
    }
    for view in &metadata.views {
        token.check()?;
        push_clickhouse_relation_script(&mut out, view);
        if let Some(block) = block_of(view) {
            push_clickhouse_data_script(&mut out, &metadata.database, block);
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
        metadata.relations_with_rows().count()
    } else {
        0
    };
    let total_steps_u32 = (metadata_steps + data_steps).max(1) as u32;
    progress(0, total_steps_u32);

    let (data_blocks, insert_rows) = if !include_data {
        (Vec::new(), 0)
    } else if let Some(relation) = metadata
        .relations_with_rows()
        .next()
        .filter(|_| table.is_some())
    {
        let block =
            load_clickhouse_export_data_block(client, database, &relation.name, max_rows, token)
                .await?;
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
