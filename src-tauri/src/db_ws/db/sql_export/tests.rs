use super::clickhouse::*;
use super::mysql::write_mysql_stored_program;
use super::postgres::*;
use super::sqlserver::*;
use super::*;
use crate::db_ws::db::sql_script::{split_sql_statements_for_dialect, SqlImportDialect};

#[test]
fn mysql_stored_programs_survive_import_splitting() {
    let trigger = "CREATE TRIGGER t_ai AFTER INSERT ON t FOR EACH ROW BEGIN\n  \
                   SET @a = ';;';\n  SET @b = 2;\nEND -- 结尾注释";
    let event = "CREATE EVENT e ON SCHEDULE EVERY 1 DAY DO DELETE FROM t";
    let mut script = Vec::new();
    write_mysql_stored_program(&mut script, "trigger", "t_ai", trigger).unwrap();
    write_mysql_stored_program(&mut script, "event", "e", event).unwrap();
    script.extend_from_slice(b"\nSET FOREIGN_KEY_CHECKS=1;\n");

    assert_eq!(
        split_sql_statements_for_dialect(
            SqlImportDialect::MySql,
            std::str::from_utf8(&script).unwrap()
        ),
        [
            format!("/* trigger `t_ai` */\n{trigger}"),
            format!("/* event `e` */\n{event}"),
            "SET FOREIGN_KEY_CHECKS=1".to_string(),
        ]
    );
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
        build_postgres_export_script(&metadata, &inserts, &QueryCancellation::default()).unwrap();

    assert!(script.contains("CREATE SCHEMA IF NOT EXISTS \"app\";"));
    assert!(script.contains("SET search_path TO \"app\";"));
    assert!(script.contains("CREATE TABLE \"users\""));
    assert!(script.contains("CREATE VIEW \"active_users\""));
    assert!(script.contains("CREATE INDEX \"idx_users_name\""));
    assert!(script.contains("ADD CONSTRAINT \"fk_users_org\""));
    assert!(script.contains("CREATE TRIGGER \"users_touch\""));
    assert!(script.contains("CREATE FUNCTION \"touch_updated_at\"()"));
    assert!(
        script.contains("INSERT INTO \"users\" (\"id\", \"name\") OVERRIDING SYSTEM VALUE VALUES (1, 'Ada'), (2, 'Bob');")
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
        build_postgres_export_script(&metadata, &[], &QueryCancellation::default()).unwrap();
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
        build_postgres_export_script(&metadata, &inserts, &QueryCancellation::default()).unwrap();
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
            checks: vec![SqlServerExportObject {
                name: "CK_users_id".to_string(),
                ddl: "ALTER TABLE [dbo].[users] WITH CHECK ADD CONSTRAINT [CK_users_id] CHECK ([id]>(0))"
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
    let position = |fragment: &str| script.find(fragment).expect(fragment);
    let check = position("ADD CONSTRAINT [CK_users_id] CHECK ([id]>(0));");
    assert!(check > position("CREATE PROCEDURE [dbo].[touch_user]"));
    assert!(check > position("SET IDENTITY_INSERT [dbo].[users] OFF;"));
    assert!(script.matches("\nGO\n").count() >= 5, "{}", script);
    assert!(!script.contains("FOREIGN_KEY_CHECKS"));
    assert!(!script.contains("SET search_path"));
}

#[test]
fn sqlserver_table_ddl_keeps_key_kinds_and_collation() {
    let column = |name: &str, data_type: &str, collation: Option<&str>| SqlServerColumnMeta {
        name: name.to_string(),
        data_type: data_type.to_string(),
        base_type: data_type.to_string(),
        collation: collation.map(str::to_string),
        nullable: false,
        default_constraint: None,
        default_expr: None,
        is_identity: false,
        identity_seed: None,
        identity_increment: None,
        computed_expr: None,
        computed_persisted: false,
    };
    let key = |name: &str, primary, index_type: &str, columns: &[(&str, bool)]| {
        SqlServerKeyConstraintMeta {
            name: name.to_string(),
            primary,
            index_type: index_type.to_string(),
            columns: columns
                .iter()
                .map(|(name, desc)| (name.to_string(), *desc))
                .collect(),
        }
    };
    let columns = [
        column("id", "int", None),
        column("code", "varchar(10)", Some("Chinese_PRC_CI_AS")),
    ];
    let keys = [
        key("PK_t", true, "NONCLUSTERED", &[("id", false)]),
        key("UQ_t", false, "CLUSTERED", &[("code", true), ("id", false)]),
    ];

    assert_eq!(
        build_sqlserver_table_ddl("dbo", "t", &columns, &keys),
        "CREATE TABLE [dbo].[t] (\n  \
         [id] int NOT NULL,\n  \
         [code] varchar(10) COLLATE Chinese_PRC_CI_AS NOT NULL,\n  \
         CONSTRAINT [PK_t] PRIMARY KEY NONCLUSTERED ([id] ASC),\n  \
         CONSTRAINT [UQ_t] UNIQUE CLUSTERED ([code] DESC, [id] ASC)\n)"
    );
}

#[test]
fn sqlserver_check_ddl_keeps_trust_and_disabled_state() {
    let ddl = |trusted, disabled| {
        build_sqlserver_check_ddl(
            "dbo",
            &SqlServerCheckMeta {
                name: "CK]t".to_string(),
                table_name: "t".to_string(),
                definition: "([id]>(0))".to_string(),
                state: SqlServerConstraintState { disabled, trusted },
            },
        )
    };

    assert_eq!(
        ddl(true, false),
        "ALTER TABLE [dbo].[t] WITH CHECK ADD CONSTRAINT [CK]]t] CHECK ([id]>(0))"
    );
    let untrusted = "ALTER TABLE [dbo].[t] WITH NOCHECK ADD CONSTRAINT [CK]]t] CHECK ([id]>(0))";
    assert_eq!(ddl(false, false), untrusted);
    assert_eq!(
        ddl(false, true),
        format!("{untrusted};\nALTER TABLE [dbo].[t] NOCHECK CONSTRAINT [CK]]t]")
    );
}

#[test]
fn sqlserver_foreign_key_ddl_keeps_trust_and_disabled_state() {
    let ddl = |trusted, disabled| {
        build_sqlserver_foreign_key_ddl(
            "dbo",
            &SqlServerForeignKeyMeta {
                name: "FK_t".to_string(),
                table_name: "t".to_string(),
                referenced_schema: "ref".to_string(),
                referenced_table: "p".to_string(),
                delete_action: "SET_NULL".to_string(),
                update_action: "NO_ACTION".to_string(),
                state: SqlServerConstraintState { disabled, trusted },
                columns: vec![("p_id".to_string(), "id".to_string())],
            },
        )
    };

    let body = "ADD CONSTRAINT [FK_t] FOREIGN KEY ([p_id]) REFERENCES [ref].[p] ([id]) \
                ON DELETE SET NULL";
    assert_eq!(
        ddl(true, false),
        format!("ALTER TABLE [dbo].[t] WITH CHECK {body}")
    );
    let untrusted = format!("ALTER TABLE [dbo].[t] WITH NOCHECK {body}");
    assert_eq!(ddl(false, false), untrusted);
    assert_eq!(
        ddl(false, true),
        format!("{untrusted};\nALTER TABLE [dbo].[t] NOCHECK CONSTRAINT [FK_t]")
    );
}

#[test]
fn sqlserver_insert_literal_expr_quotes_values_by_type() {
    assert_eq!(
            sqlserver_insert_literal_expr("[name]", "nvarchar"),
            "CASE WHEN [name] IS NULL THEN N'NULL' ELSE CONCAT(N'N''', REPLACE(CONVERT(nvarchar(max), [name]) COLLATE Latin1_General_BIN2, N'''', N''''''), N'''') END"
        );
    assert_eq!(
            sqlserver_insert_literal_expr("[payload]", "varbinary"),
            "CASE WHEN [payload] IS NULL THEN N'NULL' ELSE CONCAT(N'0x', CONVERT(nvarchar(max), CONVERT(varbinary(max), [payload]), 2)) END"
        );
    assert_eq!(
            sqlserver_insert_literal_expr("[created_at]", "datetime2"),
            "CASE WHEN [created_at] IS NULL THEN N'NULL' ELSE CONCAT(N'N''', REPLACE(CONVERT(nvarchar(max), [created_at], 126) COLLATE Latin1_General_BIN2, N'''', N''''''), N'''') END"
        );
    assert_eq!(
        sqlserver_insert_literal_expr("[amount]", "bigint"),
        "CASE WHEN [amount] IS NULL THEN N'NULL' ELSE CONVERT(nvarchar(max), [amount]) END"
    );
    assert_eq!(
        sqlserver_insert_literal_expr("[price]", "money"),
        "CASE WHEN [price] IS NULL THEN N'NULL' ELSE CONVERT(nvarchar(max), [price], 2) END"
    );
    assert_eq!(
        sqlserver_insert_literal_expr("[ratio]", "float"),
        "CASE WHEN [ratio] IS NULL THEN N'NULL' ELSE CONVERT(nvarchar(max), [ratio], 3) END"
    );
    assert_eq!(
        sqlserver_insert_literal_expr("[place]", "geography"),
        sqlserver_insert_literal_expr("[place]", "varbinary")
    );
    assert_eq!(
        sqlserver_insert_literal_expr("[other]", "sql_variant"),
        sqlserver_insert_literal_expr("[other]", "nvarchar"),
        "未列出的类型一律加引号"
    );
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
