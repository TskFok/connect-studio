use std::collections::{BTreeMap, BTreeSet};

use crate::db_ws::models::types::{
    ColumnDiff, ColumnSnapshot, CompareEndpointInfo, DatabaseCompareResult, DatabaseCompareSummary,
    DatabaseType, SchemaDiffStatus, TableDiff,
};

pub(crate) mod clickhouse;
pub(crate) mod mysql;
pub(crate) mod postgres;
pub(crate) mod sqlite;
pub(crate) mod sqlserver;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SnapshotRow {
    pub table_name: String,
    pub column_name: String,
    pub details: ColumnSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
pub struct TableSnapshot {
    pub name: String,
    pub columns: Vec<(String, ColumnSnapshot)>,
}

/// 比较共有字段先后顺序的方式，由各引擎的 `COLUMN_ORDER` 指定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnOrder {
    /// 引擎可以调整已有字段的位置，直接比较序号。
    Position,
    /// 引擎不能重排已有字段。某一端独有的字段或删除列留下的序号空洞不代表顺序不同，
    /// 只比较共有字段的先后顺序。
    Relative,
}

/// 各引擎比较两端共有字段的规则。
#[derive(Debug, Clone, Copy)]
pub struct ColumnRules {
    pub order: ColumnOrder,
    /// 生成列表达式用于比较的形式，参数为表达式原文和本表的字段名；含义相同的写法须得到相同结果。
    pub comparable_expression: fn(&str, &[String]) -> String,
}

/// 服务器已统一表达式的写法，直接比较原文。
pub(crate) fn exact_expression(expression: &str, _columns: &[String]) -> String {
    expression.to_string()
}

/// 目标端判断两个名称是否指向同一对象的规则，由目标端适配器的 `name_keys` 提供：键相同即为同一名称。
///
/// 建表、删表都发生在目标端，因此无论源端如何设置都以目标端为准。
/// 只能合并服务器确实视为同名的名称，否则会漏掉差异；把同名对象当成两个则可能误删目标端的数据。
#[derive(Debug, Clone)]
pub struct NameKeys {
    pub table: NameKey,
    pub column: NameKey,
}

#[derive(Debug, Clone)]
pub enum NameKey {
    /// 由名称直接算出。
    Rule(fn(&str) -> String),
    /// 由服务器对 `SchemaNames` 中的每个名称给出。
    Listed(BTreeMap<String, String>),
}

impl NameKey {
    fn of(&self, name: &str) -> String {
        match self {
            Self::Rule(rule) => rule(name),
            Self::Listed(keys) => keys.get(name).map_or(name, String::as_str).to_string(),
        }
    }
}

/// 两端快照中出现的全部名称，交给目标端服务器判断哪些相同。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaNames {
    pub tables: BTreeSet<String>,
    pub columns: BTreeSet<String>,
}

impl SchemaNames {
    pub(crate) fn new(source: &[TableSnapshot], target: &[TableSnapshot]) -> Self {
        let tables = || source.iter().chain(target);
        Self {
            tables: tables().map(|table| table.name.clone()).collect(),
            columns: tables()
                .flat_map(|table| table.columns.iter().map(|(name, _)| name.clone()))
                .collect(),
        }
    }
}

/// 名称必须完全一致。
pub(crate) fn exact_name(name: &str) -> String {
    name.to_string()
}

/// 名称无法与目标端一一对应的表及原因，键为 `align_source_names` 处理后的表名。
pub(crate) type NameConflicts = BTreeMap<String, String>;

/// 把源端的表名和字段名改写为目标端同一对象的实际名称，目标端没有的名称保持不变。
///
/// 对比和同步都先经过这里，之后按名称精确匹配即可，生成的 SQL 也会使用目标端的名称。
/// 目标端把多个名称视为同一个时不改写其中任何一个，对比仍会逐个列出，同步须阻断返回的表。
pub(crate) fn align_source_names(
    keys: &NameKeys,
    source: &mut [TableSnapshot],
    target: &[TableSnapshot],
) -> NameConflicts {
    let mut conflicts = NameConflicts::new();
    let matched = match_names(
        &keys.table,
        source.iter().map(|table| table.name.as_str()),
        target.iter().map(|table| table.name.as_str()),
    );
    for group in &matched.ambiguous {
        for name in group {
            conflicts.insert(name.clone(), conflict_reason("表名", group));
        }
    }
    let target_tables = target
        .iter()
        .map(|table| (table.name.as_str(), table))
        .collect::<BTreeMap<_, _>>();
    for table in source {
        if let Some(name) = matched.renamed.get(&table.name) {
            table.name.clone_from(name);
        }
        let target_columns = target_tables
            .get(table.name.as_str())
            .map_or(&[][..], |table| &table.columns);
        let matched = match_names(
            &keys.column,
            table.columns.iter().map(|(name, _)| name.as_str()),
            target_columns.iter().map(|(name, _)| name.as_str()),
        );
        if let Some(group) = matched.ambiguous.first() {
            conflicts
                .entry(table.name.clone())
                .or_insert_with(|| conflict_reason("字段名", group));
        }
        for (name, _) in &mut table.columns {
            if let Some(target_name) = matched.renamed.get(name) {
                name.clone_from(target_name);
            }
        }
    }
    conflicts
}

struct MatchedNames {
    /// 源端名称到目标端实际名称。
    renamed: BTreeMap<String, String>,
    /// 目标端视为同一个、但任一端存在多个的名称。
    ambiguous: Vec<BTreeSet<String>>,
}

fn match_names<'a>(
    key: &NameKey,
    source: impl Iterator<Item = &'a str>,
    target: impl Iterator<Item = &'a str>,
) -> MatchedNames {
    let mut groups: BTreeMap<String, (Vec<&str>, Vec<&str>)> = BTreeMap::new();
    for name in source {
        groups.entry(key.of(name)).or_default().0.push(name);
    }
    for name in target {
        groups.entry(key.of(name)).or_default().1.push(name);
    }
    let mut matched = MatchedNames {
        renamed: BTreeMap::new(),
        ambiguous: Vec::new(),
    };
    for (source, target) in groups.into_values() {
        match (source.as_slice(), target.as_slice()) {
            ([source], [target]) => {
                matched
                    .renamed
                    .insert((*source).to_string(), (*target).to_string());
            }
            ([] | [_], [] | [_]) => {}
            _ => matched.ambiguous.push(
                source
                    .into_iter()
                    .chain(target)
                    .map(str::to_string)
                    .collect(),
            ),
        }
    }
    matched
}

fn conflict_reason(kind: &str, names: &BTreeSet<String>) -> String {
    let names = names.iter().map(String::as_str).collect::<Vec<_>>();
    format!(
        "目标端把{kind} {} 视为同一个名称，无法一一对应，请先重命名后再对比",
        names.join("、")
    )
}

type ComparedTableColumns = (
    Option<Vec<(String, ColumnSnapshot)>>,
    Option<Vec<(String, ColumnSnapshot)>>,
);

pub(crate) fn rows_to_tables(rows: Vec<SnapshotRow>) -> Vec<TableSnapshot> {
    let mut tables: BTreeMap<String, Vec<(String, ColumnSnapshot)>> = BTreeMap::new();
    for row in rows {
        tables
            .entry(row.table_name)
            .or_default()
            .push((row.column_name, row.details));
    }
    tables
        .into_iter()
        .map(|(name, mut columns)| {
            columns.sort_by(|a, b| {
                a.1.ordinal_position
                    .cmp(&b.1.ordinal_position)
                    .then_with(|| a.0.cmp(&b.0))
            });
            TableSnapshot { name, columns }
        })
        .collect()
}

fn strip_balanced_outer_parentheses(value: &str) -> Option<&str> {
    let value = value.trim();
    if !value.starts_with('(') || !value.ends_with(')') {
        return None;
    }

    let mut depth = 0usize;
    for (index, character) in value.char_indices() {
        match character {
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 && index + character.len_utf8() != value.len() {
                    return None;
                }
            }
            _ => {}
        }
    }

    (depth == 0).then(|| value[1..value.len() - 1].trim())
}

fn is_semantic_null_default(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return true;
    };
    let mut value = value.trim();

    loop {
        if value.eq_ignore_ascii_case("NULL") {
            return true;
        }
        let Some(inner) = strip_balanced_outer_parentheses(value) else {
            return false;
        };
        value = inner;
    }
}

fn default_values_equal(source: Option<&str>, target: Option<&str>) -> bool {
    if is_semantic_null_default(source) && is_semantic_null_default(target) {
        true
    } else {
        source == target
    }
}

/// 两端共有、但顺序不同的字段。
fn reordered_columns(
    column_order: ColumnOrder,
    source: &[(String, ColumnSnapshot)],
    target: &[(String, ColumnSnapshot)],
) -> BTreeSet<String> {
    let positions = |columns: &[(String, ColumnSnapshot)], other: &[(String, ColumnSnapshot)]| {
        let other = other.iter().map(|(name, _)| name).collect::<BTreeSet<_>>();
        let mut common = columns
            .iter()
            .filter(|(name, _)| other.contains(name))
            .map(|(name, column)| (column.ordinal_position, name.clone()))
            .collect::<Vec<_>>();
        if column_order == ColumnOrder::Relative {
            common.sort();
            for (rank, (position, _)) in (1..).zip(&mut common) {
                *position = rank;
            }
        }
        common.into_iter().collect::<BTreeSet<_>>()
    };
    positions(source, target)
        .difference(&positions(target, source))
        .map(|(_, name)| name.clone())
        .collect()
}

fn generation_expressions_equal(
    comparable_expression: fn(&str, &[String]) -> String,
    source: &ColumnSnapshot,
    target: &ColumnSnapshot,
    source_columns: &[(String, ColumnSnapshot)],
    target_columns: &[(String, ColumnSnapshot)],
) -> bool {
    let comparable = |column: &ColumnSnapshot, columns: &[(String, ColumnSnapshot)]| {
        let expression = column.generation_expression.as_deref()?;
        Some(comparable_expression(expression, &column_names(columns)))
    };
    comparable(source, source_columns) == comparable(target, target_columns)
}

pub(crate) fn column_names(columns: &[(String, ColumnSnapshot)]) -> Vec<String> {
    columns.iter().map(|(name, _)| name.clone()).collect()
}

fn changed_fields(
    rules: ColumnRules,
    source: &ColumnSnapshot,
    target: &ColumnSnapshot,
    source_columns: &[(String, ColumnSnapshot)],
    target_columns: &[(String, ColumnSnapshot)],
    reordered: bool,
) -> Vec<String> {
    let checks = [
        ("ordinal_position", reordered),
        ("column_type", source.column_type != target.column_type),
        ("nullable", source.nullable != target.nullable),
        (
            "default_value",
            !default_values_equal(
                mysql::comparable_default(source, source_columns).as_deref(),
                mysql::comparable_default(target, target_columns).as_deref(),
            ),
        ),
        ("primary_key", source.primary_key != target.primary_key),
        (
            "primary_key_ordinal",
            // 只有一端是主键时已由 `primary_key` 说明。
            matches!(
                (source.primary_key_ordinal, target.primary_key_ordinal),
                (Some(source), Some(target)) if source != target
            ),
        ),
        ("extra", source.extra != target.extra),
        (
            "generation_expression",
            !generation_expressions_equal(
                rules.comparable_expression,
                source,
                target,
                source_columns,
                target_columns,
            ),
        ),
        ("comment", source.comment != target.comment),
    ];
    checks
        .into_iter()
        .filter(|(_, changed)| *changed)
        .map(|(name, _)| name.to_string())
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compare_schema_snapshots(
    database_type: DatabaseType,
    rules: ColumnRules,
    name_keys: &NameKeys,
    source: CompareEndpointInfo,
    target: CompareEndpointInfo,
    compared_at: String,
    mut source_tables: Vec<TableSnapshot>,
    target_tables: Vec<TableSnapshot>,
) -> DatabaseCompareResult {
    align_source_names(name_keys, &mut source_tables, &target_tables);
    let mut tables: BTreeMap<String, ComparedTableColumns> = BTreeMap::new();

    for table in source_tables {
        tables.entry(table.name).or_default().0 = Some(table.columns);
    }
    for table in target_tables {
        tables.entry(table.name).or_default().1 = Some(table.columns);
    }

    let mut summary = DatabaseCompareSummary::default();
    let mut table_diffs = Vec::new();

    for (name, (source_columns, target_columns)) in tables {
        match (source_columns, target_columns) {
            (Some(_), None) => {
                summary.source_only_tables += 1;
                table_diffs.push(TableDiff {
                    name,
                    status: SchemaDiffStatus::SourceOnly,
                    columns: Vec::new(),
                });
            }
            (None, Some(_)) => {
                summary.target_only_tables += 1;
                table_diffs.push(TableDiff {
                    name,
                    status: SchemaDiffStatus::TargetOnly,
                    columns: Vec::new(),
                });
            }
            (Some(source_columns), Some(target_columns)) => {
                let columns = compare_columns(rules, &source_columns, &target_columns);
                if !columns.is_empty() {
                    summary.changed_tables += 1;
                    summary.different_columns += columns.len();
                    table_diffs.push(TableDiff {
                        name,
                        status: SchemaDiffStatus::Changed,
                        columns,
                    });
                }
            }
            (None, None) => unreachable!("表必须至少存在于一侧"),
        }
    }

    DatabaseCompareResult {
        database_type,
        source,
        target,
        compared_at,
        summary,
        tables: table_diffs,
    }
}

fn compare_columns(
    rules: ColumnRules,
    source_columns: &[(String, ColumnSnapshot)],
    target_columns: &[(String, ColumnSnapshot)],
) -> Vec<ColumnDiff> {
    let mut columns: BTreeMap<String, (Option<ColumnSnapshot>, Option<ColumnSnapshot>)> =
        BTreeMap::new();

    for (name, details) in source_columns {
        columns.entry(name.clone()).or_default().0 = Some(details.clone());
    }
    for (name, details) in target_columns {
        columns.entry(name.clone()).or_default().1 = Some(details.clone());
    }

    build_column_differences(
        rules,
        columns,
        source_columns,
        target_columns,
        &reordered_columns(rules.order, source_columns, target_columns),
    )
}

/// 两端名称须已由 `align_source_names` 对齐。
pub(crate) fn compare_table_columns(
    rules: ColumnRules,
    source: &TableSnapshot,
    target: &TableSnapshot,
) -> Vec<ColumnDiff> {
    compare_columns(rules, &source.columns, &target.columns)
}

fn build_column_differences(
    rules: ColumnRules,
    columns: BTreeMap<String, (Option<ColumnSnapshot>, Option<ColumnSnapshot>)>,
    source_columns: &[(String, ColumnSnapshot)],
    target_columns: &[(String, ColumnSnapshot)],
    reordered: &BTreeSet<String>,
) -> Vec<ColumnDiff> {
    let mut differences = columns
        .into_iter()
        .filter_map(|(name, (source, target))| match (&source, &target) {
            (Some(source_details), Some(target_details)) => {
                let changed_fields = changed_fields(
                    rules,
                    source_details,
                    target_details,
                    source_columns,
                    target_columns,
                    reordered.contains(&name),
                );
                (!changed_fields.is_empty()).then_some(ColumnDiff {
                    name,
                    status: SchemaDiffStatus::Changed,
                    changed_fields,
                    source,
                    target,
                })
            }
            (Some(_), None) => Some(ColumnDiff {
                name,
                status: SchemaDiffStatus::SourceOnly,
                changed_fields: Vec::new(),
                source,
                target,
            }),
            (None, Some(_)) => Some(ColumnDiff {
                name,
                status: SchemaDiffStatus::TargetOnly,
                changed_fields: Vec::new(),
                source,
                target,
            }),
            (None, None) => unreachable!("字段必须至少存在于一侧"),
        })
        .collect::<Vec<_>>();

    differences.sort_by(|a, b| {
        column_position(a)
            .cmp(&column_position(b))
            .then_with(|| a.name.cmp(&b.name))
    });
    differences
}

fn column_position(column: &ColumnDiff) -> u32 {
    match (&column.source, &column.target) {
        (Some(source), Some(target)) => source.ordinal_position.min(target.ordinal_position),
        (Some(source), None) => source.ordinal_position,
        (None, Some(target)) => target.ordinal_position,
        (None, None) => unreachable!("差异字段必须至少存在于一侧"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::models::types::{CompareEndpointInfo, DatabaseType};

    fn endpoint(id: &str, name: &str, database: &str) -> CompareEndpointInfo {
        CompareEndpointInfo {
            connection_id: id.to_string(),
            connection_name: name.to_string(),
            database: database.to_string(),
        }
    }

    fn row(table: &str, column: &str, position: u32, column_type: &str) -> SnapshotRow {
        SnapshotRow {
            table_name: table.to_string(),
            column_name: column.to_string(),
            details: ColumnSnapshot {
                ordinal_position: position,
                column_type: column_type.to_string(),
                nullable: false,
                default_value: None,
                primary_key: column == "id",
                primary_key_ordinal: (column == "id").then_some(1),
                extra: String::new(),
                generation_expression: None,
                comment: String::new(),
            },
        }
    }

    fn row_with_default(default_value: Option<&str>) -> SnapshotRow {
        let mut snapshot = row("users", "status", 1, "varchar(20)");
        snapshot.details.default_value = default_value.map(str::to_string);
        snapshot
    }

    #[test]
    fn names_sharing_one_target_name_are_reported_instead_of_merged() {
        let keys = NameKeys {
            table: NameKey::Rule(str::to_lowercase),
            column: NameKey::Rule(str::to_lowercase),
        };
        let align = |source: &[(&str, &str)], target: &[(&str, &str)]| {
            let tables = |rows: &[(&str, &str)]| {
                let rows = rows
                    .iter()
                    .map(|(table, column)| row(table, column, 1, "int"));
                rows_to_tables(rows.collect())
            };
            let mut source = tables(source);
            let conflicts = align_source_names(&keys, &mut source, &tables(target));
            let mut names = Vec::new();
            for table in source {
                for (column, _) in table.columns {
                    names.push(format!("{}.{column}", table.name));
                }
            }
            (names, conflicts.into_keys().collect::<Vec<_>>())
        };

        // 一一对应时使用目标端的写法。
        let (names, conflicts) = align(&[("Users", "Id"), ("Only", "Id")], &[("USERS", "ID")]);
        assert_eq!(names, ["Only.Id", "USERS.ID"]);
        assert!(conflicts.is_empty());

        // 无论目标端是否已有这张表、写法是否恰好相同，都不改写任何一个。
        let source = [("Users", "id"), ("users", "id")];
        for (target, expected) in [
            (&[][..], &["Users", "users"][..]),
            (&[("users", "id")], &["Users", "users"]),
            (&[("USERS", "id")], &["USERS", "Users", "users"]),
        ] {
            let (names, conflicts) = align(&source, target);
            assert_eq!(names, ["Users.id", "users.id"]);
            assert_eq!(conflicts, expected);
        }
        let (_, conflicts) = align(&[("users", "id")], &[("Users", "id"), ("USERS", "id")]);
        assert_eq!(conflicts, ["USERS", "Users", "users"]);

        // 字段名冲突记在目标端的表名上；目标端没有这张表时同样无法创建。
        let source = [("Users", "Id"), ("Users", "id")];
        let (names, conflicts) = align(&source, &[("users", "ID")]);
        assert_eq!(names, ["users.Id", "users.id"]);
        assert_eq!(conflicts, ["users"]);
        assert_eq!(align(&source, &[]).1, ["Users"]);
    }

    #[test]
    fn compare_treats_only_semantic_null_defaults_as_equal() {
        for (source_default, target_default) in [
            (None, Some("NULL")),
            (Some("(( NULL ))"), None),
            (Some("null"), Some("(NULL)")),
        ] {
            let result = compare_schema_snapshots(
                DatabaseType::MySql,
                mysql::COLUMN_RULES,
                &mysql::CASE_SENSITIVE_NAME_KEYS,
                endpoint("source", "源端", "app"),
                endpoint("target", "目标端", "app"),
                "2026-07-19T00:00:00Z".to_string(),
                rows_to_tables(vec![row_with_default(source_default)]),
                rows_to_tables(vec![row_with_default(target_default)]),
            );

            assert!(
                result.tables.is_empty(),
                "source={source_default:?}, target={target_default:?}"
            );
        }

        for target_default in [
            "'NULL'",
            "NULL::text",
            "CAST(NULL AS text)",
            "0",
            "(NULL) + 1",
            "(NULL",
        ] {
            let result = compare_schema_snapshots(
                DatabaseType::MySql,
                mysql::COLUMN_RULES,
                &mysql::CASE_SENSITIVE_NAME_KEYS,
                endpoint("source", "源端", "app"),
                endpoint("target", "目标端", "app"),
                "2026-07-19T00:00:00Z".to_string(),
                rows_to_tables(vec![row_with_default(None)]),
                rows_to_tables(vec![row_with_default(Some(target_default))]),
            );

            assert_eq!(
                result.tables[0].columns[0].changed_fields,
                vec!["default_value"],
                "target={target_default:?}"
            );
        }
    }

    #[test]
    fn compare_reports_table_and_column_differences_in_stable_order() {
        let source = rows_to_tables(vec![
            row("users", "name", 2, "varchar(100)"),
            row("users", "id", 1, "bigint"),
            row("source_only", "id", 1, "bigint"),
        ]);
        let target = rows_to_tables(vec![
            row("target_only", "id", 1, "bigint"),
            row("users", "id", 1, "bigint"),
            row("users", "email", 2, "varchar(255)"),
        ]);

        let result = compare_schema_snapshots(
            DatabaseType::MySql,
            mysql::COLUMN_RULES,
            &mysql::CASE_SENSITIVE_NAME_KEYS,
            endpoint("source", "源端", "app"),
            endpoint("target", "目标端", "app"),
            "2026-07-14T00:00:00Z".to_string(),
            source,
            target,
        );

        assert_eq!(
            result
                .tables
                .iter()
                .map(|table| table.name.as_str())
                .collect::<Vec<_>>(),
            vec!["source_only", "target_only", "users"]
        );
        assert_eq!(result.summary.source_only_tables, 1);
        assert_eq!(result.summary.target_only_tables, 1);
        assert_eq!(result.summary.changed_tables, 1);
        assert_eq!(result.summary.different_columns, 2);
        assert_eq!(result.tables[2].columns[0].name, "email");
        assert_eq!(result.tables[2].columns[1].name, "name");
    }

    #[test]
    fn key_order_is_reported_only_between_key_columns() {
        let table = |ordinals: [Option<u32>; 2]| {
            let rows = ["p", "q"].into_iter().zip(ordinals).zip(1..);
            let rows = rows.map(|((name, ordinal), position)| {
                let mut row = row("memberships", name, position, "int");
                row.details.primary_key = ordinal.is_some();
                row.details.primary_key_ordinal = ordinal;
                row
            });
            rows_to_tables(rows.collect()).remove(0)
        };
        let changes = |source, target| {
            compare_table_columns(sqlite::COLUMN_RULES, &table(source), &table(target))
                .into_iter()
                .map(|column| (column.name, column.changed_fields.join(",")))
                .collect::<Vec<_>>()
        };
        let forward = [Some(1), Some(2)];
        let changed = |name: &str, field: &str| (name.to_string(), field.to_string());
        assert!(changes(forward, forward).is_empty());
        assert_eq!(
            changes(forward, [Some(2), Some(1)]),
            [
                changed("p", "primary_key_ordinal"),
                changed("q", "primary_key_ordinal")
            ]
        );
        assert_eq!(
            changes(forward, [Some(1), None]),
            [changed("q", "primary_key")]
        );
    }

    #[test]
    fn column_order_ignores_position_offsets_only_where_columns_cannot_be_reordered() {
        let table = |columns: &[(&str, u32)]| {
            let rows = columns
                .iter()
                .map(|(name, position)| row("users", name, *position, "bigint"));
            rows_to_tables(rows.collect()).remove(0)
        };
        let reordered = |rules, source: &[(&str, u32)], target: &[(&str, u32)]| {
            compare_table_columns(rules, &table(source), &table(target))
                .into_iter()
                .filter(|column| column.changed_fields == ["ordinal_position"])
                .map(|column| column.name)
                .collect::<Vec<_>>()
        };
        let gapped = [("a", 1), ("b", 3)];
        for rules in [
            postgres::COLUMN_RULES,
            sqlserver::COLUMN_RULES,
            sqlite::COLUMN_RULES,
        ] {
            for target in [
                &[("a", 1), ("b", 2)][..],
                &[("a", 1), ("x", 2), ("b", 3)],
                &[("x", 1), ("a", 2), ("b", 4), ("y", 5)],
            ] {
                assert!(reordered(rules, &gapped, target).is_empty());
                assert!(reordered(rules, target, &gapped).is_empty());
            }
            assert_eq!(reordered(rules, &gapped, &[("b", 1), ("a", 3)]), ["a", "b"]);
        }
        // 可以调整字段位置的数据库按实际位置比较。
        for rules in [mysql::COLUMN_RULES, clickhouse::COLUMN_RULES] {
            assert_eq!(
                reordered(
                    rules,
                    &[("a", 1), ("b", 2)],
                    &[("a", 1), ("x", 2), ("b", 3)]
                ),
                ["b"]
            );
        }
    }

    #[test]
    fn compare_omits_identical_tables_and_lists_all_changed_fields() {
        let base = row("users", "id", 1, "bigint");
        let mut changed = base.clone();
        changed.details = ColumnSnapshot {
            ordinal_position: 2,
            column_type: "int".to_string(),
            nullable: true,
            default_value: Some("0".to_string()),
            primary_key: false,
            primary_key_ordinal: None,
            extra: "identity".to_string(),
            generation_expression: Some("a + 1".to_string()),
            comment: "新注释".to_string(),
        };

        let result = compare_schema_snapshots(
            DatabaseType::MySql,
            mysql::COLUMN_RULES,
            &mysql::CASE_SENSITIVE_NAME_KEYS,
            endpoint("source", "源端", "app"),
            endpoint("target", "目标端", "app"),
            "2026-07-14T00:00:00Z".to_string(),
            rows_to_tables(vec![base]),
            rows_to_tables(vec![changed]),
        );

        assert_eq!(result.tables.len(), 1);
        assert_eq!(
            result.tables[0].columns[0].changed_fields,
            vec![
                "ordinal_position",
                "column_type",
                "nullable",
                "default_value",
                "primary_key",
                "extra",
                "generation_expression",
                "comment"
            ]
        );

        let identical = compare_schema_snapshots(
            DatabaseType::MySql,
            mysql::COLUMN_RULES,
            &mysql::CASE_SENSITIVE_NAME_KEYS,
            endpoint("source", "源端", "app"),
            endpoint("target", "目标端", "app"),
            "2026-07-14T00:00:00Z".to_string(),
            rows_to_tables(vec![row("same", "id", 1, "bigint")]),
            rows_to_tables(vec![row("same", "id", 1, "bigint")]),
        );
        assert!(identical.tables.is_empty());
    }
}
