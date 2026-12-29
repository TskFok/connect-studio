use crate::db_ws::db::sql_tokens::{sql_tokens, SqlTokenKind};
use crate::db_ws::db::sql_utils::{sqlite_id, sqlite_str};
use crate::db_ws::db::sqlite::{index_key_definitions, unquoted};
use crate::db_ws::models::types::ColumnSnapshot;
use deadpool_sqlite::Pool;

use super::{
    rows_to_tables, ColumnOrder, ColumnRules, NameKey, NameKeys, SnapshotRow, TableSnapshot,
};

pub(crate) const COLUMN_RULES: ColumnRules = ColumnRules {
    order: ColumnOrder::Relative,
    comparable_expression: comparable_generation_expression,
};

/// SQLite 的名称只忽略 ASCII 字母的大小写，`É` 与 `é` 仍是不同名称。
pub(crate) const NAME_KEYS: NameKeys = NameKeys {
    table: NameKey::Rule(str::to_ascii_lowercase),
    column: NameKey::Rule(str::to_ascii_lowercase),
};

/// 字段的生成列表达式。SQLite 只保存建表原文，没有单独的元数据。
fn generation_expression<'a>(create_sql: &'a str, column: &str) -> Option<&'a str> {
    index_key_definitions(create_sql)
        .into_iter()
        .find_map(|definition| {
            let mut tokens = sql_tokens(definition, false)
                .filter(|token| token.kind != SqlTokenKind::Comment)
                .peekable();
            if !unquoted(tokens.next()?.text).eq_ignore_ascii_case(column) {
                return None;
            }
            let mut depth = 0usize;
            let mut start = None;
            while let Some(token) = tokens.next() {
                match token.text {
                    "(" => depth += 1,
                    ")" => {
                        depth = depth.saturating_sub(1);
                        if let (0, Some(start)) = (depth, start) {
                            return Some(definition[start..token.end - 1].trim());
                        }
                    }
                    _ if depth == 0 && token.is("AS") => {
                        start = tokens
                            .peek()
                            .filter(|next| next.is("("))
                            .map(|next| next.end);
                    }
                    _ => {}
                }
            }
            None
        })
}

/// 表达式是用户书写的原文：统一空白、注释、关键字与函数名的大小写，以及字段引用的大小写和引号。
fn comparable_generation_expression(expression: &str, columns: &[String]) -> String {
    let mut tokens = sql_tokens(expression, false)
        .filter(|token| token.kind != SqlTokenKind::Comment)
        .peekable();
    let mut words = Vec::new();
    while let Some(token) = tokens.next() {
        let is_call = tokens.peek().is_some_and(|next| next.is("("));
        let name = unquoted(token.text);
        let is_column = token.is_name()
            && !token.text.starts_with('\'')
            && !(is_call && token.kind == SqlTokenKind::Word)
            && columns
                .iter()
                .any(|column| column.eq_ignore_ascii_case(&name));
        words.push(if is_column {
            sqlite_id(&name.to_ascii_lowercase())
        } else if token.kind == SqlTokenKind::Word {
            token.text.to_ascii_lowercase()
        } else {
            token.text.to_string()
        });
    }
    words.join(" ")
}

pub(crate) fn snapshot_sql(schema: &str) -> String {
    format!(
        "SELECT objects.name AS table_name, columns.name AS column_name, \
                columns.cid + 1 AS ordinal_position, columns.type AS column_type, \
                CASE WHEN columns.\"notnull\" = 0 THEN 1 ELSE 0 END AS nullable, \
                columns.dflt_value AS default_value, \
                columns.pk AS primary_key_ordinal, columns.hidden, \
                COALESCE(objects.sql, '') AS create_sql, \
                CASE \
                  WHEN columns.hidden <> 0 THEN 'generated' \
                  WHEN columns.pk > 0 AND instr(upper(COALESCE(objects.sql, '')), 'AUTOINCREMENT') > 0 THEN 'auto_increment' \
                  ELSE '' \
                END AS extra \
         FROM {}.sqlite_schema objects \
         JOIN pragma_table_xinfo(objects.name, {}) columns \
         WHERE objects.type = 'table' AND lower(objects.name) NOT GLOB 'sqlite_*' \
         ORDER BY objects.name, columns.cid, columns.name",
        sqlite_id(schema),
        sqlite_str(schema)
    )
}

pub(crate) async fn load_snapshot(pool: &Pool, schema: &str) -> Result<Vec<TableSnapshot>, String> {
    let conn = pool
        .get()
        .await
        .map_err(|e| format!("获取 SQLite 对比连接失败: {}", e))?;
    let sql = snapshot_sql(schema);
    conn.interact(move |conn| {
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("查询 SQLite 对比元数据失败: {}", e))?;
        let rows = stmt
            .query_map([], |row| {
                let ordinal_position = row.get::<_, i64>("ordinal_position")?;
                let primary_key_ordinal = u32::try_from(row.get::<_, i64>("primary_key_ordinal")?)
                    .ok()
                    .filter(|ordinal| *ordinal > 0);
                let column_name = row.get::<_, String>("column_name")?;
                // 2 为 VIRTUAL，3 为 STORED，1 为虚拟表的隐藏字段。
                let generation_expression = if row.get::<_, i64>("hidden")? > 1 {
                    let create_sql = row.get::<_, String>("create_sql")?;
                    generation_expression(&create_sql, &column_name).map(str::to_string)
                } else {
                    None
                };
                Ok(SnapshotRow {
                    table_name: row.get("table_name")?,
                    column_name,
                    details: ColumnSnapshot {
                        ordinal_position: u32::try_from(ordinal_position).unwrap_or_default(),
                        column_type: row.get("column_type")?,
                        nullable: row.get::<_, i64>("nullable")? != 0,
                        default_value: row.get("default_value")?,
                        primary_key: primary_key_ordinal.is_some(),
                        primary_key_ordinal,
                        extra: row.get("extra")?,
                        generation_expression,
                        comment: String::new(),
                    },
                })
            })
            .map_err(|e| format!("查询 SQLite 对比元数据失败: {}", e))?;
        let mapped = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("查询 SQLite 对比元数据失败: {}", e))?;
        Ok(rows_to_tables(mapped))
    })
    .await
    .map_err(|e| format!("SQLite 对比查询任务失败: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use deadpool_sqlite::{Config as SqliteConfig, Runtime};
    use uuid::Uuid;

    #[test]
    fn generation_expressions_are_read_from_the_create_statement() {
        let sql = r#"CREATE TABLE "t (x" (
            id INTEGER PRIMARY KEY, -- AS (comment)
            x INT DEFAULT (1 + 2) CHECK (CAST(x AS INT) > 0),
            [a b] TEXT /* , */ GENERATED ALWAYS AS (
                replace("x", ')', '(') || 'AS (1)' /* note */
            ) STORED CHECK (length([a b]) > 0),
            `q``c` INT AS (x+1),
            'AS' INT AS ((x) * 2) VIRTUAL,
            CONSTRAINT c CHECK (x > 0)
        )"#;
        for (column, expected) in [
            ("id", None),
            ("x", None),
            (
                "A B",
                Some(r#"replace("x", ')', '(') || 'AS (1)' /* note */"#),
            ),
            ("q`c", Some("x+1")),
            ("as", Some("(x) * 2")),
            ("missing", None),
        ] {
            assert_eq!(generation_expression(sql, column), expected, "{column}");
        }
    }

    #[test]
    fn comparable_generation_expressions_ignore_only_insignificant_spelling() {
        let columns = ["Name", "x", "upper"].map(str::to_string);
        let same = |left: &str, right: &str| {
            comparable_generation_expression(left, &columns)
                == comparable_generation_expression(right, &columns)
        };
        for (left, right) in [
            ("x+1", "X /* 加一 */ + 1 -- 末尾"),
            ("UPPER(name)", "upper( \"NAME\" )"),
            ("[Name] || `x`", "name || x"),
            ("CAST(x AS text)", "cast(x as TEXT)"),
            ("upper(upper)", "UPPER([Upper])"),
        ] {
            assert!(same(left, right), "{left} / {right}");
        }
        for (left, right) in [
            ("x + 1", "x * 100"),
            ("name || 'A'", "name || 'a'"),
            ("name || 'a b'", "name || 'a  b'"),
            ("name || 'x'", "name || x"),
            // 不是字段的双引号内容按字符串处理。
            ("name || \"Other\"", "name || \"other\""),
            ("(x + 1) * 2", "x + (1 * 2)"),
        ] {
            assert!(!same(left, right), "{left} / {right}");
        }
    }

    #[tokio::test]
    async fn loads_all_physical_tables_without_per_table_queries() {
        let path =
            std::env::temp_dir().join(format!("db-connect-compare-{}.sqlite", Uuid::new_v4()));
        std::fs::File::create(&path).expect("create sqlite file");
        let pool = SqliteConfig::new(path.to_str().expect("utf8 path"))
            .create_pool(Runtime::Tokio1)
            .expect("create pool");
        let conn = pool.get().await.expect("get connection");
        conn.interact(|conn| {
            conn.execute_batch(
                "CREATE TABLE users (\
                   id INTEGER PRIMARY KEY AUTOINCREMENT,\
                   name TEXT NOT NULL DEFAULT 'anon',\
                   upper_name TEXT GENERATED ALWAYS AS (upper(name)) VIRTUAL\
                 );\
                 CREATE TABLE order_items (\
                   order_id INTEGER NOT NULL, item_id INTEGER NOT NULL,\
                   PRIMARY KEY (order_id, item_id)\
                 );\
                 CREATE TABLE sqliteXnotes (id INTEGER);\
                 CREATE VIEW user_names AS SELECT name FROM users;",
            )
        })
        .await
        .expect("interact")
        .expect("create schema");
        drop(conn);

        let tables = load_snapshot(&pool, "main").await.expect("load snapshot");
        assert_eq!(
            tables
                .iter()
                .map(|table| table.name.as_str())
                .collect::<Vec<_>>(),
            vec!["order_items", "sqliteXnotes", "users"]
        );
        let users = tables.iter().find(|table| table.name == "users").unwrap();
        assert_eq!(users.columns[0].0, "id");
        assert!(users.columns[0].1.primary_key);
        assert_eq!(users.columns[0].1.extra, "auto_increment");
        assert_eq!(users.columns[1].1.default_value.as_deref(), Some("'anon'"));
        assert_eq!(users.columns[2].1.extra, "generated");
        assert_eq!(
            users.columns[2].1.generation_expression.as_deref(),
            Some("upper(name)")
        );
        assert_eq!(users.columns[0].1.primary_key_ordinal, Some(1));
        assert_eq!(users.columns[1].1.primary_key_ordinal, None);

        pool.close();
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn preserves_declared_nullability_for_primary_key_columns() {
        let path =
            std::env::temp_dir().join(format!("db-connect-nullable-pk-{}.sqlite", Uuid::new_v4()));
        std::fs::File::create(&path).expect("create sqlite file");
        let pool = SqliteConfig::new(path.to_str().expect("utf8 path"))
            .create_pool(Runtime::Tokio1)
            .expect("create pool");
        let conn = pool.get().await.expect("get connection");
        conn.interact(|conn| {
            conn.execute_batch(
                "CREATE TABLE nullable_pk (code TEXT PRIMARY KEY);\
                 CREATE TABLE required_pk (code TEXT PRIMARY KEY NOT NULL);",
            )
        })
        .await
        .expect("interact")
        .expect("create schema");
        drop(conn);

        let tables = load_snapshot(&pool, "main").await.expect("load snapshot");
        let nullable_pk = tables
            .iter()
            .find(|table| table.name == "nullable_pk")
            .expect("nullable_pk");
        let required_pk = tables
            .iter()
            .find(|table| table.name == "required_pk")
            .expect("required_pk");
        assert!(nullable_pk.columns[0].1.nullable);
        assert!(!required_pk.columns[0].1.nullable);

        pool.close();
        let _ = std::fs::remove_file(path);
    }
}
