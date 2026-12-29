use crate::db_ws::db::sql_utils::{sqlserver_id, sqlserver_str};
use crate::db_ws::db::sqlserver::{
    build_sqlserver_column_extra, format_sqlserver_column_type, normalize_sqlserver_error,
    SqlServerPool,
};
use crate::db_ws::models::types::ColumnSnapshot;
use std::collections::BTreeMap;
use tiberius::Row;

use super::{
    exact_expression, rows_to_tables, ColumnOrder, ColumnRules, NameKey, NameKeys, SchemaNames,
    SnapshotRow, TableSnapshot,
};

pub(crate) const COLUMN_RULES: ColumnRules = ColumnRules {
    order: ColumnOrder::Relative,
    comparable_expression: exact_expression,
};

/// `INSERT ... VALUES` 单条语句的行数上限。
const MAX_VALUES_ROWS: usize = 1000;

/// 查询每个名称所在同名组中最小的序号。
///
/// 对象名按目录排序规则比较：通常就是数据库的排序规则，包含数据库则固定为另一种。除大小写外，
/// 重音、全半角、`ß` 与 `ss`、尾随空格是否相同也由它决定，因此交给服务器比较。
fn name_groups_sql(names: &[&String]) -> String {
    let mut sql = "SET NOCOUNT ON; \
         DECLARE @names TABLE (id int, name nvarchar(128) COLLATE CATALOG_DEFAULT);"
        .to_string();
    for (chunk, names) in names.chunks(MAX_VALUES_ROWS).enumerate() {
        let rows = names
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let id = chunk * MAX_VALUES_ROWS + index;
                format!("({id}, N{})", sqlserver_str(name))
            })
            .collect::<Vec<_>>();
        sql.push_str(&format!(" INSERT @names VALUES {};", rows.join(", ")));
    }
    sql.push_str(" SELECT id, MIN(id) OVER (PARTITION BY name) AS group_id FROM @names");
    sql
}

/// 表名和字段名使用同一规则，合并后只查询一次。
pub(crate) async fn load_name_keys(
    pool: &SqlServerPool,
    names: &SchemaNames,
) -> Result<NameKeys, String> {
    let names = names.tables.union(&names.columns).collect::<Vec<_>>();
    let mut client = pool
        .get()
        .await
        .map_err(|e| normalize_sqlserver_error("获取连接失败", e.to_string()))?;
    let rows = client
        .simple_query(name_groups_sql(&names))
        .await
        .map_err(|e| normalize_sqlserver_error("查询名称比较规则失败", e.to_string()))?
        .into_first_result()
        .await
        .map_err(|e| normalize_sqlserver_error("读取名称比较规则失败", e.to_string()))?;
    let groups = rows
        .iter()
        .map(|row| Some((row.get::<i32, _>("id")?, row.get::<i32, _>("group_id")?)))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    let key = listed_name_key(&names, &groups)?;
    Ok(NameKeys {
        table: key.clone(),
        column: key,
    })
}

/// 以同名组中第一个名称作为键。
fn listed_name_key(names: &[&String], groups: &[(i32, i32)]) -> Result<NameKey, String> {
    let name = |id: i32| Some((*names.get(usize::try_from(id).ok()?)?).clone());
    let keys = groups
        .iter()
        .map(|(id, group)| Some((name(*id)?, name(*group)?)))
        .collect::<Option<BTreeMap<_, _>>>()
        .filter(|keys| keys.len() == names.len())
        .ok_or("服务器返回的名称比较结果不完整")?;
    Ok(NameKey::Listed(keys))
}

pub(crate) fn snapshot_sql(schema: &str) -> String {
    format!(
        "WITH primary_columns AS ( \
           SELECT index_columns.object_id, index_columns.column_id, \
                  CAST(index_columns.key_ordinal AS int) AS key_ordinal \
           FROM sys.indexes indexes \
           JOIN sys.index_columns index_columns \
             ON index_columns.object_id = indexes.object_id \
            AND index_columns.index_id = indexes.index_id \
           WHERE indexes.is_primary_key = 1 \
         ) \
         SELECT tables.name AS table_name, columns.name AS column_name, \
                columns.column_id AS ordinal_position, types.name AS type_name, \
                CAST(columns.max_length AS int) AS max_length, \
                CAST(columns.precision AS int) AS precision_value, \
                CAST(columns.scale AS int) AS scale_value, types.is_user_defined, \
                SCHEMA_NAME(types.schema_id) AS type_schema, \
                columns.is_nullable, defaults.definition AS default_value, \
                CAST(CASE WHEN primary_columns.column_id IS NULL THEN 0 ELSE 1 END AS bit) AS primary_key, \
                primary_columns.key_ordinal AS primary_key_ordinal, \
                columns.is_identity, computed.definition AS computed_definition, \
                COALESCE(CONVERT(nvarchar(4000), properties.value), N'') AS comment \
         FROM sys.tables tables \
         JOIN sys.schemas schemas ON schemas.schema_id = tables.schema_id \
         JOIN sys.columns columns ON columns.object_id = tables.object_id \
         JOIN sys.types types ON types.user_type_id = columns.user_type_id \
         LEFT JOIN sys.default_constraints defaults ON defaults.object_id = columns.default_object_id \
         LEFT JOIN sys.computed_columns computed \
           ON computed.object_id = columns.object_id AND computed.column_id = columns.column_id \
         LEFT JOIN primary_columns \
           ON primary_columns.object_id = columns.object_id AND primary_columns.column_id = columns.column_id \
         LEFT JOIN sys.extended_properties properties \
           ON properties.class = 1 AND properties.major_id = columns.object_id \
          AND properties.minor_id = columns.column_id AND properties.name = N'MS_Description' \
         WHERE schemas.name = N{} AND tables.is_ms_shipped = 0 \
         ORDER BY tables.name, columns.column_id, columns.name",
        sqlserver_str(schema)
    )
}

pub(crate) async fn load_snapshot(
    pool: &SqlServerPool,
    schema: &str,
) -> Result<Vec<TableSnapshot>, String> {
    let mut client = pool
        .get()
        .await
        .map_err(|e| normalize_sqlserver_error("获取连接失败", e.to_string()))?;
    let rows = client
        .simple_query(snapshot_sql(schema))
        .await
        .map_err(|e| normalize_sqlserver_error("查询对比元数据失败", e.to_string()))?
        .into_first_result()
        .await
        .map_err(|e| normalize_sqlserver_error("读取对比元数据失败", e.to_string()))?;
    let mapped = rows
        .iter()
        .map(|row| {
            let type_name = row_string(row, "type_name");
            let type_schema = row_string(row, "type_schema");
            let is_user_defined = row.get::<bool, _>("is_user_defined").unwrap_or(false);
            let ordinal_position = row.get::<i32, _>("ordinal_position").unwrap_or_default();
            SnapshotRow {
                table_name: row_string(row, "table_name"),
                column_name: row_string(row, "column_name"),
                details: ColumnSnapshot {
                    ordinal_position: u32::try_from(ordinal_position).unwrap_or_default(),
                    column_type: format_comparison_column_type(
                        &type_name,
                        &type_schema,
                        is_user_defined,
                        row.get::<i32, _>("max_length"),
                        row.get::<i32, _>("precision_value"),
                        row.get::<i32, _>("scale_value"),
                    ),
                    nullable: row.get::<bool, _>("is_nullable").unwrap_or(false),
                    default_value: row.get::<&str, _>("default_value").map(str::to_string),
                    primary_key: row.get::<bool, _>("primary_key").unwrap_or(false),
                    primary_key_ordinal: row
                        .get::<i32, _>("primary_key_ordinal")
                        .and_then(|ordinal| u32::try_from(ordinal).ok()),
                    extra: build_sqlserver_column_extra(
                        row.get::<bool, _>("is_identity").unwrap_or(false),
                        row.get::<&str, _>("computed_definition")
                            .map(str::to_string),
                    ),
                    generation_expression: None,
                    comment: row_string(row, "comment"),
                },
            }
        })
        .collect();
    Ok(rows_to_tables(mapped))
}

fn format_comparison_column_type(
    type_name: &str,
    type_schema: &str,
    is_user_defined: bool,
    max_length: Option<i32>,
    precision: Option<i32>,
    scale: Option<i32>,
) -> String {
    let display_name = if is_user_defined && !type_schema.is_empty() {
        format!("{}.{}", sqlserver_id(type_schema), sqlserver_id(type_name))
    } else {
        type_name.to_string()
    };
    format_sqlserver_column_type(&display_name, max_length, precision, scale, is_user_defined)
}

fn row_string(row: &Row, column: &str) -> String {
    row.get::<&str, _>(column)
        .map(str::to_string)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_groups_query_uses_the_catalog_collation_and_splits_long_lists() {
        let names = (0..1001).map(|id| format!("t{id}'")).collect::<Vec<_>>();
        let sql = name_groups_sql(&names.iter().collect::<Vec<_>>());
        assert!(sql.contains("COLLATE CATALOG_DEFAULT"));
        assert!(sql.contains("(999, N't999''');"));
        assert!(sql.contains(" INSERT @names VALUES (1000, N't1000''');"));
        assert_eq!(sql.matches("INSERT @names").count(), 2);
        assert!(!name_groups_sql(&[]).contains("INSERT"));
    }

    #[test]
    fn name_groups_from_the_server_must_be_complete() {
        let names = ["Users", "straße", "strasse", "users"].map(str::to_string);
        let names = names.iter().collect::<Vec<_>>();
        let key = listed_name_key(&names, &[(3, 0), (0, 0), (2, 1), (1, 1)]).unwrap();
        assert_eq!(key.of("users"), "Users");
        assert_eq!(key.of("strasse"), key.of("straße"));
        for incomplete in [
            &[][..],
            &[(0, 0), (1, 1), (2, 2)],
            &[(0, 0), (1, 1), (2, 2), (3, 9)],
        ] {
            assert!(listed_name_key(&names, incomplete).is_err());
        }
    }

    #[test]
    fn sqlserver_snapshot_query_filters_one_schema_and_physical_tables() {
        let sql = snapshot_sql("dbo");
        assert!(sql.contains("FROM sys.tables"));
        assert!(sql.contains("JOIN sys.columns"));
        assert!(sql.contains(" SCHEMA_NAME(types.schema_id) AS type_schema"));
        assert!(sql.contains("indexes.is_primary_key = 1"));
        assert!(sql.contains("primary_columns.key_ordinal AS primary_key_ordinal"));
        assert!(sql.contains("schemas.name = N'dbo'"));
        assert!(!sql.contains("sys.views"));
    }

    #[test]
    fn sqlserver_user_defined_types_include_their_schema() {
        assert_eq!(
            format_comparison_column_type("Phone", "billing", true, None, None, None),
            "[billing].[Phone]"
        );
        assert_eq!(
            format_comparison_column_type("Phone", "crm", true, None, None, None),
            "[crm].[Phone]"
        );
    }

    #[test]
    fn sqlserver_float_precision_is_preserved_in_snapshot_type() {
        assert_eq!(
            format_comparison_column_type("float", "sys", false, None, Some(24), None),
            "float(24)"
        );
        assert_eq!(
            format_comparison_column_type("float", "sys", false, None, Some(53), None),
            "float(53)"
        );
    }
}
