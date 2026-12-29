use std::collections::{BTreeMap, BTreeSet};

use mysql_async::{params, prelude::Queryable, Pool};

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::mysql_column_definition::is_one_token;
use crate::db_ws::db::mysql_ddl::{is_bit_value, is_column_type, is_datetime_type};
use crate::db_ws::db::schema_compare::mysql::{
    comparable_expression, generation_expression_sql, COLUMN_ORDER, EXPRESSION_DEFAULT,
};
use crate::db_ws::db::schema_compare::{compare_table_columns, ColumnOrder, TableSnapshot};
use crate::db_ws::db::sql_utils::{
    esc_id, esc_str, validate_column_extra, validate_column_type, validate_engine_name,
};
use crate::db_ws::models::types::{
    ColumnSnapshot, DatabaseSyncOperationKind, DatabaseSyncRisk, DatabaseType, SchemaDiffStatus,
};

use super::{
    add_column_risk, primary_key_columns, ColumnSyncMetadata, OperationPhase, PlanFragments,
    SyncDialect, TablePlanContext, TableSyncMetadata,
};

/// 与对比快照的查询一样，关联表名时还须按字节比较。
pub(crate) fn metadata_sql(has_generation_expression: bool) -> String {
    let generation_expression = if has_generation_expression {
        "COALESCE(columns.GENERATION_EXPRESSION, '')"
    } else {
        "''"
    };
    format!(
        "SELECT tables.TABLE_NAME AS table_name, COALESCE(tables.ENGINE, '') AS engine, \
            tables.CREATE_OPTIONS AS create_options, \
            COALESCE(partition_info.is_partitioned, 0) AS is_partitioned, \
            tables.TABLE_COMMENT AS comment, columns.COLUMN_NAME AS column_name, \
            {generation_expression} AS generation_expression, \
            statistics.SEQ_IN_INDEX AS primary_key_ordinal \
     FROM information_schema.TABLES tables \
     JOIN information_schema.COLUMNS columns \
       ON columns.TABLE_SCHEMA = tables.TABLE_SCHEMA \
      AND columns.TABLE_NAME = tables.TABLE_NAME \
      AND CAST(columns.TABLE_NAME AS BINARY) = CAST(tables.TABLE_NAME AS BINARY) \
     LEFT JOIN information_schema.STATISTICS statistics \
       ON statistics.TABLE_SCHEMA = columns.TABLE_SCHEMA \
      AND statistics.TABLE_NAME = columns.TABLE_NAME \
      AND CAST(statistics.TABLE_NAME AS BINARY) = CAST(columns.TABLE_NAME AS BINARY) \
      AND statistics.COLUMN_NAME = columns.COLUMN_NAME \
      AND statistics.INDEX_NAME = 'PRIMARY' \
     LEFT JOIN ( \
       SELECT TABLE_SCHEMA, CAST(TABLE_NAME AS BINARY) AS table_key, \
              MAX(CASE WHEN PARTITION_NAME IS NOT NULL THEN 1 ELSE 0 END) AS is_partitioned \
       FROM information_schema.PARTITIONS \
       WHERE TABLE_SCHEMA = :schema \
       GROUP BY TABLE_SCHEMA, table_key \
     ) partition_info \
       ON partition_info.TABLE_SCHEMA = tables.TABLE_SCHEMA \
      AND partition_info.table_key = CAST(tables.TABLE_NAME AS BINARY) \
     WHERE tables.TABLE_SCHEMA = :schema AND tables.TABLE_TYPE = 'BASE TABLE' \
     ORDER BY tables.TABLE_NAME, columns.ORDINAL_POSITION"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MetadataRow {
    table_name: String,
    engine: String,
    create_options: String,
    partitioned: bool,
    comment: String,
    column_name: String,
    generation_expression: String,
    primary_key_ordinal: Option<u32>,
}

fn aggregate_metadata_rows(rows: Vec<MetadataRow>) -> BTreeMap<String, TableSyncMetadata> {
    let mut metadata = BTreeMap::new();
    for row in rows {
        let entry = metadata
            .entry(row.table_name)
            .or_insert_with(|| TableSyncMetadata::MySql {
                engine: row.engine,
                create_options: row.create_options,
                partitioned: row.partitioned,
                comment: row.comment,
                columns: BTreeMap::new(),
            });
        let TableSyncMetadata::MySql { columns, .. } = entry else {
            unreachable!("MySQL 元数据映射只能创建 MySql 变体");
        };
        columns.insert(
            row.column_name,
            ColumnSyncMetadata::MySql {
                generation_expression: row.generation_expression,
                primary_key_ordinal: row.primary_key_ordinal,
            },
        );
    }
    metadata
}

fn mysql_primary_key_columns(
    table: &TableSnapshot,
    metadata: Option<&TableSyncMetadata>,
) -> Result<Vec<String>, String> {
    let snapshot_columns = primary_key_columns(table);
    if snapshot_columns.len() <= 1 {
        return Ok(snapshot_columns);
    }
    let Some(TableSyncMetadata::MySql { columns, .. }) = metadata else {
        return Err(format!(
            "复合主键表 {} 缺少 MySQL 原生主键序号，无法无损规划",
            table.name
        ));
    };
    let mut ordered = Vec::with_capacity(snapshot_columns.len());
    let mut ordinals = BTreeSet::new();
    for name in snapshot_columns {
        let Some(ColumnSyncMetadata::MySql {
            primary_key_ordinal: Some(ordinal),
            ..
        }) = columns.get(&name)
        else {
            return Err(format!(
                "复合主键字段 {}.{} 缺少原生主键序号，无法无损规划",
                table.name, name
            ));
        };
        if !ordinals.insert(*ordinal) {
            return Err(format!(
                "复合主键表 {} 包含重复的原生主键序号 {}",
                table.name, ordinal
            ));
        }
        ordered.push((*ordinal, name));
    }
    ordered.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    Ok(ordered.into_iter().map(|(_, name)| name).collect())
}

pub(crate) async fn load_metadata(
    pool: &Pool,
    schema: &str,
) -> Result<BTreeMap<String, TableSyncMetadata>, String> {
    let mut conn = get_conn_with_retry(pool).await?;
    let supports_generation_expression = supports_generation_expression(&mut conn).await?;
    let rows: Vec<mysql_async::Row> = conn
        .exec(
            metadata_sql(supports_generation_expression),
            params! { "schema" => schema },
        )
        .await
        .map_err(|error| format!("查询 MySQL 同步表元数据失败: {error}"))?;
    let version: Option<String> = conn
        .query_first("SELECT VERSION()")
        .await
        .map_err(|error| format!("查询 MySQL 版本失败: {error}"))?;
    let version = version.unwrap_or_default();
    let mapped = rows
        .into_iter()
        .map(|row| MetadataRow {
            table_name: row.get::<String, _>("table_name").unwrap_or_default(),
            engine: row.get::<String, _>("engine").unwrap_or_default(),
            create_options: row.get::<String, _>("create_options").unwrap_or_default(),
            partitioned: row.get::<u64, _>("is_partitioned").unwrap_or_default() != 0,
            comment: row.get::<String, _>("comment").unwrap_or_default(),
            column_name: row.get::<String, _>("column_name").unwrap_or_default(),
            generation_expression: generation_expression_sql(
                &version,
                row.get::<String, _>("generation_expression")
                    .unwrap_or_default(),
            ),
            primary_key_ordinal: row.get::<Option<u32>, _>("primary_key_ordinal").flatten(),
        })
        .collect();
    Ok(aggregate_metadata_rows(mapped))
}

pub(crate) async fn execute_statement(pool: &Pool, sql: &str) -> Result<(), String> {
    let mut connection = get_conn_with_retry(pool)
        .await
        .map_err(|error| format!("MySQL 同步 DDL 获取连接失败: {error}"))?;
    connection
        .query_drop(sql)
        .await
        .map_err(|error| format!("MySQL 同步 DDL 执行失败: {error}"))
}

async fn supports_generation_expression(conn: &mut mysql_async::Conn) -> Result<bool, String> {
    let rows: Vec<mysql_async::Row> = conn
        .exec(
            "SELECT 1 \
             FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = 'information_schema' \
               AND TABLE_NAME = 'COLUMNS' \
               AND COLUMN_NAME = 'GENERATION_EXPRESSION' \
             LIMIT 1",
            (),
        )
        .await
        .map_err(|error| format!("查询 MySQL 同步元数据能力失败: {error}"))?;
    Ok(!rows.is_empty())
}

fn validate_supported_table_shape(metadata: &TableSyncMetadata) -> Result<(), String> {
    let TableSyncMetadata::MySql {
        engine,
        create_options,
        partitioned,
        ..
    } = metadata
    else {
        return Err("缺少 MySQL 原生表元数据".to_string());
    };
    if *partitioned {
        return Err("MySQL 分区表无法由首期结构化同步无损表达".to_string());
    }
    if !create_options.trim().is_empty() {
        return Err("MySQL 表包含系统版本或其他无法由首期结构化同步无损表达的建表选项".to_string());
    }
    if !["InnoDB", "MyISAM", "MEMORY"]
        .iter()
        .any(|allowed| engine.eq_ignore_ascii_case(allowed))
    {
        return Err("MySQL 表使用首期本地安全 allowlist 之外的特殊或外部存储引擎".to_string());
    }
    Ok(())
}

pub(crate) struct MySqlSyncDialect;

impl SyncDialect for MySqlSyncDialect {
    fn name(&self) -> &'static str {
        "MySQL"
    }

    fn column_order(&self) -> ColumnOrder {
        COLUMN_ORDER
    }

    fn owns_table_metadata(&self, metadata: &TableSyncMetadata) -> bool {
        matches!(metadata, TableSyncMetadata::MySql { .. })
    }

    fn owns_column_metadata(&self, metadata: &ColumnSyncMetadata) -> bool {
        matches!(metadata, ColumnSyncMetadata::MySql { .. })
    }

    fn native_metadata_differs(
        &self,
        source: Option<&TableSyncMetadata>,
        target: Option<&TableSyncMetadata>,
    ) -> bool {
        comparable_metadata(source) != comparable_metadata(target)
    }

    fn plan_table(&self, context: TablePlanContext<'_>) -> PlanFragments {
        let mut plan = plan_table(context);
        block_unplanned_table_metadata(&context, &mut plan);
        plan
    }
}

/// 用于比较的元数据，其中的生成列表达式不区分字段引用的大小写。
fn comparable_metadata(metadata: Option<&TableSyncMetadata>) -> Option<TableSyncMetadata> {
    let mut metadata = metadata.cloned()?;
    if let TableSyncMetadata::MySql { columns, .. } = &mut metadata {
        let names = columns.keys().cloned().collect::<Vec<_>>();
        for column in columns.values_mut() {
            if let ColumnSyncMetadata::MySql {
                generation_expression,
                ..
            } = column
            {
                *generation_expression = comparable_expression(generation_expression, &names);
            }
        }
    }
    Some(metadata)
}

/// 计划器不修改存储引擎和表注释，两端不一致时阻断。
fn block_unplanned_table_metadata(context: &TablePlanContext<'_>, plan: &mut PlanFragments) {
    let (
        Some(table),
        Some(TableSyncMetadata::MySql {
            engine: source_engine,
            comment: source_comment,
            ..
        }),
        Some(TableSyncMetadata::MySql {
            engine: target_engine,
            comment: target_comment,
            ..
        }),
    ) = (
        context.target.or(context.source),
        context.source_metadata,
        context.target_metadata,
    )
    else {
        return;
    };
    let table_name = &table.name;
    if source_engine != target_engine {
        plan.block(
            table_name,
            &format!("无法同步表 {table_name} 的存储引擎"),
            "MySQL 存储引擎原生元数据差异未被当前方言计划器支持",
        );
    }
    if source_comment != target_comment {
        plan.block(
            table_name,
            &format!("无法同步表 {table_name} 的表注释"),
            "MySQL 表注释原生元数据差异未被当前方言计划器支持",
        );
    }
}

/// 字段的原生属性是否使新增该字段成为高风险操作。
pub(super) fn is_high_risk_column(metadata: &ColumnSyncMetadata) -> bool {
    matches!(
        metadata,
        ColumnSyncMetadata::MySql { generation_expression, .. }
            if !generation_expression.trim().is_empty()
    )
}

fn plan_table(context: TablePlanContext<'_>) -> PlanFragments {
    let mut plan = PlanFragments::default();
    for (table, metadata) in [
        (context.source, context.source_metadata),
        (context.target, context.target_metadata),
    ] {
        let (Some(table), Some(metadata)) = (table, metadata) else {
            continue;
        };
        if let Err(reason) = validate_supported_table_shape(metadata) {
            plan.block(
                &table.name,
                &format!("无法同步 MySQL 表 {}", table.name),
                &reason,
            );
            return plan;
        }
    }
    match (context.source, context.target) {
        (Some(source), None) => plan_create_table(&mut plan, &context, source),
        (None, Some(target)) => {
            if context.include_drops {
                plan.operation(
                    OperationPhase::DropTable,
                    &target.name,
                    DatabaseSyncOperationKind::DropTable,
                    DatabaseSyncRisk::Destructive,
                    &format!("删除目标端独有表 {}", target.name),
                    vec![format!(
                        "DROP TABLE {}.{}",
                        esc_id(context.target_database),
                        esc_id(&target.name)
                    )],
                );
            } else {
                plan.skip(&target.name, "跳过删除目标端独有表", "未开启包含删除操作");
            }
        }
        (Some(source), Some(target)) => plan_changed_table(&mut plan, &context, source, target),
        (None, None) => plan.block("", "无法规划同步", "表在源端和目标端都不存在"),
    }
    plan
}

fn plan_create_table(
    plan: &mut PlanFragments,
    context: &TablePlanContext<'_>,
    source: &TableSnapshot,
) {
    let (engine, comment) = match context.source_metadata {
        Some(TableSyncMetadata::MySql {
            engine, comment, ..
        }) => (engine.as_str(), comment.as_str()),
        _ => {
            plan.block(
                &source.name,
                &format!("无法创建表 {}", source.name),
                "缺少 MySQL 原生表元数据",
            );
            return;
        }
    };
    if source.columns.is_empty() {
        plan.block(
            &source.name,
            &format!("无法创建表 {}", source.name),
            "源表没有字段",
        );
        return;
    }
    if !engine.is_empty() {
        if let Err(reason) = validate_engine_name(engine) {
            plan.block(
                &source.name,
                &format!("无法创建表 {}", source.name),
                &reason,
            );
            return;
        }
    }

    let mut columns = source.columns.iter().collect::<Vec<_>>();
    columns.sort_by(|left, right| {
        left.1
            .ordinal_position
            .cmp(&right.1.ordinal_position)
            .then_with(|| left.0.as_str().cmp(right.0.as_str()))
    });
    let mut definitions = Vec::with_capacity(columns.len() + 1);
    for (name, column) in columns {
        match source_column_definition(context, &source.name, name, column) {
            Ok(definition) => definitions.push(format!("  {} {}", esc_id(name), definition)),
            Err(reason) => plan.block(
                &source.name,
                &format!("无法生成字段 {}.{} 的定义", source.name, name),
                &reason,
            ),
        }
    }
    if !plan.blockers.is_empty() {
        return;
    }

    let primary_keys = match mysql_primary_key_columns(source, context.source_metadata) {
        Ok(columns) => columns,
        Err(reason) => {
            plan.block(
                &source.name,
                &format!("无法创建表 {}", source.name),
                &reason,
            );
            return;
        }
    };
    if !primary_keys.is_empty() {
        definitions.push(format!(
            "  PRIMARY KEY ({})",
            primary_keys
                .iter()
                .map(|name| esc_id(name))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let engine_clause = if engine.is_empty() {
        String::new()
    } else {
        format!(" ENGINE={engine}")
    };
    let comment_clause = if comment.is_empty() {
        String::new()
    } else {
        format!(" COMMENT={}", esc_str(comment))
    };
    plan.operation(
        OperationPhase::CreateTable,
        &source.name,
        DatabaseSyncOperationKind::CreateTable,
        DatabaseSyncRisk::Normal,
        &format!("创建目标端表 {}", source.name),
        vec![format!(
            "CREATE TABLE {}.{} (\n{}\n){}{}",
            esc_id(context.target_database),
            esc_id(&source.name),
            definitions.join(",\n"),
            engine_clause,
            comment_clause
        )],
    );
}

fn plan_changed_table(
    plan: &mut PlanFragments,
    context: &TablePlanContext<'_>,
    source: &TableSnapshot,
    target: &TableSnapshot,
) {
    let alter_table = format!(
        "ALTER TABLE {}.{}",
        esc_id(context.target_database),
        esc_id(&source.name)
    );
    // 以下均为 `ALTER TABLE` 的子句；新增和修改字段带有源端序号与字段名，用于排序。
    let mut add_columns = Vec::new();
    let mut add_risk = DatabaseSyncRisk::Normal;
    let mut adds_auto_increment = false;
    let mut alter_columns = Vec::new();
    let mut dropped_auto_increment = None;
    let mut publicly_changed_columns = BTreeSet::new();
    let mut blocked_generated_columns = BTreeSet::new();
    let mut generation_expression_changes = BTreeSet::new();
    let source_names = column_names(source);
    let target_names = column_names(target);

    for (name, source_column) in &source.columns {
        let Some((_, target_column)) = target
            .columns
            .iter()
            .find(|(target_name, _)| target_name == name)
        else {
            continue;
        };
        let source_storage = match generated_storage(&source_column.extra) {
            Ok(storage) => storage,
            Err(reason) => {
                plan.block(
                    &source.name,
                    &format!("无法比较生成列表达式 {}.{}", source.name, name),
                    &reason,
                );
                blocked_generated_columns.insert(name.clone());
                continue;
            }
        };
        if source_storage.is_none() {
            continue;
        }
        let target_storage = match generated_storage(&target_column.extra) {
            Ok(storage) => storage,
            Err(reason) => {
                plan.block(
                    &source.name,
                    &format!("无法比较生成列表达式 {}.{}", source.name, name),
                    &reason,
                );
                blocked_generated_columns.insert(name.clone());
                continue;
            }
        };
        if target_storage.is_none() {
            continue;
        }
        let source_expression = match mysql_generation_expression(
            source_column,
            context.source_metadata,
            &source.name,
            name,
        ) {
            Ok(Some(expression)) => expression,
            Ok(None) => unreachable!("生成列必须返回生成表达式或错误"),
            Err(reason) => {
                plan.block(
                    &source.name,
                    &format!("无法比较生成列表达式 {}.{}", source.name, name),
                    &reason,
                );
                blocked_generated_columns.insert(name.clone());
                continue;
            }
        };
        let target_expression = match mysql_generation_expression(
            target_column,
            context.target_metadata,
            &target.name,
            name,
        ) {
            Ok(Some(expression)) => expression,
            Ok(None) => unreachable!("生成列必须返回生成表达式或错误"),
            Err(reason) => {
                plan.block(
                    &source.name,
                    &format!("无法比较生成列表达式 {}.{}", source.name, name),
                    &reason,
                );
                blocked_generated_columns.insert(name.clone());
                continue;
            }
        };
        if comparable_expression(source_expression, &source_names)
            != comparable_expression(target_expression, &target_names)
        {
            generation_expression_changes.insert(name.clone());
        }
    }

    let changed_primary_keys = match mysql_primary_key_columns(source, context.source_metadata) {
        Ok(source_columns) => match mysql_primary_key_columns(target, context.target_metadata) {
            Ok(target_columns) => Some((source_columns, target_columns)),
            Err(reason) => {
                plan.block(&source.name, "无法规划目标端主键", &reason);
                None
            }
        },
        Err(reason) => {
            plan.block(&source.name, "无法规划源端主键", &reason);
            None
        }
    }
    .filter(|(source, target)| source != target);

    for difference in compare_table_columns(COLUMN_ORDER, source, target) {
        match difference.status {
            SchemaDiffStatus::SourceOnly => {
                let Some(column) = difference.source.as_ref() else {
                    unreachable!("源端独有字段必须包含源端定义");
                };
                match source_column_definition(context, &source.name, &difference.name, column) {
                    Ok(definition) => {
                        let native = context.source_metadata.and_then(|metadata| {
                            let TableSyncMetadata::MySql { columns, .. } = metadata else {
                                return None;
                            };
                            columns.get(&difference.name)
                        });
                        if add_column_risk(column, native.is_some_and(is_high_risk_column))
                            == DatabaseSyncRisk::High
                        {
                            add_risk = DatabaseSyncRisk::High;
                        }
                        adds_auto_increment |= is_auto_increment(column);
                        add_columns.push((
                            column.ordinal_position,
                            difference.name.clone(),
                            format!(
                                "ADD COLUMN {} {}{}",
                                esc_id(&difference.name),
                                definition,
                                source_position_clause(source, &difference.name)
                            ),
                        ));
                    }
                    Err(reason) => plan.block(
                        &source.name,
                        &format!("无法新增字段 {}.{}", source.name, difference.name),
                        &reason,
                    ),
                }
            }
            SchemaDiffStatus::Changed => {
                publicly_changed_columns.insert(difference.name.clone());
                if blocked_generated_columns.contains(&difference.name) {
                    continue;
                }
                let Some(column) = difference.source.as_ref() else {
                    unreachable!("变化字段必须包含源端定义");
                };
                match source_column_definition(context, &source.name, &difference.name, column) {
                    Ok(definition) => {
                        let position = if difference
                            .changed_fields
                            .iter()
                            .any(|field| field == "ordinal_position")
                        {
                            source_position_clause(source, &difference.name)
                        } else {
                            String::new()
                        };
                        alter_columns.push((
                            column.ordinal_position,
                            difference.name.clone(),
                            format!(
                                "MODIFY COLUMN {} {}{}",
                                esc_id(&difference.name),
                                definition,
                                position
                            ),
                        ));
                    }
                    Err(reason) => plan.block(
                        &source.name,
                        &format!("无法修改字段 {}.{}", source.name, difference.name),
                        &reason,
                    ),
                }
            }
            SchemaDiffStatus::TargetOnly => {
                if context.include_drops
                    && changed_primary_keys.is_some()
                    && difference.target.as_ref().is_some_and(is_auto_increment)
                {
                    dropped_auto_increment = Some(difference.name);
                } else if context.include_drops {
                    plan.operation(
                        OperationPhase::DropColumn,
                        &source.name,
                        DatabaseSyncOperationKind::DropColumn,
                        DatabaseSyncRisk::Destructive,
                        &format!("删除目标端独有字段 {}.{}", source.name, difference.name),
                        vec![format!(
                            "{alter_table} DROP COLUMN {}",
                            esc_id(&difference.name)
                        )],
                    );
                } else {
                    plan.skip(
                        &source.name,
                        &format!("跳过删除目标端独有字段 {}.{}", source.name, difference.name),
                        "未开启包含删除操作",
                    );
                }
            }
        }
    }

    for name in generation_expression_changes {
        if publicly_changed_columns.contains(&name) || blocked_generated_columns.contains(&name) {
            continue;
        }
        let Some((_, column)) = source
            .columns
            .iter()
            .find(|(source_name, _)| source_name == &name)
        else {
            continue;
        };
        match source_column_definition(context, &source.name, &name, column) {
            Ok(definition) => alter_columns.push((
                column.ordinal_position,
                name.clone(),
                format!("MODIFY COLUMN {} {}", esc_id(&name), definition),
            )),
            Err(reason) => plan.block(
                &source.name,
                &format!("无法修改生成列表达式 {}.{}", source.name, name),
                &reason,
            ),
        }
    }

    alter_columns.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));

    let drop_required = changed_primary_keys
        .as_ref()
        .is_some_and(|(_, target_primary_keys)| !target_primary_keys.is_empty());
    let replacement_blocked = drop_required && !context.include_drops;
    // 自增列在语句结束时必须是键，不能先于新主键单独新增。其余新增字段的位置可能依赖它，一并合并。
    let mut replacement_columns = Vec::new();
    if changed_primary_keys.is_some() && !replacement_blocked && adds_auto_increment {
        replacement_columns.append(&mut add_columns);
    }

    if !add_columns.is_empty() {
        plan.operation(
            OperationPhase::AddColumn,
            &source.name,
            DatabaseSyncOperationKind::AddColumn,
            add_risk,
            &format!("新增表 {} 的 {} 个字段", source.name, add_columns.len()),
            add_columns
                .into_iter()
                .map(|(_, _, clause)| format!("{alter_table} {clause}"))
                .collect(),
        );
    }

    if let Some((source_primary_keys, _)) = changed_primary_keys {
        if replacement_blocked {
            plan.block(
                &source.name,
                &format!("无法替换表 {} 的主键", source.name),
                "目标端已有主键，替换主键需要先删除旧主键，但未开启包含删除操作",
            );
            return;
        }
        // MySQL 的 DDL 逐条隐式提交，分开执行时中途失败会让表失去主键。
        let mut clauses = Vec::new();
        if drop_required {
            clauses.push("DROP PRIMARY KEY".to_string());
        }
        if let Some(name) = &dropped_auto_increment {
            clauses.push(format!("DROP COLUMN {}", esc_id(name)));
        }
        // `AFTER` 引用源端的前一个字段，按源端顺序排列才能保证它已经就位。
        replacement_columns.append(&mut alter_columns);
        replacement_columns
            .sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        clauses.extend(replacement_columns.into_iter().map(|(_, _, clause)| clause));
        if !source_primary_keys.is_empty() {
            clauses.push(format!(
                "ADD PRIMARY KEY ({})",
                source_primary_keys
                    .iter()
                    .map(|name| esc_id(name))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        let (risk, summary) = match &dropped_auto_increment {
            Some(name) => (
                DatabaseSyncRisk::Destructive,
                format!(
                    "替换表 {} 的主键并同步相关字段，同时删除目标端独有字段 {}.{}",
                    source.name, source.name, name
                ),
            ),
            None => (
                DatabaseSyncRisk::High,
                format!("替换表 {} 的主键并同步相关字段", source.name),
            ),
        };
        plan.operation(
            OperationPhase::AlterColumn,
            &source.name,
            DatabaseSyncOperationKind::ReplacePrimaryKey,
            risk,
            &summary,
            vec![format!("{alter_table} {}", clauses.join(", "))],
        );
    } else if !alter_columns.is_empty() {
        plan.operation(
            OperationPhase::AlterColumn,
            &source.name,
            DatabaseSyncOperationKind::AlterColumn,
            DatabaseSyncRisk::High,
            &format!("修改表 {} 的 {} 个字段", source.name, alter_columns.len()),
            alter_columns
                .into_iter()
                .map(|(_, _, clause)| format!("{alter_table} {clause}"))
                .collect(),
        );
    }
}

fn column_names(table: &TableSnapshot) -> Vec<String> {
    table.columns.iter().map(|(name, _)| name.clone()).collect()
}

fn is_auto_increment(column: &ColumnSnapshot) -> bool {
    column.extra.to_ascii_lowercase().contains("auto_increment")
}

fn mysql_generation_expression<'a>(
    column: &ColumnSnapshot,
    metadata: Option<&'a TableSyncMetadata>,
    table_name: &str,
    column_name: &str,
) -> Result<Option<&'a str>, String> {
    if generated_storage(&column.extra)?.is_none() {
        return Ok(None);
    }
    let Some(TableSyncMetadata::MySql { columns, .. }) = metadata else {
        return Err(format!(
            "生成列 {table_name}.{column_name} 缺少 MySQL 生成列表达式元数据，无法无损比较"
        ));
    };
    let Some(ColumnSyncMetadata::MySql {
        generation_expression,
        ..
    }) = columns.get(column_name)
    else {
        return Err(format!(
            "生成列 {table_name}.{column_name} 缺少 MySQL 生成列表达式元数据，无法无损比较"
        ));
    };
    if generation_expression.trim().is_empty() {
        return Err(format!(
            "生成列 {table_name}.{column_name} 的 MySQL 生成列表达式元数据为空，无法无损比较"
        ));
    }
    Ok(Some(generation_expression.as_str()))
}

fn source_column_definition(
    context: &TablePlanContext<'_>,
    table_name: &str,
    column_name: &str,
    column: &ColumnSnapshot,
) -> Result<String, String> {
    validate_column_type(DatabaseType::MySql, &column.column_type)?;
    validate_column_extra(&column.extra)?;

    let generated_storage = generated_storage(&column.extra)?;
    if let Some(storage) = generated_storage {
        if column.default_value.is_some() {
            return Err(format!(
                "生成列 {table_name}.{column_name} 同时包含默认值，无法无损生成定义"
            ));
        }
        let expression = match context.source_metadata {
            Some(TableSyncMetadata::MySql { columns, .. }) => match columns.get(column_name) {
                Some(ColumnSyncMetadata::MySql {
                    generation_expression,
                    ..
                }) if !generation_expression.trim().is_empty() => generation_expression,
                _ => {
                    return Err(format!(
                        "生成列 {table_name}.{column_name} 缺少生成表达式，无法无损生成定义"
                    ));
                }
            },
            _ => {
                return Err(format!(
                    "生成列 {table_name}.{column_name} 缺少 MySQL 原生元数据，无法无损生成定义"
                ));
            }
        };
        let nullability = if column.nullable { "" } else { " NOT NULL" };
        let comment = if column.comment.is_empty() {
            String::new()
        } else {
            format!(" COMMENT {}", esc_str(&column.comment))
        };
        return Ok(format!(
            "{} GENERATED ALWAYS AS ({expression}) {storage}{nullability}{comment}",
            column.column_type
        ));
    }

    let ordinary_extra = normalize_ordinary_extra(&column.extra)?;
    let mut parts = vec![column.column_type.clone()];
    parts.push(if column.nullable { "NULL" } else { "NOT NULL" }.to_string());
    if ordinary_extra.default_is_expression {
        let Some(expression) = &column.default_value else {
            return Err(format!(
                "字段 {table_name}.{column_name} 标记为 DEFAULT_GENERATED 但缺少默认值，无法无损生成定义"
            ));
        };
        if expression.trim().is_empty() {
            return Err(format!(
                "字段 {table_name}.{column_name} 的生成默认表达式为空，无法无损生成定义"
            ));
        }
        parts.push(expression_default_clause(&column.column_type, expression));
    } else if let Some(literal) = &column.default_value {
        parts.push(literal_default_clause(&column.column_type, literal));
    }
    if !ordinary_extra.ddl.is_empty() {
        parts.push(ordinary_extra.ddl);
    }
    if !column.comment.is_empty() {
        parts.push(format!("COMMENT {}", esc_str(&column.comment)));
    }
    Ok(parts.join(" "))
}

/// 快照中的表达式默认值。MySQL 8.0 要求表达式带括号，只有时间列的当前时间例外。
fn expression_default_clause(column_type: &str, expression: &str) -> String {
    let bare = (is_datetime_type(column_type) && is_current_timestamp(expression))
        || (expression.starts_with('(') && is_one_token(expression));
    if bare {
        format!("DEFAULT {expression}")
    } else {
        format!("DEFAULT ({expression})")
    }
}

/// 快照中的字面量默认值。与用户填写的默认值不同，形如函数调用的内容也是文本。
fn literal_default_clause(column_type: &str, literal: &str) -> String {
    let bare = (is_datetime_type(column_type) && is_current_timestamp(literal))
        || (is_column_type(column_type, &["bit"]) && is_bit_value(literal))
        || (is_column_type(column_type, &["binary", "varbinary"]) && literal.starts_with("0x"));
    if bare {
        format!("DEFAULT {literal}")
    } else {
        format!("DEFAULT {}", esc_str(literal))
    }
}

struct NormalizedOrdinaryExtra {
    ddl: String,
    default_is_expression: bool,
}

fn normalize_ordinary_extra(extra: &str) -> Result<NormalizedOrdinaryExtra, String> {
    let tokens = extra.split_whitespace().collect::<Vec<_>>();
    let upper = tokens
        .iter()
        .map(|token| token.to_ascii_uppercase())
        .collect::<Vec<_>>();
    let normalized = match upper.as_slice() {
        [] => NormalizedOrdinaryExtra {
            ddl: String::new(),
            default_is_expression: false,
        },
        [token] if token == "AUTO_INCREMENT" => NormalizedOrdinaryExtra {
            ddl: "auto_increment".to_string(),
            default_is_expression: false,
        },
        [token] if token == EXPRESSION_DEFAULT => NormalizedOrdinaryExtra {
            ddl: String::new(),
            default_is_expression: true,
        },
        [on, update, timestamp]
            if on == "ON" && update == "UPDATE" && is_current_timestamp(timestamp) =>
        {
            NormalizedOrdinaryExtra {
                ddl: format!("ON UPDATE {timestamp}"),
                default_is_expression: false,
            }
        }
        [generated, on, update, timestamp]
            if generated == EXPRESSION_DEFAULT
                && on == "ON"
                && update == "UPDATE"
                && is_current_timestamp(timestamp) =>
        {
            NormalizedOrdinaryExtra {
                ddl: format!("ON UPDATE {timestamp}"),
                default_is_expression: true,
            }
        }
        _ => {
            return Err(format!("无法无损解析 MySQL 普通列 extra 片段: {extra}"));
        }
    };
    Ok(normalized)
}

fn is_current_timestamp(value: &str) -> bool {
    if value == "CURRENT_TIMESTAMP" {
        return true;
    }
    let Some(precision) = value
        .strip_prefix("CURRENT_TIMESTAMP(")
        .and_then(|value| value.strip_suffix(')'))
    else {
        return false;
    };
    precision
        .parse::<u8>()
        .is_ok_and(|precision| precision <= 6)
}

fn generated_storage(extra: &str) -> Result<Option<&'static str>, String> {
    let tokens = extra
        .split_whitespace()
        .map(|token| token.to_ascii_uppercase())
        .collect::<Vec<_>>();
    match tokens.as_slice() {
        [storage] if storage == "VIRTUAL" => Ok(Some("VIRTUAL")),
        [storage] if storage == "STORED" || storage == "PERSISTENT" => Ok(Some("STORED")),
        [storage, generated] if storage == "VIRTUAL" && generated == "GENERATED" => {
            Ok(Some("VIRTUAL"))
        }
        [storage, generated]
            if (storage == "STORED" || storage == "PERSISTENT") && generated == "GENERATED" =>
        {
            Ok(Some("STORED"))
        }
        _ if tokens.iter().any(|token| {
            matches!(
                token.as_str(),
                "GENERATED" | "VIRTUAL" | "STORED" | "PERSISTENT"
            )
        }) =>
        {
            Err(format!("无法无损解析 MySQL 生成列 extra 片段: {extra}"))
        }
        _ => Ok(None),
    }
}

fn source_position_clause(source: &TableSnapshot, column_name: &str) -> String {
    let mut columns = source.columns.iter().collect::<Vec<_>>();
    columns.sort_by(|left, right| {
        left.1
            .ordinal_position
            .cmp(&right.1.ordinal_position)
            .then_with(|| left.0.as_str().cmp(right.0.as_str()))
    });
    let Some(index) = columns.iter().position(|(name, _)| name == column_name) else {
        return String::new();
    };
    if index == 0 {
        " FIRST".to_string()
    } else {
        format!(" AFTER {}", esc_id(columns[index - 1].0.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use crate::db_ws::db::schema_compare::mysql::CASE_SENSITIVE_NAME_KEYS;
    use crate::db_ws::db::schema_compare::{compare_schema_snapshots, TableSnapshot};
    use crate::db_ws::db::schema_sync::{
        build_database_sync_preview, finalize_preview, SyncSchemaSnapshot, TablePlanContext,
        TableSyncMetadata,
    };
    use crate::db_ws::models::types::{
        ColumnSnapshot, CompareEndpointInfo, DatabaseCompareEndpointRequest,
        DatabaseSyncOperationKind, DatabaseSyncRequest, DatabaseSyncRisk, DatabaseType,
    };

    fn table(name: &str, columns: Vec<(&str, u32, &str, bool)>) -> TableSnapshot {
        TableSnapshot {
            name: name.to_string(),
            columns: columns
                .into_iter()
                .map(|(name, position, column_type, primary_key)| {
                    (
                        name.to_string(),
                        ColumnSnapshot {
                            ordinal_position: position,
                            column_type: column_type.to_string(),
                            nullable: false,
                            default_value: None,
                            primary_key,
                            extra: String::new(),
                            comment: String::new(),
                        },
                    )
                })
                .collect(),
        }
    }

    fn all_sql(plan: &crate::db_ws::db::schema_sync::PlanFragments) -> Vec<&str> {
        plan.operations
            .iter()
            .flat_map(|operation| operation.sql.iter().map(String::as_str))
            .collect()
    }

    #[test]
    fn metadata_query_omits_unsupported_generation_expression_column() {
        let sql = metadata_sql(false);
        assert!(sql.contains("information_schema.TABLES"));
        assert!(sql.contains("information_schema.COLUMNS"));
        assert!(sql.contains("LEFT JOIN information_schema.STATISTICS"));
        assert!(sql.contains("INDEX_NAME = 'PRIMARY'"));
        assert!(sql.contains("SEQ_IN_INDEX"));
        assert!(!sql.contains("columns.GENERATION_EXPRESSION"));
        assert!(sql.contains("'' AS generation_expression"));
        assert!(sql.contains("tables.CREATE_OPTIONS AS create_options"));
        assert!(sql.contains("information_schema.PARTITIONS"));
        assert!(sql.contains("PARTITION_NAME IS NOT NULL"));
        assert!(!sql.to_ascii_uppercase().contains("SHOW CREATE"));
        assert!(sql.contains("TABLE_SCHEMA = :schema"));
        assert!(sql.contains("TABLE_TYPE = 'BASE TABLE'"));
        assert!(!sql.contains(":table"));
    }

    #[test]
    fn metadata_query_reads_generation_expression_when_supported() {
        let sql = metadata_sql(true);
        assert!(sql.contains("COALESCE(columns.GENERATION_EXPRESSION, '')"));
    }

    #[test]
    fn aggregates_metadata_rows_with_primary_key_ordinals() {
        let metadata = aggregate_metadata_rows(vec![
            MetadataRow {
                table_name: "orders".to_string(),
                engine: "InnoDB".to_string(),
                create_options: "SYSTEM VERSIONING".to_string(),
                partitioned: true,
                comment: "订单".to_string(),
                column_name: "a".to_string(),
                generation_expression: String::new(),
                primary_key_ordinal: Some(2),
            },
            MetadataRow {
                table_name: "orders".to_string(),
                engine: "InnoDB".to_string(),
                create_options: "SYSTEM VERSIONING".to_string(),
                partitioned: true,
                comment: "订单".to_string(),
                column_name: "b".to_string(),
                generation_expression: String::new(),
                primary_key_ordinal: Some(1),
            },
            MetadataRow {
                table_name: "users".to_string(),
                engine: "MyISAM".to_string(),
                create_options: String::new(),
                partitioned: false,
                comment: String::new(),
                column_name: "id".to_string(),
                generation_expression: String::new(),
                primary_key_ordinal: None,
            },
        ]);

        assert_eq!(metadata.len(), 2);
        let TableSyncMetadata::MySql {
            engine,
            create_options,
            partitioned,
            comment,
            columns,
        } = &metadata["orders"]
        else {
            panic!("应聚合为 MySQL 表元数据");
        };
        assert_eq!(engine, "InnoDB");
        assert_eq!(create_options, "SYSTEM VERSIONING");
        assert!(*partitioned);
        assert_eq!(comment, "订单");
        assert!(matches!(
            &columns["a"],
            crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                generation_expression,
                primary_key_ordinal: Some(2),
            } if generation_expression.is_empty()
        ));
        assert!(matches!(
            &columns["b"],
            crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                primary_key_ordinal: Some(1),
                ..
            }
        ));
    }

    #[test]
    fn partitioned_versioned_and_special_engine_tables_block_all_planning_paths() {
        let source = table("events", vec![("id", 1, "bigint", false)]);
        let target = table("events", vec![("id", 1, "int", false)]);
        let secret = "never-show-mysql-special-option";
        let cases = [
            ("FEDERATED", String::new(), false),
            ("MRG_MYISAM", String::new(), false),
            ("InnoDB", format!("SYSTEM VERSIONING {secret}"), false),
            ("InnoDB", String::new(), true),
        ];

        for (engine, create_options, partitioned) in cases {
            let native = TableSyncMetadata::MySql {
                engine: engine.to_string(),
                create_options,
                partitioned,
                comment: String::new(),
                columns: BTreeMap::new(),
            };
            for (source_table, target_table, include_drops) in [
                (Some(&source), None, false),
                (Some(&source), Some(&target), true),
                (None, Some(&target), true),
            ] {
                let plan = plan_table(TablePlanContext {
                    target_database: "copy",
                    source: source_table,
                    target: target_table,
                    source_metadata: source_table.map(|_| &native),
                    target_metadata: target_table.map(|_| &native),
                    include_drops,
                });
                assert!(plan.operations.is_empty(), "engine={engine}");
                assert_eq!(plan.blockers.len(), 1, "engine={engine}");
                let visible = format!("{} {}", plan.blockers[0].summary, plan.blockers[0].reason);
                assert!(!visible.contains(secret), "{visible}");
            }
        }
    }

    #[test]
    fn creates_composite_primary_key_in_native_sequence() {
        let source = table(
            "orders",
            vec![("a", 1, "bigint", true), ("b", 2, "bigint", true)],
        );
        let metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::from([
                (
                    "a".to_string(),
                    crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                        generation_expression: String::new(),
                        primary_key_ordinal: Some(2),
                    },
                ),
                (
                    "b".to_string(),
                    crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                        generation_expression: String::new(),
                        primary_key_ordinal: Some(1),
                    },
                ),
            ]),
        };
        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: None,
            source_metadata: Some(&metadata),
            target_metadata: None,
            include_drops: false,
        });

        assert!(all_sql(&plan)[0].contains("PRIMARY KEY (`b`, `a`)"));
    }

    #[test]
    fn detects_composite_primary_key_sequence_changes_from_metadata() {
        let source = table(
            "orders",
            vec![("a", 1, "bigint", true), ("b", 2, "bigint", true)],
        );
        let target = source.clone();
        let source_metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::from([
                (
                    "a".to_string(),
                    crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                        generation_expression: String::new(),
                        primary_key_ordinal: Some(2),
                    },
                ),
                (
                    "b".to_string(),
                    crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                        generation_expression: String::new(),
                        primary_key_ordinal: Some(1),
                    },
                ),
            ]),
        };
        let target_metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::from([
                (
                    "a".to_string(),
                    crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                        generation_expression: String::new(),
                        primary_key_ordinal: Some(1),
                    },
                ),
                (
                    "b".to_string(),
                    crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                        generation_expression: String::new(),
                        primary_key_ordinal: Some(2),
                    },
                ),
            ]),
        };
        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: Some(&source_metadata),
            target_metadata: Some(&target_metadata),
            include_drops: true,
        });
        let sql = all_sql(&plan);

        assert_eq!(
            sql,
            ["ALTER TABLE `copy`.`orders` DROP PRIMARY KEY, ADD PRIMARY KEY (`b`, `a`)"]
        );
    }

    #[test]
    fn blocks_replacing_existing_primary_key_when_drops_are_disabled() {
        let source = table(
            "users",
            vec![("id", 1, "bigint", false), ("code", 2, "varchar(32)", true)],
        );
        let target = table(
            "users",
            vec![("id", 1, "bigint", true), ("code", 2, "varchar(32)", false)],
        );
        let fragments = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: None,
            target_metadata: None,
            include_drops: false,
        });

        assert!(!all_sql(&fragments)
            .iter()
            .any(|sql| sql.to_ascii_uppercase().contains("DROP")));
        assert!(!fragments
            .operations
            .iter()
            .any(|operation| operation.kind == DatabaseSyncOperationKind::ReplacePrimaryKey));
        assert_eq!(fragments.blockers.len(), 1);
        assert!(fragments.blockers[0]
            .reason
            .contains("替换主键需要先删除旧主键"));
        assert!(fragments.blockers[0].reason.contains("未开启包含删除操作"));

        let request = DatabaseSyncRequest {
            source: DatabaseCompareEndpointRequest {
                saved_connection_id: "source".to_string(),
                database: "app".to_string(),
            },
            target: DatabaseCompareEndpointRequest {
                saved_connection_id: "target".to_string(),
                database: "copy".to_string(),
            },
            selected_tables: vec!["users".to_string()],
            include_drops: false,
        };
        let preview = finalize_preview(
            &request,
            &SyncSchemaSnapshot {
                tables: vec![source],
                metadata: BTreeMap::new(),
            },
            &SyncSchemaSnapshot {
                tables: vec![target],
                metadata: BTreeMap::new(),
            },
            fragments,
        )
        .unwrap();

        assert!(!preview.can_execute);
        assert!(!preview
            .operations
            .iter()
            .flat_map(|operation| &operation.sql)
            .any(|sql| sql.to_ascii_uppercase().contains("DROP")));
    }

    #[test]
    fn plans_create_modify_primary_key_and_protected_drop() {
        let source = table(
            "users",
            vec![
                ("id", 1, "bigint", true),
                ("email", 2, "varchar(255)", false),
            ],
        );
        let target = table(
            "users",
            vec![("id", 1, "int", false), ("legacy", 2, "text", false)],
        );
        let metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: "用户".to_string(),
            columns: BTreeMap::new(),
        };
        let protected = plan_table(TablePlanContext {
            target_database: "app_copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: Some(&metadata),
            target_metadata: None,
            include_drops: false,
        });
        assert!(protected.operations.iter().any(|item| item
            .sql
            .iter()
            .any(|sql| sql.contains("MODIFY COLUMN `id` bigint"))));
        assert!(protected.operations.iter().any(|item| item
            .sql
            .iter()
            .any(|sql| sql.contains("ADD COLUMN `email` varchar(255)"))));
        assert!(protected.operations.iter().any(|item| item
            .sql
            .iter()
            .any(|sql| sql.contains("ADD PRIMARY KEY (`id`)"))));
        assert!(!protected
            .operations
            .iter()
            .flat_map(|item| &item.sql)
            .any(|sql| sql.contains("DROP COLUMN `legacy`")));
        assert_eq!(protected.skipped_items.len(), 1);
    }

    #[test]
    fn creates_qualified_table_with_columns_primary_key_engine_and_comment() {
        let source = table(
            "users",
            vec![
                ("id", 1, "bigint unsigned", true),
                ("name", 2, "varchar(100)", false),
            ],
        );
        let metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: "用户表".to_string(),
            columns: BTreeMap::new(),
        };

        let plan = plan_table(TablePlanContext {
            target_database: "app`copy",
            source: Some(&source),
            target: None,
            source_metadata: Some(&metadata),
            target_metadata: None,
            include_drops: false,
        });

        assert_eq!(all_sql(&plan).len(), 1);
        assert_eq!(
            all_sql(&plan)[0],
            "CREATE TABLE `app``copy`.`users` (\n  `id` bigint unsigned NOT NULL,\n  `name` varchar(100) NOT NULL,\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB COMMENT='用户表'"
        );
        assert!(plan.blockers.is_empty());
    }

    #[test]
    fn places_added_and_reordered_columns_from_source_ordinals() {
        let source = table(
            "users",
            vec![
                ("first_name", 1, "varchar(50)", false),
                ("id", 2, "bigint", false),
                ("email", 3, "varchar(255)", false),
            ],
        );
        let target = table(
            "users",
            vec![
                ("email", 1, "varchar(255)", false),
                ("id", 2, "bigint", false),
            ],
        );

        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: None,
            target_metadata: None,
            include_drops: false,
        });
        let sql = all_sql(&plan);

        assert!(sql.iter().any(|sql| sql.contains(
            "ALTER TABLE `copy`.`users` ADD COLUMN `first_name` varchar(50) NOT NULL FIRST"
        )));
        assert!(sql.iter().any(|sql| sql.contains(
            "ALTER TABLE `copy`.`users` MODIFY COLUMN `email` varchar(255) NOT NULL AFTER `id`"
        )));
        assert_eq!(
            plan.operations
                .iter()
                .find(|operation| operation.kind == DatabaseSyncOperationKind::AddColumn)
                .unwrap()
                .risk,
            DatabaseSyncRisk::High
        );
    }

    #[test]
    fn includes_column_and_table_drops_only_when_enabled() {
        let source = table("users", vec![("id", 1, "bigint", false)]);
        let target = table(
            "users",
            vec![("id", 1, "bigint", false), ("legacy", 2, "text", false)],
        );
        let changed = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: None,
            target_metadata: None,
            include_drops: true,
        });
        assert!(all_sql(&changed)
            .iter()
            .any(|sql| sql.contains("DROP COLUMN `legacy`")));

        let target_only = table("audit", vec![("id", 1, "bigint", false)]);
        let protected = plan_table(TablePlanContext {
            target_database: "copy",
            source: None,
            target: Some(&target_only),
            source_metadata: None,
            target_metadata: None,
            include_drops: false,
        });
        assert!(all_sql(&protected).is_empty());
        assert_eq!(protected.skipped_items.len(), 1);

        let enabled = plan_table(TablePlanContext {
            target_database: "copy",
            source: None,
            target: Some(&target_only),
            source_metadata: None,
            target_metadata: None,
            include_drops: true,
        });
        assert_eq!(all_sql(&enabled), vec!["DROP TABLE `copy`.`audit`"]);
    }

    #[test]
    fn preserves_generated_expression_and_blocks_missing_expression() {
        let mut source = table("totals", vec![("total", 1, "decimal(10,2)", false)]);
        source.columns[0].1.extra = "STORED GENERATED".to_string();
        let with_expression = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::from([(
                "total".to_string(),
                crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                    generation_expression: "(`price` * `quantity`)".to_string(),
                    primary_key_ordinal: None,
                },
            )]),
        };
        let generated = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: None,
            source_metadata: Some(&with_expression),
            target_metadata: None,
            include_drops: false,
        });
        assert!(all_sql(&generated)[0].contains(
            "decimal(10,2) GENERATED ALWAYS AS ((`price` * `quantity`)) STORED NOT NULL"
        ));

        let missing_expression = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::new(),
        };
        let blocked = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: None,
            source_metadata: Some(&missing_expression),
            target_metadata: None,
            include_drops: false,
        });
        assert!(all_sql(&blocked).is_empty());
        assert_eq!(blocked.blockers.len(), 1);
    }

    #[test]
    fn reconstructs_mariadb_persistent_generated_columns() {
        let mut source = table("totals", vec![("total", 1, "decimal(10,2)", false)]);
        source.columns[0].1.nullable = true;
        source.columns[0].1.extra = "PERSISTENT".to_string();
        let metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::from([(
                "total".to_string(),
                crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                    generation_expression: "price * quantity".to_string(),
                    primary_key_ordinal: None,
                },
            )]),
        };
        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: None,
            source_metadata: Some(&metadata),
            target_metadata: None,
            include_drops: false,
        });

        assert!(all_sql(&plan)[0]
            .contains("decimal(10,2) GENERATED ALWAYS AS (price * quantity) STORED"));
        assert!(!all_sql(&plan)[0].contains(" PERSISTENT"));
    }

    #[test]
    fn modifies_column_when_only_generation_expression_changes() {
        let mut source = table("totals", vec![("total", 1, "decimal(10,2)", false)]);
        source.columns[0].1.extra = "STORED GENERATED".to_string();
        let target = source.clone();
        let source_metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::from([(
                "total".to_string(),
                crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                    generation_expression: "price * quantity".to_string(),
                    primary_key_ordinal: None,
                },
            )]),
        };
        let target_metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::from([(
                "total".to_string(),
                crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                    generation_expression: "price + quantity".to_string(),
                    primary_key_ordinal: None,
                },
            )]),
        };

        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: Some(&source_metadata),
            target_metadata: Some(&target_metadata),
            include_drops: false,
        });

        assert!(all_sql(&plan).iter().any(|sql| sql.contains(
            "MODIFY COLUMN `total` decimal(10,2) GENERATED ALWAYS AS (price * quantity) STORED"
        )));
        assert!(plan.blockers.is_empty());
    }

    #[test]
    fn keeps_same_generated_expression_unchanged() {
        let mut source = table("totals", vec![("total", 1, "decimal(10,2)", false)]);
        source.columns[0].1.extra = "STORED GENERATED".to_string();
        let target = source.clone();
        let metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::from([(
                "total".to_string(),
                crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                    generation_expression: "price * quantity".to_string(),
                    primary_key_ordinal: None,
                },
            )]),
        };

        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: Some(&metadata),
            target_metadata: Some(&metadata),
            include_drops: false,
        });

        assert!(all_sql(&plan).is_empty());
        assert!(plan.blockers.is_empty());
    }

    /// 源端字段为 `Name`、目标端为 `name`，另有生成列 `label` 与 `code`，表达式依次给出。
    fn preview_generated_columns(
        source: [&str; 2],
        target: [&str; 2],
    ) -> Result<crate::db_ws::models::types::DatabaseSyncPreview, String> {
        let snapshot = |name: &str, expressions: [&str; 2]| {
            let mut table = table(
                "users",
                vec![
                    (name, 1, "varchar(20)", false),
                    ("label", 2, "varchar(40)", false),
                    ("code", 3, "varchar(40)", false),
                ],
            );
            let mut columns = BTreeMap::new();
            for ((column, details), expression) in
                table
                    .columns
                    .iter_mut()
                    .zip(["", expressions[0], expressions[1]])
            {
                if !expression.is_empty() {
                    details.extra = "STORED GENERATED".to_string();
                }
                columns.insert(
                    column.clone(),
                    ColumnSyncMetadata::MySql {
                        generation_expression: expression.to_string(),
                        primary_key_ordinal: None,
                    },
                );
            }
            let metadata = TableSyncMetadata::MySql {
                engine: "InnoDB".to_string(),
                create_options: String::new(),
                partitioned: false,
                comment: String::new(),
                columns,
            };
            SyncSchemaSnapshot {
                tables: vec![table],
                metadata: BTreeMap::from([("users".to_string(), metadata)]),
            }
        };
        let endpoint = |id: &str| DatabaseCompareEndpointRequest {
            saved_connection_id: id.to_string(),
            database: id.to_string(),
        };
        build_database_sync_preview(
            &MySqlSyncDialect,
            &CASE_SENSITIVE_NAME_KEYS,
            &DatabaseSyncRequest {
                source: endpoint("source"),
                target: endpoint("target"),
                selected_tables: vec!["users".to_string()],
                include_drops: false,
            },
            &snapshot("Name", source),
            &snapshot("name", target),
        )
    }

    #[test]
    fn preview_ignores_column_case_in_generation_expressions() {
        let error = preview_generated_columns(
            ["upper(`Name`)", "concat(`Label`,'A')"],
            ["upper(`name`)", "concat(`label`,'A')"],
        )
        .unwrap_err();
        assert_eq!(error, "所选表 users 已不存在差异，请重新对比");
    }

    #[test]
    fn preview_modifies_only_columns_whose_expression_really_changes() {
        let preview = preview_generated_columns(
            ["upper(`Name`)", "concat(`Name`,'A')"],
            ["upper(`name`)", "concat(`name`,'a')"],
        )
        .unwrap();
        assert!(preview.can_execute, "{:#?}", preview.blockers);
        let sql = preview.operations.iter().flat_map(|item| &item.sql);
        assert_eq!(
            sql.collect::<Vec<_>>(),
            [
                "ALTER TABLE `target`.`users` MODIFY COLUMN `code` varchar(40) \
                 GENERATED ALWAYS AS (concat(`Name`,'A')) STORED NOT NULL"
            ]
        );
    }

    /// 源端字段为 `Name`、目标端为 `name`，`label` 的默认值和 `extra` 依次给出。
    /// 返回对比得到的差异字段和同步计划的 SQL，并确认两者一致。
    fn compare_and_preview_default(source: (&str, &str), target: (&str, &str)) -> Vec<String> {
        let snapshot = |name: &str, (default, extra): (&str, &str)| {
            let columns = vec![
                (name, 1, "varchar(20)", false),
                ("label", 2, "varchar(40)", false),
            ];
            let mut table = table("users", columns);
            table.columns[1].1.default_value = Some(default.to_string());
            table.columns[1].1.extra = extra.to_string();
            SyncSchemaSnapshot {
                tables: vec![table],
                metadata: BTreeMap::new(),
            }
        };
        let (source, target) = (snapshot("Name", source), snapshot("name", target));
        let endpoint = |id: &str| DatabaseCompareEndpointRequest {
            saved_connection_id: id.to_string(),
            database: id.to_string(),
        };
        let compared_endpoint = || CompareEndpointInfo {
            connection_id: String::new(),
            connection_name: String::new(),
            database: String::new(),
        };
        let compared = compare_schema_snapshots(
            DatabaseType::MySql,
            COLUMN_ORDER,
            &CASE_SENSITIVE_NAME_KEYS,
            compared_endpoint(),
            compared_endpoint(),
            String::new(),
            source.tables.clone(),
            target.tables.clone(),
        );
        let preview = build_database_sync_preview(
            &MySqlSyncDialect,
            &CASE_SENSITIVE_NAME_KEYS,
            &DatabaseSyncRequest {
                source: endpoint("source"),
                target: endpoint("target"),
                selected_tables: vec!["users".to_string()],
                include_drops: false,
            },
            &source,
            &target,
        );
        if compared.tables.is_empty() {
            let error = preview.unwrap_err();
            assert_eq!(error, "所选表 users 已不存在差异，请重新对比");
            return Vec::new();
        }
        let preview = preview.unwrap();
        assert!(preview.can_execute, "{:#?}", preview.blockers);
        // 对比结果显示服务器返回的原文。
        let [column] = compared.tables[0].columns.as_slice() else {
            panic!("{:#?}", compared.tables);
        };
        assert_eq!(column.source, Some(source.tables[0].columns[1].1.clone()));
        assert_eq!(column.target, Some(target.tables[0].columns[1].1.clone()));
        let sql = preview.operations.into_iter().flat_map(|item| item.sql);
        column.changed_fields.iter().cloned().chain(sql).collect()
    }

    #[test]
    fn default_expressions_ignore_only_the_case_of_column_references() {
        let expression = EXPRESSION_DEFAULT;
        for (source, target) in [
            ("upper(`Name`)", "upper(`name`)"),
            ("upper(Name)", "upper(name)"),
            ("concat(`Name`,'`Name`')", "concat(`name`,'`Name`')"),
        ] {
            let changes = compare_and_preview_default((source, expression), (target, expression));
            assert!(changes.is_empty(), "{changes:#?}");
        }
        // 字段引用的大小写与真实变化并存时，SQL 使用源端的原文。
        for (source, target) in [
            ("concat(`Name`,'A')", "concat(`name`,'a')"),
            ("concat(`Name`,'`Name`')", "concat(`name`,'`name`')"),
            ("concat(`Name`,_latin1'A')", "concat(`name`,_latin1'a')"),
            ("upper(`Name`)", "lower(`name`)"),
            ("`Name` + 1", "`name` - 1"),
        ] {
            assert_eq!(
                compare_and_preview_default((source, expression), (target, expression)),
                [
                    "default_value".to_string(),
                    format!(
                        "ALTER TABLE `target`.`users` MODIFY COLUMN `label` varchar(40) \
                         NOT NULL DEFAULT ({source})"
                    )
                ]
            );
        }
    }

    #[test]
    fn literal_defaults_named_like_a_column_stay_case_sensitive() {
        let sql = "ALTER TABLE `target`.`users` MODIFY COLUMN `label` varchar(40) \
                   NOT NULL DEFAULT 'Name'";
        assert_eq!(
            compare_and_preview_default(("Name", ""), ("name", "")),
            ["default_value", sql]
        );
        // 目标端是引用该字段的表达式，与文本不是同一个默认值。
        assert_eq!(
            compare_and_preview_default(("Name", ""), ("`name`", EXPRESSION_DEFAULT)),
            ["default_value", "extra", sql]
        );
    }

    #[test]
    fn blocks_when_both_generated_expressions_are_missing() {
        let mut source = table("totals", vec![("total", 1, "decimal(10,2)", false)]);
        source.columns[0].1.extra = "STORED GENERATED".to_string();
        let target = source.clone();

        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: None,
            target_metadata: None,
            include_drops: false,
        });

        assert!(all_sql(&plan).is_empty());
        assert_eq!(plan.blockers.len(), 1);
        assert!(plan.blockers[0].reason.contains("生成列表达式元数据"));
    }

    #[test]
    fn blocks_changed_generated_columns_when_target_expression_is_missing() {
        let mut source = table("totals", vec![("total", 1, "decimal(10,2)", false)]);
        source.columns[0].1.extra = "STORED GENERATED".to_string();
        let mut target = source.clone();
        target.columns[0].1.nullable = true;
        let source_metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::from([(
                "total".to_string(),
                crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                    generation_expression: "price * quantity".to_string(),
                    primary_key_ordinal: None,
                },
            )]),
        };

        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: Some(&source_metadata),
            target_metadata: None,
            include_drops: false,
        });

        assert!(all_sql(&plan).is_empty());
        assert_eq!(plan.blockers.len(), 1);
        assert!(plan.blockers[0].reason.contains("生成列表达式元数据"));
    }

    #[test]
    fn changes_generated_target_to_ordinary_source_without_expression_metadata() {
        let source = table("totals", vec![("total", 1, "decimal(10,2)", false)]);
        let mut target = source.clone();
        target.columns[0].1.extra = "STORED GENERATED".to_string();

        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: None,
            target_metadata: None,
            include_drops: false,
        });

        assert_eq!(plan.blockers.len(), 0);
        assert!(all_sql(&plan)
            .iter()
            .any(|sql| sql.contains("MODIFY COLUMN `total` decimal(10,2) NOT NULL")));
    }

    #[test]
    fn blocks_expression_changes_when_generated_extra_is_not_lossless() {
        let mut source = table("totals", vec![("total", 1, "decimal(10,2)", false)]);
        source.columns[0].1.extra = "STORED GENERATED UNKNOWN".to_string();
        let target = source.clone();
        let source_metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::from([(
                "total".to_string(),
                crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                    generation_expression: "price * quantity".to_string(),
                    primary_key_ordinal: None,
                },
            )]),
        };
        let target_metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::from([(
                "total".to_string(),
                crate::db_ws::db::schema_sync::ColumnSyncMetadata::MySql {
                    generation_expression: "price + quantity".to_string(),
                    primary_key_ordinal: None,
                },
            )]),
        };
        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: Some(&source_metadata),
            target_metadata: Some(&target_metadata),
            include_drops: false,
        });

        assert!(all_sql(&plan).is_empty());
        assert_eq!(plan.blockers.len(), 1);
    }

    #[test]
    fn blocks_unsafe_column_fragments_without_emitting_ddl() {
        let source = table("users", vec![("id", 1, "bigint; DROP TABLE users", false)]);
        let metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::new(),
        };
        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: None,
            source_metadata: Some(&metadata),
            target_metadata: None,
            include_drops: false,
        });

        assert!(all_sql(&plan).is_empty());
        assert_eq!(plan.blockers.len(), 1);
    }

    #[test]
    fn normalizes_default_generated_and_preserves_legal_extra_clauses() {
        let mut source = table(
            "events",
            vec![
                ("created_at", 1, "timestamp", false),
                ("updated_at", 2, "timestamp", false),
                ("token", 3, "char(36)", false),
                ("id", 4, "bigint", true),
            ],
        );
        source.columns[0].1.default_value = Some("CURRENT_TIMESTAMP".to_string());
        source.columns[0].1.extra = "DEFAULT_GENERATED".to_string();
        source.columns[1].1.default_value = Some("CURRENT_TIMESTAMP".to_string());
        source.columns[1].1.extra = "DEFAULT_GENERATED on update CURRENT_TIMESTAMP".to_string();
        source.columns[2].1.default_value = Some("(uuid())".to_string());
        source.columns[2].1.extra = "DEFAULT_GENERATED".to_string();
        source.columns[3].1.extra = "auto_increment".to_string();
        let metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::new(),
        };
        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: None,
            source_metadata: Some(&metadata),
            target_metadata: None,
            include_drops: false,
        });
        let sql = all_sql(&plan)[0];

        assert!(sql.contains("`created_at` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP"));
        assert!(sql.contains(
            "`updated_at` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP"
        ));
        assert!(sql.contains("`token` char(36) NOT NULL DEFAULT (uuid())"));
        assert!(sql.contains("`id` bigint NOT NULL auto_increment"));
        assert!(!sql.contains("DEFAULT_GENERATED"));
    }

    #[test]
    fn source_defaults_keep_the_distinction_between_text_and_expressions() {
        for (column_type, default, extra, expected) in [
            (
                "varchar(36)",
                "uuid()",
                "DEFAULT_GENERATED",
                "DEFAULT (uuid())",
            ),
            ("varchar(36)", "uuid()", "", "DEFAULT 'uuid()'"),
            ("varchar(36)", "NULL", "", "DEFAULT 'NULL'"),
            ("varchar(36)", "'a'", "", "DEFAULT '''a'''"),
            (
                "varchar(36)",
                "CURRENT_TIMESTAMP",
                "",
                "DEFAULT 'CURRENT_TIMESTAMP'",
            ),
            ("text", "'a'", "DEFAULT_GENERATED", "DEFAULT ('a')"),
            ("int", "(1 + 2)", "DEFAULT_GENERATED", "DEFAULT (1 + 2)"),
            (
                "int",
                "(1) + (2)",
                "DEFAULT_GENERATED",
                "DEFAULT ((1) + (2))",
            ),
            ("int", "5", "", "DEFAULT '5'"),
            ("bit(3)", "b'101'", "", "DEFAULT b'101'"),
            ("binary(2)", "0x6162", "", "DEFAULT 0x6162"),
            (
                "datetime(3)",
                "CURRENT_TIMESTAMP(3)",
                "on update CURRENT_TIMESTAMP(3)",
                "DEFAULT CURRENT_TIMESTAMP(3) ON UPDATE CURRENT_TIMESTAMP(3)",
            ),
        ] {
            let mut source = table("t", vec![("c", 1, column_type, false)]);
            source.columns[0].1.default_value = Some(default.to_string());
            source.columns[0].1.extra = extra.to_string();
            let context = TablePlanContext {
                target_database: "copy",
                source: Some(&source),
                target: None,
                source_metadata: None,
                target_metadata: None,
                include_drops: false,
            };
            assert_eq!(
                source_column_definition(&context, "t", "c", &source.columns[0].1).unwrap(),
                format!("{column_type} NOT NULL {expected}")
            );
        }
    }

    /// 把源库的表同步到空的目标库，两端的默认值必须相同且再次对比没有差异。
    ///
    /// 目标默认与源在同一服务器；设置 `DB_CONNECT_TEST_MYSQL_TARGET_URL` 后同步到另一服务器，
    /// 用来验证 MySQL 与 MariaDB 之间的对比。
    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
    async fn mysql_live_sync_reproduces_column_defaults() {
        use crate::db_ws::db::schema_compare::mysql::load_snapshot;

        let connect = |url: &str| {
            let opts =
                mysql_async::OptsBuilder::from_opts(mysql_async::Opts::from_url(url).unwrap())
                    .setup(vec!["SET NAMES utf8mb4"]);
            Pool::new(opts)
        };
        let source_url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
        let target_url = std::env::var("DB_CONNECT_TEST_MYSQL_TARGET_URL").ok();
        let source_pool = connect(&source_url);
        let target_pool = connect(target_url.as_deref().unwrap_or(&source_url));
        // 库名带随机后缀，多个测试进程可以同时使用一台服务器。
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let source_db = &format!("sync_source_{suffix}");
        let target_db = &format!("sync_target_{suffix}");
        for (pool, database) in [(&source_pool, source_db), (&target_pool, target_db)] {
            let sql = format!(
                "CREATE DATABASE {database} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"
            );
            execute_statement(pool, &sql).await.unwrap();
        }
        let mut conn = source_pool.get_conn().await.unwrap();
        let version: String = conn.query_first("SELECT VERSION()").await.unwrap().unwrap();
        // MySQL 8.0.13 之前没有表达式默认值。
        let expressions = if version.starts_with("5.7") {
            ""
        } else {
            r#", uid varchar(36) DEFAULT (uuid()),
               joined varchar(50) DEFAULT (concat('a\'b', '\\', "x")),
               body text DEFAULT ('it''s'),
               summed int DEFAULT (1 + 2),
               made varchar(30) DEFAULT (now())"#
        };
        conn.query_drop(format!(
            r"CREATE TABLE {source_db}.items (
                id int NOT NULL PRIMARY KEY,
                nothing varchar(20),
                txt varchar(20) NOT NULL DEFAULT 'abc',
                quoted varchar(20) DEFAULT 'it''s \\ \n',
                empty_text varchar(20) DEFAULT '',
                null_text varchar(20) DEFAULT 'NULL',
                call_text varchar(30) DEFAULT 'current_timestamp()',
                number int DEFAULT -5,
                price decimal(10,2) DEFAULT 1.5,
                flag bit(3) DEFAULT b'101',
                choice enum('a','b') DEFAULT 'a',
                day date DEFAULT '2024-01-01',
                raw_bytes varbinary(8) DEFAULT 'ab',
                fixed binary(3) DEFAULT 'a',
                doubled int GENERATED ALWAYS AS (number * 2) VIRTUAL,
                created datetime(3) DEFAULT CURRENT_TIMESTAMP(3) ON UPDATE CURRENT_TIMESTAMP(3),
                stamped timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP
                {expressions}
            ) ENGINE=InnoDB"
        ))
        .await
        .unwrap();

        let load = async |pool: &Pool, database: &str| {
            let tables = load_snapshot(pool, database).await.unwrap();
            let metadata = load_metadata(pool, database).await.unwrap();
            (tables.into_iter().next(), metadata.into_values().next())
        };
        let (source, source_metadata) = load(&source_pool, source_db).await;
        // 先在空库中建表，再把被改动的默认值同步回来。
        for changes in [
            &[][..],
            &[
                "txt SET DEFAULT 'changed'",
                "quoted DROP DEFAULT",
                "flag DROP DEFAULT",
            ],
        ] {
            for change in changes {
                let sql = format!("ALTER TABLE {target_db}.items ALTER {change}");
                execute_statement(&target_pool, &sql).await.unwrap();
            }
            let (target, target_metadata) = load(&target_pool, target_db).await;
            let plan = plan_table(TablePlanContext {
                target_database: target_db,
                source: source.as_ref(),
                target: target.as_ref(),
                source_metadata: source_metadata.as_ref(),
                target_metadata: target_metadata.as_ref(),
                include_drops: false,
            });
            assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
            for sql in all_sql(&plan) {
                execute_statement(&target_pool, sql)
                    .await
                    .unwrap_or_else(|error| panic!("{error}\n{sql}"));
            }
            let (target, _) = load(&target_pool, target_db).await;
            let (source, target) = (source.as_ref().unwrap(), target.unwrap());
            for ((name, expected), (_, actual)) in source.columns.iter().zip(&target.columns) {
                assert_eq!(
                    (&actual.default_value, &actual.extra),
                    (&expected.default_value, &expected.extra),
                    "{name}"
                );
            }
        }

        let mut target_conn = target_pool.get_conn().await.unwrap();
        if target_url.is_none() {
            let mut definitions = Vec::new();
            for database in [source_db, target_db] {
                let row: Option<(String, String)> = conn
                    .query_first(format!("SHOW CREATE TABLE {database}.items"))
                    .await
                    .unwrap();
                definitions.push(row.unwrap().1);
            }
            assert_eq!(definitions[1], definitions[0]);
        }
        let mut columns = "nothing, txt, quoted, empty_text, null_text, call_text, number, price, \
                           flag + 0, choice, day, hex(raw_bytes), hex(fixed)"
            .to_string();
        if !expressions.is_empty() {
            columns.push_str(", length(uid), joined, body, summed");
        }
        let mut rows = Vec::new();
        for (conn, database) in [(&mut conn, source_db), (&mut target_conn, target_db)] {
            conn.query_drop(format!("INSERT INTO {database}.items (id) VALUES (1)"))
                .await
                .unwrap();
            let row: Option<mysql_async::Row> = conn
                .query_first(format!("SELECT {columns} FROM {database}.items"))
                .await
                .unwrap();
            rows.push(row.unwrap().unwrap());
        }
        assert_eq!(rows[1], rows[0]);
        for (pool, database) in [(&source_pool, source_db), (&target_pool, target_db)] {
            execute_statement(pool, &format!("DROP DATABASE {database}"))
                .await
                .unwrap();
        }
    }

    #[test]
    fn blocks_unrecognized_default_generated_extra_combinations() {
        let mut source = table("events", vec![("created_at", 1, "timestamp", false)]);
        source.columns[0].1.default_value = Some("CURRENT_TIMESTAMP".to_string());
        source.columns[0].1.extra = "DEFAULT_GENERATED SOMETHING".to_string();
        let metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::new(),
        };
        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: None,
            source_metadata: Some(&metadata),
            target_metadata: None,
            include_drops: false,
        });

        assert!(all_sql(&plan).is_empty());
        assert_eq!(plan.blockers.len(), 1);
    }

    #[test]
    fn blocks_default_generated_without_a_default_value() {
        let mut source = table("events", vec![("created_at", 1, "timestamp", false)]);
        source.columns[0].1.extra = "DEFAULT_GENERATED".to_string();
        let metadata = TableSyncMetadata::MySql {
            engine: "InnoDB".to_string(),
            create_options: String::new(),
            partitioned: false,
            comment: String::new(),
            columns: BTreeMap::new(),
        };

        let plan = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: None,
            source_metadata: Some(&metadata),
            target_metadata: None,
            include_drops: false,
        });

        assert!(all_sql(&plan).is_empty());
        assert_eq!(plan.blockers.len(), 1);
        assert!(plan.blockers[0].reason.contains("缺少默认值"));
    }

    #[test]
    fn final_preview_keeps_dependent_add_columns_in_source_order() {
        let source = table(
            "users",
            vec![
                ("z_parent", 1, "bigint", false),
                ("a_child", 2, "bigint", false),
                ("id", 3, "bigint", false),
            ],
        );
        let target = table("users", vec![("id", 3, "bigint", false)]);
        let fragments = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: None,
            target_metadata: None,
            include_drops: false,
        });
        let request = DatabaseSyncRequest {
            source: DatabaseCompareEndpointRequest {
                saved_connection_id: "source".to_string(),
                database: "app".to_string(),
            },
            target: DatabaseCompareEndpointRequest {
                saved_connection_id: "target".to_string(),
                database: "copy".to_string(),
            },
            selected_tables: vec!["users".to_string()],
            include_drops: false,
        };
        let preview = finalize_preview(
            &request,
            &SyncSchemaSnapshot {
                tables: vec![source],
                metadata: BTreeMap::new(),
            },
            &SyncSchemaSnapshot {
                tables: vec![target],
                metadata: BTreeMap::new(),
            },
            fragments,
        )
        .unwrap();
        let add_sql = preview
            .operations
            .iter()
            .filter(|operation| operation.kind == DatabaseSyncOperationKind::AddColumn)
            .flat_map(|operation| operation.sql.iter().map(String::as_str))
            .collect::<Vec<_>>();

        assert_eq!(add_sql.len(), 2);
        assert!(add_sql[0].contains("ADD COLUMN `z_parent`"));
        assert!(
            add_sql[1].contains("ADD COLUMN `a_child`") && add_sql[1].contains("AFTER `z_parent`")
        );
    }

    #[test]
    fn final_preview_keeps_modify_columns_in_source_ordinal_order() {
        let source = table(
            "items",
            vec![
                ("c", 1, "bigint", false),
                ("b", 2, "bigint", false),
                ("a", 3, "bigint", false),
            ],
        );
        let target = table(
            "items",
            vec![
                ("b", 1, "bigint", false),
                ("a", 2, "bigint", false),
                ("c", 3, "bigint", false),
            ],
        );
        let fragments = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: None,
            target_metadata: None,
            include_drops: false,
        });
        let request = DatabaseSyncRequest {
            source: DatabaseCompareEndpointRequest {
                saved_connection_id: "source".to_string(),
                database: "app".to_string(),
            },
            target: DatabaseCompareEndpointRequest {
                saved_connection_id: "target".to_string(),
                database: "copy".to_string(),
            },
            selected_tables: vec!["items".to_string()],
            include_drops: false,
        };
        let preview = finalize_preview(
            &request,
            &SyncSchemaSnapshot {
                tables: vec![source],
                metadata: BTreeMap::new(),
            },
            &SyncSchemaSnapshot {
                tables: vec![target],
                metadata: BTreeMap::new(),
            },
            fragments,
        )
        .unwrap();
        let alter_sql = preview
            .operations
            .iter()
            .filter(|operation| operation.kind == DatabaseSyncOperationKind::AlterColumn)
            .flat_map(|operation| operation.sql.iter().map(String::as_str))
            .collect::<Vec<_>>();

        assert_eq!(alter_sql.len(), 3);
        assert!(alter_sql[0].contains("MODIFY COLUMN `c`") && alter_sql[0].ends_with(" FIRST"));
        assert!(alter_sql[1].contains("MODIFY COLUMN `b`") && alter_sql[1].ends_with(" AFTER `c`"));
        assert!(alter_sql[2].contains("MODIFY COLUMN `a`") && alter_sql[2].ends_with(" AFTER `b`"));
    }

    #[test]
    fn replaces_primary_key_and_alters_columns_in_one_statement() {
        let mut source = table(
            "users",
            vec![
                ("id", 1, "bigint", false),
                ("code", 2, "varchar(32)", true),
                ("new_column", 3, "text", false),
            ],
        );
        source.columns[0].1.nullable = true;
        let target = table(
            "users",
            vec![
                ("id", 1, "bigint", true),
                ("code", 2, "varchar(32)", false),
                ("legacy", 3, "text", false),
            ],
        );
        let fragments = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: None,
            target_metadata: None,
            include_drops: true,
        });
        let request = DatabaseSyncRequest {
            source: DatabaseCompareEndpointRequest {
                saved_connection_id: "source".to_string(),
                database: "app".to_string(),
            },
            target: DatabaseCompareEndpointRequest {
                saved_connection_id: "target".to_string(),
                database: "copy".to_string(),
            },
            selected_tables: vec!["users".to_string()],
            include_drops: true,
        };
        let preview = finalize_preview(
            &request,
            &SyncSchemaSnapshot {
                tables: vec![source],
                metadata: BTreeMap::new(),
            },
            &SyncSchemaSnapshot {
                tables: vec![target],
                metadata: BTreeMap::new(),
            },
            fragments,
        )
        .unwrap();
        let replacement_operations = preview
            .operations
            .iter()
            .filter(|operation| operation.kind == DatabaseSyncOperationKind::ReplacePrimaryKey)
            .collect::<Vec<_>>();
        assert_eq!(replacement_operations.len(), 1);
        assert_eq!(
            replacement_operations[0].sql,
            [
                "ALTER TABLE `copy`.`users` DROP PRIMARY KEY, MODIFY COLUMN `id` bigint NULL, \
              MODIFY COLUMN `code` varchar(32) NOT NULL, ADD PRIMARY KEY (`code`)"
            ]
        );
        assert!(!preview
            .operations
            .iter()
            .any(|operation| operation.kind == DatabaseSyncOperationKind::AlterColumn));
        let add_operation_index = preview
            .operations
            .iter()
            .position(|operation| operation.kind == DatabaseSyncOperationKind::AddColumn)
            .unwrap();
        let replace_operation_index = preview
            .operations
            .iter()
            .position(|operation| operation.kind == DatabaseSyncOperationKind::ReplacePrimaryKey)
            .unwrap();
        let drop_operation_index = preview
            .operations
            .iter()
            .position(|operation| operation.kind == DatabaseSyncOperationKind::DropColumn)
            .unwrap();
        assert!(add_operation_index < replace_operation_index);
        assert!(replace_operation_index < drop_operation_index);
    }

    fn auto_increment(mut table: TableSnapshot, column_name: &str) -> TableSnapshot {
        for (name, column) in &mut table.columns {
            if name == column_name {
                column.extra = "auto_increment".to_string();
            }
        }
        table
    }

    fn plan_with_drops(source: &TableSnapshot, target: &TableSnapshot) -> PlanFragments {
        plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(source),
            target: Some(target),
            source_metadata: None,
            target_metadata: None,
            include_drops: true,
        })
    }

    #[test]
    fn moves_primary_key_between_common_auto_increment_columns_in_one_statement() {
        let keyed_by_x = table("t", vec![("id", 1, "int", false), ("x", 2, "int", true)]);
        let keyed_by_id = auto_increment(
            table("t", vec![("id", 1, "int", true), ("x", 2, "int", false)]),
            "id",
        );

        assert_eq!(
            all_sql(&plan_with_drops(&keyed_by_id, &keyed_by_x)),
            ["ALTER TABLE `copy`.`t` DROP PRIMARY KEY, \
              MODIFY COLUMN `id` int NOT NULL auto_increment, \
              MODIFY COLUMN `x` int NOT NULL, ADD PRIMARY KEY (`id`)"]
        );
        assert_eq!(
            all_sql(&plan_with_drops(&keyed_by_x, &keyed_by_id)),
            [
                "ALTER TABLE `copy`.`t` DROP PRIMARY KEY, MODIFY COLUMN `id` int NOT NULL, \
              MODIFY COLUMN `x` int NOT NULL, ADD PRIMARY KEY (`x`)"
            ]
        );
    }

    #[test]
    fn adds_auto_increment_primary_key_together_with_the_replacement() {
        let source = auto_increment(
            table(
                "t",
                vec![
                    ("x", 1, "int", false),
                    ("id", 2, "int", true),
                    ("note", 3, "text", false),
                    ("y", 4, "int", false),
                ],
            ),
            "id",
        );
        let target = table("t", vec![("y", 1, "int", true), ("x", 2, "int", false)]);
        let plan = plan_with_drops(&source, &target);

        assert_eq!(plan.operations.len(), 1);
        assert_eq!(plan.operations[0].risk, DatabaseSyncRisk::High);
        assert_eq!(
            all_sql(&plan),
            [
                "ALTER TABLE `copy`.`t` DROP PRIMARY KEY, MODIFY COLUMN `x` int NOT NULL FIRST, \
              ADD COLUMN `id` int NOT NULL auto_increment AFTER `x`, \
              ADD COLUMN `note` text NOT NULL AFTER `id`, \
              MODIFY COLUMN `y` int NOT NULL AFTER `note`, ADD PRIMARY KEY (`id`)"
            ]
        );
    }

    #[test]
    fn drops_target_only_auto_increment_key_together_with_the_replacement() {
        let source = auto_increment(
            table("t", vec![("id", 1, "int", true), ("x", 2, "int", false)]),
            "id",
        );
        let target = auto_increment(
            table(
                "t",
                vec![
                    ("old_id", 1, "int", true),
                    ("x", 2, "int", false),
                    ("legacy", 3, "text", false),
                ],
            ),
            "old_id",
        );
        let plan = plan_with_drops(&source, &target);

        let replacement = plan
            .operations
            .iter()
            .find(|operation| operation.kind == DatabaseSyncOperationKind::ReplacePrimaryKey)
            .unwrap();
        assert_eq!(replacement.risk, DatabaseSyncRisk::Destructive);
        assert!(replacement.summary.contains("t.old_id"));
        assert_eq!(
            replacement.sql,
            [
                "ALTER TABLE `copy`.`t` DROP PRIMARY KEY, DROP COLUMN `old_id`, \
              ADD COLUMN `id` int NOT NULL auto_increment FIRST, ADD PRIMARY KEY (`id`)"
            ]
        );
        let dropped = plan
            .operations
            .iter()
            .filter(|operation| operation.kind == DatabaseSyncOperationKind::DropColumn)
            .flat_map(|operation| &operation.sql)
            .collect::<Vec<_>>();
        assert_eq!(dropped, ["ALTER TABLE `copy`.`t` DROP COLUMN `legacy`"]);

        // 未开启包含删除操作时仍然阻断，不删除主键或字段。
        let protected = plan_table(TablePlanContext {
            target_database: "copy",
            source: Some(&source),
            target: Some(&target),
            source_metadata: None,
            target_metadata: None,
            include_drops: false,
        });
        assert_eq!(protected.blockers.len(), 1);
        assert!(!all_sql(&protected).iter().any(|sql| sql.contains("DROP")));
    }

    /// 在真实服务器上替换主键：成功时与源端一致，失败时目标表保持原样。
    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
    async fn mysql_live_sync_replaces_primary_keys_atomically() {
        use crate::db_ws::db::schema_compare::mysql::load_snapshot;

        let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
        let pool = Pool::new(mysql_async::Opts::from_url(&url).unwrap());
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let source_db = format!("sync_pk_source_{suffix}");
        let target_db = format!("sync_pk_target_{suffix}");
        let auto_id = "id int NOT NULL AUTO_INCREMENT PRIMARY KEY";
        // 源端字段、目标端字段、目标端数据、同步能否成功。
        let cases = [
            (
                format!("{auto_id}, x int NOT NULL"),
                "id int NOT NULL, x int NOT NULL PRIMARY KEY".to_string(),
                "(1, 5), (2, 6)",
                true,
            ),
            (
                "id int NOT NULL, x int NOT NULL PRIMARY KEY".to_string(),
                format!("{auto_id}, x int NOT NULL"),
                "(1, 5), (2, 6)",
                true,
            ),
            (
                format!("x int NOT NULL, {auto_id}, note varchar(9) NOT NULL, y int NOT NULL"),
                "y int NOT NULL PRIMARY KEY, x int NOT NULL".to_string(),
                "(1, 5), (2, 6)",
                true,
            ),
            (
                format!("{auto_id}, x int NOT NULL"),
                "old_id int NOT NULL AUTO_INCREMENT PRIMARY KEY, x int NOT NULL, legacy int"
                    .to_string(),
                "(1, 5, 0), (2, 6, 0)",
                true,
            ),
            (
                "a int NOT NULL, b int NOT NULL, PRIMARY KEY (b, a)".to_string(),
                "a int NOT NULL, b int NOT NULL, PRIMARY KEY (a, b)".to_string(),
                "(1, 5), (2, 6)",
                true,
            ),
            // 新主键列有重复值，替换必须整体失败。
            (
                format!("{auto_id}, x int NOT NULL"),
                "id int NOT NULL, x int NOT NULL PRIMARY KEY".to_string(),
                "(1, 5), (1, 6)",
                false,
            ),
        ];
        for database in [&source_db, &target_db] {
            execute_statement(&pool, &format!("CREATE DATABASE {database}"))
                .await
                .unwrap();
        }
        let load = async |database: &str| {
            let table = load_snapshot(&pool, database).await.unwrap().remove(0);
            let metadata = load_metadata(&pool, database).await.unwrap();
            (table, metadata.into_values().next().unwrap())
        };
        for (source_columns, target_columns, rows, succeeds) in cases {
            for sql in [
                format!("CREATE TABLE {source_db}.t ({source_columns}) ENGINE=InnoDB"),
                format!("CREATE TABLE {target_db}.t ({target_columns}) ENGINE=InnoDB"),
                format!("INSERT INTO {target_db}.t VALUES {rows}"),
            ] {
                execute_statement(&pool, &sql).await.unwrap();
            }
            let (source, source_metadata) = load(&source_db).await;
            let before = load(&target_db).await;
            let mut plan = plan_table(TablePlanContext {
                target_database: &target_db,
                source: Some(&source),
                target: Some(&before.0),
                source_metadata: Some(&source_metadata),
                target_metadata: Some(&before.1),
                include_drops: true,
            });
            assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
            plan.operations.sort_by_key(|operation| operation.phase);
            let mut result = Ok(());
            for sql in all_sql(&plan) {
                result = execute_statement(&pool, sql).await;
                if result.is_err() {
                    break;
                }
            }
            assert_eq!(result.is_ok(), succeeds, "{target_columns}: {result:?}");
            let after = load(&target_db).await;
            let expected = if succeeds {
                (source, source_metadata)
            } else {
                before
            };
            assert_eq!(after, expected, "{target_columns}");
            let count: Option<u64> = pool
                .get_conn()
                .await
                .unwrap()
                .query_first(format!("SELECT COUNT(*) FROM {target_db}.t"))
                .await
                .unwrap();
            assert_eq!(count, Some(2));
            for database in [&source_db, &target_db] {
                execute_statement(&pool, &format!("DROP TABLE {database}.t"))
                    .await
                    .unwrap();
            }
        }
        for database in [&source_db, &target_db] {
            execute_statement(&pool, &format!("DROP DATABASE {database}"))
                .await
                .unwrap();
        }
    }
}
