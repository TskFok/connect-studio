use crate::db_ws::db::postgres::get_client_with_retry;
use crate::db_ws::models::types::ColumnSnapshot;
use deadpool_postgres::Pool as PgPool;

use super::{
    exact_expression, exact_name, rows_to_tables, ColumnOrder, ColumnRules, NameKey, NameKeys,
    SnapshotRow, TableSnapshot,
};

pub(crate) const COLUMN_RULES: ColumnRules = ColumnRules {
    order: ColumnOrder::Relative,
    comparable_expression: exact_expression,
};

pub(crate) const NAME_KEYS: NameKeys = NameKeys {
    table: NameKey::Rule(exact_name),
    column: NameKey::Rule(exact_name),
};

/// 主键从 `pg_constraint` 读取：information_schema 不显示当前角色只有 SELECT 权限的表的约束。
pub(crate) fn snapshot_sql() -> &'static str {
    "SELECT cls.relname AS table_name, cols.column_name, cols.ordinal_position, \
            pg_catalog.format_type(attr.atttypid, attr.atttypmod) AS column_type, \
            cols.is_nullable = 'YES' AS nullable, cols.column_default, \
            ( \
              SELECT pg_catalog.array_position(pk.conkey, attr.attnum) \
              FROM pg_catalog.pg_constraint pk \
              WHERE pk.conrelid = cls.oid AND pk.contype = 'p' \
            ) AS primary_key_ordinal, \
            cols.generation_expression, \
            trim(concat_ws(' ', \
              CASE WHEN cols.is_identity = 'YES' THEN 'identity' END, \
              CASE WHEN cols.is_generated <> 'NEVER' THEN lower(cols.is_generated) || ' generated' END \
            )) AS extra, \
            COALESCE(description.description, '') AS comment \
     FROM pg_catalog.pg_class cls \
     JOIN pg_catalog.pg_namespace ns ON ns.oid = cls.relnamespace \
     JOIN information_schema.columns cols \
       ON cols.table_schema = ns.nspname AND cols.table_name = cls.relname \
     JOIN pg_catalog.pg_attribute attr \
       ON attr.attrelid = cls.oid AND attr.attname = cols.column_name \
      AND attr.attnum > 0 AND NOT attr.attisdropped \
     LEFT JOIN pg_catalog.pg_description description \
       ON description.classoid = 'pg_catalog.pg_class'::regclass \
      AND description.objoid = cls.oid AND description.objsubid = attr.attnum \
     WHERE cols.table_schema = $1 AND cls.relkind IN ('r', 'p') \
     ORDER BY cls.relname, cols.ordinal_position, cols.column_name"
}

pub(crate) async fn load_snapshot(
    pool: &PgPool,
    schema: &str,
) -> Result<Vec<TableSnapshot>, String> {
    let client = get_client_with_retry(pool).await?;
    let rows = client
        .query(snapshot_sql(), &[&schema])
        .await
        .map_err(|e| format!("查询 PostgreSQL 对比元数据失败: {}", e))?;
    let mapped = rows
        .into_iter()
        .map(|row| {
            let ordinal_position = row.get::<_, i32>("ordinal_position");
            let primary_key_ordinal = row
                .get::<_, Option<i32>>("primary_key_ordinal")
                .and_then(|ordinal| u32::try_from(ordinal).ok());
            SnapshotRow {
                table_name: row.get("table_name"),
                column_name: row.get("column_name"),
                details: ColumnSnapshot {
                    ordinal_position: u32::try_from(ordinal_position).unwrap_or_default(),
                    column_type: row.get("column_type"),
                    nullable: row.get("nullable"),
                    default_value: row.get("column_default"),
                    primary_key: primary_key_ordinal.is_some(),
                    primary_key_ordinal,
                    extra: row.get("extra"),
                    generation_expression: row.get("generation_expression"),
                    comment: row.get("comment"),
                },
            }
        })
        .collect();
    Ok(rows_to_tables(mapped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_snapshot_query_reads_all_physical_table_columns_once() {
        let sql = snapshot_sql();
        assert!(sql.contains("information_schema.columns"));
        assert!(
            sql.contains("pg_catalog.format_type(attr.atttypid, attr.atttypmod) AS column_type")
        );
        assert!(sql.contains("cls.relkind IN ('r', 'p')"));
        assert!(sql.contains("cols.table_schema = $1"));
        assert!(sql.contains("description.classoid = 'pg_catalog.pg_class'::regclass"));
        assert!(!sql.contains("table_name = $2"));
        assert!(sql.contains("array_position(pk.conkey, attr.attnum)"));
        assert!(sql.contains("cols.generation_expression"));
    }
}
