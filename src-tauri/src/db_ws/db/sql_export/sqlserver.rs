//! SQL Server 导出：元数据加载、DDL 与数据脚本生成。

use crate::db_ws::db::sql_utils::{sqlserver_id, sqlserver_str};
use crate::db_ws::db::sqlserver;
use crate::db_ws::db::table_query::QueryCancellation;
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SqlServerExportDataColumn {
    pub(super) name: String,
    pub(super) data_type: String,
    pub(super) is_identity: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SqlServerExportRelation {
    pub(super) name: String,
    pub(super) columns: Vec<SqlServerExportDataColumn>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SqlServerExportObject {
    pub(super) name: String,
    pub(super) ddl: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SqlServerExportTrigger {
    pub(super) name: String,
    /// 所在的表或视图。
    pub(super) parent_name: String,
    pub(super) ddl: String,
    pub(super) disabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SqlServerExportDefinitionKind {
    Table,
    View,
    /// 函数或存储过程。
    Routine,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SqlServerExportDefinition {
    pub(super) object_id: i32,
    pub(super) kind: SqlServerExportDefinitionKind,
    pub(super) name: String,
    pub(super) ddl: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SqlServerExportMetadata {
    pub(super) schema: String,
    /// 导出数据的表。
    pub(super) tables: Vec<SqlServerExportRelation>,
    /// 表、视图和例程的定义，按创建顺序排列。
    pub(super) definitions: Vec<SqlServerExportDefinition>,
    pub(super) indexes: Vec<SqlServerExportObject>,
    pub(super) checks: Vec<SqlServerExportObject>,
    pub(super) foreign_keys: Vec<SqlServerExportObject>,
    pub(super) triggers: Vec<SqlServerExportTrigger>,
}

impl SqlServerExportMetadata {
    fn count(&self, kind: SqlServerExportDefinitionKind) -> u32 {
        self.definitions.iter().filter(|d| d.kind == kind).count() as u32
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SqlServerExportInsertBatch {
    pub(super) table: String,
    pub(super) columns: Vec<SqlServerExportDataColumn>,
    pub(super) rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone)]
pub(super) struct SqlServerColumnMeta {
    pub(super) name: String,
    pub(super) data_type: String,
    /// 不带长度的系统类型；别名类型（如 `sysname`）在此还原为其底层类型。
    pub(super) base_type: String,
    pub(super) collation: Option<String>,
    pub(super) nullable: bool,
    pub(super) default_constraint: Option<String>,
    pub(super) default_expr: Option<String>,
    pub(super) is_identity: bool,
    pub(super) identity_seed: Option<String>,
    pub(super) identity_increment: Option<String>,
    pub(super) computed_expr: Option<String>,
    pub(super) computed_persisted: bool,
}

#[derive(Debug, Clone)]
pub(super) struct SqlServerKeyConstraintMeta {
    pub(super) name: String,
    pub(super) primary: bool,
    pub(super) index_type: String,
    pub(super) columns: Vec<(String, bool)>,
}

#[derive(Debug, Clone)]
pub(super) struct SqlServerIndexMeta {
    pub(super) table_name: String,
    pub(super) index_name: String,
    pub(super) unique: bool,
    pub(super) index_type: String,
    pub(super) filter_definition: Option<String>,
    pub(super) key_columns: Vec<(String, bool)>,
    pub(super) included_columns: Vec<String>,
}

/// CHECK 与外键约束的生效状态。
#[derive(Debug, Clone, Copy)]
pub(super) struct SqlServerConstraintState {
    pub(super) disabled: bool,
    /// 未受信任的约束没有校验过已有数据，数据可能并不满足它。
    pub(super) trusted: bool,
}

#[derive(Debug, Clone)]
pub(super) struct SqlServerCheckMeta {
    pub(super) name: String,
    pub(super) table_name: String,
    pub(super) definition: String,
    pub(super) state: SqlServerConstraintState,
}

#[derive(Debug, Clone)]
pub(super) struct SqlServerForeignKeyMeta {
    pub(super) name: String,
    pub(super) table_name: String,
    pub(super) referenced_schema: String,
    pub(super) referenced_table: String,
    pub(super) delete_action: String,
    pub(super) update_action: String,
    pub(super) state: SqlServerConstraintState,
    pub(super) columns: Vec<(String, String)>,
}

pub(super) fn sqlserver_nstr(value: &str) -> String {
    format!("N{}", sqlserver_str(value))
}

pub(super) fn sqlserver_base_type(data_type: &str) -> String {
    data_type
        .split_once('(')
        .map(|(base, _)| base)
        .unwrap_or(data_type)
        .trim()
        .to_ascii_lowercase()
}

/// 各列的排序规则可能不同，统一后才能拼接；按二进制比较还可避免把全角单引号当作单引号替换。
pub(super) fn sqlserver_quoted_literal_expr(column_sql: &str, convert_expr: &str) -> String {
    format!(
        "CASE WHEN {column_sql} IS NULL THEN N'NULL' ELSE CONCAT(N'N''', REPLACE({convert_expr} COLLATE Latin1_General_BIN2, N'''', N''''''), N'''') END"
    )
}

pub(super) fn sqlserver_insert_literal_expr(column_sql: &str, data_type: &str) -> String {
    let base = sqlserver_base_type(data_type);
    match base.as_str() {
        // CLR 类型的文本形式会丢失 SRID，二进制形式可以隐式转换回原类型。
        "binary" | "varbinary" | "image" | "timestamp" | "rowversion" | "hierarchyid"
        | "geography" | "geometry" => format!(
            "CASE WHEN {column_sql} IS NULL THEN N'NULL' ELSE CONCAT(N'0x', CONVERT(nvarchar(max), CONVERT(varbinary(max), {column_sql}), 2)) END"
        ),
        "date" => sqlserver_quoted_literal_expr(
            column_sql,
            &format!("CONVERT(nvarchar(max), {column_sql}, 23)"),
        ),
        "time" => sqlserver_quoted_literal_expr(
            column_sql,
            &format!("CONVERT(nvarchar(max), {column_sql}, 114)"),
        ),
        "datetime" | "datetime2" | "datetimeoffset" | "smalldatetime" => {
            sqlserver_quoted_literal_expr(
                column_sql,
                &format!("CONVERT(nvarchar(max), {column_sql}, 126)"),
            )
        }
        // 样式 3 输出 17 位有效数字，浮点数才能无损还原。
        "real" | "float" => format!(
            "CASE WHEN {column_sql} IS NULL THEN N'NULL' ELSE CONVERT(nvarchar(max), {column_sql}, 3) END"
        ),
        // 默认样式只保留两位小数。
        "money" | "smallmoney" => format!(
            "CASE WHEN {column_sql} IS NULL THEN N'NULL' ELSE CONVERT(nvarchar(max), {column_sql}, 2) END"
        ),
        "bit" | "tinyint" | "smallint" | "int" | "bigint" | "decimal" | "numeric" => format!(
            "CASE WHEN {column_sql} IS NULL THEN N'NULL' ELSE CONVERT(nvarchar(max), {column_sql}) END"
        ),
        _ => sqlserver_quoted_literal_expr(
            column_sql,
            &format!("CONVERT(nvarchar(max), {column_sql})"),
        ),
    }
}

pub(super) fn sqlserver_column_definition(col: &SqlServerColumnMeta) -> String {
    if let Some(expr) = col
        .computed_expr
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let mut line = format!("  {} AS {}", sqlserver_id(&col.name), expr);
        if col.computed_persisted {
            line.push_str(" PERSISTED");
        }
        return line;
    }

    let mut parts = vec![format!("  {} {}", sqlserver_id(&col.name), col.data_type)];
    // 省略时会套用目标库的默认规则：唯一性判断可能改变，varchar 还可能因代码页不同丢失字符。
    if let Some(collation) = &col.collation {
        parts.push(format!("COLLATE {collation}"));
    }
    if col.is_identity {
        let seed = col.identity_seed.as_deref().unwrap_or("1");
        let increment = col.identity_increment.as_deref().unwrap_or("1");
        parts.push(format!("IDENTITY({},{})", seed, increment));
    }
    parts.push(if col.nullable { "NULL" } else { "NOT NULL" }.to_string());
    if let Some(default_expr) = col
        .default_expr
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(name) = col
            .default_constraint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!(
                "CONSTRAINT {} DEFAULT {}",
                sqlserver_id(name),
                default_expr
            ));
        } else {
            parts.push(format!("DEFAULT {}", default_expr));
        }
    }
    parts.join(" ")
}

/// 未注明时主键默认建成聚集索引、唯一约束默认建成非聚集索引，因此两者都要写明。
pub(super) fn sqlserver_index_type(index_type: &str) -> &'static str {
    if index_type.eq_ignore_ascii_case("CLUSTERED") {
        "CLUSTERED"
    } else {
        "NONCLUSTERED"
    }
}

fn sqlserver_key_columns(columns: &[(String, bool)]) -> String {
    columns
        .iter()
        .map(|(name, desc)| {
            format!(
                "{} {}",
                sqlserver_id(name),
                if *desc { "DESC" } else { "ASC" }
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn build_sqlserver_table_ddl(
    schema: &str,
    table: &str,
    columns: &[SqlServerColumnMeta],
    keys: &[SqlServerKeyConstraintMeta],
) -> String {
    let mut lines = columns
        .iter()
        .map(sqlserver_column_definition)
        .collect::<Vec<_>>();
    lines.extend(keys.iter().map(|key| {
        format!(
            "  CONSTRAINT {} {} {} ({})",
            sqlserver_id(&key.name),
            if key.primary { "PRIMARY KEY" } else { "UNIQUE" },
            sqlserver_index_type(&key.index_type),
            sqlserver_key_columns(&key.columns)
        )
    }));
    format!(
        "CREATE TABLE {}.{} (\n{}\n)",
        sqlserver_id(schema),
        sqlserver_id(table),
        lines.join(",\n")
    )
}

pub(super) fn build_sqlserver_index_ddl(
    schema: &str,
    index: &SqlServerIndexMeta,
) -> Option<String> {
    if index.key_columns.is_empty() {
        return None;
    }
    let include = if index.included_columns.is_empty() {
        String::new()
    } else {
        format!(
            " INCLUDE ({})",
            index
                .included_columns
                .iter()
                .map(|name| sqlserver_id(name))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let filter = index
        .filter_definition
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!(" WHERE {}", s))
        .unwrap_or_default();
    Some(format!(
        "CREATE {}{} INDEX {} ON {}.{} ({}){}{}",
        if index.unique { "UNIQUE " } else { "" },
        sqlserver_index_type(&index.index_type),
        sqlserver_id(&index.index_name),
        sqlserver_id(schema),
        sqlserver_id(&index.table_name),
        sqlserver_key_columns(&index.key_columns),
        include,
        filter
    ))
}

fn sqlserver_add_constraint_ddl(
    schema: &str,
    table: &str,
    name: &str,
    body: &str,
    state: SqlServerConstraintState,
) -> String {
    let table = format!("{}.{}", sqlserver_id(schema), sqlserver_id(table));
    let name = sqlserver_id(name);
    let mut sql = format!(
        "ALTER TABLE {table} WITH {} ADD CONSTRAINT {name} {body}",
        if state.trusted { "CHECK" } else { "NOCHECK" }
    );
    if state.disabled {
        sql.push_str(&format!(";\nALTER TABLE {table} NOCHECK CONSTRAINT {name}"));
    }
    sql
}

pub(super) fn build_sqlserver_check_ddl(schema: &str, check: &SqlServerCheckMeta) -> String {
    sqlserver_add_constraint_ddl(
        schema,
        &check.table_name,
        &check.name,
        &format!("CHECK {}", check.definition),
        check.state,
    )
}

pub(super) fn sqlserver_referential_action(action: &str) -> Option<String> {
    let normalized = action.trim().replace('_', " ").to_ascii_uppercase();
    (!normalized.is_empty() && normalized != "NO ACTION").then_some(normalized)
}

pub(super) fn build_sqlserver_foreign_key_ddl(
    schema: &str,
    fk: &SqlServerForeignKeyMeta,
) -> String {
    let columns = fk
        .columns
        .iter()
        .map(|(column, _)| sqlserver_id(column))
        .collect::<Vec<_>>()
        .join(", ");
    let ref_columns = fk
        .columns
        .iter()
        .map(|(_, column)| sqlserver_id(column))
        .collect::<Vec<_>>()
        .join(", ");
    let mut body = format!(
        "FOREIGN KEY ({}) REFERENCES {}.{} ({})",
        columns,
        sqlserver_id(&fk.referenced_schema),
        sqlserver_id(&fk.referenced_table),
        ref_columns
    );
    if let Some(action) = sqlserver_referential_action(&fk.delete_action) {
        body.push_str(&format!(" ON DELETE {}", action));
    }
    if let Some(action) = sqlserver_referential_action(&fk.update_action) {
        body.push_str(&format!(" ON UPDATE {}", action));
    }
    sqlserver_add_constraint_ddl(schema, &fk.table_name, &fk.name, &body, fk.state)
}

/// 被引用的对象排在前面，其余保持原有顺序；`references` 从引用方指向被引用的对象。
pub(super) fn sort_sqlserver_definitions(
    definitions: Vec<SqlServerExportDefinition>,
    references: &HashMap<i32, Vec<i32>>,
) -> Vec<SqlServerExportDefinition> {
    let positions: HashMap<i32, usize> = definitions
        .iter()
        .enumerate()
        .map(|(position, definition)| (definition.object_id, position))
        .collect();
    let references: Vec<Vec<usize>> = definitions
        .iter()
        .map(|definition| {
            let referenced = references.get(&definition.object_id).into_iter().flatten();
            referenced
                .filter_map(|object_id| positions.get(object_id).copied())
                .collect()
        })
        .collect();
    let mut definitions: Vec<_> = definitions.into_iter().map(Some).collect();
    references_first(&references)
        .into_iter()
        .filter_map(|position| definitions[position].take())
        .collect()
}

pub(super) fn append_sqlserver_batch(out: &mut String, ddl: &str) {
    let trimmed = ddl.trim();
    if trimmed.is_empty() {
        return;
    }
    out.push_str(&ensure_semicolon(trimmed));
    out.push('\n');
    out.push_str("GO\n");
}

pub(super) fn build_sqlserver_export_script(
    metadata: &SqlServerExportMetadata,
    inserts: &[SqlServerExportInsertBatch],
    token: &QueryCancellation,
) -> Result<String, String> {
    token.check()?;
    if metadata.schema.trim().is_empty() {
        return Err("schema 名称不能为空".to_string());
    }

    let mut out = String::new();
    out.push_str("-- Exported by DB Connect\n");
    out.push_str("-- Source database type: SQL Server\n");
    out.push_str(
        "-- Import: run in the target database; schema-qualified objects are preserved\n\n",
    );
    out.push_str(&format!(
        "IF SCHEMA_ID({}) IS NULL EXEC({});\nGO\n\n",
        sqlserver_nstr(&metadata.schema),
        sqlserver_nstr(&format!("CREATE SCHEMA {}", sqlserver_id(&metadata.schema)))
    ));

    if !metadata.definitions.is_empty() {
        out.push_str("/* Tables, routines and views */\n");
        for definition in &metadata.definitions {
            token.check()?;
            let name = sqlserver_id(&definition.name);
            out.push_str(&match definition.kind {
                SqlServerExportDefinitionKind::Table => format!("/* table {name} */\n"),
                SqlServerExportDefinitionKind::View => format!("/* view {name} */\n"),
                SqlServerExportDefinitionKind::Routine => {
                    format!("/* routine {} */\n", definition.name)
                }
            });
            append_sqlserver_batch(&mut out, &definition.ddl);
        }
        out.push('\n');
    }

    if !inserts.is_empty() {
        out.push_str("/* Data */\n");
        for batch in inserts {
            token.check()?;
            if batch.rows.is_empty() || batch.columns.is_empty() {
                continue;
            }
            let table_ref = format!(
                "{}.{}",
                sqlserver_id(&metadata.schema),
                sqlserver_id(&batch.table)
            );
            let has_identity = batch.columns.iter().any(|column| column.is_identity);
            if has_identity {
                out.push_str(&format!("SET IDENTITY_INSERT {} ON;\n", table_ref));
            }
            let cols = batch
                .columns
                .iter()
                .map(|column| sqlserver_id(&column.name))
                .collect::<Vec<_>>()
                .join(", ");
            for rows in batch.rows.chunks(EXPORT_INSERT_BATCH) {
                token.check()?;
                let values = rows
                    .iter()
                    .map(|row| format!("({})", row.join(", ")))
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!(
                    "INSERT INTO {} ({}) VALUES {};\n",
                    table_ref, cols, values
                ));
            }
            if has_identity {
                out.push_str(&format!("SET IDENTITY_INSERT {} OFF;\n", table_ref));
            }
            out.push_str("GO\n\n");
        }
    }

    if !metadata.indexes.is_empty() {
        out.push_str("/* Indexes */\n");
        for idx in &metadata.indexes {
            token.check()?;
            out.push_str(&format!("/* index {} */\n", sqlserver_id(&idx.name)));
            append_sqlserver_batch(&mut out, &idx.ddl);
        }
        out.push('\n');
    }

    // 放在函数与数据之后：约束可以调用函数，未受信任的约束也不能拦截已有数据。
    if !metadata.checks.is_empty() {
        out.push_str("/* Check constraints */\n");
        for check in &metadata.checks {
            token.check()?;
            out.push_str(&format!(
                "/* check constraint {} */\n",
                sqlserver_id(&check.name)
            ));
            append_sqlserver_batch(&mut out, &check.ddl);
        }
        out.push('\n');
    }

    if !metadata.foreign_keys.is_empty() {
        out.push_str("/* Foreign keys */\n");
        for fk in &metadata.foreign_keys {
            token.check()?;
            out.push_str(&format!("/* foreign key {} */\n", sqlserver_id(&fk.name)));
            append_sqlserver_batch(&mut out, &fk.ddl);
        }
        out.push('\n');
    }

    if !metadata.triggers.is_empty() {
        out.push_str("/* Triggers */\n");
        for trigger in &metadata.triggers {
            token.check()?;
            out.push_str(&format!("/* trigger {} */\n", sqlserver_id(&trigger.name)));
            append_sqlserver_batch(&mut out, &trigger.ddl);
            // 同一批次中的后续语句会成为触发器的内容，因此单独成批。ALTER TABLE 不能用于视图上的触发器。
            if trigger.disabled {
                let schema = sqlserver_id(&metadata.schema);
                let disable = format!(
                    "DISABLE TRIGGER {schema}.{} ON {schema}.{}",
                    sqlserver_id(&trigger.name),
                    sqlserver_id(&trigger.parent_name)
                );
                append_sqlserver_batch(&mut out, &disable);
            }
        }
        out.push('\n');
    }

    Ok(out)
}

pub(super) fn sqlserver_row_string(row: &tiberius::Row, column: &str) -> String {
    row.get::<&str, _>(column)
        .map(str::to_string)
        .unwrap_or_default()
}

pub(super) fn sqlserver_row_opt_string(row: &tiberius::Row, column: &str) -> Option<String> {
    row.get::<&str, _>(column)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn sqlserver_constraint_state(row: &tiberius::Row) -> SqlServerConstraintState {
    SqlServerConstraintState {
        disabled: row.get::<bool, _>("is_disabled").unwrap_or(false),
        trusted: !row.get::<bool, _>("is_not_trusted").unwrap_or(false),
    }
}

pub(super) async fn query_sqlserver_rows(
    client: &mut sqlserver::SqlServerConnection,
    action: &str,
    sql: String,
) -> Result<Vec<tiberius::Row>, String> {
    let rows = client
        .simple_query(sql)
        .await
        .map_err(|e| sqlserver::normalize_sqlserver_error(action, e.to_string()))?
        .into_first_result()
        .await
        .map_err(|e| sqlserver::normalize_sqlserver_error(action, e.to_string()))?;
    Ok(rows)
}

pub(super) async fn load_sqlserver_export_metadata(
    client: &mut sqlserver::SqlServerConnection,
    schema: &str,
    table: Option<&str>,
) -> Result<SqlServerExportMetadata, String> {
    let schema_lit = sqlserver_nstr(schema);
    let table_lit = table
        .map(sqlserver_nstr)
        .unwrap_or_else(|| "NULL".to_string());
    let relation_rows = query_sqlserver_rows(
        client,
        "查询 SQL Server 表/视图",
        format!(
            "SELECT CAST(o.object_id AS int) AS object_id, o.name, RTRIM(o.type) AS object_type, \
                    m.definition \
             FROM sys.objects o \
             JOIN sys.schemas s ON s.schema_id = o.schema_id \
             LEFT JOIN sys.sql_modules m ON m.object_id = o.object_id \
             WHERE s.name = {schema_lit} AND o.type IN ('U', 'V') AND o.is_ms_shipped = 0 \
               AND ({table_lit} IS NULL OR (o.type = 'U' AND o.name = {table_lit})) \
             ORDER BY CASE WHEN o.type = 'U' THEN 0 ELSE 1 END, o.name"
        ),
    )
    .await?;

    let relations = relation_rows
        .iter()
        .map(|row| {
            (
                row.get::<i32, _>("object_id").unwrap_or(0),
                sqlserver_row_string(row, "name"),
                sqlserver_row_string(row, "object_type"),
                sqlserver_row_opt_string(row, "definition"),
            )
        })
        .filter(|(object_id, name, _, _)| *object_id != 0 && !name.is_empty())
        .collect::<Vec<_>>();

    let column_rows = query_sqlserver_rows(
        client,
        "查询 SQL Server 列",
        format!(
            "SELECT CAST(t.object_id AS int) AS object_id, c.name AS column_name, \
                    ty.name AS type_name, COALESCE(TYPE_NAME(c.system_type_id), ty.name) AS base_type, \
                    CAST(c.max_length AS int) AS max_length, \
                    CAST(c.precision AS int) AS precision_value, CAST(c.scale AS int) AS scale_value, \
                    CAST(c.is_nullable AS bit) AS is_nullable, CAST(c.is_identity AS bit) AS is_identity, \
                    CAST(c.is_computed AS bit) AS is_computed, \
                    CONVERT(nvarchar(100), ident.seed_value) AS identity_seed, \
                    CONVERT(nvarchar(100), ident.increment_value) AS identity_increment, \
                    dc.name AS default_constraint, dc.definition AS default_definition, \
                    comp.definition AS computed_definition, \
                    CAST(COALESCE(comp.is_persisted, 0) AS bit) AS computed_persisted, \
                    CAST(ty.is_user_defined AS bit) AS is_user_defined, c.collation_name \
             FROM sys.tables t \
             JOIN sys.schemas s ON s.schema_id = t.schema_id \
             JOIN sys.columns c ON c.object_id = t.object_id \
             JOIN sys.types ty ON ty.user_type_id = c.user_type_id \
             LEFT JOIN sys.identity_columns ident ON ident.object_id = c.object_id AND ident.column_id = c.column_id \
             LEFT JOIN sys.default_constraints dc ON dc.parent_object_id = c.object_id AND dc.parent_column_id = c.column_id \
             LEFT JOIN sys.computed_columns comp ON comp.object_id = c.object_id AND comp.column_id = c.column_id \
             WHERE s.name = {schema_lit} AND t.is_ms_shipped = 0 \
               AND ({table_lit} IS NULL OR t.name = {table_lit}) \
             ORDER BY t.name, c.column_id"
        ),
    )
    .await?;

    let mut columns_by_object: BTreeMap<i32, Vec<SqlServerColumnMeta>> = BTreeMap::new();
    for row in &column_rows {
        let object_id = row.get::<i32, _>("object_id").unwrap_or(0);
        if object_id == 0 {
            continue;
        }
        let type_name = sqlserver_row_string(row, "type_name");
        let is_user_defined = row.get::<bool, _>("is_user_defined").unwrap_or(false);
        let data_type = sqlserver::format_sqlserver_column_type(
            &type_name,
            row.get::<i32, _>("max_length"),
            row.get::<i32, _>("precision_value"),
            row.get::<i32, _>("scale_value"),
            is_user_defined,
        );
        columns_by_object
            .entry(object_id)
            .or_default()
            .push(SqlServerColumnMeta {
                name: sqlserver_row_string(row, "column_name"),
                data_type,
                base_type: sqlserver_row_string(row, "base_type"),
                // 用户定义的别名类型不接受 COLLATE 子句。
                collation: sqlserver_row_opt_string(row, "collation_name")
                    .filter(|_| !is_user_defined),
                nullable: row.get::<bool, _>("is_nullable").unwrap_or(false),
                default_constraint: sqlserver_row_opt_string(row, "default_constraint"),
                default_expr: sqlserver_row_opt_string(row, "default_definition"),
                is_identity: row.get::<bool, _>("is_identity").unwrap_or(false),
                identity_seed: sqlserver_row_opt_string(row, "identity_seed"),
                identity_increment: sqlserver_row_opt_string(row, "identity_increment"),
                computed_expr: sqlserver_row_opt_string(row, "computed_definition"),
                computed_persisted: row.get::<bool, _>("computed_persisted").unwrap_or(false),
            });
    }

    let key_rows = query_sqlserver_rows(
        client,
        "查询 SQL Server 主键与唯一约束",
        format!(
            "SELECT CAST(t.object_id AS int) AS object_id, i.name AS constraint_name, \
                    CAST(i.is_primary_key AS bit) AS is_primary_key, i.type_desc AS index_type, \
                    c.name AS column_name, CAST(ic.is_descending_key AS bit) AS is_descending_key \
             FROM sys.indexes i \
             JOIN sys.tables t ON t.object_id = i.object_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id \
             JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
             JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
             WHERE s.name = {schema_lit} AND (i.is_primary_key = 1 OR i.is_unique_constraint = 1) \
               AND ({table_lit} IS NULL OR t.name = {table_lit}) \
             ORDER BY t.name, i.is_primary_key DESC, i.name, ic.key_ordinal"
        ),
    )
    .await?;

    let mut keys_by_object: BTreeMap<i32, Vec<SqlServerKeyConstraintMeta>> = BTreeMap::new();
    for row in &key_rows {
        let object_id = row.get::<i32, _>("object_id").unwrap_or(0);
        if object_id == 0 {
            continue;
        }
        let keys = keys_by_object.entry(object_id).or_default();
        let name = sqlserver_row_string(row, "constraint_name");
        // 结果按约束排序，名称变化即为下一个约束。
        if keys.last().is_none_or(|key| key.name != name) {
            keys.push(SqlServerKeyConstraintMeta {
                name,
                primary: row.get::<bool, _>("is_primary_key").unwrap_or(false),
                index_type: sqlserver_row_string(row, "index_type"),
                columns: Vec::new(),
            });
        }
        if let Some(key) = keys.last_mut() {
            key.columns.push((
                sqlserver_row_string(row, "column_name"),
                row.get::<bool, _>("is_descending_key").unwrap_or(false),
            ));
        }
    }

    let mut tables = Vec::new();
    let mut definitions = Vec::new();
    let mut views = Vec::new();
    for (object_id, name, object_type, definition) in &relations {
        if object_type == "U" {
            let columns = columns_by_object.remove(object_id).unwrap_or_default();
            let data_columns = columns
                .iter()
                // 计算列与 rowversion 由服务器生成，不接受显式值；后者的系统类型名是 timestamp。
                .filter(|column| column.computed_expr.is_none() && column.base_type != "timestamp")
                .map(|column| SqlServerExportDataColumn {
                    name: column.name.clone(),
                    data_type: column.base_type.clone(),
                    is_identity: column.is_identity,
                })
                .collect::<Vec<_>>();
            let keys = keys_by_object.remove(object_id).unwrap_or_default();
            definitions.push(SqlServerExportDefinition {
                object_id: *object_id,
                kind: SqlServerExportDefinitionKind::Table,
                name: name.clone(),
                ddl: build_sqlserver_table_ddl(schema, name, &columns, &keys),
            });
            tables.push(SqlServerExportRelation {
                name: name.clone(),
                columns: data_columns,
            });
        } else if let Some(ddl) = definition.as_ref().filter(|ddl| !ddl.trim().is_empty()) {
            views.push(SqlServerExportDefinition {
                object_id: *object_id,
                kind: SqlServerExportDefinitionKind::View,
                name: name.clone(),
                ddl: ddl.clone(),
            });
        }
    }

    let index_rows = query_sqlserver_rows(
        client,
        "查询 SQL Server 索引",
        format!(
            "SELECT t.name AS table_name, i.name AS index_name, CAST(i.is_unique AS bit) AS is_unique, \
                    i.type_desc AS index_type, i.filter_definition, c.name AS column_name, \
                    CAST(COALESCE(ic.key_ordinal, 0) AS int) AS key_ordinal, \
                    CAST(COALESCE(ic.is_descending_key, 0) AS bit) AS is_descending_key, \
                    CAST(COALESCE(ic.is_included_column, 0) AS bit) AS is_included_column, \
                    CAST(COALESCE(ic.index_column_id, 0) AS int) AS index_column_id \
             FROM sys.indexes i \
             JOIN sys.tables t ON t.object_id = i.object_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id \
             LEFT JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
             LEFT JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
             WHERE s.name = {schema_lit} AND i.index_id > 0 AND i.type IN (1, 2) \
               AND ({table_lit} IS NULL OR t.name = {table_lit}) \
               AND i.is_primary_key = 0 AND i.is_unique_constraint = 0 AND i.is_hypothetical = 0 \
             ORDER BY t.name, i.name, ic.is_included_column, ic.key_ordinal, ic.index_column_id"
        ),
    )
    .await?;

    let mut indexes_by_name: BTreeMap<(String, String), SqlServerIndexMeta> = BTreeMap::new();
    for row in &index_rows {
        let table_name = sqlserver_row_string(row, "table_name");
        let index_name = sqlserver_row_string(row, "index_name");
        if table_name.is_empty() || index_name.is_empty() {
            continue;
        }
        let column_name = sqlserver_row_string(row, "column_name");
        let entry = indexes_by_name
            .entry((table_name.clone(), index_name.clone()))
            .or_insert_with(|| SqlServerIndexMeta {
                table_name: table_name.clone(),
                index_name: index_name.clone(),
                unique: row.get::<bool, _>("is_unique").unwrap_or(false),
                index_type: sqlserver_row_string(row, "index_type"),
                filter_definition: sqlserver_row_opt_string(row, "filter_definition"),
                key_columns: Vec::new(),
                included_columns: Vec::new(),
            });
        if column_name.is_empty() {
            continue;
        }
        if row.get::<bool, _>("is_included_column").unwrap_or(false) {
            entry.included_columns.push(column_name);
        } else if row.get::<i32, _>("key_ordinal").unwrap_or(0) > 0 {
            entry.key_columns.push((
                column_name,
                row.get::<bool, _>("is_descending_key").unwrap_or(false),
            ));
        }
    }
    let indexes = indexes_by_name
        .values()
        .filter_map(|index| {
            build_sqlserver_index_ddl(schema, index).map(|ddl| SqlServerExportObject {
                name: index.index_name.clone(),
                ddl,
            })
        })
        .collect::<Vec<_>>();

    let check_rows = query_sqlserver_rows(
        client,
        "查询 SQL Server 检查约束",
        format!(
            "SELECT cc.name, t.name AS table_name, cc.definition, \
                    CAST(cc.is_disabled AS bit) AS is_disabled, \
                    CAST(cc.is_not_trusted AS bit) AS is_not_trusted \
             FROM sys.check_constraints cc \
             JOIN sys.tables t ON t.object_id = cc.parent_object_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id \
             WHERE s.name = {schema_lit} AND t.is_ms_shipped = 0 \
               AND ({table_lit} IS NULL OR t.name = {table_lit}) \
             ORDER BY t.name, cc.name"
        ),
    )
    .await?;
    let checks = check_rows
        .iter()
        .filter_map(|row| {
            let check = SqlServerCheckMeta {
                name: sqlserver_row_string(row, "name"),
                table_name: sqlserver_row_string(row, "table_name"),
                definition: sqlserver_row_opt_string(row, "definition")?,
                state: sqlserver_constraint_state(row),
            };
            Some(SqlServerExportObject {
                ddl: build_sqlserver_check_ddl(schema, &check),
                name: check.name,
            })
        })
        .collect::<Vec<_>>();

    let fk_rows = query_sqlserver_rows(
        client,
        "查询 SQL Server 外键",
        format!(
            "SELECT fk.name AS fk_name, t.name AS table_name, rs.name AS referenced_schema, \
                    rt.name AS referenced_table, fk.delete_referential_action_desc AS delete_action, \
                    fk.update_referential_action_desc AS update_action, pc.name AS column_name, \
                    rc.name AS referenced_column, CAST(fkc.constraint_column_id AS int) AS ordinal, \
                    CAST(fk.is_disabled AS bit) AS is_disabled, \
                    CAST(fk.is_not_trusted AS bit) AS is_not_trusted \
             FROM sys.foreign_keys fk \
             JOIN sys.tables t ON t.object_id = fk.parent_object_id \
             JOIN sys.schemas s ON s.schema_id = t.schema_id \
             JOIN sys.tables rt ON rt.object_id = fk.referenced_object_id \
             JOIN sys.schemas rs ON rs.schema_id = rt.schema_id \
             JOIN sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
             JOIN sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id \
             JOIN sys.columns rc ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id \
             WHERE s.name = {schema_lit} \
               AND ({table_lit} IS NULL OR t.name = {table_lit}) \
             ORDER BY t.name, fk.name, fkc.constraint_column_id"
        ),
    )
    .await?;

    let mut fks_by_name: BTreeMap<(String, String), SqlServerForeignKeyMeta> = BTreeMap::new();
    for row in &fk_rows {
        let table_name = sqlserver_row_string(row, "table_name");
        let name = sqlserver_row_string(row, "fk_name");
        if table_name.is_empty() || name.is_empty() {
            continue;
        }
        fks_by_name
            .entry((table_name.clone(), name.clone()))
            .or_insert_with(|| SqlServerForeignKeyMeta {
                name: name.clone(),
                table_name: table_name.clone(),
                referenced_schema: sqlserver_row_string(row, "referenced_schema"),
                referenced_table: sqlserver_row_string(row, "referenced_table"),
                delete_action: sqlserver_row_string(row, "delete_action"),
                update_action: sqlserver_row_string(row, "update_action"),
                state: sqlserver_constraint_state(row),
                columns: Vec::new(),
            })
            .columns
            .push((
                sqlserver_row_string(row, "column_name"),
                sqlserver_row_string(row, "referenced_column"),
            ));
    }
    let foreign_keys = fks_by_name
        .values()
        .map(|fk| SqlServerExportObject {
            name: fk.name.clone(),
            ddl: build_sqlserver_foreign_key_ddl(schema, fk),
        })
        .collect::<Vec<_>>();

    let trigger_rows = query_sqlserver_rows(
        client,
        "查询 SQL Server 触发器",
        format!(
            "SELECT tr.name, o.name AS parent_name, m.definition, \
                    CAST(tr.is_disabled AS bit) AS is_disabled \
             FROM sys.triggers tr \
             JOIN sys.objects o ON o.object_id = tr.parent_id AND o.type IN ('U', 'V') \
             JOIN sys.schemas s ON s.schema_id = o.schema_id \
             JOIN sys.sql_modules m ON m.object_id = tr.object_id \
             WHERE s.name = {schema_lit} AND tr.is_ms_shipped = 0 \
               AND {table_lit} IS NULL \
             ORDER BY o.name, tr.name"
        ),
    )
    .await?;
    let triggers = trigger_rows
        .iter()
        .filter_map(|row| {
            let ddl = sqlserver_row_opt_string(row, "definition")?;
            Some(SqlServerExportTrigger {
                name: sqlserver_row_string(row, "name"),
                parent_name: sqlserver_row_string(row, "parent_name"),
                ddl,
                disabled: row.get::<bool, _>("is_disabled").unwrap_or(false),
            })
        })
        .collect::<Vec<_>>();

    let routine_rows = query_sqlserver_rows(
        client,
        "查询 SQL Server 函数/过程",
        format!(
            "SELECT CAST(o.object_id AS int) AS object_id, o.name, m.definition \
             FROM sys.objects o \
             JOIN sys.schemas s ON s.schema_id = o.schema_id \
             JOIN sys.sql_modules m ON m.object_id = o.object_id \
             WHERE s.name = {schema_lit} AND o.type IN ('P', 'PC', 'FN', 'IF', 'TF', 'FS', 'FT') \
               AND {table_lit} IS NULL \
             ORDER BY o.type, o.name"
        ),
    )
    .await?;
    definitions.extend(routine_rows.iter().filter_map(|row| {
        let ddl = sqlserver_row_opt_string(row, "definition")?;
        Some(SqlServerExportDefinition {
            object_id: row.get::<i32, _>("object_id")?,
            kind: SqlServerExportDefinitionKind::Routine,
            name: sqlserver_row_string(row, "name"),
            ddl,
        })
    }));
    definitions.extend(views);

    // 只有视图、内联函数、绑定架构的引用，以及表的计算列和默认值，要求对象在创建时已存在。
    // 其余例程在执行时才解析引用，计入它们会与视图或表形成循环，反而可能让引用方排到所用函数的前面。
    // 默认值的引用记在约束名下，换成所在的表；检查约束最后才添加，不需要计入。
    // 读取 sys.sql_expression_dependencies 默认需要 db_owner；没有权限时改用任何人可读的旧视图，
    // 它在被引用的对象重建后可能缺少记录。
    let reference_rows = query_sqlserver_rows(
        client,
        "查询 SQL Server 对象的依赖",
        format!(
            "IF HAS_PERMS_BY_NAME(N'sys.sql_expression_dependencies', N'OBJECT', N'SELECT') = 1 \
               SELECT DISTINCT CAST(IIF(o.type = 'D', o.parent_object_id, o.object_id) AS int) \
                        AS referencing_id, \
                      CAST(d.referenced_id AS int) AS referenced_id \
               FROM sys.sql_expression_dependencies d \
               JOIN sys.objects o ON o.object_id = d.referencing_id \
               WHERE o.schema_id = SCHEMA_ID({schema_lit}) AND {table_lit} IS NULL \
                 AND d.referencing_class = 1 AND d.referenced_class = 1 \
                 AND d.referenced_id IS NOT NULL \
                 AND (o.type IN ('V', 'IF', 'U', 'D') OR d.is_schema_bound_reference = 1) \
             ELSE \
               SELECT DISTINCT CAST(IIF(o.type = 'D', o.parent_object_id, o.object_id) AS int) \
                        AS referencing_id, \
                      CAST(d.referenced_major_id AS int) AS referenced_id \
               FROM sys.sql_dependencies d \
               JOIN sys.objects o ON o.object_id = d.object_id \
               WHERE o.schema_id = SCHEMA_ID({schema_lit}) AND {table_lit} IS NULL \
                 AND d.class IN (0, 1) AND (o.type IN ('V', 'IF', 'U', 'D') OR d.class = 1)"
        ),
    )
    .await?;
    let mut references: HashMap<i32, Vec<i32>> = HashMap::new();
    for row in &reference_rows {
        if let (Some(referencing), Some(referenced)) = (
            row.get::<i32, _>("referencing_id"),
            row.get::<i32, _>("referenced_id"),
        ) {
            references.entry(referencing).or_default().push(referenced);
        }
    }
    let definitions = sort_sqlserver_definitions(definitions, &references);

    Ok(SqlServerExportMetadata {
        schema: schema.to_string(),
        tables,
        definitions,
        indexes,
        checks,
        foreign_keys,
        triggers,
    })
}

pub(super) fn build_sqlserver_insert_batch_query(
    schema: &str,
    tables: &[SqlServerExportRelation],
    max_rows: u64,
) -> Option<String> {
    let parts = tables
        .iter()
        .enumerate()
        .filter(|(_, table)| !table.columns.is_empty())
        .map(|(idx, table)| {
            let literal_expr = table
                .columns
                .iter()
                .map(|column| {
                    sqlserver_insert_literal_expr(&sqlserver_id(&column.name), &column.data_type)
                })
                .collect::<Vec<_>>()
                .join(" + N', ' + ");
            let select_cols = table
                .columns
                .iter()
                .map(|column| sqlserver_id(&column.name))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "(SELECT {idx} AS table_order, {} AS table_name, {} AS values_sql \
                  FROM (SELECT TOP ({}) {} FROM {}.{}) AS exported_rows)",
                sqlserver_nstr(&table.name),
                literal_expr,
                max_rows,
                select_cols,
                sqlserver_id(schema),
                sqlserver_id(&table.name)
            )
        })
        .collect::<Vec<_>>();

    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "SELECT table_name, values_sql FROM ({}) AS exported_rows ORDER BY table_order",
        parts.join(" UNION ALL ")
    ))
}

pub(super) async fn load_sqlserver_insert_batches(
    client: &mut sqlserver::SqlServerConnection,
    schema: &str,
    tables: &[SqlServerExportRelation],
    max_rows: u64,
    token: &QueryCancellation,
) -> Result<(Vec<SqlServerExportInsertBatch>, u64), String> {
    let Some(sql) = build_sqlserver_insert_batch_query(schema, tables, max_rows) else {
        return Ok((Vec::new(), 0));
    };
    let rows = query_sqlserver_rows(client, "导出 SQL Server 表数据", sql).await?;
    let mut insert_rows = 0u64;
    let mut rows_by_table: BTreeMap<String, Vec<Vec<String>>> = BTreeMap::new();
    for row in &rows {
        token.check()?;
        let table_name = sqlserver_row_string(row, "table_name");
        // 任一列的字面量为 NULL 都会使整行为 NULL，不能静默丢掉这一行。
        let values_sql = row
            .get::<&str, _>("values_sql")
            .ok_or_else(|| format!("导出表「{table_name}」数据失败：存在无法转换为 SQL 的值"))?
            .to_string();
        insert_rows += 1;
        rows_by_table
            .entry(table_name)
            .or_default()
            .push(vec![values_sql]);
    }

    let batches = tables
        .iter()
        .filter_map(|table| {
            rows_by_table
                .remove(&table.name)
                .map(|rows| SqlServerExportInsertBatch {
                    table: table.name.clone(),
                    columns: table.columns.clone(),
                    rows,
                })
        })
        .collect();

    Ok((batches, insert_rows))
}

pub async fn export(
    pool: &sqlserver::SqlServerPool,
    options: SqlExportOptions<'_>,
    file: SqlExportFile,
) -> Result<SqlExportSummary, String> {
    let token = options.token;
    // select! 只丢弃借用连接的查询，连接本身必须活到取消清理结束。
    let mut client = token.run(sqlserver::get_client_with_retry(pool)).await?;
    let result = token
        .run(export_on_client(&mut client, options, file))
        .await;
    client.discard_on_error(result)
}

async fn export_on_client(
    client: &mut sqlserver::SqlServerConnection,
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
    let metadata = load_sqlserver_export_metadata(client, schema, table).await?;
    ensure_export_table_exists(table, !metadata.tables.is_empty())?;
    let metadata_steps = metadata.definitions.len()
        + metadata.indexes.len()
        + metadata.checks.len()
        + metadata.foreign_keys.len()
        + metadata.triggers.len();
    let data_steps = if include_data {
        metadata.tables.len()
    } else {
        0
    };
    let total_steps_u32 = (metadata_steps + data_steps).max(1) as u32;
    progress(0, total_steps_u32);

    let (inserts, insert_rows) = if include_data {
        load_sqlserver_insert_batches(client, schema, &metadata.tables, max_rows, token).await?
    } else {
        (Vec::new(), 0)
    };

    let script = build_sqlserver_export_script(&metadata, &inserts, token)?;
    write_export_script(file, &script, token)?;

    progress(total_steps_u32, total_steps_u32);

    Ok(SqlExportSummary {
        tables_exported: metadata.count(SqlServerExportDefinitionKind::Table),
        views_exported: metadata.count(SqlServerExportDefinitionKind::View),
        routines_exported: metadata.count(SqlServerExportDefinitionKind::Routine),
        triggers_exported: metadata.triggers.len() as u32,
        events_exported: 0,
        insert_rows,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}
