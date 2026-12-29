use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::db_ws::db::adapter::DatabaseAdapter;
use crate::db_ws::db::schema_compare::{
    align_source_names, compare_table_columns, ColumnRules, NameConflicts, NameKeys, TableSnapshot,
};
use crate::db_ws::models::types::{
    DatabaseSyncBlocker, DatabaseSyncOperation, DatabaseSyncOperationKind, DatabaseSyncPlanSummary,
    DatabaseSyncPreview, DatabaseSyncRequest, DatabaseSyncRisk, DatabaseSyncSkippedItem,
};

pub(crate) mod clickhouse;
pub(crate) mod mysql;
pub(crate) mod postgres;
pub(crate) mod sqlite;
pub(crate) mod sqlserver;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub enum ColumnSyncMetadata {
    MySql {
        generation_expression: String,
        primary_key_ordinal: Option<u32>,
    },
    Postgres {
        identity_generation: String,
        generated_kind: String,
        generation_expression: Option<String>,
        default_expression: Option<String>,
        is_user_defined: bool,
        type_schema: String,
        type_name: String,
        /// 带 schema 的排序规则名；类型不支持排序规则时为 `None`。
        collation: Option<String>,
        primary_key_ordinal: Option<u32>,
    },
    Sqlite {
        hidden: i64,
        primary_key_ordinal: Option<u32>,
    },
    SqlServer {
        is_identity: bool,
        identity_seed: Option<String>,
        identity_increment: Option<String>,
        computed_definition: Option<String>,
        default_expression: Option<String>,
        default_constraint_name: Option<String>,
        default_constraint_is_system_named: Option<bool>,
        is_user_defined: bool,
        type_schema: String,
        type_name: String,
        collation: Option<String>,
        primary_key_ordinal: Option<u32>,
        is_hidden: bool,
        generated_always_type: i32,
        is_sparse: bool,
        is_column_set: bool,
        is_filestream: bool,
        is_rowguidcol: bool,
        is_masked: bool,
        encryption_type: Option<i32>,
    },
    ClickHouse {
        default_kind: String,
        default_expression: String,
        compression_codec: String,
        ttl_expression: String,
        unsupported_clauses: Vec<String>,
        is_in_partition_key: bool,
        is_in_sorting_key: bool,
        is_in_primary_key: bool,
        is_in_sampling_key: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub enum TableSyncMetadata {
    MySql {
        engine: String,
        create_options: String,
        partitioned: bool,
        comment: String,
        columns: BTreeMap<String, ColumnSyncMetadata>,
    },
    Postgres {
        relkind: String,
        table_comment: String,
        primary_key_constraint: Option<String>,
        columns: BTreeMap<String, ColumnSyncMetadata>,
    },
    Sqlite {
        create_sql: String,
        columns: BTreeMap<String, ColumnSyncMetadata>,
    },
    SqlServer {
        table_comment: String,
        primary_key_constraint: Option<String>,
        temporal_type: i32,
        is_memory_optimized: bool,
        is_node: bool,
        is_edge: bool,
        is_filetable: bool,
        columns: BTreeMap<String, ColumnSyncMetadata>,
    },
    ClickHouse {
        engine: String,
        engine_full: String,
        create_table_query: String,
        sorting_key: String,
        partition_key: String,
        primary_key: String,
        sampling_key: String,
        table_ttl: String,
        settings: String,
        unsupported_definitions: Vec<String>,
        comment: String,
        columns: BTreeMap<String, ColumnSyncMetadata>,
    },
}

impl TableSyncMetadata {
    /// 排序规则只用于在修改字段时保留目标端原值，不作为两端的差异。
    fn without_collations(&self) -> Self {
        let mut metadata = self.clone();
        if let Self::Postgres { columns, .. } | Self::SqlServer { columns, .. } = &mut metadata {
            for column in columns.values_mut() {
                if let ColumnSyncMetadata::Postgres { collation, .. }
                | ColumnSyncMetadata::SqlServer { collation, .. } = column
                {
                    *collation = None;
                }
            }
        }
        metadata
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct SyncSchemaSnapshot {
    pub tables: Vec<TableSnapshot>,
    pub metadata: BTreeMap<String, TableSyncMetadata>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OperationPhase {
    CreateTable,
    AddColumn,
    AlterColumn,
    DropColumn,
    DropTable,
}

#[derive(Debug, Clone)]
pub struct PendingOperation {
    phase: OperationPhase,
    table_name: String,
    kind: DatabaseSyncOperationKind,
    summary: String,
    risk: DatabaseSyncRisk,
    sql: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct PlanFragments {
    pub operations: Vec<PendingOperation>,
    pub skipped_items: Vec<DatabaseSyncSkippedItem>,
    pub blockers: Vec<DatabaseSyncBlocker>,
}

impl PlanFragments {
    pub fn operation(
        &mut self,
        phase: OperationPhase,
        table_name: &str,
        kind: DatabaseSyncOperationKind,
        risk: DatabaseSyncRisk,
        summary: &str,
        sql: Vec<String>,
    ) {
        self.operations.push(PendingOperation {
            phase,
            table_name: table_name.to_string(),
            kind,
            summary: summary.to_string(),
            risk,
            sql,
        });
    }

    pub fn skip(&mut self, table_name: &str, summary: &str, reason: &str) {
        self.skipped_items.push(DatabaseSyncSkippedItem {
            table_name: table_name.to_string(),
            summary: summary.to_string(),
            reason: reason.to_string(),
        });
    }

    pub fn block(&mut self, table_name: &str, summary: &str, reason: &str) {
        self.blockers.push(DatabaseSyncBlocker {
            table_name: table_name.to_string(),
            summary: summary.to_string(),
            reason: reason.to_string(),
        });
    }
}

/// 共有字段在源端的最大序号。只能追加字段的数据库中，源端独有字段须排在它之后，
/// 追加到目标端末尾才能保持与源端一致的先后顺序。
fn last_common_source_position(source: &TableSnapshot, target: &TableSnapshot) -> u32 {
    let target_names = target
        .columns
        .iter()
        .map(|(name, _)| name)
        .collect::<BTreeSet<_>>();
    source
        .columns
        .iter()
        .filter(|(name, _)| target_names.contains(name))
        .map(|(_, column)| column.ordinal_position)
        .max()
        .unwrap_or_default()
}

#[derive(Clone, Copy)]
pub struct TablePlanContext<'a> {
    pub target_database: &'a str,
    pub source: Option<&'a TableSnapshot>,
    pub target: Option<&'a TableSnapshot>,
    pub source_metadata: Option<&'a TableSyncMetadata>,
    pub target_metadata: Option<&'a TableSyncMetadata>,
    pub include_drops: bool,
}

/// 各引擎生成同步计划的规则，由 `DatabaseAdapter::sync_dialect` 提供。只处理已读取的快照，
/// 不访问数据库。所有方法都没有默认实现，新增引擎时遗漏会直接编译失败。
pub trait SyncDialect: Send + Sync {
    /// 错误信息中使用的引擎名称。
    fn name(&self) -> &'static str;

    fn column_rules(&self) -> ColumnRules;

    /// 元数据是否由本引擎读取。
    fn owns_table_metadata(&self, metadata: &TableSyncMetadata) -> bool;

    fn owns_column_metadata(&self, metadata: &ColumnSyncMetadata) -> bool;

    fn native_metadata_differs(
        &self,
        source: Option<&TableSyncMetadata>,
        target: Option<&TableSyncMetadata>,
    ) -> bool;

    /// 规划单张表；不能同步的原生差异必须记为阻断项。
    fn plan_table(&self, context: TablePlanContext<'_>) -> PlanFragments;
}

pub(crate) async fn load_sync_schema_snapshot(
    adapter: &dyn DatabaseAdapter,
    database: &str,
) -> Result<SyncSchemaSnapshot, String> {
    let tables = adapter.schema_snapshot(database).await?;
    let metadata = adapter.sync_metadata(database).await?;
    Ok(SyncSchemaSnapshot { tables, metadata })
}

fn metadata_columns(metadata: &TableSyncMetadata) -> &BTreeMap<String, ColumnSyncMetadata> {
    match metadata {
        TableSyncMetadata::MySql { columns, .. }
        | TableSyncMetadata::Postgres { columns, .. }
        | TableSyncMetadata::Sqlite { columns, .. }
        | TableSyncMetadata::SqlServer { columns, .. }
        | TableSyncMetadata::ClickHouse { columns, .. } => columns,
    }
}

fn metadata_columns_mut(
    metadata: &mut TableSyncMetadata,
) -> &mut BTreeMap<String, ColumnSyncMetadata> {
    match metadata {
        TableSyncMetadata::MySql { columns, .. }
        | TableSyncMetadata::Postgres { columns, .. }
        | TableSyncMetadata::Sqlite { columns, .. }
        | TableSyncMetadata::SqlServer { columns, .. }
        | TableSyncMetadata::ClickHouse { columns, .. } => columns,
    }
}

/// 与对比使用同一规则对齐源端名称，原生元数据中的表名和字段名随快照一起改写。
fn align_source_snapshot(
    keys: &NameKeys,
    source: &SyncSchemaSnapshot,
    target: &SyncSchemaSnapshot,
) -> (SyncSchemaSnapshot, NameConflicts) {
    let mut aligned = source.clone();
    let conflicts = align_source_names(keys, &mut aligned.tables, &target.tables);
    for (original, table) in source.tables.iter().zip(&aligned.tables) {
        let Some(mut metadata) = aligned.metadata.remove(&original.name) else {
            continue;
        };
        let columns = metadata_columns_mut(&mut metadata);
        for ((original, _), (name, _)) in original.columns.iter().zip(&table.columns) {
            if let Some(column) = columns.remove(original) {
                columns.insert(name.clone(), column);
            }
        }
        aligned.metadata.insert(table.name.clone(), metadata);
    }
    (aligned, conflicts)
}

fn validate_snapshot_metadata(
    dialect: &dyn SyncDialect,
    endpoint: &str,
    snapshot: &SyncSchemaSnapshot,
) -> Result<(), String> {
    for (table_name, metadata) in &snapshot.metadata {
        if !dialect.owns_table_metadata(metadata) {
            return Err(format!(
                "{endpoint}表 {table_name} 的原生元数据与 {} 方言不兼容",
                dialect.name()
            ));
        }
        if let Some((column_name, _)) = metadata_columns(metadata)
            .iter()
            .find(|(_, metadata)| !dialect.owns_column_metadata(metadata))
        {
            return Err(format!(
                "{endpoint}表 {table_name} 字段 {column_name} 的原生元数据与 {} 方言不兼容",
                dialect.name()
            ));
        }
    }
    Ok(())
}

pub(crate) fn build_database_sync_preview(
    dialect: &dyn SyncDialect,
    name_keys: &NameKeys,
    request: &DatabaseSyncRequest,
    source: &SyncSchemaSnapshot,
    target: &SyncSchemaSnapshot,
) -> Result<DatabaseSyncPreview, String> {
    let selected = normalize_selected_tables(&request.selected_tables)?;
    validate_snapshot_metadata(dialect, "源端", source)?;
    validate_snapshot_metadata(dialect, "目标端", target)?;
    let (source, conflicts) = &align_source_snapshot(name_keys, source, target);

    let source_tables = source
        .tables
        .iter()
        .map(|table| (table.name.as_str(), table))
        .collect::<BTreeMap<_, _>>();
    let target_tables = target
        .tables
        .iter()
        .map(|table| (table.name.as_str(), table))
        .collect::<BTreeMap<_, _>>();
    let mut fragments = PlanFragments::default();
    for table_name in &selected {
        let source_table = source_tables.get(table_name.as_str()).copied();
        let target_table = target_tables.get(table_name.as_str()).copied();
        if source_table.is_none() && target_table.is_none() {
            return Err(format!("所选表 {table_name} 已不存在，请重新对比"));
        }

        let source_metadata = source.metadata.get(table_name);
        let target_metadata = target.metadata.get(table_name);
        let public_difference = match (source_table, target_table) {
            (Some(source_table), Some(target_table)) => {
                !compare_table_columns(dialect.column_rules(), source_table, target_table)
                    .is_empty()
            }
            _ => true,
        };
        let native_difference = dialect.native_metadata_differs(source_metadata, target_metadata);
        if !public_difference && !native_difference {
            return Err(format!("所选表 {table_name} 已不存在差异，请重新对比"));
        }

        if let Some(reason) = conflicts.get(table_name) {
            fragments.block(table_name, &format!("无法同步表 {table_name}"), reason);
            continue;
        }

        let context = TablePlanContext {
            target_database: &request.target.database,
            source: source_table,
            target: target_table,
            source_metadata,
            target_metadata,
            include_drops: request.include_drops,
        };
        let mut table_plan = dialect.plan_table(context);
        if !public_difference
            && native_difference
            && table_plan.operations.is_empty()
            && table_plan.skipped_items.is_empty()
            && table_plan.blockers.is_empty()
        {
            table_plan.block(
                table_name,
                &format!("无法规划表 {table_name} 的原生元数据变更"),
                &format!("{} 方言未能安全表达检测到的原生元数据差异", dialect.name()),
            );
        }
        fragments.operations.append(&mut table_plan.operations);
        fragments
            .skipped_items
            .append(&mut table_plan.skipped_items);
        fragments.blockers.append(&mut table_plan.blockers);
    }

    finalize_preview(request, source, target, fragments)
}

pub(crate) fn normalize_selected_tables(values: &[String]) -> Result<Vec<String>, String> {
    let tables = values
        .iter()
        .map(|value| {
            if value.trim().is_empty() {
                Err("同步表名不能为空".to_string())
            } else {
                Ok(value.clone())
            }
        })
        .collect::<Result<BTreeSet<_>, _>>()?
        .into_iter()
        .collect::<Vec<_>>();
    if tables.is_empty() {
        return Err("请至少选择一张差异表".to_string());
    }
    Ok(tables)
}

#[derive(Serialize, specta::Type)]
struct FingerprintPayload<'a> {
    request: &'a DatabaseSyncRequest,
    source_tables: BTreeMap<&'a str, (TableSnapshot, Option<&'a TableSyncMetadata>)>,
    target_tables: BTreeMap<&'a str, (TableSnapshot, Option<&'a TableSyncMetadata>)>,
    operations: &'a [DatabaseSyncOperation],
    skipped_items: &'a [DatabaseSyncSkippedItem],
    blockers: &'a [DatabaseSyncBlocker],
}

fn fingerprint_tables<'a>(
    snapshot: &'a SyncSchemaSnapshot,
    selected: &[String],
) -> BTreeMap<&'a str, (TableSnapshot, Option<&'a TableSyncMetadata>)> {
    snapshot
        .tables
        .iter()
        .filter(|table| selected.binary_search(&table.name).is_ok())
        .map(|table| {
            let mut canonical_table = table.clone();
            canonical_table.columns.sort_by(|left, right| {
                left.1
                    .ordinal_position
                    .cmp(&right.1.ordinal_position)
                    .then_with(|| left.0.cmp(&right.0))
            });
            (
                table.name.as_str(),
                (canonical_table, snapshot.metadata.get(&table.name)),
            )
        })
        .collect()
}

pub(crate) fn finalize_preview(
    request: &DatabaseSyncRequest,
    source: &SyncSchemaSnapshot,
    target: &SyncSchemaSnapshot,
    mut fragments: PlanFragments,
) -> Result<DatabaseSyncPreview, String> {
    let selected = normalize_selected_tables(&request.selected_tables)?;
    if !request.include_drops {
        let (drop_operations, retained_operations): (Vec<_>, Vec<_>) =
            fragments.operations.into_iter().partition(|operation| {
                matches!(
                    operation.kind,
                    DatabaseSyncOperationKind::DropColumn | DatabaseSyncOperationKind::DropTable
                )
            });
        fragments.operations = retained_operations;
        fragments
            .skipped_items
            .extend(
                drop_operations
                    .into_iter()
                    .map(|operation| DatabaseSyncSkippedItem {
                        table_name: operation.table_name,
                        summary: operation.summary,
                        reason: "未开启包含删除操作".to_string(),
                    }),
            );
    }
    fragments.operations.sort_by(|left, right| {
        left.phase
            .cmp(&right.phase)
            .then_with(|| left.table_name.cmp(&right.table_name))
            .then_with(|| operation_kind_key(left.kind).cmp(operation_kind_key(right.kind)))
            .then_with(|| left.summary.cmp(&right.summary))
            .then_with(|| operation_risk_key(left.risk).cmp(&operation_risk_key(right.risk)))
            .then_with(|| left.sql.cmp(&right.sql))
    });
    fragments.skipped_items.sort_by(|a, b| {
        a.table_name
            .cmp(&b.table_name)
            .then_with(|| a.summary.cmp(&b.summary))
            .then_with(|| a.reason.cmp(&b.reason))
    });
    fragments.blockers.sort_by(|a, b| {
        a.table_name
            .cmp(&b.table_name)
            .then_with(|| a.summary.cmp(&b.summary))
            .then_with(|| a.reason.cmp(&b.reason))
    });
    let operations = fragments
        .operations
        .into_iter()
        .enumerate()
        .map(|(index, operation)| {
            let identity = format!(
                "{}\0{}\0{}",
                index + 1,
                operation.table_name,
                operation_kind_key(operation.kind),
            );
            let suffix = format!("{:x}", Sha256::digest(identity.as_bytes()));
            DatabaseSyncOperation {
                id: format!("op-{:04}-{}", index + 1, &suffix[..12]),
                table_name: operation.table_name,
                kind: operation.kind,
                summary: operation.summary,
                risk: operation.risk,
                sql: operation.sql,
            }
        })
        .collect::<Vec<_>>();
    let summary = DatabaseSyncPlanSummary {
        selected_tables: selected.len(),
        executable_operations: operations.len(),
        high_risk_operations: operations
            .iter()
            .filter(|item| item.risk == DatabaseSyncRisk::High)
            .count(),
        destructive_operations: operations
            .iter()
            .filter(|item| item.risk == DatabaseSyncRisk::Destructive)
            .count(),
        skipped_items: fragments.skipped_items.len(),
        blockers: fragments.blockers.len(),
    };
    let source_map = fingerprint_tables(source, &selected);
    let target_map = fingerprint_tables(target, &selected);
    let mut canonical_request = request.clone();
    canonical_request.selected_tables = selected;
    let payload = FingerprintPayload {
        request: &canonical_request,
        source_tables: source_map,
        target_tables: target_map,
        operations: &operations,
        skipped_items: &fragments.skipped_items,
        blockers: &fragments.blockers,
    };
    let bytes =
        serde_json::to_vec(&payload).map_err(|error| format!("生成同步计划指纹失败: {error}"))?;
    let plan_fingerprint = format!("{:x}", Sha256::digest(bytes));
    let can_execute = !operations.is_empty() && fragments.blockers.is_empty();
    Ok(DatabaseSyncPreview {
        plan_fingerprint,
        summary,
        operations,
        skipped_items: fragments.skipped_items,
        blockers: fragments.blockers,
        can_execute,
    })
}

fn operation_kind_key(kind: DatabaseSyncOperationKind) -> &'static str {
    match kind {
        DatabaseSyncOperationKind::CreateTable => "create_table",
        DatabaseSyncOperationKind::AddColumn => "add_column",
        DatabaseSyncOperationKind::AlterColumn => "alter_column",
        DatabaseSyncOperationKind::ReplacePrimaryKey => "replace_primary_key",
        DatabaseSyncOperationKind::DropColumn => "drop_column",
        DatabaseSyncOperationKind::DropTable => "drop_table",
        DatabaseSyncOperationKind::UpdateComment => "update_comment",
    }
}

fn operation_risk_key(risk: DatabaseSyncRisk) -> u8 {
    match risk {
        DatabaseSyncRisk::Normal => 0,
        DatabaseSyncRisk::High => 1,
        DatabaseSyncRisk::Destructive => 2,
    }
}

pub(crate) fn primary_key_columns(table: &TableSnapshot) -> Vec<String> {
    table
        .columns
        .iter()
        .filter(|(_, details)| details.primary_key)
        .map(|(name, _)| name.clone())
        .collect()
}

/// `native_is_high_risk` 由各引擎的 `is_high_risk_column` 判断。
pub(crate) fn add_column_risk(
    column: &crate::db_ws::models::types::ColumnSnapshot,
    native_is_high_risk: bool,
) -> DatabaseSyncRisk {
    let snapshot_is_high_risk =
        !column.nullable || column.default_value.is_some() || !column.extra.trim().is_empty();
    if snapshot_is_high_risk || native_is_high_risk {
        DatabaseSyncRisk::High
    } else {
        DatabaseSyncRisk::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::db::schema_compare::{self, NameKey};
    use crate::db_ws::models::types::{
        ColumnSnapshot, DatabaseCompareEndpointRequest, DatabaseSyncOperationKind,
        DatabaseSyncRequest, DatabaseSyncRisk, DatabaseType,
    };

    fn dialect(database_type: DatabaseType) -> &'static dyn SyncDialect {
        match database_type {
            DatabaseType::MySql => &mysql::MySqlSyncDialect,
            DatabaseType::Postgres => &postgres::PostgresSyncDialect,
            DatabaseType::Sqlite => &sqlite::SqliteSyncDialect,
            DatabaseType::SqlServer => &sqlserver::SqlServerSyncDialect,
            DatabaseType::ClickHouse => &clickhouse::ClickHouseSyncDialect,
        }
    }

    /// 服务器区分大小写时的规则。
    fn name_keys(database_type: DatabaseType) -> NameKeys {
        match database_type {
            DatabaseType::MySql => schema_compare::mysql::CASE_SENSITIVE_NAME_KEYS,
            DatabaseType::Postgres => schema_compare::postgres::NAME_KEYS,
            DatabaseType::Sqlite => schema_compare::sqlite::NAME_KEYS,
            DatabaseType::SqlServer => NameKeys {
                table: NameKey::Rule(schema_compare::exact_name),
                column: NameKey::Rule(schema_compare::exact_name),
            },
            DatabaseType::ClickHouse => schema_compare::clickhouse::NAME_KEYS,
        }
    }

    /// 服务器不区分大小写时逐个给出的规则：这里列出的名称按小写归为一组，其余互不相同。
    fn listed_key() -> NameKey {
        let names = ["Users", "users", "Name", "name", "Id", "id"];
        let keys = names.map(|name| (name.to_string(), name.to_lowercase()));
        NameKey::Listed(BTreeMap::from(keys))
    }

    fn request(selected_tables: Vec<&str>, include_drops: bool) -> DatabaseSyncRequest {
        DatabaseSyncRequest {
            source: DatabaseCompareEndpointRequest {
                saved_connection_id: "source".to_string(),
                database: "app".to_string(),
            },
            target: DatabaseCompareEndpointRequest {
                saved_connection_id: "target".to_string(),
                database: "app_copy".to_string(),
            },
            selected_tables: selected_tables.into_iter().map(str::to_string).collect(),
            include_drops,
        }
    }

    fn table(name: &str, column_type: &str) -> TableSnapshot {
        TableSnapshot {
            name: name.to_string(),
            columns: vec![(
                "id".to_string(),
                ColumnSnapshot {
                    ordinal_position: 1,
                    column_type: column_type.to_string(),
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    primary_key_ordinal: None,
                    extra: String::new(),
                    generation_expression: None,
                    comment: String::new(),
                },
            )],
        }
    }

    fn snapshot(tables: Vec<TableSnapshot>) -> SyncSchemaSnapshot {
        SyncSchemaSnapshot {
            tables,
            metadata: BTreeMap::new(),
        }
    }

    fn mysql_metadata(
        generation_expression: &str,
        engine: &str,
    ) -> BTreeMap<String, TableSyncMetadata> {
        BTreeMap::from([(
            "users".to_string(),
            TableSyncMetadata::MySql {
                engine: engine.to_string(),
                create_options: String::new(),
                partitioned: false,
                comment: String::new(),
                columns: BTreeMap::from([(
                    "id".to_string(),
                    ColumnSyncMetadata::MySql {
                        generation_expression: generation_expression.to_string(),
                        primary_key_ordinal: Some(1),
                    },
                )]),
            },
        )])
    }

    fn native_metadata(database_type: DatabaseType) -> TableSyncMetadata {
        match database_type {
            DatabaseType::MySql => mysql_metadata("", "InnoDB")
                .remove("users")
                .expect("MySQL 测试元数据必须存在"),
            DatabaseType::Postgres => TableSyncMetadata::Postgres {
                relkind: "r".to_string(),
                table_comment: String::new(),
                primary_key_constraint: Some("users_pkey".to_string()),
                columns: BTreeMap::from([(
                    "id".to_string(),
                    ColumnSyncMetadata::Postgres {
                        identity_generation: String::new(),
                        generated_kind: "NEVER".to_string(),
                        generation_expression: None,
                        default_expression: None,
                        is_user_defined: false,
                        type_schema: "pg_catalog".to_string(),
                        type_name: "int8".to_string(),
                        collation: None,
                        primary_key_ordinal: Some(1),
                    },
                )]),
            },
            DatabaseType::Sqlite => TableSyncMetadata::Sqlite {
                create_sql: "CREATE TABLE users (id bigint PRIMARY KEY)".to_string(),
                columns: BTreeMap::from([(
                    "id".to_string(),
                    ColumnSyncMetadata::Sqlite {
                        hidden: 0,
                        primary_key_ordinal: Some(1),
                    },
                )]),
            },
            DatabaseType::SqlServer => TableSyncMetadata::SqlServer {
                table_comment: String::new(),
                primary_key_constraint: Some("PK_users".to_string()),
                temporal_type: 0,
                is_memory_optimized: false,
                is_node: false,
                is_edge: false,
                is_filetable: false,
                columns: BTreeMap::from([(
                    "id".to_string(),
                    ColumnSyncMetadata::SqlServer {
                        is_identity: false,
                        identity_seed: None,
                        identity_increment: None,
                        computed_definition: None,
                        default_expression: None,
                        default_constraint_name: None,
                        default_constraint_is_system_named: None,
                        is_user_defined: false,
                        type_schema: "sys".to_string(),
                        type_name: "bigint".to_string(),
                        collation: None,
                        primary_key_ordinal: Some(1),
                        is_hidden: false,
                        generated_always_type: 0,
                        is_sparse: false,
                        is_column_set: false,
                        is_filestream: false,
                        is_rowguidcol: false,
                        is_masked: false,
                        encryption_type: None,
                    },
                )]),
            },
            DatabaseType::ClickHouse => TableSyncMetadata::ClickHouse {
                engine: "MergeTree".to_string(),
                engine_full: "MergeTree ORDER BY id".to_string(),
                create_table_query: "CREATE TABLE users (id Int64) ENGINE = MergeTree ORDER BY id"
                    .to_string(),
                sorting_key: "id".to_string(),
                partition_key: String::new(),
                primary_key: "id".to_string(),
                sampling_key: String::new(),
                table_ttl: String::new(),
                settings: String::new(),
                unsupported_definitions: Vec::new(),
                comment: String::new(),
                columns: BTreeMap::from([(
                    "id".to_string(),
                    ColumnSyncMetadata::ClickHouse {
                        default_kind: String::new(),
                        default_expression: String::new(),
                        compression_codec: String::new(),
                        ttl_expression: String::new(),
                        unsupported_clauses: Vec::new(),
                        is_in_partition_key: false,
                        is_in_sorting_key: true,
                        is_in_primary_key: true,
                        is_in_sampling_key: false,
                    },
                )]),
            },
        }
    }

    #[test]
    fn build_preview_rejects_selected_table_that_is_no_longer_different() {
        for database_type in [
            DatabaseType::MySql,
            DatabaseType::Postgres,
            DatabaseType::Sqlite,
            DatabaseType::SqlServer,
            DatabaseType::ClickHouse,
        ] {
            let error = build_database_sync_preview(
                dialect(database_type),
                &name_keys(database_type),
                &request(vec!["users"], false),
                &snapshot(vec![table("users", "bigint")]),
                &snapshot(vec![table("users", "bigint")]),
            )
            .unwrap_err();

            assert_eq!(error, "所选表 users 已不存在差异，请重新对比");
        }
    }

    #[test]
    fn add_column_risk_covers_native_special_shapes_and_plain_nullable_columns() {
        let plain_nullable = ColumnSnapshot {
            ordinal_position: 2,
            column_type: "text".to_string(),
            nullable: true,
            default_value: None,
            primary_key: false,
            primary_key_ordinal: None,
            extra: String::new(),
            generation_expression: None,
            comment: String::new(),
        };
        assert_eq!(
            add_column_risk(&plain_nullable, false),
            DatabaseSyncRisk::Normal
        );
        let mut with_default = plain_nullable.clone();
        with_default.default_value = Some("42".to_string());
        assert_eq!(
            add_column_risk(&with_default, false),
            DatabaseSyncRisk::High
        );

        for database_type in [
            DatabaseType::MySql,
            DatabaseType::Postgres,
            DatabaseType::Sqlite,
            DatabaseType::SqlServer,
            DatabaseType::ClickHouse,
        ] {
            let mut table_metadata = native_metadata(database_type);
            let native_is_high_risk = match &mut table_metadata {
                TableSyncMetadata::MySql { columns, .. } => {
                    let ColumnSyncMetadata::MySql {
                        generation_expression,
                        ..
                    } = columns.get_mut("id").unwrap()
                    else {
                        unreachable!()
                    };
                    *generation_expression = "id + 1".to_string();
                    mysql::is_high_risk_column(&columns["id"])
                }
                TableSyncMetadata::Postgres { columns, .. } => {
                    let ColumnSyncMetadata::Postgres {
                        identity_generation,
                        ..
                    } = columns.get_mut("id").unwrap()
                    else {
                        unreachable!()
                    };
                    *identity_generation = "ALWAYS".to_string();
                    postgres::is_high_risk_column(&columns["id"])
                }
                TableSyncMetadata::Sqlite { columns, .. } => {
                    let ColumnSyncMetadata::Sqlite { hidden, .. } = columns.get_mut("id").unwrap()
                    else {
                        unreachable!()
                    };
                    *hidden = 2;
                    sqlite::is_high_risk_column(&columns["id"])
                }
                TableSyncMetadata::SqlServer { columns, .. } => {
                    let ColumnSyncMetadata::SqlServer {
                        computed_definition,
                        ..
                    } = columns.get_mut("id").unwrap()
                    else {
                        unreachable!()
                    };
                    *computed_definition = Some("([id]+1)".to_string());
                    sqlserver::is_high_risk_column(&columns["id"])
                }
                TableSyncMetadata::ClickHouse { columns, .. } => {
                    let ColumnSyncMetadata::ClickHouse {
                        default_kind,
                        default_expression,
                        ..
                    } = columns.get_mut("id").unwrap()
                    else {
                        unreachable!()
                    };
                    *default_kind = "ALIAS".to_string();
                    *default_expression = "id + 1".to_string();
                    clickhouse::is_high_risk_column(&columns["id"])
                }
            };
            assert_eq!(
                add_column_risk(&plain_nullable, native_is_high_risk),
                DatabaseSyncRisk::High,
                "{database_type:?}"
            );
        }
    }

    #[test]
    fn preview_summary_uses_highest_add_column_risk() {
        let target_table = table("users", "bigint");
        let mut source_table = target_table.clone();
        source_table.columns.push((
            "backfill_value".to_string(),
            ColumnSnapshot {
                ordinal_position: 2,
                column_type: "varchar(32)".to_string(),
                nullable: false,
                default_value: None,
                primary_key: false,
                primary_key_ordinal: None,
                extra: String::new(),
                generation_expression: None,
                comment: String::new(),
            },
        ));
        let mut source_metadata = mysql_metadata("", "InnoDB");
        let TableSyncMetadata::MySql { columns, .. } = source_metadata.get_mut("users").unwrap()
        else {
            unreachable!()
        };
        columns.insert(
            "backfill_value".to_string(),
            ColumnSyncMetadata::MySql {
                generation_expression: String::new(),
                primary_key_ordinal: None,
            },
        );
        let source = SyncSchemaSnapshot {
            tables: vec![source_table.clone()],
            metadata: source_metadata,
        };
        let target = SyncSchemaSnapshot {
            tables: vec![target_table.clone()],
            metadata: mysql_metadata("", "InnoDB"),
        };

        let high = build_database_sync_preview(
            dialect(DatabaseType::MySql),
            &name_keys(DatabaseType::MySql),
            &request(vec!["users"], false),
            &source,
            &target,
        )
        .unwrap();
        assert_eq!(high.operations[0].risk, DatabaseSyncRisk::High);
        assert_eq!(high.summary.high_risk_operations, 1);

        let mut nullable_source = source;
        nullable_source.tables[0].columns[1].1.nullable = true;
        let normal = build_database_sync_preview(
            dialect(DatabaseType::MySql),
            &name_keys(DatabaseType::MySql),
            &request(vec!["users"], false),
            &nullable_source,
            &target,
        )
        .unwrap();
        assert_eq!(normal.operations[0].risk, DatabaseSyncRisk::Normal);
        assert_eq!(normal.summary.high_risk_operations, 0);
    }

    #[test]
    fn compare_and_preview_match_names_by_the_same_engine_rule() {
        use crate::db_ws::db::schema_compare::compare_schema_snapshots;
        use crate::db_ws::models::types::CompareEndpointInfo;

        let endpoint = || CompareEndpointInfo {
            connection_id: String::new(),
            connection_name: String::new(),
            database: "app".to_string(),
        };
        // 主键字段 `id` 之外再加一个待比较的字段。
        let with_column = |table_name: &str, column: &str, database_type| {
            let mut table = table(table_name, "bigint");
            let mut details = table.columns[0].1.clone();
            details.ordinal_position = 2;
            details.nullable = true;
            details.primary_key = false;
            table.columns.push((column.to_string(), details));
            let mut metadata = native_metadata(database_type);
            let columns = metadata_columns_mut(&mut metadata);
            let mut native = columns["id"].clone();
            match &mut native {
                ColumnSyncMetadata::MySql {
                    primary_key_ordinal,
                    ..
                }
                | ColumnSyncMetadata::Postgres {
                    primary_key_ordinal,
                    ..
                }
                | ColumnSyncMetadata::Sqlite {
                    primary_key_ordinal,
                    ..
                }
                | ColumnSyncMetadata::SqlServer {
                    primary_key_ordinal,
                    ..
                } => *primary_key_ordinal = None,
                ColumnSyncMetadata::ClickHouse {
                    is_in_sorting_key,
                    is_in_primary_key,
                    ..
                } => (*is_in_sorting_key, *is_in_primary_key) = (false, false),
            }
            columns.insert(column.to_string(), native);
            SyncSchemaSnapshot {
                tables: vec![table],
                metadata: BTreeMap::from([(table_name.to_string(), metadata)]),
            }
        };
        let case_insensitive_mysql = NameKeys {
            table: listed_key(),
            ..name_keys(DatabaseType::MySql)
        };
        let case_insensitive_sqlserver = NameKeys {
            table: listed_key(),
            column: listed_key(),
        };
        // 依次为：表名 ASCII、字段名 ASCII、字段名 `É` 是否视为同名。
        for (database_type, keys, table_matches, column_matches, accented_matches) in [
            (DatabaseType::Sqlite, None, true, true, false),
            (DatabaseType::MySql, None, false, true, true),
            (
                DatabaseType::MySql,
                Some(case_insensitive_mysql),
                true,
                true,
                true,
            ),
            (DatabaseType::Postgres, None, false, false, false),
            (DatabaseType::SqlServer, None, false, false, false),
            (
                DatabaseType::SqlServer,
                Some(case_insensitive_sqlserver),
                true,
                true,
                false,
            ),
            (DatabaseType::ClickHouse, None, false, false, false),
        ] {
            let dialect = dialect(database_type);
            let keys = &keys.unwrap_or_else(|| name_keys(database_type));
            for (source_names, target_names, matches) in [
                (("Users", "name"), ("users", "name"), table_matches),
                (("users", "Name"), ("users", "name"), column_matches),
                (("users", "É"), ("users", "é"), accented_matches),
                // 重音不同始终是不同名称。
                (("users", "e"), ("users", "é"), false),
            ] {
                let source = with_column(source_names.0, source_names.1, database_type);
                let target = with_column(target_names.0, target_names.1, database_type);
                let case = format!("{database_type:?} {source_names:?} {target_names:?}");
                let compared = compare_schema_snapshots(
                    database_type,
                    dialect.column_rules(),
                    keys,
                    endpoint(),
                    endpoint(),
                    String::new(),
                    source.tables.clone(),
                    target.tables.clone(),
                );
                assert_eq!(compared.tables.is_empty(), matches, "{case}");

                let request = request(vec!["users"], true);
                let preview =
                    build_database_sync_preview(dialect, keys, &request, &source, &target);
                if matches {
                    let error = preview.unwrap_err();
                    assert_eq!(error, "所选表 users 已不存在差异，请重新对比", "{case}");
                } else {
                    let preview = preview.unwrap();
                    let drops = preview.summary.destructive_operations;
                    assert_eq!(drops, 1, "{case}: {preview:#?}");
                }
            }
        }
    }

    /// 只有主键顺序不同：各引擎都须在对比中列出，并得到可执行的计划或明确的阻断原因。
    #[test]
    fn compare_and_preview_agree_on_primary_key_order() {
        for (database_type, can_execute) in [
            (DatabaseType::MySql, true),
            (DatabaseType::Postgres, true),
            (DatabaseType::SqlServer, true),
            (DatabaseType::Sqlite, false),
            (DatabaseType::ClickHouse, false),
        ] {
            let with_key = |keys: [(&str, u32); 2]| {
                let mut table = table("users", "bigint");
                let details = table.columns.remove(0).1;
                let mut metadata = native_metadata(database_type);
                let native = metadata_columns_mut(&mut metadata).remove("id").unwrap();
                for ((name, ordinal), position) in keys.into_iter().zip(1..) {
                    let mut details = details.clone();
                    details.ordinal_position = position;
                    details.primary_key_ordinal = Some(ordinal);
                    table.columns.push((name.to_string(), details));
                    let mut native = native.clone();
                    if let ColumnSyncMetadata::MySql {
                        primary_key_ordinal,
                        ..
                    }
                    | ColumnSyncMetadata::Postgres {
                        primary_key_ordinal,
                        ..
                    }
                    | ColumnSyncMetadata::Sqlite {
                        primary_key_ordinal,
                        ..
                    }
                    | ColumnSyncMetadata::SqlServer {
                        primary_key_ordinal,
                        ..
                    } = &mut native
                    {
                        *primary_key_ordinal = Some(ordinal);
                    }
                    metadata_columns_mut(&mut metadata).insert(name.to_string(), native);
                }
                if let TableSyncMetadata::ClickHouse {
                    primary_key,
                    sorting_key,
                    engine_full,
                    ..
                } = &mut metadata
                {
                    let key = if keys[0].1 == 1 { "p, q" } else { "q, p" };
                    *primary_key = key.to_string();
                    *sorting_key = key.to_string();
                    *engine_full = format!("MergeTree ORDER BY ({key})");
                }
                SyncSchemaSnapshot {
                    tables: vec![table],
                    metadata: BTreeMap::from([("users".to_string(), metadata)]),
                }
            };
            let dialect = dialect(database_type);
            let source = with_key([("p", 1), ("q", 2)]);
            let target = with_key([("p", 2), ("q", 1)]);
            let differences =
                compare_table_columns(dialect.column_rules(), &source.tables[0], &target.tables[0]);
            assert_eq!(differences.len(), 2, "{database_type:?}");
            for difference in differences {
                assert_eq!(difference.changed_fields, ["primary_key_ordinal"]);
            }
            let preview = |target| {
                build_database_sync_preview(
                    dialect,
                    &name_keys(database_type),
                    &request(vec!["users"], true),
                    &source,
                    target,
                )
            };
            let changed = preview(&target).unwrap();
            assert_eq!(changed.can_execute, can_execute, "{changed:#?}");
            if can_execute {
                assert_eq!(changed.operations.len(), 1, "{changed:#?}");
                assert_eq!(
                    changed.operations[0].kind,
                    DatabaseSyncOperationKind::ReplacePrimaryKey
                );
                let sql = changed.operations[0].sql.join(";");
                // 字段定义没有变化，不需要修改字段。
                assert!(
                    !sql.contains("MODIFY") && !sql.contains("ALTER COLUMN"),
                    "{sql}"
                );
            } else {
                assert!(changed.blockers[0].reason.contains("主键"), "{changed:#?}");
            }
            assert_eq!(
                preview(&source).unwrap_err(),
                "所选表 users 已不存在差异，请重新对比"
            );
        }
    }

    /// 只有 MySQL 的表达式默认值忽略字段引用的大小写，其余一律按原文比较。
    #[test]
    fn compare_and_preview_ignore_column_case_only_in_mysql_default_expressions() {
        use crate::db_ws::db::schema_compare::compare_schema_snapshots;
        use crate::db_ws::models::types::CompareEndpointInfo;

        let endpoint = || CompareEndpointInfo {
            connection_id: String::new(),
            connection_name: String::new(),
            database: "app".to_string(),
        };
        let expression = schema_compare::mysql::EXPRESSION_DEFAULT;
        for (database_type, extra, matches) in [
            (DatabaseType::MySql, expression, true),
            (DatabaseType::MySql, "", false),
            (DatabaseType::Postgres, "", false),
            (DatabaseType::Sqlite, "", false),
            (DatabaseType::SqlServer, "", false),
            (DatabaseType::ClickHouse, "default", false),
        ] {
            let with_default = |default: &str| {
                let mut table = table("users", "bigint");
                let mut details = table.columns[0].1.clone();
                details.ordinal_position = 2;
                details.primary_key = false;
                details.default_value = Some(default.to_string());
                details.extra = extra.to_string();
                table.columns.push(("label".to_string(), details));
                let metadata = native_metadata(database_type);
                SyncSchemaSnapshot {
                    tables: vec![table],
                    metadata: BTreeMap::from([("users".to_string(), metadata)]),
                }
            };
            let dialect = dialect(database_type);
            let keys = &name_keys(database_type);
            for (source, target) in [("abs(Id)", "abs(id)"), ("abs(`Id`)", "abs(`id`)")] {
                let case = format!("{database_type:?} {extra:?} {source}");
                let (source, target) = (with_default(source), with_default(target));
                let compared = compare_schema_snapshots(
                    database_type,
                    dialect.column_rules(),
                    keys,
                    endpoint(),
                    endpoint(),
                    String::new(),
                    source.tables.clone(),
                    target.tables.clone(),
                );
                assert_eq!(compared.tables.is_empty(), matches, "{case}");
                let request = request(vec!["users"], true);
                let preview =
                    build_database_sync_preview(dialect, keys, &request, &source, &target);
                assert_eq!(preview.is_err(), matches, "{case}: {preview:#?}");
            }
        }
    }

    /// 源端区分大小写、目标端不区分：`Users` 与 `users` 在目标端只能是同一张表。
    #[test]
    fn preview_blocks_source_names_that_share_one_target_name() {
        let keys = NameKeys {
            table: listed_key(),
            column: listed_key(),
        };
        let table_with = |name: &str, columns: &[&str]| {
            let mut table = table(name, "bigint");
            let details = table.columns.remove(0).1;
            table.columns = columns
                .iter()
                .map(|column| (column.to_string(), details.clone()))
                .collect();
            table
        };
        let assert_blocked = |source: Vec<TableSnapshot>, target, table: &str, reason: &str| {
            let preview = build_database_sync_preview(
                dialect(DatabaseType::SqlServer),
                &keys,
                &request(vec![table], true),
                &snapshot(source),
                &snapshot(target),
            )
            .unwrap();
            assert!(!preview.can_execute);
            assert!(preview.operations.is_empty(), "{:#?}", preview.operations);
            assert_eq!(preview.blockers.len(), 1);
            assert_eq!(preview.blockers[0].table_name, table);
            assert!(preview.blockers[0].reason.contains(reason), "{preview:#?}");
        };

        for selected in ["Users", "users"] {
            for target in [vec![], vec![table_with("users", &["id"])]] {
                let source = vec![
                    table_with("Users", &["id"]),
                    table_with("users", &["id", "other"]),
                ];
                assert_blocked(source, target, selected, "表名 Users、users");
            }
        }
        // 字段名冲突时不能新增、删除其中任何一个。
        let source = || vec![table_with("Users", &["Name", "name"])];
        let target = vec![table_with("users", &["name"])];
        assert_blocked(source(), target, "users", "字段名 Name、name");
        assert_blocked(source(), vec![], "Users", "字段名 Name、name");
    }

    #[test]
    fn delete_disabled_preview_contains_skipped_item_and_no_drop_sql() {
        let preview = build_database_sync_preview(
            dialect(DatabaseType::MySql),
            &name_keys(DatabaseType::MySql),
            &request(vec!["legacy"], false),
            &snapshot(Vec::new()),
            &snapshot(vec![table("legacy", "bigint")]),
        )
        .unwrap();

        assert!(!preview.can_execute);
        assert!(preview.operations.is_empty());
        assert_eq!(preview.skipped_items.len(), 1);
        assert!(preview
            .operations
            .iter()
            .flat_map(|operation| &operation.sql)
            .all(|sql| !sql.to_ascii_uppercase().contains("DROP")));
    }

    #[test]
    fn build_preview_dispatches_generation_expression_difference_to_mysql_planner() {
        let mut source_table = table("users", "bigint");
        source_table.columns[0].1.extra = "STORED GENERATED".to_string();
        source_table.columns[0].1.generation_expression = Some("price * quantity".to_string());
        let mut target_table = source_table.clone();
        target_table.columns[0].1.generation_expression = Some("price + quantity".to_string());
        let source = SyncSchemaSnapshot {
            tables: vec![source_table],
            metadata: mysql_metadata("price * quantity", "InnoDB"),
        };
        let target = SyncSchemaSnapshot {
            tables: vec![target_table],
            metadata: mysql_metadata("price + quantity", "InnoDB"),
        };

        let preview = build_database_sync_preview(
            dialect(DatabaseType::MySql),
            &name_keys(DatabaseType::MySql),
            &request(vec!["users"], false),
            &source,
            &target,
        )
        .unwrap();

        assert!(preview.can_execute);
        assert_eq!(preview.operations.len(), 1);
        assert!(preview.operations[0].sql.iter().any(|sql| sql
            .contains("MODIFY COLUMN `id` bigint GENERATED ALWAYS AS (price * quantity) STORED")));
    }

    #[test]
    fn build_preview_surfaces_unplanned_native_metadata_difference_as_blocker() {
        let source = SyncSchemaSnapshot {
            tables: vec![table("users", "bigint")],
            metadata: mysql_metadata("", "InnoDB"),
        };
        let target = SyncSchemaSnapshot {
            tables: vec![table("users", "bigint")],
            metadata: mysql_metadata("", "MyISAM"),
        };

        let preview = build_database_sync_preview(
            dialect(DatabaseType::MySql),
            &name_keys(DatabaseType::MySql),
            &request(vec!["users"], false),
            &source,
            &target,
        )
        .unwrap();

        assert!(!preview.can_execute);
        assert!(preview.operations.is_empty());
        assert_eq!(preview.blockers.len(), 1);
        assert_eq!(preview.blockers[0].table_name, "users");
        assert!(preview.blockers[0].reason.contains("原生元数据差异"));
    }

    #[test]
    fn build_preview_blocks_partial_plan_when_public_and_unhandled_native_changes_coexist() {
        let mut source_table = table("users", "bigint");
        source_table.columns.push((
            "name".to_string(),
            ColumnSnapshot {
                ordinal_position: 2,
                column_type: "varchar(100)".to_string(),
                nullable: true,
                default_value: None,
                primary_key: false,
                primary_key_ordinal: None,
                extra: String::new(),
                generation_expression: None,
                comment: String::new(),
            },
        ));
        let mut source_mysql_metadata = mysql_metadata("", "InnoDB");
        let TableSyncMetadata::MySql { columns, .. } = source_mysql_metadata
            .get_mut("users")
            .expect("MySQL 测试元数据必须存在")
        else {
            unreachable!("MySQL 测试元数据必须是 MySql 变体");
        };
        columns.insert(
            "name".to_string(),
            ColumnSyncMetadata::MySql {
                generation_expression: String::new(),
                primary_key_ordinal: None,
            },
        );

        let mysql_preview = build_database_sync_preview(
            dialect(DatabaseType::MySql),
            &name_keys(DatabaseType::MySql),
            &request(vec!["users"], false),
            &SyncSchemaSnapshot {
                tables: vec![source_table.clone()],
                metadata: source_mysql_metadata,
            },
            &SyncSchemaSnapshot {
                tables: vec![table("users", "bigint")],
                metadata: mysql_metadata("", "MyISAM"),
            },
        )
        .unwrap();

        assert!(!mysql_preview.operations.is_empty());
        assert!(!mysql_preview.can_execute);
        assert!(mysql_preview
            .blockers
            .iter()
            .any(|blocker| blocker.reason.contains("存储引擎")));

        let mut source_postgres_metadata = native_metadata(DatabaseType::Postgres);
        let TableSyncMetadata::Postgres {
            table_comment,
            columns,
            ..
        } = &mut source_postgres_metadata
        else {
            unreachable!("PostgreSQL 测试元数据必须是 Postgres 变体");
        };
        *table_comment = "源端用户表".to_string();
        columns.insert(
            "name".to_string(),
            ColumnSyncMetadata::Postgres {
                identity_generation: String::new(),
                generated_kind: "NEVER".to_string(),
                generation_expression: None,
                default_expression: None,
                is_user_defined: false,
                type_schema: "pg_catalog".to_string(),
                type_name: "varchar".to_string(),
                collation: None,
                primary_key_ordinal: None,
            },
        );
        let postgres_preview = build_database_sync_preview(
            dialect(DatabaseType::Postgres),
            &name_keys(DatabaseType::Postgres),
            &request(vec!["users"], false),
            &SyncSchemaSnapshot {
                tables: vec![source_table],
                metadata: BTreeMap::from([("users".to_string(), source_postgres_metadata)]),
            },
            &SyncSchemaSnapshot {
                tables: vec![table("users", "bigint")],
                metadata: BTreeMap::from([(
                    "users".to_string(),
                    native_metadata(DatabaseType::Postgres),
                )]),
            },
        )
        .unwrap();

        assert!(!postgres_preview.operations.is_empty());
        assert!(!postgres_preview.can_execute);
        assert!(postgres_preview
            .blockers
            .iter()
            .any(|blocker| blocker.reason.contains("表注释")));
    }

    #[test]
    fn build_preview_rejects_metadata_incompatible_with_database_type() {
        let source = SyncSchemaSnapshot {
            tables: vec![table("users", "bigint")],
            metadata: BTreeMap::from([(
                "users".to_string(),
                TableSyncMetadata::Postgres {
                    relkind: "r".to_string(),
                    table_comment: String::new(),
                    primary_key_constraint: None,
                    columns: BTreeMap::new(),
                },
            )]),
        };

        let error = build_database_sync_preview(
            dialect(DatabaseType::MySql),
            &name_keys(DatabaseType::MySql),
            &request(vec!["users"], false),
            &source,
            &snapshot(Vec::new()),
        )
        .unwrap_err();

        assert_eq!(error, "源端表 users 的原生元数据与 MySQL 方言不兼容");
    }

    #[test]
    fn build_preview_rejects_incompatible_source_and_target_column_metadata() {
        for endpoint in ["源端", "目标端"] {
            let incompatible = SyncSchemaSnapshot {
                tables: vec![table("users", "bigint")],
                metadata: BTreeMap::from([(
                    "users".to_string(),
                    TableSyncMetadata::MySql {
                        engine: "InnoDB".to_string(),
                        create_options: String::new(),
                        partitioned: false,
                        comment: String::new(),
                        columns: BTreeMap::from([(
                            "id".to_string(),
                            ColumnSyncMetadata::Postgres {
                                identity_generation: String::new(),
                                generated_kind: "NEVER".to_string(),
                                generation_expression: None,
                                default_expression: None,
                                is_user_defined: false,
                                type_schema: "pg_catalog".to_string(),
                                type_name: "int8".to_string(),
                                collation: None,
                                primary_key_ordinal: Some(1),
                            },
                        )]),
                    },
                )]),
            };
            let compatible = SyncSchemaSnapshot {
                tables: Vec::new(),
                metadata: BTreeMap::new(),
            };
            let (source, target) = if endpoint == "源端" {
                (&incompatible, &compatible)
            } else {
                (&compatible, &incompatible)
            };

            let error = build_database_sync_preview(
                dialect(DatabaseType::MySql),
                &name_keys(DatabaseType::MySql),
                &request(vec!["users"], false),
                source,
                target,
            )
            .unwrap_err();

            assert_eq!(
                error,
                format!("{endpoint}表 users 字段 id 的原生元数据与 MySQL 方言不兼容")
            );
        }
    }

    #[test]
    fn build_preview_dispatches_source_only_table_to_every_dialect() {
        let cases = [
            (DatabaseType::MySql, "`app_copy`.`users`"),
            (DatabaseType::Postgres, "\"app_copy\".\"users\""),
            (DatabaseType::Sqlite, "\"app_copy\".\"users\""),
            (DatabaseType::SqlServer, "[app_copy].[users]"),
            (DatabaseType::ClickHouse, "`app_copy`.`users`"),
        ];
        for (database_type, qualified_table) in cases {
            let source = SyncSchemaSnapshot {
                tables: vec![table("users", "bigint")],
                metadata: BTreeMap::from([("users".to_string(), native_metadata(database_type))]),
            };

            let preview = build_database_sync_preview(
                dialect(database_type),
                &name_keys(database_type),
                &request(vec!["users"], false),
                &source,
                &snapshot(Vec::new()),
            )
            .unwrap();

            assert_eq!(preview.operations.len(), 1, "{database_type:?}");
            assert_eq!(
                preview.operations[0].kind,
                DatabaseSyncOperationKind::CreateTable,
                "{database_type:?}"
            );
            assert!(
                preview.operations[0]
                    .sql
                    .iter()
                    .any(|sql| sql.contains(qualified_table)),
                "{database_type:?} 未生成预期限定表名: {:?}",
                preview.operations[0].sql
            );
        }
    }

    #[test]
    fn build_preview_fingerprint_changes_with_native_metadata() {
        let mut source_table = table("users", "bigint");
        source_table.columns[0].1.extra = "STORED GENERATED".to_string();
        let target_table = source_table.clone();
        let target = SyncSchemaSnapshot {
            tables: vec![target_table],
            metadata: mysql_metadata("price + quantity", "InnoDB"),
        };
        let preview = |expression| {
            build_database_sync_preview(
                dialect(DatabaseType::MySql),
                &name_keys(DatabaseType::MySql),
                &request(vec!["users"], false),
                &SyncSchemaSnapshot {
                    tables: vec![source_table.clone()],
                    metadata: mysql_metadata(expression, "InnoDB"),
                },
                &target,
            )
            .unwrap()
        };

        assert_ne!(
            preview("price * quantity").plan_fingerprint,
            preview("price - quantity").plan_fingerprint
        );
    }

    #[test]
    fn preview_normalizes_selection_orders_operations_and_summarizes_risk() {
        let mut fragments = PlanFragments::default();
        fragments.operation(
            OperationPhase::DropTable,
            "z_logs",
            DatabaseSyncOperationKind::DropTable,
            DatabaseSyncRisk::Destructive,
            "删除目标端表 z_logs",
            vec!["DROP TABLE `app_copy`.`z_logs`".to_string()],
        );
        fragments.operation(
            OperationPhase::CreateTable,
            "a_users",
            DatabaseSyncOperationKind::CreateTable,
            DatabaseSyncRisk::Normal,
            "创建表 a_users",
            vec!["CREATE TABLE `app_copy`.`a_users` (`id` bigint)".to_string()],
        );

        let source = snapshot(vec![table("a_users", "bigint")]);
        let target = snapshot(vec![table("z_logs", "bigint")]);
        let preview = finalize_preview(
            &request(vec!["z_logs", "a_users", "z_logs"], true),
            &source,
            &target,
            fragments,
        )
        .unwrap();

        assert_eq!(preview.summary.selected_tables, 2);
        assert_eq!(preview.summary.executable_operations, 2);
        assert_eq!(preview.summary.destructive_operations, 1);
        assert_eq!(preview.operations[0].table_name, "a_users");
        assert_eq!(preview.operations[1].table_name, "z_logs");
        assert!(preview.can_execute);
        assert_eq!(preview.plan_fingerprint.len(), 64);
    }

    #[test]
    fn preview_fingerprint_changes_when_relevant_snapshot_changes() {
        let fragments = PlanFragments::default();
        let first_source = snapshot(vec![table("users", "bigint")]);
        let second_source = snapshot(vec![table("users", "uuid")]);
        let target = snapshot(vec![table("users", "int")]);
        let first = finalize_preview(
            &request(vec!["users"], false),
            &first_source,
            &target,
            fragments.clone(),
        )
        .unwrap();
        let second = finalize_preview(
            &request(vec!["users"], false),
            &second_source,
            &target,
            fragments,
        )
        .unwrap();

        assert_ne!(first.plan_fingerprint, second.plan_fingerprint);
    }

    #[test]
    fn preview_fingerprint_is_stable_and_includes_native_column_metadata() {
        let mut first_source = snapshot(vec![table("users", "bigint")]);
        first_source.metadata.insert(
            "users".to_string(),
            TableSyncMetadata::MySql {
                engine: "InnoDB".to_string(),
                create_options: String::new(),
                partitioned: false,
                comment: String::new(),
                columns: BTreeMap::from([(
                    "id".to_string(),
                    ColumnSyncMetadata::MySql {
                        generation_expression: String::new(),
                        primary_key_ordinal: Some(1),
                    },
                )]),
            },
        );
        let mut changed_source = first_source.clone();
        changed_source.metadata.insert(
            "users".to_string(),
            TableSyncMetadata::MySql {
                engine: "InnoDB".to_string(),
                create_options: String::new(),
                partitioned: false,
                comment: String::new(),
                columns: BTreeMap::from([(
                    "id".to_string(),
                    ColumnSyncMetadata::MySql {
                        generation_expression: "id + 1".to_string(),
                        primary_key_ordinal: Some(1),
                    },
                )]),
            },
        );
        let target = snapshot(vec![table("users", "int")]);
        let first = finalize_preview(
            &request(vec!["users"], false),
            &first_source,
            &target,
            PlanFragments::default(),
        )
        .unwrap();
        let same = finalize_preview(
            &request(vec!["users"], false),
            &first_source,
            &target,
            PlanFragments::default(),
        )
        .unwrap();
        let changed = finalize_preview(
            &request(vec!["users"], false),
            &changed_source,
            &target,
            PlanFragments::default(),
        )
        .unwrap();
        assert_eq!(first.plan_fingerprint, same.plan_fingerprint);
        assert_ne!(first.plan_fingerprint, changed.plan_fingerprint);
    }

    #[test]
    fn preview_rejects_empty_selection() {
        let error = finalize_preview(
            &request(vec![], false),
            &snapshot(Vec::new()),
            &snapshot(Vec::new()),
            PlanFragments::default(),
        )
        .unwrap_err();
        assert_eq!(error, "请至少选择一张差异表");
    }

    #[test]
    fn preview_rejects_blank_table_name() {
        let error = finalize_preview(
            &request(vec!["users", "   "], false),
            &snapshot(Vec::new()),
            &snapshot(Vec::new()),
            PlanFragments::default(),
        )
        .unwrap_err();

        assert_eq!(error, "同步表名不能为空");
    }

    #[test]
    fn selected_table_normalization_preserves_distinct_exact_names() {
        assert_eq!(
            normalize_selected_tables(&[
                "users".to_string(),
                " users ".to_string(),
                "users".to_string(),
            ])
            .unwrap(),
            vec![" users ", "users"]
        );
    }

    #[test]
    fn preview_converts_drop_operations_to_skipped_when_drops_are_disabled() {
        let mut fragments = PlanFragments::default();
        fragments.operation(
            OperationPhase::DropColumn,
            "users",
            DatabaseSyncOperationKind::DropColumn,
            DatabaseSyncRisk::Destructive,
            "删除目标端字段 users.legacy",
            vec!["ALTER TABLE users DROP COLUMN legacy".to_string()],
        );
        fragments.operation(
            OperationPhase::DropTable,
            "logs",
            DatabaseSyncOperationKind::DropTable,
            DatabaseSyncRisk::Destructive,
            "删除目标端表 logs",
            vec!["DROP TABLE logs".to_string()],
        );

        let preview = finalize_preview(
            &request(vec!["users", "logs"], false),
            &snapshot(Vec::new()),
            &snapshot(Vec::new()),
            fragments,
        )
        .unwrap();

        assert!(preview.operations.is_empty());
        assert_eq!(preview.summary.executable_operations, 0);
        assert_eq!(preview.summary.destructive_operations, 0);
        assert_eq!(preview.summary.skipped_items, 2);
        assert!(preview
            .skipped_items
            .iter()
            .all(|item| item.reason == "未开启包含删除操作"));
        assert!(!preview.can_execute);
    }

    #[test]
    fn equivalent_fragments_have_stable_order_ids_and_fingerprint() {
        let mut forward = PlanFragments::default();
        forward.operation(
            OperationPhase::AlterColumn,
            "users",
            DatabaseSyncOperationKind::UpdateComment,
            DatabaseSyncRisk::Normal,
            "同步 users 字段",
            vec!["COMMENT ON COLUMN users.name IS 'name'".to_string()],
        );
        forward.operation(
            OperationPhase::AlterColumn,
            "users",
            DatabaseSyncOperationKind::AlterColumn,
            DatabaseSyncRisk::High,
            "同步 users 字段",
            vec!["ALTER TABLE users ALTER COLUMN name TYPE varchar(200)".to_string()],
        );
        forward.operation(
            OperationPhase::AlterColumn,
            "users",
            DatabaseSyncOperationKind::AlterColumn,
            DatabaseSyncRisk::Normal,
            "同步 users 字段",
            vec!["ALTER TABLE users ALTER COLUMN age TYPE bigint".to_string()],
        );
        forward.operation(
            OperationPhase::AlterColumn,
            "users",
            DatabaseSyncOperationKind::AlterColumn,
            DatabaseSyncRisk::High,
            "同步 users 字段",
            vec!["ALTER TABLE users ALTER COLUMN email TYPE varchar(320)".to_string()],
        );
        forward.skip("users", "跳过字段", "原因 B");
        forward.skip("users", "跳过字段", "原因 A");
        forward.block("users", "阻塞字段", "原因 B");
        forward.block("users", "阻塞字段", "原因 A");

        let mut reversed = forward.clone();
        reversed.operations.reverse();
        reversed.skipped_items.reverse();
        reversed.blockers.reverse();

        let sync_request = request(vec!["users"], true);
        let source = snapshot(Vec::new());
        let target = snapshot(Vec::new());
        let first = finalize_preview(&sync_request, &source, &target, forward).unwrap();
        let second = finalize_preview(&sync_request, &source, &target, reversed).unwrap();

        assert_eq!(first.operations, second.operations);
        assert_eq!(first.skipped_items, second.skipped_items);
        assert_eq!(first.blockers, second.blockers);
        assert_eq!(first.plan_fingerprint, second.plan_fingerprint);
        assert_eq!(
            first
                .operations
                .iter()
                .map(|operation| operation.kind)
                .collect::<Vec<_>>(),
            vec![
                DatabaseSyncOperationKind::AlterColumn,
                DatabaseSyncOperationKind::AlterColumn,
                DatabaseSyncOperationKind::AlterColumn,
                DatabaseSyncOperationKind::UpdateComment,
            ]
        );
        assert_eq!(
            first
                .operations
                .iter()
                .map(|operation| operation.risk)
                .collect::<Vec<_>>(),
            vec![
                DatabaseSyncRisk::Normal,
                DatabaseSyncRisk::High,
                DatabaseSyncRisk::High,
                DatabaseSyncRisk::Normal,
            ]
        );
        assert_eq!(
            first
                .operations
                .iter()
                .map(|operation| operation.id.as_str())
                .collect::<BTreeSet<_>>()
                .len(),
            first.operations.len()
        );
        assert_eq!(
            first
                .skipped_items
                .iter()
                .map(|item| item.reason.as_str())
                .collect::<Vec<_>>(),
            vec!["原因 A", "原因 B"]
        );
        assert_eq!(
            first
                .blockers
                .iter()
                .map(|item| item.reason.as_str())
                .collect::<Vec<_>>(),
            vec!["原因 A", "原因 B"]
        );
    }

    #[test]
    fn preview_fingerprint_normalizes_column_vector_order() {
        let id = (
            "id".to_string(),
            ColumnSnapshot {
                ordinal_position: 1,
                column_type: "bigint".to_string(),
                nullable: false,
                default_value: None,
                primary_key: true,
                primary_key_ordinal: None,
                extra: String::new(),
                generation_expression: None,
                comment: String::new(),
            },
        );
        let name = (
            "name".to_string(),
            ColumnSnapshot {
                ordinal_position: 2,
                column_type: "varchar(100)".to_string(),
                nullable: false,
                default_value: None,
                primary_key: false,
                primary_key_ordinal: None,
                extra: String::new(),
                generation_expression: None,
                comment: String::new(),
            },
        );
        let ordered = snapshot(vec![TableSnapshot {
            name: "users".to_string(),
            columns: vec![id.clone(), name.clone()],
        }]);
        let reordered = snapshot(vec![TableSnapshot {
            name: "users".to_string(),
            columns: vec![name, id],
        }]);
        let sync_request = request(vec!["users"], false);
        let target = snapshot(Vec::new());

        let first =
            finalize_preview(&sync_request, &ordered, &target, PlanFragments::default()).unwrap();
        let second =
            finalize_preview(&sync_request, &reordered, &target, PlanFragments::default()).unwrap();

        assert_eq!(first.plan_fingerprint, second.plan_fingerprint);
    }
}
