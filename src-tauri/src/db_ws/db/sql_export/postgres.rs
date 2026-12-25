//! PostgreSQL 导出：元数据加载、DDL 与数据脚本生成。

use crate::db_ws::db::postgres::{self, PostgresPoolHandle};
use crate::db_ws::db::postgres_ddl::format_pg_error;
use crate::db_ws::db::sql_utils::{pg_id, pg_str};
use crate::db_ws::db::table_query::QueryCancellation;
use std::collections::BTreeMap;
use std::time::Instant;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PgExportRelationKind {
    Table,
    View,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PgExportRelation {
    pub(super) name: String,
    pub(super) relation_kind: PgExportRelationKind,
    pub(super) ddl: String,
    pub(super) columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PgExportObject {
    pub(super) name: String,
    pub(super) ddl: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PgExportMetadata {
    pub(super) schema: String,
    pub(super) tables: Vec<PgExportRelation>,
    pub(super) sequences: Vec<PgExportSequence>,
    pub(super) views: Vec<PgExportRelation>,
    pub(super) indexes: Vec<PgExportObject>,
    pub(super) foreign_keys: Vec<PgExportObject>,
    pub(super) triggers: Vec<PgExportObject>,
    pub(super) routines: Vec<PgExportObject>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PgExportSequence {
    pub(super) create: Option<String>,
    pub(super) ownership: Option<String>,
    /// 没有列可供推算、又从未取过值或无权读取时为 `None`。
    pub(super) restore_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PgExportInsertBatch {
    pub(super) table: String,
    pub(super) columns: Vec<String>,
    pub(super) rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone)]
pub(super) struct PgPrimaryKeyMeta {
    pub(super) name: String,
    pub(super) columns: Vec<String>,
}

#[derive(Debug, Clone)]
pub(super) struct PgColumnMeta {
    pub(super) name: String,
    pub(super) data_type: String,
    pub(super) not_null: bool,
    pub(super) default_expr: Option<String>,
    pub(super) identity: String,
    pub(super) generated: String,
    pub(super) generated_expr: Option<String>,
    pub(super) comment: String,
}

pub(super) fn starts_with_chars(chars: &[char], start: usize, expected: &str) -> bool {
    let expected_chars = expected.chars().collect::<Vec<_>>();
    if start + expected_chars.len() > chars.len() {
        return false;
    }
    chars[start..start + expected_chars.len()] == expected_chars[..]
}

pub(super) fn is_pg_identifier_part(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

pub(super) fn is_pg_bare_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_') && chars.all(is_pg_identifier_part)
}

pub(super) fn read_quoted_pg_identifier(chars: &[char], start: usize) -> Option<(String, usize)> {
    if chars.get(start) != Some(&'"') {
        return None;
    }
    let mut value = String::new();
    let mut i = start + 1;
    while i < chars.len() {
        if chars[i] == '"' {
            if chars.get(i + 1) == Some(&'"') {
                value.push('"');
                i += 2;
                continue;
            }
            return Some((value, i + 1));
        }
        value.push(chars[i]);
        i += 1;
    }
    None
}

pub(super) fn read_pg_dollar_quote_tag(chars: &[char], start: usize) -> Option<String> {
    if chars.get(start) != Some(&'$') {
        return None;
    }
    let mut end = start + 1;
    while end < chars.len() && chars[end] != '$' {
        end += 1;
    }
    if end >= chars.len() {
        return None;
    }
    let tag_body = &chars[start + 1..end];
    let valid = tag_body.is_empty()
        || (tag_body
            .first()
            .map(|c| c.is_ascii_alphabetic() || *c == '_')
            .unwrap_or(false)
            && tag_body
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || *c == '_'));
    if valid {
        Some(chars[start..=end].iter().collect())
    } else {
        None
    }
}

pub(super) fn push_until_line_end(out: &mut String, chars: &[char], mut i: usize) -> usize {
    while i < chars.len() {
        out.push(chars[i]);
        i += 1;
        if chars[i - 1] == '\n' {
            break;
        }
    }
    i
}

pub(super) fn push_until_block_comment_end(
    out: &mut String,
    chars: &[char],
    mut i: usize,
) -> usize {
    while i < chars.len() {
        out.push(chars[i]);
        if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
            out.push('/');
            return i + 2;
        }
        i += 1;
    }
    i
}

pub(super) fn push_single_quoted_literal(out: &mut String, chars: &[char], mut i: usize) -> usize {
    out.push(chars[i]);
    i += 1;
    while i < chars.len() {
        out.push(chars[i]);
        if chars[i] == '\'' {
            if chars.get(i + 1) == Some(&'\'') {
                out.push('\'');
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    i
}

pub(super) fn push_dollar_quoted_literal(
    out: &mut String,
    chars: &[char],
    mut i: usize,
    tag: &str,
) -> usize {
    out.push_str(tag);
    i += tag.chars().count();
    while i < chars.len() {
        if starts_with_chars(chars, i, tag) {
            out.push_str(tag);
            return i + tag.chars().count();
        }
        out.push(chars[i]);
        i += 1;
    }
    i
}

pub(super) fn strip_postgres_schema_qualifiers(ddl: &str, schema: &str) -> String {
    if schema.trim().is_empty() {
        return ddl.to_string();
    }

    let chars = ddl.chars().collect::<Vec<_>>();
    let schema_len = schema.chars().count();
    let bare_schema = is_pg_bare_identifier(schema);
    let mut out = String::with_capacity(ddl.len());
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '-' && chars.get(i + 1) == Some(&'-') {
            i = push_until_line_end(&mut out, &chars, i);
            continue;
        }
        if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
            i = push_until_block_comment_end(&mut out, &chars, i);
            continue;
        }
        if chars[i] == '\'' {
            i = push_single_quoted_literal(&mut out, &chars, i);
            continue;
        }
        if chars[i] == '$' {
            if let Some(tag) = read_pg_dollar_quote_tag(&chars, i) {
                i = push_dollar_quoted_literal(&mut out, &chars, i, &tag);
                continue;
            }
        }
        if let Some((quoted, end)) = read_quoted_pg_identifier(&chars, i) {
            if quoted == schema && chars.get(end) == Some(&'.') {
                i = end + 1;
                continue;
            }
            for c in &chars[i..end] {
                out.push(*c);
            }
            i = end;
            continue;
        }
        if bare_schema
            && starts_with_chars(&chars, i, schema)
            && chars.get(i + schema_len) == Some(&'.')
            && i.checked_sub(1)
                .and_then(|prev| chars.get(prev))
                .map(|c| !is_pg_identifier_part(*c) && *c != '.')
                .unwrap_or(true)
        {
            i += schema_len + 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }

    out
}

pub(super) fn build_postgres_table_ddl(
    schema: &str,
    table: &str,
    columns: &[PgColumnMeta],
    primary_key: Option<&PgPrimaryKeyMeta>,
) -> String {
    let mut lines: Vec<String> =
        Vec::with_capacity(columns.len() + usize::from(primary_key.is_some()));
    for col in columns {
        let mut parts = vec![format!("  {} {}", pg_id(&col.name), col.data_type)];
        if !col.identity.is_empty() {
            let mode = if col.identity == "a" {
                "ALWAYS"
            } else {
                "BY DEFAULT"
            };
            parts.push(format!("GENERATED {} AS IDENTITY", mode));
        } else if !col.generated.is_empty() {
            if let Some(expr) = col
                .generated_expr
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                parts.push(format!("GENERATED ALWAYS AS ({}) STORED", expr));
            }
        } else if let Some(default_expr) = col.default_expr.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("DEFAULT {}", default_expr));
        }
        if col.not_null {
            parts.push("NOT NULL".to_string());
        }
        lines.push(parts.join(" "));
    }
    if let Some(pk) = primary_key {
        let cols = pk
            .columns
            .iter()
            .map(|c| pg_id(c))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "  CONSTRAINT {} PRIMARY KEY ({})",
            pg_id(&pk.name),
            cols
        ));
    }
    let ddl = format!("CREATE TABLE {} (\n{}\n)", pg_id(table), lines.join(",\n"));
    strip_postgres_schema_qualifiers(&ddl, schema)
}

pub(super) fn append_ddl(out: &mut String, ddl: &str) {
    if ddl.trim().is_empty() {
        return;
    }
    out.push_str(&ensure_semicolon(ddl));
    out.push('\n');
}

pub(super) fn build_postgres_export_script(
    metadata: &PgExportMetadata,
    inserts: &[PgExportInsertBatch],
    token: &QueryCancellation,
) -> Result<String, String> {
    token.check()?;
    if metadata.schema.trim().is_empty() {
        return Err("schema 名称不能为空".to_string());
    }

    let mut out = String::new();
    out.push_str("-- Exported by DB Connect\n");
    out.push_str("-- Source database type: PostgreSQL\n");
    out.push_str(
        "-- Import: choose target schema before import, or edit SET search_path below\n\n",
    );
    out.push_str(&format!(
        "CREATE SCHEMA IF NOT EXISTS {};\n",
        pg_id(&metadata.schema)
    ));
    out.push_str(&format!(
        "SET search_path TO {};\n\n",
        pg_id(&metadata.schema)
    ));

    for sequence in &metadata.sequences {
        token.check()?;
        if let Some(ddl) = &sequence.create {
            append_ddl(&mut out, ddl);
        }
    }

    if !metadata.tables.is_empty() {
        out.push_str("/* Tables */\n");
        for table in &metadata.tables {
            token.check()?;
            out.push_str(&format!("/* table {} */\n", pg_id(&table.name)));
            append_ddl(&mut out, &table.ddl);
            out.push('\n');
        }
    }

    for sequence in &metadata.sequences {
        token.check()?;
        if let Some(ddl) = &sequence.ownership {
            append_ddl(&mut out, ddl);
        }
    }

    if !metadata.routines.is_empty() {
        out.push_str("/* Functions and procedures */\n");
        for routine in &metadata.routines {
            token.check()?;
            out.push_str(&format!("/* routine {} */\n", routine.name));
            append_ddl(&mut out, &routine.ddl);
        }
        out.push('\n');
    }

    if !inserts.is_empty() {
        out.push_str("/* Data */\n");
        for batch in inserts {
            token.check()?;
            if batch.rows.is_empty() {
                continue;
            }
            let cols = batch
                .columns
                .iter()
                .map(|c| pg_id(c))
                .collect::<Vec<_>>()
                .join(", ");
            // GENERATED ALWAYS 标识列只有这样才接受显式值，对其他列没有影响。
            out.push_str(&format!(
                "INSERT INTO {} ({}) OVERRIDING SYSTEM VALUE VALUES ",
                pg_id(&batch.table),
                cols
            ));
            for (index, row) in batch.rows.iter().enumerate() {
                token.check()?;
                if index > 0 {
                    out.push_str(", ");
                }
                out.push('(');
                out.push_str(&row.join(", "));
                out.push(')');
            }
            out.push_str(";\n");
        }
        for sequence in &metadata.sequences {
            token.check()?;
            if let Some(sql) = &sequence.restore_value {
                append_ddl(&mut out, sql);
            }
        }
        out.push('\n');
    }

    if !metadata.views.is_empty() {
        out.push_str("/* Views */\n");
        for view in &metadata.views {
            token.check()?;
            out.push_str(&format!("/* view {} */\n", pg_id(&view.name)));
            append_ddl(&mut out, &view.ddl);
            out.push('\n');
        }
    }

    if !metadata.indexes.is_empty() {
        out.push_str("/* Indexes */\n");
        for idx in &metadata.indexes {
            token.check()?;
            out.push_str(&format!("/* index {} */\n", pg_id(&idx.name)));
            append_ddl(&mut out, &idx.ddl);
        }
        out.push('\n');
    }

    if !metadata.foreign_keys.is_empty() {
        out.push_str("/* Foreign keys */\n");
        for fk in &metadata.foreign_keys {
            token.check()?;
            out.push_str(&format!("/* foreign key {} */\n", pg_id(&fk.name)));
            append_ddl(&mut out, &fk.ddl);
        }
        out.push('\n');
    }

    if !metadata.triggers.is_empty() {
        out.push_str("/* Triggers */\n");
        for trigger in &metadata.triggers {
            token.check()?;
            out.push_str(&format!("/* trigger {} */\n", pg_id(&trigger.name)));
            append_ddl(&mut out, &trigger.ddl);
        }
        out.push('\n');
    }

    Ok(out)
}

pub(super) async fn load_postgres_export_metadata(
    client: &deadpool_postgres::Client,
    schema: &str,
    table: Option<&str>,
) -> Result<PgExportMetadata, String> {
    let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&schema, &table];

    let relation_rows = client
        .query(
            "SELECT c.relname AS name, c.relkind::text AS kind, \
                    CASE WHEN c.relkind IN ('v', 'm') THEN pg_catalog.pg_get_viewdef(c.oid, true) ELSE NULL END AS view_def \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm') \
               AND ($2::text IS NULL OR (c.relkind IN ('r', 'p') AND c.relname::text = $2)) \
             ORDER BY CASE WHEN c.relkind IN ('r', 'p') THEN 0 ELSE 1 END, c.relname",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 表/视图", e))?;

    let column_rows = client
        .query(
            "SELECT c.relname AS table_name, a.attname AS column_name, \
                    pg_catalog.format_type(a.atttypid, a.atttypmod) AS data_type, \
                    a.attnotnull AS not_null, \
                    pg_catalog.pg_get_expr(ad.adbin, ad.adrelid) AS default_expr, \
                    a.attidentity::text AS identity_kind, \
                    a.attgenerated::text AS generated_kind, \
                    COALESCE(pg_catalog.col_description(a.attrelid, a.attnum), '') AS comment \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid \
             LEFT JOIN pg_catalog.pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p') \
               AND ($2::text IS NULL OR c.relname::text = $2) \
               AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY c.relname, a.attnum",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 列", e))?;

    let mut columns_by_table: BTreeMap<String, Vec<PgColumnMeta>> = BTreeMap::new();
    for row in &column_rows {
        let table_name: String = row.get("table_name");
        let default_expr: Option<String> = row.get("default_expr");
        let generated: String = row.get("generated_kind");
        let generated_expr = if generated.trim().is_empty() {
            None
        } else {
            default_expr.clone()
        };
        columns_by_table
            .entry(table_name)
            .or_default()
            .push(PgColumnMeta {
                name: row.get("column_name"),
                data_type: row.get("data_type"),
                not_null: row.get("not_null"),
                default_expr: if generated.trim().is_empty() {
                    default_expr
                } else {
                    None
                },
                identity: row.get("identity_kind"),
                generated,
                generated_expr,
                comment: row.get("comment"),
            });
    }

    let primary_key_rows = client
        .query(
            "SELECT t.relname AS table_name, con.conname AS constraint_name, \
                    ARRAY(SELECT a.attname \
                          FROM unnest(con.conkey) WITH ORDINALITY AS u(attnum, ord) \
                          JOIN pg_catalog.pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = u.attnum \
                          ORDER BY u.ord) AS column_names \
             FROM pg_catalog.pg_constraint con \
             JOIN pg_catalog.pg_class t ON t.oid = con.conrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace \
             WHERE n.nspname = $1 AND con.contype = 'p' \
               AND ($2::text IS NULL OR t.relname::text = $2) \
             ORDER BY t.relname",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 主键", e))?;

    let mut primary_keys: BTreeMap<String, PgPrimaryKeyMeta> = BTreeMap::new();
    for row in &primary_key_rows {
        primary_keys.insert(
            row.get("table_name"),
            PgPrimaryKeyMeta {
                name: row.get("constraint_name"),
                columns: row.get("column_names"),
            },
        );
    }

    let mut tables = Vec::new();
    let mut views = Vec::new();
    for row in &relation_rows {
        let name: String = row.get("name");
        let kind: String = row.get("kind");
        if kind == "r" || kind == "p" {
            let columns = columns_by_table.remove(&name).unwrap_or_default();
            let mut ddl =
                build_postgres_table_ddl(schema, &name, &columns, primary_keys.get(&name));
            for col in &columns {
                if !col.comment.trim().is_empty() {
                    ddl.push_str(";\n");
                    ddl.push_str(&format!(
                        "COMMENT ON COLUMN {}.{} IS {}",
                        pg_id(&name),
                        pg_id(&col.name),
                        crate::db_ws::db::sql_utils::pg_str(&col.comment)
                    ));
                }
            }
            let column_names = columns
                .into_iter()
                .filter(|column| column.generated.is_empty())
                .map(|c| c.name)
                .collect();
            tables.push(PgExportRelation {
                name,
                relation_kind: PgExportRelationKind::Table,
                ddl,
                columns: column_names,
            });
        } else {
            let view_def: Option<String> = row.get("view_def");
            let ddl = if kind == "m" {
                format!(
                    "CREATE MATERIALIZED VIEW {} AS\n{}",
                    pg_id(&name),
                    view_def.unwrap_or_default()
                )
            } else {
                format!(
                    "CREATE OR REPLACE VIEW {} AS\n{}",
                    pg_id(&name),
                    view_def.unwrap_or_default()
                )
            };
            views.push(PgExportRelation {
                name,
                relation_kind: PgExportRelationKind::View,
                ddl: strip_postgres_schema_qualifiers(&ddl, schema),
                columns: Vec::new(),
            });
        }
    }

    let index_rows = client
        .query(
            "SELECT i.relname AS name, pg_catalog.pg_get_indexdef(i.oid) AS ddl \
             FROM pg_catalog.pg_index ix \
             JOIN pg_catalog.pg_class i ON i.oid = ix.indexrelid \
             JOIN pg_catalog.pg_class t ON t.oid = ix.indrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace \
             WHERE n.nspname = $1 AND NOT ix.indisprimary \
               AND ($2::text IS NULL OR t.relname::text = $2) \
             ORDER BY t.relname, i.relname",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 索引", e))?;
    let indexes = index_rows
        .iter()
        .map(|row| PgExportObject {
            name: row.get("name"),
            ddl: strip_postgres_schema_qualifiers(&row.get::<_, String>("ddl"), schema),
        })
        .collect();

    let fk_rows = client
        .query(
            "SELECT con.conname AS name, t.relname AS table_name, \
                    pg_catalog.pg_get_constraintdef(con.oid, true) AS constraint_def \
             FROM pg_catalog.pg_constraint con \
             JOIN pg_catalog.pg_class t ON t.oid = con.conrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace \
             WHERE n.nspname = $1 AND con.contype = 'f' \
               AND ($2::text IS NULL OR t.relname::text = $2) \
             ORDER BY t.relname, con.conname",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 外键", e))?;
    let foreign_keys = fk_rows
        .iter()
        .map(|row| {
            let table_name: String = row.get("table_name");
            let constraint_def: String = row.get("constraint_def");
            PgExportObject {
                name: row.get("name"),
                ddl: strip_postgres_schema_qualifiers(
                    &format!(
                        "ALTER TABLE {} ADD CONSTRAINT {} {}",
                        pg_id(&table_name),
                        pg_id(&row.get::<_, String>("name")),
                        constraint_def
                    ),
                    schema,
                ),
            }
        })
        .collect();

    let trigger_rows = client
        .query(
            "SELECT t.tgname AS name, pg_catalog.pg_get_triggerdef(t.oid, true) AS ddl \
             FROM pg_catalog.pg_trigger t \
             JOIN pg_catalog.pg_class c ON c.oid = t.tgrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND NOT t.tgisinternal \
               AND $2::text IS NULL \
             ORDER BY c.relname, t.tgname",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 触发器", e))?;
    let triggers = trigger_rows
        .iter()
        .map(|row| PgExportObject {
            name: row.get("name"),
            ddl: strip_postgres_schema_qualifiers(&row.get::<_, String>("ddl"), schema),
        })
        .collect();

    let routine_rows = client
        .query(
            "SELECT p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')' AS name, \
                    pg_catalog.pg_get_functiondef(p.oid) AS ddl \
             FROM pg_catalog.pg_proc p \
             JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') \
               AND $2::text IS NULL \
             ORDER BY p.prokind, p.proname",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 函数/过程", e))?;
    let routines = routine_rows
        .iter()
        .map(|row| PgExportObject {
            name: row.get("name"),
            ddl: strip_postgres_schema_qualifiers(&row.get::<_, String>("ddl"), schema),
        })
        .collect();

    // 单表导出只含该表列所属的序列；整库导出还包括不属于任何列的序列，建表语句可能引用它们。
    // 标识列的序列由建表语句创建，只需恢复当前值。
    let sequence_rows = client
        .query(
            "SELECT CASE WHEN d.deptype IS DISTINCT FROM 'i' THEN format( \
                 'CREATE SEQUENCE %I AS %s INCREMENT BY %s MINVALUE %s MAXVALUE %s START WITH %s CACHE %s %s', \
                 seq.relname, s.seqtypid::regtype, s.seqincrement, s.seqmin, s.seqmax, \
                 s.seqstart, s.seqcache, CASE WHEN s.seqcycle THEN 'CYCLE' ELSE 'NO CYCLE' END) END AS ddl, \
                 CASE WHEN d.deptype = 'a' THEN format('ALTER SEQUENCE %I OWNED BY %I.%I', \
                     seq.relname, d.table_name, d.column_name) END AS ownership, \
                 CASE WHEN d.deptype IS NOT NULL THEN \
                     format('SELECT pg_catalog.setval(pg_catalog.pg_get_serial_sequence(%L, %L), value) \
                             FROM (SELECT %s(%I)::bigint AS value FROM %I) AS exported \
                             WHERE value BETWEEN %s AND %s', quote_ident(d.table_name), d.column_name, \
                         CASE WHEN s.seqincrement > 0 THEN 'MAX' ELSE 'MIN' END, \
                         d.column_name, d.table_name, s.seqmin, s.seqmax) \
                 WHEN pg_catalog.has_sequence_privilege(seq.oid, 'SELECT, USAGE') THEN \
                     format('SELECT pg_catalog.setval(%L, ', quote_ident(seq.relname)) \
                         || pg_catalog.pg_sequence_last_value(seq.oid) || ')' END AS restore_value \
             FROM pg_catalog.pg_class seq \
             JOIN pg_catalog.pg_namespace n ON n.oid = seq.relnamespace \
             JOIN pg_catalog.pg_sequence s ON s.seqrelid = seq.oid \
             LEFT JOIN (SELECT d.objid, d.deptype, t.relname AS table_name, a.attname AS column_name, a.attnum \
                        FROM pg_catalog.pg_depend d \
                        JOIN pg_catalog.pg_class t ON t.oid = d.refobjid AND t.relkind IN ('r', 'p') \
                        JOIN pg_catalog.pg_attribute a ON a.attrelid = t.oid AND a.attnum = d.refobjsubid \
                            AND NOT a.attisdropped \
                        WHERE d.classid = 'pg_class'::regclass AND d.refclassid = 'pg_class'::regclass \
                            AND d.deptype IN ('a', 'i')) AS d ON d.objid = seq.oid \
             WHERE n.nspname = $1 AND ($2::text IS NULL OR d.table_name::text = $2) \
             ORDER BY d.table_name, d.attnum, seq.relname",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 序列", e))?;
    let sequences = sequence_rows
        .iter()
        .map(|row| PgExportSequence {
            create: row.get("ddl"),
            ownership: row.get("ownership"),
            restore_value: row.get("restore_value"),
        })
        .collect();

    Ok(PgExportMetadata {
        schema: schema.to_string(),
        tables,
        sequences,
        views,
        indexes,
        foreign_keys,
        triggers,
        routines,
    })
}

pub(super) fn build_postgres_insert_value_select(columns: &[String]) -> String {
    columns
        .iter()
        .map(|c| format!("quote_nullable({})", pg_id(c)))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn build_postgres_insert_batch_query(
    schema: &str,
    tables: &[PgExportRelation],
    max_rows: u64,
) -> Option<String> {
    let parts = tables
        .iter()
        .enumerate()
        .filter(|(_, table)| !table.columns.is_empty())
        .map(|(idx, table)| {
            let value_select = build_postgres_insert_value_select(&table.columns);
            format!(
                "(SELECT {}::int AS table_order, {}::text AS table_name, ARRAY[{}] AS values_sql FROM {}.{} LIMIT {})",
                idx,
                pg_str(&table.name),
                value_select,
                pg_id(schema),
                pg_id(&table.name),
                max_rows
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

pub(super) async fn load_postgres_insert_batches(
    client: &deadpool_postgres::Client,
    schema: &str,
    tables: &[PgExportRelation],
    max_rows: u64,
    token: &QueryCancellation,
) -> Result<(Vec<PgExportInsertBatch>, u64), String> {
    let mut batches = Vec::new();
    let mut insert_rows = 0u64;

    let Some(sql) = build_postgres_insert_batch_query(schema, tables, max_rows) else {
        return Ok((batches, insert_rows));
    };
    let rows = client
        .query(&sql, &[])
        .await
        .map_err(|e| format_pg_error("导出 PostgreSQL 表数据", e))?;

    let mut rows_by_table: BTreeMap<String, Vec<Vec<String>>> = BTreeMap::new();
    for row in &rows {
        token.check()?;
        let table_name: String = row.get("table_name");
        let values_sql: Vec<String> = row.get("values_sql");
        insert_rows += 1;
        rows_by_table
            .entry(table_name)
            .or_default()
            .push(values_sql);
    }

    for table in tables {
        if let Some(value_rows) = rows_by_table.remove(&table.name) {
            batches.push(PgExportInsertBatch {
                table: table.name.clone(),
                columns: table.columns.clone(),
                rows: value_rows,
            });
        }
    }

    Ok((batches, insert_rows))
}

pub async fn export(
    handle: &PostgresPoolHandle,
    options: SqlExportOptions<'_>,
    file: SqlExportFile,
) -> Result<SqlExportSummary, String> {
    let token = options.token;
    // select! 只丢弃借用连接的查询，连接本身必须活到取消清理结束。
    let client = token
        .run(postgres::get_client_with_retry(&handle.pool))
        .await?;
    let result = token.run(export_on_client(&client, options, file)).await;
    postgres::finish_table_query(client, result, handle).await
}

async fn export_on_client(
    client: &deadpool_postgres::Client,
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
    let metadata = load_postgres_export_metadata(client, schema, table).await?;
    ensure_export_table_exists(table, !metadata.tables.is_empty())?;
    let metadata_steps = metadata.tables.len()
        + metadata.views.len()
        + metadata.indexes.len()
        + metadata.foreign_keys.len()
        + metadata.triggers.len()
        + metadata.routines.len();
    let data_steps = if include_data {
        metadata.tables.len()
    } else {
        0
    };
    let total_steps_u32 = (metadata_steps + data_steps).max(1) as u32;
    progress(0, total_steps_u32);

    let (inserts, insert_rows) = if include_data {
        load_postgres_insert_batches(client, schema, &metadata.tables, max_rows, token).await?
    } else {
        (Vec::new(), 0)
    };

    let script = build_postgres_export_script(&metadata, &inserts, token)?;
    write_export_script(file, &script, token)?;

    progress(total_steps_u32, total_steps_u32);

    Ok(SqlExportSummary {
        tables_exported: metadata.tables.len() as u32,
        views_exported: metadata.views.len() as u32,
        triggers_exported: metadata.triggers.len() as u32,
        events_exported: 0,
        insert_rows,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}
