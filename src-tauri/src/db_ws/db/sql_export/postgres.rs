//! PostgreSQL 导出：元数据加载、DDL 与数据脚本生成。

use crate::db_ws::db::postgres::{self, PostgresPoolHandle};
use crate::db_ws::db::postgres_ddl::format_pg_error;
use crate::db_ws::db::sql_utils::{pg_id, pg_str};
use crate::db_ws::db::table_query::QueryCancellation;
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use super::*;

/// 对象在 `pg_depend` 中的标识：所属系统表的 oid（固定值）和对象自身的 oid。
pub(super) type PgObjectKey = (u32, u32);
const PG_TYPE: u32 = 1247;
const PG_PROC: u32 = 1255;
const PG_CLASS: u32 = 1259;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PgExportTable {
    pub(super) name: String,
    /// 写入 INSERT 的列；数据由各分区导出的分区父表为空。
    pub(super) columns: Vec<String>,
    /// 子表的行由子表自己导出。
    pub(super) own_rows_only: bool,
}

/// 类型、表、函数和视图可以互相引用，按依赖关系统一排序后创建。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PgExportDefinition {
    pub(super) key: PgObjectKey,
    /// 脚本注释中的说明，如 `table "users"`。
    pub(super) label: String,
    pub(super) ddl: String,
    /// 物化视图在写入数据之后才能填充。
    pub(super) refresh: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PgExportObject {
    pub(super) name: String,
    pub(super) ddl: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PgExportMetadata {
    pub(super) schema: String,
    pub(super) definitions: Vec<PgExportDefinition>,
    pub(super) tables: Vec<PgExportTable>,
    pub(super) view_count: usize,
    /// 把分区挂到父表的语句。
    pub(super) partitions: Vec<String>,
    pub(super) sequences: Vec<PgExportSequence>,
    /// 含唯一约束和排他约束。
    pub(super) indexes: Vec<PgExportObject>,
    /// CHECK 与外键。
    pub(super) constraints: Vec<PgExportObject>,
    pub(super) triggers: Vec<PgExportObject>,
    pub(super) comments: Vec<String>,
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
    /// 由 `INHERITS` 父表带入。写进子表的列清单会变成子表自有的列，不再随父表删除。
    pub(super) inherited: bool,
    /// 默认值或非空约束与父表不同，建表之后单独设置。
    pub(super) overrides_parent: bool,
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
            // `"s"."s"."c"` 中的第二段是与架构同名的表。
            let qualified = i > 0 && chars[i - 1] == '.';
            if quoted == schema && chars.get(end) == Some(&'.') && !qualified {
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
    options: &str,
) -> String {
    let mut lines: Vec<String> =
        Vec::with_capacity(columns.len() + usize::from(primary_key.is_some()));
    for col in columns.iter().filter(|col| !col.inherited) {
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
    let mut ddl = format!(
        "CREATE TABLE {} (\n{}\n){}",
        pg_id(table),
        lines.join(",\n"),
        options
    );
    let overridden = columns
        .iter()
        .filter(|col| col.inherited && col.overrides_parent);
    for col in overridden {
        let mut actions = Vec::new();
        if let Some(default_expr) = &col.default_expr {
            actions.push(format!("SET DEFAULT {default_expr}"));
        }
        if col.not_null {
            actions.push("SET NOT NULL".to_string());
        }
        for action in actions {
            ddl.push_str(&format!(
                ";\nALTER TABLE ONLY {} ALTER COLUMN {} {}",
                pg_id(table),
                pg_id(&col.name),
                action
            ));
        }
    }
    strip_postgres_schema_qualifiers(&ddl, schema)
}

/// 被引用的对象排在前面，其余保持原有顺序。
/// 循环引用无法排序，循环中的对象按原有顺序输出。
pub(super) fn sort_postgres_definitions(
    definitions: Vec<PgExportDefinition>,
    references: &HashMap<PgObjectKey, Vec<PgObjectKey>>,
) -> Vec<PgExportDefinition> {
    fn visit(
        key: PgObjectKey,
        pending: &mut HashMap<PgObjectKey, PgExportDefinition>,
        references: &HashMap<PgObjectKey, Vec<PgObjectKey>>,
        sorted: &mut Vec<PgExportDefinition>,
    ) {
        let Some(definition) = pending.remove(&key) else {
            return;
        };
        for reference in references.get(&key).into_iter().flatten() {
            visit(*reference, pending, references, sorted);
        }
        sorted.push(definition);
    }

    let keys: Vec<_> = definitions.iter().map(|item| item.key).collect();
    let mut pending = definitions
        .into_iter()
        .map(|item| (item.key, item))
        .collect();
    let mut sorted = Vec::with_capacity(keys.len());
    for key in keys {
        visit(key, &mut pending, references, &mut sorted);
    }
    sorted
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

    // 函数体引用的对象不记录在依赖关系中，可能排在函数之后，创建时不检查函数体。
    // 脚本也可能在其他客户端的会话中执行，用完立即恢复。
    let has_routines = metadata.definitions.iter().any(|d| d.key.0 == PG_PROC);
    if has_routines {
        out.push_str("SET check_function_bodies = false;\n");
    }
    for definition in &metadata.definitions {
        token.check()?;
        out.push_str(&format!("/* {} */\n", definition.label));
        append_ddl(&mut out, &definition.ddl);
        out.push('\n');
    }
    if has_routines {
        out.push_str("RESET check_function_bodies;\n\n");
    }

    if !metadata.partitions.is_empty() {
        out.push_str("/* Partitions */\n");
        for ddl in &metadata.partitions {
            token.check()?;
            append_ddl(&mut out, ddl);
        }
        out.push('\n');
    }

    for sequence in &metadata.sequences {
        token.check()?;
        if let Some(ddl) = &sequence.ownership {
            append_ddl(&mut out, ddl);
        }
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

    for definition in &metadata.definitions {
        token.check()?;
        if let Some(sql) = &definition.refresh {
            append_ddl(&mut out, sql);
        }
    }
    out.push('\n');

    if !metadata.indexes.is_empty() {
        out.push_str("/* Indexes */\n");
        for idx in &metadata.indexes {
            token.check()?;
            out.push_str(&format!("/* index {} */\n", pg_id(&idx.name)));
            append_ddl(&mut out, &idx.ddl);
        }
        out.push('\n');
    }

    // CHECK 可能调用函数，也可能是已有数据并不满足的 NOT VALID 约束，因此同外键一样最后添加。
    if !metadata.constraints.is_empty() {
        out.push_str("/* Constraints */\n");
        for constraint in &metadata.constraints {
            token.check()?;
            out.push_str(&format!("/* constraint {} */\n", pg_id(&constraint.name)));
            append_ddl(&mut out, &constraint.ddl);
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

    if !metadata.comments.is_empty() {
        out.push_str("/* Comments */\n");
        for ddl in &metadata.comments {
            token.check()?;
            append_ddl(&mut out, ddl);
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

    // 单表导出与 pg_dump 一样不含表所引用的类型。域的 NOT VALID 约束可能与已有数据冲突，
    // 和表约束一起在写入数据之后添加。
    let type_rows = client
        .query(
            "SELECT t.oid, t.typname AS name, CASE t.typtype \
                 WHEN 'e' THEN pg_catalog.format('CREATE TYPE %I AS ENUM (%s)', t.typname, \
                     (SELECT string_agg(quote_literal(e.enumlabel), ', ' ORDER BY e.enumsortorder) \
                      FROM pg_catalog.pg_enum e WHERE e.enumtypid = t.oid)) \
                 WHEN 'c' THEN pg_catalog.format('CREATE TYPE %I AS (%s)', t.typname, \
                     (SELECT string_agg(pg_catalog.format('%I %s%s', a.attname, \
                                 pg_catalog.format_type(a.atttypid, a.atttypmod), \
                                 CASE WHEN a.attcollation <> base.typcollation \
                                     THEN ' COLLATE ' || a.attcollation::regcollation END), \
                             ', ' ORDER BY a.attnum) \
                      FROM pg_catalog.pg_attribute a \
                      JOIN pg_catalog.pg_type base ON base.oid = a.atttypid \
                      WHERE a.attrelid = t.typrelid AND a.attnum > 0 AND NOT a.attisdropped)) \
                 ELSE pg_catalog.format('CREATE DOMAIN %I AS %s%s%s%s%s', t.typname, \
                     pg_catalog.format_type(t.typbasetype, t.typtypmod), \
                     (SELECT ' COLLATE ' || t.typcollation::regcollation FROM pg_catalog.pg_type base \
                      WHERE base.oid = t.typbasetype AND base.typcollation <> t.typcollation), \
                     ' DEFAULT ' || pg_catalog.pg_get_expr(t.typdefaultbin, 'pg_catalog.pg_type'::regclass), \
                     CASE WHEN t.typnotnull THEN ' NOT NULL' END, \
                     (SELECT string_agg(pg_catalog.format(' CONSTRAINT %I %s', con.conname, \
                                 pg_catalog.pg_get_constraintdef(con.oid)), '' ORDER BY con.conname) \
                      FROM pg_catalog.pg_constraint con \
                      WHERE con.contypid = t.oid AND con.contype = 'c' AND con.convalidated)) \
                 END AS ddl \
             FROM pg_catalog.pg_type t \
             JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace \
             LEFT JOIN pg_catalog.pg_class c ON c.oid = t.typrelid \
             WHERE n.nspname = $1 AND $2::text IS NULL \
               AND (t.typtype IN ('e', 'd') OR (t.typtype = 'c' AND c.relkind = 'c')) \
             ORDER BY t.typname",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 类型", e))?;
    let mut definitions: Vec<_> = type_rows
        .iter()
        .map(|row| PgExportDefinition {
            key: (PG_TYPE, row.get("oid")),
            label: format!("type {}", pg_id(row.get("name"))),
            ddl: strip_postgres_schema_qualifiers(row.get("ddl"), schema),
            refresh: None,
        })
        .collect();

    // `is_complete` 表示整棵分区树或全部子表都在导出范围内，此时才重建分区与继承关系。
    // 否则有些行会找不到所属的表，父表和子表都按独立的普通表导出，父表包含全部数据。
    let relation_rows = client
        .query(
            "SELECT c.oid, c.relname AS name, c.relkind::text AS kind, c.relispopulated AS is_populated, \
                    CASE WHEN c.relkind IN ('v', 'm') THEN pg_catalog.pg_get_viewdef(c.oid, true) ELSE NULL END AS view_def, \
                    CASE WHEN tree.is_complete AND c.relkind = 'p' \
                        THEN pg_catalog.pg_get_partkeydef(c.oid) END AS partition_key, \
                    tree.is_complete \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             CROSS JOIN LATERAL ( \
                 WITH RECURSIVE members (oid) AS ( \
                     SELECT COALESCE(pg_catalog.pg_partition_root(c.oid)::oid, c.oid) \
                     UNION \
                     SELECT i.inhrelid FROM pg_catalog.pg_inherits i \
                     JOIN members ON i.inhparent = members.oid \
                 ) \
                 SELECT $2::text IS NULL AND NOT EXISTS ( \
                     SELECT 1 FROM members JOIN pg_catalog.pg_class member ON member.oid = members.oid \
                     WHERE member.relnamespace <> c.relnamespace OR member.relkind = 'f' \
                 ) AS is_complete) AS tree \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm') \
               AND ($2::text IS NULL OR (c.relkind IN ('r', 'p') AND c.relname::text = $2)) \
             ORDER BY CASE WHEN c.relkind IN ('r', 'p') THEN 0 ELSE 1 END, c.relname",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 表/视图", e))?;
    let complete: Vec<u32> = relation_rows
        .iter()
        .filter(|row| row.get("is_complete"))
        .map(|row| row.get("oid"))
        .collect();
    let inheritance_rows = client
        .query(
            "SELECT c.oid, parent.relname AS parent_name, \
                    CASE WHEN c.relispartition THEN \
                        pg_catalog.format('ALTER TABLE %I ATTACH PARTITION %I %s', \
                            parent.relname, c.relname, pg_catalog.pg_get_expr(c.relpartbound, c.oid)) \
                    END AS attach_ddl \
             FROM pg_catalog.pg_inherits i \
             JOIN pg_catalog.pg_class c ON c.oid = i.inhrelid \
             JOIN pg_catalog.pg_class parent ON parent.oid = i.inhparent \
             WHERE i.inhparent = ANY($1) \
             ORDER BY c.relname, i.inhseqno",
            &[&complete],
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 分区与继承关系", e))?;
    let mut attached: Vec<u32> = Vec::new();
    let mut partitions = Vec::new();
    let mut parents: HashMap<u32, Vec<String>> = HashMap::new();
    for row in &inheritance_rows {
        let oid = row.get("oid");
        if let Some(ddl) = row.get::<_, Option<String>>("attach_ddl") {
            attached.push(oid);
            partitions.push(strip_postgres_schema_qualifiers(&ddl, schema));
        } else {
            parents
                .entry(oid)
                .or_default()
                .push(pg_id(row.get("parent_name")));
        }
    }

    // 子表单独取消了父表的默认值时，须写明 DEFAULT NULL。
    // 17 版起分区的标识列来自父表，带标识列的表不能挂为分区。
    let column_rows = client
        .query(
            "SELECT c.relname AS table_name, a.attname AS column_name, \
                    pg_catalog.format_type(a.atttypid, a.atttypmod) AS data_type, \
                    a.attnotnull AS not_null, \
                    COALESCE(pg_catalog.pg_get_expr(ad.adbin, ad.adrelid), \
                             CASE WHEN parent.has_default THEN 'NULL' END) AS default_expr, \
                    NOT a.attislocal AND a.attidentity = '' AND parent.is_same IS NOT NULL \
                        AND (parent.is_same OR a.attgenerated = '') AS inherited, \
                    NOT COALESCE(parent.is_same, true) AS overrides_parent, \
                    CASE WHEN a.attrelid = ANY($3) \
                              AND current_setting('server_version_num')::int >= 170000 \
                        THEN '' ELSE a.attidentity::text END AS identity_kind, \
                    a.attgenerated::text AS generated_kind \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid \
             LEFT JOIN pg_catalog.pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum \
             LEFT JOIN LATERAL ( \
                 SELECT bool_or(pd.oid IS NOT NULL) AS has_default, \
                        bool_and(pa.attnotnull = a.attnotnull AND pa.attgenerated = a.attgenerated \
                            AND pg_catalog.pg_get_expr(pd.adbin, pd.adrelid) \
                                IS NOT DISTINCT FROM pg_catalog.pg_get_expr(ad.adbin, ad.adrelid)) AS is_same \
                 FROM pg_catalog.pg_inherits i \
                 JOIN pg_catalog.pg_attribute pa ON pa.attrelid = i.inhparent \
                     AND pa.attname = a.attname AND NOT pa.attisdropped \
                 LEFT JOIN pg_catalog.pg_attrdef pd ON pd.adrelid = pa.attrelid AND pd.adnum = pa.attnum \
                 WHERE i.inhrelid = c.oid AND i.inhparent = ANY($4) AND NOT c.relispartition \
             ) AS parent ON true \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p') \
               AND ($2::text IS NULL OR c.relname::text = $2) \
               AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY c.relname, a.attnum",
            &[&schema, &table, &attached, &complete],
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
                inherited: row.get("inherited"),
                overrides_parent: row.get("overrides_parent"),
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
    let mut view_count = 0;
    let mut views = Vec::new();
    for row in &relation_rows {
        let name: String = row.get("name");
        let kind: String = row.get("kind");
        let oid: u32 = row.get("oid");
        let key = (PG_CLASS, oid);
        if kind == "r" || kind == "p" {
            let columns = columns_by_table.remove(&name).unwrap_or_default();
            let partition_key: Option<String> = row.get("partition_key");
            let options = match (&partition_key, parents.get(&oid)) {
                (Some(key), _) => format!(" PARTITION BY {key}"),
                (None, Some(parents)) => format!(" INHERITS ({})", parents.join(", ")),
                (None, None) => String::new(),
            };
            let ddl = build_postgres_table_ddl(
                schema,
                &name,
                &columns,
                primary_keys.get(&name),
                &options,
            );
            definitions.push(PgExportDefinition {
                key,
                label: format!("table {}", pg_id(&name)),
                ddl,
                refresh: None,
            });
            let columns = columns
                .into_iter()
                .filter(|column| column.generated.is_empty() && partition_key.is_none())
                .map(|c| c.name)
                .collect();
            tables.push(PgExportTable {
                name,
                columns,
                own_rows_only: row.get("is_complete"),
            });
        } else {
            view_count += 1;
            let view_def: Option<String> = row.get("view_def");
            let view_def = view_def.unwrap_or_default();
            let ddl = if kind == "m" {
                format!(
                    "CREATE MATERIALIZED VIEW {} AS\n{}\nWITH NO DATA",
                    pg_id(&name),
                    view_def.trim_end().trim_end_matches(';')
                )
            } else {
                format!("CREATE OR REPLACE VIEW {} AS\n{}", pg_id(&name), view_def)
            };
            views.push(PgExportDefinition {
                key,
                label: format!("view {}", pg_id(&name)),
                ddl: strip_postgres_schema_qualifiers(&ddl, schema),
                refresh: (kind == "m" && row.get("is_populated"))
                    .then(|| format!("REFRESH MATERIALIZED VIEW {}", pg_id(&name))),
            });
        }
    }

    // 唯一约束和排他约束按约束创建；分区父表用 ONLY，与普通索引一样再挂上各分区的索引。
    let index_rows = client
        .query(
            "SELECT i.relname AS name, CASE WHEN con.oid IS NULL \
                    THEN pg_catalog.pg_get_indexdef(i.oid) \
                    ELSE pg_catalog.format('ALTER TABLE ONLY %I ADD CONSTRAINT %I %s', \
                        t.relname, con.conname, pg_catalog.pg_get_constraintdef(con.oid)) END AS ddl \
             FROM pg_catalog.pg_index ix \
             JOIN pg_catalog.pg_class i ON i.oid = ix.indexrelid \
             JOIN pg_catalog.pg_class t ON t.oid = ix.indrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace \
             LEFT JOIN pg_catalog.pg_constraint con ON con.conindid = i.oid \
                 AND con.conrelid = t.oid AND con.contype IN ('u', 'x') \
             WHERE n.nspname = $1 AND NOT ix.indisprimary \
               AND ($2::text IS NULL OR t.relname::text = $2) \
             ORDER BY t.relname, i.relname",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 索引", e))?;
    // 分区父表的索引定义带有 ON ONLY，挂上各分区的索引后才生效；主键索引已随分区挂接。
    let index_partition_rows = client
        .query(
            "SELECT i.relname AS name, pg_catalog.format('ALTER INDEX %I ATTACH PARTITION %I', \
                    parent.relname, i.relname) AS ddl \
             FROM pg_catalog.pg_index ix \
             JOIN pg_catalog.pg_class i ON i.oid = ix.indexrelid \
             JOIN pg_catalog.pg_inherits h ON h.inhrelid = i.oid \
             JOIN pg_catalog.pg_index parent_ix ON parent_ix.indexrelid = h.inhparent \
             JOIN pg_catalog.pg_class parent ON parent.oid = h.inhparent \
             WHERE ix.indrelid = ANY($1) AND NOT parent_ix.indisprimary \
             ORDER BY parent.relname, i.relname",
            &[&attached],
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 分区索引", e))?;
    let indexes = index_rows
        .iter()
        .chain(&index_partition_rows)
        .map(|row| PgExportObject {
            name: row.get("name"),
            ddl: strip_postgres_schema_qualifiers(&row.get::<_, String>("ddl"), schema),
        })
        .collect();

    // 随父表带入的约束不再单独创建。外键引用分区表时，系统还会在同一张表上
    // 为每个被引用的分区生成一条约束，同样不导出。
    let constraint_rows = client
        .query(
            "SELECT con.conname AS name, pg_catalog.format('ALTER %s %I ADD CONSTRAINT %I %s', \
                    CASE WHEN t.oid IS NULL THEN 'DOMAIN' ELSE 'TABLE' END, \
                    COALESCE(t.relname, d.typname), con.conname, \
                    pg_catalog.pg_get_constraintdef(con.oid, true)) AS ddl \
             FROM pg_catalog.pg_constraint con \
             LEFT JOIN pg_catalog.pg_class t ON t.oid = con.conrelid \
             LEFT JOIN pg_catalog.pg_type d ON d.oid = con.contypid \
             JOIN pg_catalog.pg_namespace n ON n.oid = COALESCE(t.relnamespace, d.typnamespace) \
             WHERE n.nspname = $1 AND con.contype IN ('c', 'f') \
               AND ($2::text IS NULL OR t.relname::text = $2) \
               AND (d.oid IS NULL OR NOT con.convalidated) \
               AND NOT (con.coninhcount > 0 AND EXISTS ( \
                   SELECT 1 FROM pg_catalog.pg_inherits i \
                   JOIN pg_catalog.pg_constraint parent ON parent.conrelid = i.inhparent \
                       AND parent.contype = con.contype \
                       AND (parent.oid = con.conparentid OR parent.conname = con.conname) \
                   WHERE i.inhrelid = con.conrelid AND i.inhparent = ANY($3))) \
               AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_constraint parent \
                               WHERE parent.oid = con.conparentid AND parent.conrelid = con.conrelid) \
             ORDER BY con.contype, COALESCE(t.relname, d.typname), con.conname",
            &[&schema, &table, &complete],
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL CHECK 与外键约束", e))?;
    let constraints = constraint_rows
        .iter()
        .map(|row| PgExportObject {
            name: row.get("name"),
            ddl: strip_postgres_schema_qualifiers(row.get("ddl"), schema),
        })
        .collect();

    // `tgparentid` 从 13 版起才有，经 `to_jsonb` 读取以兼容旧版本；旧版本把分区上的副本标为内部触发器。
    // 新建的触发器总是启用的，修改父表上的状态又会传给所有下级分区的副本，因此从上到下
    // 只写出与上一级不同的状态。导入后副本与父表的触发器同名。
    let trigger_rows = client
        .query(
            "WITH RECURSIVE copies AS ( \
                 SELECT t.oid AS root, t.oid, t.tgrelid, t.tgenabled, \
                        'O'::\"char\" AS initial_state, 0 AS depth \
                 FROM pg_catalog.pg_trigger t \
                 JOIN pg_catalog.pg_class c ON c.oid = t.tgrelid \
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND NOT t.tgisinternal \
                   AND $2::text IS NULL \
                   AND NOT (t.tgrelid = ANY($3) \
                            AND COALESCE(pg_catalog.to_jsonb(t) ->> 'tgparentid', '0') <> '0') \
                 UNION ALL \
                 SELECT parent.root, t.oid, t.tgrelid, t.tgenabled, parent.tgenabled, parent.depth + 1 \
                 FROM copies parent \
                 JOIN pg_catalog.pg_trigger t \
                     ON pg_catalog.to_jsonb(t) ->> 'tgparentid' = parent.oid::text \
                 WHERE t.tgrelid = ANY($3) \
             ) \
             SELECT t.tgname AS name, \
                    concat_ws(E';\\n', pg_catalog.pg_get_triggerdef(t.oid, true), \
                        string_agg(pg_catalog.format('ALTER TABLE %I %s TRIGGER %I', c.relname, \
                                CASE copies.tgenabled WHEN 'D' THEN 'DISABLE' \
                                    WHEN 'R' THEN 'ENABLE REPLICA' \
                                    WHEN 'A' THEN 'ENABLE ALWAYS' ELSE 'ENABLE' END, t.tgname), \
                            E';\\n' ORDER BY copies.depth, c.relname) \
                        FILTER (WHERE copies.tgenabled <> copies.initial_state)) AS ddl \
             FROM copies \
             JOIN pg_catalog.pg_trigger t ON t.oid = copies.root \
             JOIN pg_catalog.pg_class root ON root.oid = t.tgrelid \
             JOIN pg_catalog.pg_class c ON c.oid = copies.tgrelid \
             GROUP BY t.oid, t.tgname, root.relname \
             ORDER BY root.relname, t.tgname",
            &[&schema, &table, &attached],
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
            "SELECT p.oid, p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')' AS name, \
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
    definitions.extend(routine_rows.iter().map(|row| PgExportDefinition {
        key: (PG_PROC, row.get("oid")),
        label: format!("routine {}", row.get::<_, String>("name")),
        ddl: strip_postgres_schema_qualifiers(row.get("ddl"), schema),
        refresh: None,
    }));
    definitions.extend(views);

    // 默认值、视图规则和域约束的依赖归到所属对象；数组类型归到元素类型，行类型归到对应的表或视图。
    // 分区对父表的依赖不是 'n'：分区在全部对象创建之后才挂到父表。
    let reference_rows = client
        .query(
            "SELECT DISTINCT \
                    CASE WHEN COALESCE(def.oid, rule.oid) IS NOT NULL THEN 'pg_catalog.pg_class'::regclass::oid \
                         WHEN COALESCE(con.oid, composite.oid) IS NOT NULL THEN 'pg_catalog.pg_type'::regclass::oid \
                         ELSE d.classid END AS class, \
                    COALESCE(def.adrelid, rule.ev_class, con.contypid, composite.reltype, d.objid) AS object, \
                    CASE WHEN row_type.oid IS NOT NULL THEN 'pg_catalog.pg_class'::regclass::oid \
                         WHEN ref_class.relkind = 'c' THEN 'pg_catalog.pg_type'::regclass::oid \
                         ELSE d.refclassid END AS ref_class, \
                    CASE WHEN ref_class.relkind = 'c' THEN ref_class.reltype \
                         ELSE COALESCE(row_type.oid, element.oid, d.refobjid) END AS ref_object \
             FROM pg_catalog.pg_depend d \
             LEFT JOIN pg_catalog.pg_attrdef def \
                 ON d.classid = 'pg_catalog.pg_attrdef'::regclass AND def.oid = d.objid \
             LEFT JOIN pg_catalog.pg_rewrite rule \
                 ON d.classid = 'pg_catalog.pg_rewrite'::regclass AND rule.oid = d.objid \
             LEFT JOIN pg_catalog.pg_constraint con \
                 ON d.classid = 'pg_catalog.pg_constraint'::regclass AND con.oid = d.objid AND con.contypid <> 0 \
             LEFT JOIN pg_catalog.pg_class composite \
                 ON d.classid = 'pg_catalog.pg_class'::regclass AND composite.oid = d.objid \
                     AND composite.relkind = 'c' \
             LEFT JOIN pg_catalog.pg_class ref_class \
                 ON d.refclassid = 'pg_catalog.pg_class'::regclass AND ref_class.oid = d.refobjid \
             LEFT JOIN pg_catalog.pg_proc ref_proc \
                 ON d.refclassid = 'pg_catalog.pg_proc'::regclass AND ref_proc.oid = d.refobjid \
             LEFT JOIN pg_catalog.pg_type ref_type \
                 ON d.refclassid = 'pg_catalog.pg_type'::regclass AND ref_type.oid = d.refobjid \
             LEFT JOIN pg_catalog.pg_type element ON element.typarray = ref_type.oid \
             LEFT JOIN pg_catalog.pg_class row_type \
                 ON row_type.oid = COALESCE(element.typrelid, ref_type.typrelid) AND row_type.relkind <> 'c' \
             JOIN pg_catalog.pg_namespace n ON n.oid = \
                 COALESCE(ref_class.relnamespace, ref_proc.pronamespace, ref_type.typnamespace) \
             WHERE n.nspname = $1 AND $2::text IS NULL AND d.deptype = 'n' \
             ORDER BY 1, 2, 3, 4",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 对象依赖", e))?;
    let mut references: HashMap<PgObjectKey, Vec<PgObjectKey>> = HashMap::new();
    for row in &reference_rows {
        references
            .entry((row.get("class"), row.get("object")))
            .or_default()
            .push((row.get("ref_class"), row.get("ref_object")));
    }
    let definitions = sort_postgres_definitions(definitions, &references);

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

    // 范围与上面导出的对象一致：标识列的序列，以及分区上由父表生成的外键和触发器
    // 在脚本中不一定有同名对象，对它们加注释会使导入失败。
    let comment_rows = client
        .query(
            "WITH relations AS ( \
                 SELECT c.oid FROM pg_catalog.pg_class c \
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'c') \
                   AND ($2::text IS NULL OR (c.relkind IN ('r', 'p') AND c.relname::text = $2)) \
             ), objects (classoid, objoid) AS ( \
                 SELECT 'pg_catalog.pg_class'::regclass, oid FROM relations \
                 UNION ALL \
                 SELECT 'pg_catalog.pg_class'::regclass, indexrelid FROM pg_catalog.pg_index \
                 WHERE indrelid IN (SELECT oid FROM relations) \
                 UNION ALL \
                 SELECT 'pg_catalog.pg_class'::regclass, seq.oid FROM pg_catalog.pg_class seq \
                 JOIN pg_catalog.pg_namespace n ON n.oid = seq.relnamespace \
                 LEFT JOIN pg_catalog.pg_depend d ON d.objid = seq.oid AND d.deptype IN ('a', 'i') \
                     AND d.classid = 'pg_catalog.pg_class'::regclass \
                     AND d.refclassid = 'pg_catalog.pg_class'::regclass \
                 WHERE n.nspname = $1 AND seq.relkind = 'S' AND d.deptype IS DISTINCT FROM 'i' \
                   AND ($2::text IS NULL OR d.refobjid IN (SELECT oid FROM relations)) \
                 UNION ALL \
                 SELECT 'pg_catalog.pg_constraint'::regclass, oid FROM pg_catalog.pg_constraint \
                 WHERE conrelid IN (SELECT oid FROM relations) \
                   AND (contype IN ('c', 'p', 'u', 'x') OR (contype = 'f' AND conparentid = 0)) \
                 UNION ALL \
                 SELECT 'pg_catalog.pg_constraint'::regclass, con.oid FROM pg_catalog.pg_constraint con \
                 JOIN pg_catalog.pg_type t ON t.oid = con.contypid \
                 JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace \
                 WHERE $2::text IS NULL AND n.nspname = $1 AND con.contype = 'c' \
                 UNION ALL \
                 SELECT 'pg_catalog.pg_trigger'::regclass, t.oid FROM pg_catalog.pg_trigger t \
                 WHERE $2::text IS NULL AND NOT t.tgisinternal \
                   AND t.tgrelid IN (SELECT oid FROM relations) \
                   AND COALESCE(pg_catalog.to_jsonb(t) ->> 'tgparentid', '0') = '0' \
                 UNION ALL \
                 SELECT 'pg_catalog.pg_proc'::regclass, p.oid FROM pg_catalog.pg_proc p \
                 JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
                 WHERE $2::text IS NULL AND n.nspname = $1 AND p.prokind IN ('f', 'p') \
                 UNION ALL \
                 SELECT 'pg_catalog.pg_type'::regclass, t.oid FROM pg_catalog.pg_type t \
                 JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace \
                 WHERE $2::text IS NULL AND n.nspname = $1 AND (t.typtype IN ('e', 'd') \
                     OR (t.typtype = 'c' AND t.typrelid IN (SELECT oid FROM relations))) \
             ) \
             SELECT pg_catalog.format('COMMENT ON %s %s IS %L', \
                    CASE WHEN d.objsubid <> 0 THEN 'COLUMN' \
                         WHEN o.type IN ('table constraint', 'domain constraint') THEN 'CONSTRAINT' \
                         ELSE upper(o.type) END, \
                    CASE WHEN con.oid IS NULL THEN o.identity \
                         ELSE pg_catalog.format('%I ON DOMAIN %s', con.conname, \
                             pg_catalog.format_type(con.contypid, NULL)) END, \
                    d.description) AS ddl \
             FROM pg_catalog.pg_description d \
             CROSS JOIN LATERAL pg_catalog.pg_identify_object(d.classoid, d.objoid, d.objsubid) o \
             LEFT JOIN pg_catalog.pg_constraint con ON con.oid = d.objoid AND con.contypid <> 0 \
                 AND d.classoid = 'pg_catalog.pg_constraint'::regclass \
             WHERE (d.classoid, d.objoid) IN (SELECT classoid, objoid FROM objects) \
             ORDER BY o.type, o.identity",
            params,
        )
        .await
        .map_err(|e| format_pg_error("查询 PostgreSQL 注释", e))?;
    let comments = comment_rows
        .iter()
        .map(|row| strip_postgres_schema_qualifiers(&row.get::<_, String>("ddl"), schema))
        .collect();

    Ok(PgExportMetadata {
        schema: schema.to_string(),
        definitions,
        tables,
        view_count,
        partitions,
        sequences,
        indexes,
        constraints,
        triggers,
        comments,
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
    tables: &[PgExportTable],
    max_rows: u64,
) -> Option<String> {
    let parts = tables
        .iter()
        .enumerate()
        .filter(|(_, table)| !table.columns.is_empty())
        .map(|(idx, table)| {
            let value_select = build_postgres_insert_value_select(&table.columns);
            format!(
                "(SELECT {}::int AS table_order, {}::text AS table_name, ARRAY[{}] AS values_sql FROM {}{}.{} LIMIT {})",
                idx,
                pg_str(&table.name),
                value_select,
                if table.own_rows_only { "ONLY " } else { "" },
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
    tables: &[PgExportTable],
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
    let metadata_steps = metadata.definitions.len()
        + metadata.indexes.len()
        + metadata.constraints.len()
        + metadata.triggers.len();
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
        views_exported: metadata.view_count as u32,
        routines_exported: metadata
            .definitions
            .iter()
            .filter(|d| d.key.0 == PG_PROC)
            .count() as u32,
        triggers_exported: metadata.triggers.len() as u32,
        events_exported: 0,
        insert_rows,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}
