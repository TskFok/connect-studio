use super::*;
use crate::db_ws::db::sql_script::{split_sql_statements_for_dialect, SqlImportDialect};

fn split_sqlserver_batches(sql: &str) -> Vec<String> {
    split_sql_statements_for_dialect(SqlImportDialect::SqlServer, sql)
}

fn split_import_sql_for_database_type(database_type: &str, sql_text: &str) -> Vec<String> {
    split_sql_statements_for_dialect(
        SqlImportDialect::from_database_type(database_type),
        sql_text,
    )
}

#[test]
fn permission_denied_hint_in_message() {
    let e = std::io::Error::new(ErrorKind::PermissionDenied, "test");
    let s = format_fs_err("创建导出文件失败", e);
    assert!(s.contains("权限"), "{}", s);
}

#[test]
fn postgres_export_script_includes_schema_objects_and_insert_data() {
    let metadata = PgExportMetadata {
            sequences: vec![],
            schema: "app".to_string(),
            tables: vec![PgExportRelation {
                name: "users".to_string(),
                relation_kind: PgExportRelationKind::Table,
                ddl: "CREATE TABLE \"users\" (\"id\" integer PRIMARY KEY, \"name\" text)"
                    .to_string(),
                columns: vec!["id".to_string(), "name".to_string()],
            }],
            views: vec![PgExportRelation {
                name: "active_users".to_string(),
                relation_kind: PgExportRelationKind::View,
                ddl: "CREATE VIEW \"active_users\" AS SELECT id, name FROM users WHERE active"
                    .to_string(),
                columns: Vec::new(),
            }],
            indexes: vec![PgExportObject {
                name: "idx_users_name".to_string(),
                ddl: "CREATE INDEX \"idx_users_name\" ON \"users\" (\"name\")".to_string(),
            }],
            foreign_keys: vec![PgExportObject {
                name: "fk_users_org".to_string(),
                ddl: "ALTER TABLE \"users\" ADD CONSTRAINT \"fk_users_org\" FOREIGN KEY (\"org_id\") REFERENCES \"orgs\" (\"id\")"
                    .to_string(),
            }],
            triggers: vec![PgExportObject {
                name: "users_touch".to_string(),
                ddl: "CREATE TRIGGER \"users_touch\" BEFORE UPDATE ON \"users\" FOR EACH ROW EXECUTE FUNCTION touch_updated_at()"
                    .to_string(),
            }],
            routines: vec![PgExportObject {
                name: "touch_updated_at()".to_string(),
                ddl: "CREATE FUNCTION \"touch_updated_at\"() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END; $$"
                    .to_string(),
            }],
        };
    let inserts = vec![PgExportInsertBatch {
        table: "users".to_string(),
        columns: vec!["id".to_string(), "name".to_string()],
        rows: vec![
            vec!["1".to_string(), "'Ada'".to_string()],
            vec!["2".to_string(), "'Bob'".to_string()],
        ],
    }];

    let script =
        build_postgres_export_script(&metadata, &inserts, false, &QueryCancellation::default())
            .unwrap();

    assert!(script.contains("CREATE SCHEMA IF NOT EXISTS \"app\";"));
    assert!(script.contains("SET search_path TO \"app\";"));
    assert!(script.contains("CREATE TABLE \"users\""));
    assert!(script.contains("CREATE VIEW \"active_users\""));
    assert!(script.contains("CREATE INDEX \"idx_users_name\""));
    assert!(script.contains("ADD CONSTRAINT \"fk_users_org\""));
    assert!(script.contains("CREATE TRIGGER \"users_touch\""));
    assert!(script.contains("CREATE FUNCTION \"touch_updated_at\"()"));
    assert!(
        script.contains("INSERT INTO \"users\" (\"id\", \"name\") VALUES (1, 'Ada'), (2, 'Bob');")
    );
    assert!(!script.contains("FOREIGN_KEY_CHECKS"));
    assert!(!script.contains("SET NAMES"));
}

#[test]
fn postgres_export_script_places_routines_before_dependent_triggers() {
    let metadata = PgExportMetadata {
            sequences: vec![],
            schema: "app".to_string(),
            tables: vec![PgExportRelation {
                name: "users".to_string(),
                relation_kind: PgExportRelationKind::Table,
                ddl: "CREATE TABLE \"users\" (\"id\" integer PRIMARY KEY)".to_string(),
                columns: vec!["id".to_string()],
            }],
            views: Vec::new(),
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
            triggers: vec![PgExportObject {
                name: "users_touch".to_string(),
                ddl: "CREATE TRIGGER \"users_touch\" BEFORE UPDATE ON \"users\" FOR EACH ROW EXECUTE FUNCTION touch_updated_at()"
                    .to_string(),
            }],
            routines: vec![PgExportObject {
                name: "touch_updated_at()".to_string(),
                ddl: "CREATE FUNCTION \"touch_updated_at\"() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END; $$"
                    .to_string(),
            }],
        };

    let script =
        build_postgres_export_script(&metadata, &[], false, &QueryCancellation::default()).unwrap();
    let routine_pos = script.find("CREATE FUNCTION").expect("routine DDL");
    let trigger_pos = script.find("CREATE TRIGGER").expect("trigger DDL");

    assert!(
        routine_pos < trigger_pos,
        "routine must be created before trigger:\n{}",
        script
    );
}

#[test]
fn postgres_export_script_places_data_before_foreign_keys_and_triggers() {
    let metadata = PgExportMetadata {
            sequences: vec![],
            schema: "app".to_string(),
            tables: vec![
                PgExportRelation {
                    name: "orders".to_string(),
                    relation_kind: PgExportRelationKind::Table,
                    ddl: "CREATE TABLE \"orders\" (\"id\" integer PRIMARY KEY, \"user_id\" integer)"
                        .to_string(),
                    columns: vec!["id".to_string(), "user_id".to_string()],
                },
                PgExportRelation {
                    name: "users".to_string(),
                    relation_kind: PgExportRelationKind::Table,
                    ddl: "CREATE TABLE \"users\" (\"id\" integer PRIMARY KEY)".to_string(),
                    columns: vec!["id".to_string()],
                },
            ],
            views: Vec::new(),
            indexes: Vec::new(),
            foreign_keys: vec![PgExportObject {
                name: "orders_user_id_fkey".to_string(),
                ddl: "ALTER TABLE \"orders\" ADD CONSTRAINT \"orders_user_id_fkey\" FOREIGN KEY (\"user_id\") REFERENCES \"users\" (\"id\")"
                    .to_string(),
            }],
            triggers: vec![PgExportObject {
                name: "orders_touch".to_string(),
                ddl: "CREATE TRIGGER \"orders_touch\" BEFORE UPDATE ON \"orders\" FOR EACH ROW EXECUTE FUNCTION touch_updated_at()"
                    .to_string(),
            }],
            routines: vec![PgExportObject {
                name: "touch_updated_at()".to_string(),
                ddl: "CREATE FUNCTION \"touch_updated_at\"() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END; $$"
                    .to_string(),
            }],
        };
    let inserts = vec![
        PgExportInsertBatch {
            table: "orders".to_string(),
            columns: vec!["id".to_string(), "user_id".to_string()],
            rows: vec![vec!["10".to_string(), "1".to_string()]],
        },
        PgExportInsertBatch {
            table: "users".to_string(),
            columns: vec!["id".to_string()],
            rows: vec![vec!["1".to_string()]],
        },
    ];

    let script =
        build_postgres_export_script(&metadata, &inserts, false, &QueryCancellation::default())
            .unwrap();
    let insert_pos = script.find("INSERT INTO").expect("insert data");
    let fk_pos = script.find("ADD CONSTRAINT").expect("foreign key DDL");
    let trigger_pos = script.find("CREATE TRIGGER").expect("trigger DDL");

    assert!(
        insert_pos < fk_pos,
        "data should load before foreign keys:\n{}",
        script
    );
    assert!(
        insert_pos < trigger_pos,
        "data should load before triggers:\n{}",
        script
    );
}

#[test]
fn postgres_schema_qualifier_stripping_preserves_literals_comments_and_dollar_bodies() {
    let ddl = "CREATE VIEW public.v AS SELECT 'public.users' AS literal, col FROM public.users;\n\
                   -- public.comment should remain\n\
                   SELECT $$public.inside_body$$ AS body, \"public\".\"orders\".id FROM \"public\".\"orders\";";

    let stripped = strip_postgres_schema_qualifiers(ddl, "public");

    assert!(
        stripped.contains("'public.users' AS literal"),
        "{}",
        stripped
    );
    assert!(
        stripped.contains("-- public.comment should remain"),
        "{}",
        stripped
    );
    assert!(
        stripped.contains("$$public.inside_body$$ AS body"),
        "{}",
        stripped
    );
    assert!(stripped.contains("FROM users"), "{}", stripped);
    assert!(stripped.contains("FROM \"orders\""), "{}", stripped);
    assert!(!stripped.contains("FROM public.users"), "{}", stripped);
    assert!(
        !stripped.contains("FROM \"public\".\"orders\""),
        "{}",
        stripped
    );
}

#[test]
fn import_failure_records_statement_preview() {
    let mut failures = Vec::new();

    record_import_failure(
        &mut failures,
        2,
        "  CREATE TABLE users (\n    id integer primary key\n  )  ",
        "syntax error".to_string(),
    );

    assert_eq!(failures[0].statement_index, 2);
    assert_eq!(
        failures[0].statement_preview,
        "CREATE TABLE users ( id integer primary key )"
    );
    assert_eq!(failures[0].error, "syntax error");
}

#[test]
fn postgres_insert_data_query_batches_all_tables_once() {
    let tables = vec![
        PgExportRelation {
            name: "users".to_string(),
            relation_kind: PgExportRelationKind::Table,
            ddl: String::new(),
            columns: vec!["id".to_string(), "name".to_string()],
        },
        PgExportRelation {
            name: "orders".to_string(),
            relation_kind: PgExportRelationKind::Table,
            ddl: String::new(),
            columns: vec!["id".to_string(), "user_id".to_string()],
        },
    ];

    let sql = build_postgres_insert_batch_query("app", &tables, 100).expect("query");

    assert!(sql.contains("'users'::text AS table_name"));
    assert!(sql.contains("'orders'::text AS table_name"));
    assert!(sql.contains("FROM \"app\".\"users\" LIMIT 100"));
    assert!(sql.contains("FROM \"app\".\"orders\" LIMIT 100"));
    assert!(sql.contains("UNION ALL"));
    assert!(sql.contains("ORDER BY table_order"));
}

#[test]
fn sqlserver_go_splitter_respects_strings_comments_and_batches() {
    let sql = "\
CREATE TABLE [dbo].[users] ([name] nvarchar(100));\n\
GO\n\
INSERT INTO [dbo].[users] ([name]) VALUES (N'GO is data');\n\
-- GO in a line comment must not split\n\
/*\n\
GO in a block comment must not split\n\
*/\n\
GO\n\
CREATE TRIGGER [dbo].[users_ai] ON [dbo].[users]\n\
AFTER INSERT AS\n\
BEGIN\n\
  PRINT N'created by trigger';\n\
END\n\
go\n";

    let batches = split_sqlserver_batches(sql);

    assert_eq!(batches.len(), 3, "{:#?}", batches);
    assert!(batches[0].contains("CREATE TABLE"));
    assert!(batches[1].contains("GO is data"));
    assert!(batches[1].contains("GO in a block comment"));
    assert!(batches[2].contains("CREATE TRIGGER"));
    assert!(!batches
        .iter()
        .any(|batch| batch.trim().eq_ignore_ascii_case("GO")));
}

#[test]
fn sqlserver_export_script_includes_schema_objects_insert_data_and_go_batches() {
    let metadata = SqlServerExportMetadata {
            schema: "dbo".to_string(),
            tables: vec![SqlServerExportRelation {
                name: "users".to_string(),
                ddl: "CREATE TABLE [dbo].[users] (\n  [id] int IDENTITY(1,1) NOT NULL,\n  [name] nvarchar(100) NULL,\n  CONSTRAINT [PK_users] PRIMARY KEY ([id])\n)"
                    .to_string(),
                columns: vec![
                    SqlServerExportDataColumn {
                        name: "id".to_string(),
                        data_type: "int".to_string(),
                        is_identity: true,
                    },
                    SqlServerExportDataColumn {
                        name: "name".to_string(),
                        data_type: "nvarchar".to_string(),
                        is_identity: false,
                    },
                ],
            }],
            views: vec![SqlServerExportObject {
                name: "active_users".to_string(),
                ddl: "CREATE VIEW [dbo].[active_users] AS SELECT [id], [name] FROM [dbo].[users]"
                    .to_string(),
            }],
            indexes: vec![SqlServerExportObject {
                name: "IX_users_name".to_string(),
                ddl: "CREATE UNIQUE NONCLUSTERED INDEX [IX_users_name] ON [dbo].[users] ([name] ASC)"
                    .to_string(),
            }],
            foreign_keys: vec![SqlServerExportObject {
                name: "FK_users_org".to_string(),
                ddl: "ALTER TABLE [dbo].[users] WITH CHECK ADD CONSTRAINT [FK_users_org] FOREIGN KEY ([org_id]) REFERENCES [dbo].[orgs] ([id])"
                    .to_string(),
            }],
            triggers: vec![SqlServerExportObject {
                name: "users_ai".to_string(),
                ddl: "CREATE TRIGGER [dbo].[users_ai] ON [dbo].[users] AFTER INSERT AS BEGIN SELECT 1; END"
                    .to_string(),
            }],
            routines: vec![SqlServerExportObject {
                name: "touch_user".to_string(),
                ddl: "CREATE PROCEDURE [dbo].[touch_user] AS SELECT 1".to_string(),
            }],
        };
    let inserts = vec![SqlServerExportInsertBatch {
        table: "users".to_string(),
        columns: vec![
            SqlServerExportDataColumn {
                name: "id".to_string(),
                data_type: "int".to_string(),
                is_identity: true,
            },
            SqlServerExportDataColumn {
                name: "name".to_string(),
                data_type: "nvarchar".to_string(),
                is_identity: false,
            },
        ],
        rows: vec![
            vec!["1".to_string(), "N'Ada'".to_string()],
            vec!["2".to_string(), "N'Bob'".to_string()],
        ],
    }];

    let script =
        build_sqlserver_export_script(&metadata, &inserts, &QueryCancellation::default()).unwrap();

    assert!(script.contains("IF SCHEMA_ID(N'dbo') IS NULL EXEC(N'CREATE SCHEMA [dbo]');"));
    assert!(script.contains("CREATE TABLE [dbo].[users]"));
    assert!(script.contains("CREATE PROCEDURE [dbo].[touch_user]"));
    assert!(script.contains("CREATE VIEW [dbo].[active_users]"));
    assert!(script.contains("CREATE UNIQUE NONCLUSTERED INDEX [IX_users_name]"));
    assert!(script.contains("ADD CONSTRAINT [FK_users_org]"));
    assert!(script.contains("CREATE TRIGGER [dbo].[users_ai]"));
    assert!(script.contains("SET IDENTITY_INSERT [dbo].[users] ON;"));
    assert!(script
        .contains("INSERT INTO [dbo].[users] ([id], [name]) VALUES (1, N'Ada'), (2, N'Bob');"));
    assert!(script.contains("SET IDENTITY_INSERT [dbo].[users] OFF;"));
    assert!(script.matches("\nGO\n").count() >= 5, "{}", script);
    assert!(!script.contains("FOREIGN_KEY_CHECKS"));
    assert!(!script.contains("SET search_path"));
}

#[test]
fn sqlserver_insert_literal_expr_quotes_values_by_type() {
    assert_eq!(
            sqlserver_insert_literal_expr("[name]", "nvarchar"),
            "CASE WHEN [name] IS NULL THEN N'NULL' ELSE CONCAT(N'N''', REPLACE(CONVERT(nvarchar(max), [name]), N'''', N''''''), N'''') END"
        );
    assert_eq!(
            sqlserver_insert_literal_expr("[payload]", "varbinary"),
            "CASE WHEN [payload] IS NULL THEN N'NULL' ELSE CONVERT(nvarchar(max), sys.fn_varbintohexstr(CONVERT(varbinary(max), [payload]))) END"
        );
    assert_eq!(
            sqlserver_insert_literal_expr("[created_at]", "datetime2"),
            "CASE WHEN [created_at] IS NULL THEN N'NULL' ELSE CONCAT(N'N''', REPLACE(CONVERT(nvarchar(max), [created_at], 126), N'''', N''''''), N'''') END"
        );
    assert_eq!(
        sqlserver_insert_literal_expr("[amount]", "bigint"),
        "CASE WHEN [amount] IS NULL THEN N'NULL' ELSE CONVERT(nvarchar(max), [amount]) END"
    );
}

#[test]
fn sqlserver_import_preview_detects_dangerous_go_batches() {
    let sql = "\
TRUNCATE TABLE [dbo].[users]\n\
GO\n\
SELECT N'TRUNCATE TABLE is only string data';\n\
GO\n\
DROP SCHEMA [old_schema]\n";

    let preview = preview_sql_file_dangerous_statements("sqlserver", sql);

    assert_eq!(preview.statements_total, 3);
    assert_eq!(preview.dangerous_statements.len(), 2);
    assert_eq!(preview.dangerous_statements[0].statement_index, 1);
    assert_eq!(
        preview.dangerous_statements[0].statement_preview,
        "TRUNCATE TABLE [dbo].[users]"
    );
    assert_eq!(preview.dangerous_statements[1].statement_index, 3);
    assert_eq!(
        preview.dangerous_statements[1].statement_preview,
        "DROP SCHEMA [old_schema]"
    );
}

#[test]
fn clickhouse_import_splitter_keeps_format_payload_semicolons() {
    let sql = r#"
CREATE TABLE `analytics`.`events`
(
  `id` UInt64,
  `payload` String
)
ENGINE = MergeTree
ORDER BY id;

INSERT INTO `analytics`.`events` FORMAT JSONEachRow
{"id":1,"payload":"keeps;semicolon"}
{"id":2,"payload":"second row"}
;

INSERT INTO `analytics`.`events` (`id`, `payload`) VALUES (3, 'values;semicolon');
"#;

    let statements = split_import_sql_for_database_type("clickhouse", sql);

    assert_eq!(statements.len(), 3, "{:#?}", statements);
    assert!(statements[0].contains("CREATE TABLE `analytics`.`events`"));
    assert!(statements[0].contains("ORDER BY id"));
    assert!(statements[1].starts_with("INSERT INTO `analytics`.`events` FORMAT JSONEachRow"));
    assert!(statements[1].contains("keeps;semicolon"));
    assert!(statements[2].contains("VALUES (3, 'values;semicolon')"));
}

#[test]
fn clickhouse_import_preview_detects_dangerous_statements() {
    let sql = r#"
SELECT 'DROP DATABASE is only data';
TRUNCATE TABLE `analytics`.`events`;
DROP DATABASE `old_analytics`;
"#;

    let preview = preview_sql_file_dangerous_statements("clickhouse", sql);

    assert_eq!(preview.statements_total, 3);
    assert_eq!(preview.dangerous_statements_total, 2);
    assert_eq!(preview.dangerous_statements[0].statement_index, 2);
    assert_eq!(
        preview.dangerous_statements[0].statement_preview,
        "TRUNCATE TABLE `analytics`.`events`"
    );
    assert_eq!(preview.dangerous_statements[1].statement_index, 3);
}

#[test]
fn clickhouse_export_metadata_query_uses_single_system_tables_query() {
    let sql = build_clickhouse_export_metadata_sql(false);

    assert!(sql.contains("system.tables"));
    assert!(sql.contains("create_table_query"));
    assert!(sql.contains("database = ?"));
    assert!(!sql.contains("system.columns"));
}

#[test]
fn clickhouse_values_row_count_counts_comma_separated_rows() {
    assert_eq!(
        count_clickhouse_values_rows(
            "(1,'Ada'),(2,'Bob'),(3,'Eve')",
            &QueryCancellation::default()
        )
        .unwrap(),
        3
    );
    assert_eq!(
        count_clickhouse_values_rows(
            "(1,'comma, inside string'),(2,'paren ) inside string')",
            &QueryCancellation::default()
        )
        .unwrap(),
        2
    );
}

#[test]
fn sql_export_cancel_token_reports_cancelled() {
    let registry = crate::db_ws::db::table_query::QueryRegistry::default();
    let guard = registry
        .register_with_message("export", Some("id"), "导出已取消")
        .unwrap();
    let token = &guard.cancellation;

    assert!(token.check().is_ok());
    assert!(registry.cancel("export", "id"));
    assert_eq!(token.check().unwrap_err(), "导出已取消");
}

#[test]
fn clickhouse_export_script_includes_database_objects_and_values_data() {
    let metadata = ClickHouseExportMetadata {
            database: "analytics".to_string(),
            tables: vec![ClickHouseExportRelation {
                name: "events".to_string(),
                relation_kind: ClickHouseExportRelationKind::Table,
                ddl: "CREATE TABLE `analytics`.`events` (`id` UInt64, `payload` String) ENGINE = MergeTree ORDER BY id"
                    .to_string(),
            }],
            views: vec![ClickHouseExportRelation {
                name: "events_view".to_string(),
                relation_kind: ClickHouseExportRelationKind::View,
                ddl: "CREATE VIEW `analytics`.`events_view` AS SELECT id FROM `analytics`.`events`"
                    .to_string(),
            }],
        };
    let data = vec![ClickHouseExportDataBlock {
        table: "events".to_string(),
        rows_sql: "(1,'Ada')\n(2,'Bob')\n".to_string(),
        row_count: 2,
    }];

    let script =
        build_clickhouse_export_script(&metadata, &data, true, 100, &QueryCancellation::default())
            .unwrap();

    assert!(script.contains("CREATE DATABASE IF NOT EXISTS `analytics`;"));
    assert!(script.contains("USE `analytics`;"));
    assert!(script.contains("CREATE TABLE `analytics`.`events`"));
    assert!(script.contains("CREATE VIEW `analytics`.`events_view`"));
    assert!(script.contains("INSERT INTO `analytics`.`events` FORMAT Values"));
    assert!(script.contains("(1,'Ada')"));
    assert!(script.contains("-- ClickHouse data export is a per-table business loop"));
    assert!(!script.contains("FOREIGN_KEY_CHECKS"));
}
