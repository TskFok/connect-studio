use super::clickhouse::*;
use super::mysql::{
    ensure_mysql_routines_exportable, export_column_expression, sort_mysql_views,
    write_mysql_stored_program,
};
use super::postgres::*;
use super::sqlserver::*;
use super::*;
use crate::db_ws::db::mysql_routines::MysqlStoredProgram;
use crate::db_ws::db::sql_script::{split_sql_statements_for_dialect, SqlImportDialect};
use crate::db_ws::db::sql_utils::sqlserver_id;
use std::collections::HashMap;

#[test]
fn mysql_views_follow_their_references() {
    let view =
        |name: &str, body: &str| (name.to_string(), format!("CREATE VIEW `{name}` AS {body}"));
    let sorted = sort_mysql_views(vec![
        view("a", "select `c`.`id` AS `z` from (`c` join `t`)"),
        view("b", "select 1 AS `z`"),
        view("c", "select `z`.`id` AS `a` from `z` `x`"),
        view(
            "z",
            "select 'it\\'s from `a`' AS `id`,`t`.`b` AS `b` from `t`",
        ),
    ]);
    let names: Vec<_> = sorted.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["z", "c", "a", "b"]);
}

#[test]
fn mysql_stored_programs_survive_import_splitting() {
    let trigger = "CREATE TRIGGER t_ai AFTER INSERT ON t FOR EACH ROW BEGIN\n  \
                   SET @a = ';;';\n  SET @b = 2;\nEND -- 结尾注释";
    let event = "CREATE EVENT e ON SCHEDULE EVERY 1 DAY DO DELETE FROM t";
    let procedure = "CREATE PROCEDURE `p`(IN n INT)\n    COMMENT 'a;b'\nBEGIN\n  \
                     SELECT ';;';\n  IF n > 0 THEN SELECT n; END IF;\nEND # 结尾注释";
    let mut script = Vec::new();
    for (kind, name, ddl) in [
        ("PROCEDURE", "p", procedure),
        ("TRIGGER", "t_ai", trigger),
        ("EVENT", "e", event),
    ] {
        let program = MysqlStoredProgram {
            ddl: ddl.to_string(),
            sql_mode: "ANSI_QUOTES,NO_AUTO_CREATE_USER,STRICT_ALL_TABLES".to_string(),
            time_zone: (kind == "EVENT").then(|| "Asia/Shanghai".to_string()),
        };
        write_mysql_stored_program(&mut script, "db", kind, name, &program).unwrap();
    }
    script.extend_from_slice(b"\nSET FOREIGN_KEY_CHECKS=1;\n");

    let mut expected = Vec::new();
    for (create, time_zone) in [
        (format!("/* procedure `p` */\n{procedure}"), None),
        (format!("/* trigger `t_ai` */\n{trigger}"), None),
        (
            format!("/* event `e` */\n{event}"),
            Some("SET time_zone = 'Asia/Shanghai'"),
        ),
    ] {
        expected.push("SET @saved_sql_mode = @@sql_mode".to_string());
        expected.push("SET sql_mode = 'ANSI_QUOTES,STRICT_ALL_TABLES'".to_string());
        if let Some(time_zone) = time_zone {
            expected.push("SET @saved_time_zone = @@time_zone".to_string());
            expected.push(time_zone.to_string());
        }
        expected.push(create);
        expected.push("SET sql_mode = @saved_sql_mode".to_string());
        if time_zone.is_some() {
            expected.push("SET time_zone = @saved_time_zone".to_string());
        }
    }
    expected.push("SET FOREIGN_KEY_CHECKS=1".to_string());
    assert_eq!(
        split_sql_statements_for_dialect(
            SqlImportDialect::MySql,
            std::str::from_utf8(&script).unwrap()
        ),
        expected
    );
}

#[test]
fn mysql_export_rejects_programs_the_importer_would_split_wrongly() {
    let write = |ddl: &str| {
        let program = MysqlStoredProgram {
            ddl: ddl.to_string(),
            sql_mode: "NO_BACKSLASH_ESCAPES".to_string(),
            time_zone: None,
        };
        write_mysql_stored_program(&mut Vec::new(), "db", "FUNCTION", "f", &program)
    };
    assert_eq!(
        write(r"CREATE FUNCTION f() RETURNS int RETURN 'C:\x'"),
        Ok(())
    );
    let error = write(r"CREATE FUNCTION f() RETURNS int RETURN 'C:\'").unwrap_err();
    assert!(error.contains("`f`"), "{error}");
}

#[test]
fn mysql_export_rejects_routine_kinds_it_cannot_write() {
    let routine = |kind: &str| (kind.to_string(), "r".to_string());
    let supported = [routine("FUNCTION"), routine("PROCEDURE")];
    assert_eq!(ensure_mysql_routines_exportable(&supported), Ok(()));
    let error = ensure_mysql_routines_exportable(&[routine("FUNCTION"), routine("PACKAGE BODY")]);
    assert!(error.unwrap_err().contains("PACKAGE BODY `r`"));
}

#[test]
fn mysql_export_reads_only_plain_float_columns_as_double() {
    for column_type in [
        "float",
        "FLOAT",
        "float unsigned",
        "float unsigned zerofill",
    ] {
        let expression = export_column_expression("a`b", column_type);
        assert_eq!(expression, "`a``b` * 1e0", "{column_type}");
    }
    for column_type in [
        "float(10,3)",
        "float(10,3) unsigned zerofill",
        "double",
        "double unsigned",
        "decimal(20,6)",
        "int(11)",
        "bigint unsigned",
        "varchar(20)",
        "enum('float ')",
        "",
    ] {
        let expression = export_column_expression("a`b", column_type);
        assert_eq!(expression, "`a``b`", "{column_type}");
    }
}

fn postgres_definition(key: (u32, u32), label: &str, ddl: &str) -> PgExportDefinition {
    PgExportDefinition {
        key,
        label: label.to_string(),
        ddl: ddl.to_string(),
        refresh: None,
    }
}

#[test]
fn postgres_export_script_orders_schema_objects_around_data() {
    let object = |name: &str, ddl: &str| PgExportObject {
        name: name.to_string(),
        ddl: ddl.to_string(),
    };
    let mut names = postgres_definition(
        (1259, 2),
        r#"view "names""#,
        r#"CREATE MATERIALIZED VIEW "names" AS SELECT name FROM users WITH NO DATA"#,
    );
    names.refresh = Some(r#"REFRESH MATERIALIZED VIEW "names""#.to_string());
    let metadata = PgExportMetadata {
        schema: "app".to_string(),
        definitions: vec![
            postgres_definition(
                (1259, 1),
                r#"table "users""#,
                r#"CREATE TABLE "users" ("id" integer PRIMARY KEY, "name" text)"#,
            ),
            postgres_definition(
                (1255, 1),
                "routine touch()",
                r#"CREATE FUNCTION "touch"() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END; $$"#,
            ),
            names,
        ],
        tables: vec![],
        view_count: 1,
        partitions: vec!["ALTER TABLE users ATTACH PARTITION users_a DEFAULT".to_string()],
        sequences: vec![],
        indexes: vec![object("i", r#"CREATE INDEX "i" ON "users" ("name")"#)],
        constraints: vec![object(
            "fk",
            r#"ALTER TABLE "users" ADD CONSTRAINT "fk" FOREIGN KEY ("id") REFERENCES "orgs" ("id")"#,
        )],
        triggers: vec![object(
            "t",
            r#"CREATE TRIGGER "t" BEFORE UPDATE ON "users" FOR EACH ROW EXECUTE FUNCTION touch()"#,
        )],
        comments: vec!["COMMENT ON TABLE users IS 'x'".to_string()],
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

    let mut position = 0;
    for expected in [
        r#"CREATE SCHEMA IF NOT EXISTS "app";"#,
        r#"SET search_path TO "app";"#,
        "SET check_function_bodies = false;",
        r#"/* table "users" */"#,
        r#"CREATE TABLE "users""#,
        r#"CREATE FUNCTION "touch"()"#,
        r#"CREATE MATERIALIZED VIEW "names""#,
        "RESET check_function_bodies;",
        "ATTACH PARTITION users_a",
        r#"INSERT INTO "users" ("id", "name") OVERRIDING SYSTEM VALUE VALUES (1, 'Ada'), (2, 'Bob');"#,
        r#"REFRESH MATERIALIZED VIEW "names";"#,
        r#"CREATE INDEX "i""#,
        r#"ADD CONSTRAINT "fk""#,
        r#"CREATE TRIGGER "t""#,
        "COMMENT ON TABLE users IS 'x';",
    ] {
        let found = script[position..].find(expected);
        position += found.unwrap_or_else(|| panic!("{expected} 缺失或顺序不对:\n{script}"));
    }
    assert!(!script.contains("FOREIGN_KEY_CHECKS"));
    assert!(!script.contains("SET NAMES"));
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
fn postgres_schema_qualifier_stripping_keeps_table_named_like_schema() {
    for (ddl, schema, expected) in [
        (
            r#"COMMENT ON COLUMN "My App"."My App".id"#,
            "My App",
            r#"COMMENT ON COLUMN "My App".id"#,
        ),
        (
            "COMMENT ON COLUMN app.app.id",
            "app",
            "COMMENT ON COLUMN app.id",
        ),
    ] {
        assert_eq!(strip_postgres_schema_qualifiers(ddl, schema), expected);
    }
}

#[test]
fn postgres_definitions_follow_the_objects_they_reference() {
    let sorted = |references: &[(u32, &[u32])]| -> Vec<u32> {
        let definitions = references
            .iter()
            .map(|(oid, _)| postgres_definition((1259, *oid), "", ""))
            .collect();
        let references = references.iter().map(|(oid, references)| {
            let references = references.iter().map(|oid| (1259, *oid)).collect();
            ((1259, *oid), references)
        });
        let sorted = sort_postgres_definitions(definitions, &references.collect());
        sorted.into_iter().map(|item| item.key.1).collect()
    };
    // 99 不在导出范围内。
    assert_eq!(
        sorted(&[(1, &[3, 99]), (2, &[]), (3, &[4]), (4, &[99])]),
        [4, 3, 1, 2]
    );
    // 循环引用时仍输出全部对象，且引用循环的对象排在循环之后。
    assert_eq!(sorted(&[(3, &[1]), (1, &[2]), (2, &[1])]), [2, 1, 3]);
}

#[test]
fn postgres_insert_data_query_batches_all_tables_once() {
    let tables = vec![
        PgExportTable {
            name: "users".to_string(),
            columns: vec!["id".to_string(), "name".to_string()],
            own_rows_only: false,
        },
        PgExportTable {
            name: "orders".to_string(),
            columns: vec!["id".to_string(), "user_id".to_string()],
            own_rows_only: true,
        },
    ];

    let sql = build_postgres_insert_batch_query("app", &tables, 100).expect("query");

    assert!(sql.contains("'users'::text AS table_name"));
    assert!(sql.contains("'orders'::text AS table_name"));
    assert!(sql.contains("FROM \"app\".\"users\" LIMIT 100"));
    assert!(sql.contains("FROM ONLY \"app\".\"orders\" LIMIT 100"));
    assert!(sql.contains("UNION ALL"));
    assert!(sql.contains("ORDER BY table_order"));
}

#[test]
fn sqlserver_export_script_includes_schema_objects_insert_data_and_go_batches() {
    let metadata = SqlServerExportMetadata {
            schema: "dbo".to_string(),
            tables: vec![SqlServerExportRelation {
                name: "users".to_string(),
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
            definitions: vec![
                SqlServerExportDefinition {
                    object_id: 1,
                    kind: SqlServerExportDefinitionKind::Table,
                    name: "users".to_string(),
                    ddl: "CREATE TABLE [dbo].[users] (\n  [id] int IDENTITY(1,1) NOT NULL,\n  [name] nvarchar(100) NULL,\n  CONSTRAINT [PK_users] PRIMARY KEY ([id])\n)"
                        .to_string(),
                },
                SqlServerExportDefinition {
                    object_id: 2,
                    kind: SqlServerExportDefinitionKind::Routine,
                    name: "touch_user".to_string(),
                    ddl: "CREATE PROCEDURE [dbo].[touch_user] AS SELECT 1".to_string(),
                },
                SqlServerExportDefinition {
                    object_id: 3,
                    kind: SqlServerExportDefinitionKind::View,
                    name: "active_users".to_string(),
                    ddl: "CREATE VIEW [dbo].[active_users] AS SELECT [id], [name] FROM [dbo].[users]"
                        .to_string(),
                },
            ],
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
            triggers: [("users_ai", false), ("users]off", true)]
                .map(|(name, disabled)| SqlServerExportTrigger {
                    name: name.to_string(),
                    parent_name: "users".to_string(),
                    ddl: format!(
                        "CREATE TRIGGER [dbo].{} ON [dbo].[users] AFTER INSERT AS BEGIN SELECT 1; END",
                        sqlserver_id(name)
                    ),
                    disabled,
                })
                .to_vec(),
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
    assert!(script.contains(
        "SELECT 1; END;\nGO\nDISABLE TRIGGER [dbo].[users]]off] ON [dbo].[users];\nGO\n"
    ));
    assert_eq!(script.matches("DISABLE TRIGGER").count(), 1);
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
fn sqlserver_definitions_follow_their_references() {
    let definition = |(object_id, name): (i32, &str)| SqlServerExportDefinition {
        object_id,
        kind: SqlServerExportDefinitionKind::View,
        name: name.to_string(),
        ddl: String::new(),
    };
    let definitions = [(1, "a"), (2, "b"), (3, "c"), (4, "x"), (5, "y"), (6, "z")];
    // 99 不在导出范围内；x 与 y 互相引用，仍要各输出一次。
    let references = HashMap::from([(1, vec![3, 99]), (3, vec![6]), (4, vec![5]), (5, vec![4])]);
    let sorted = sort_sqlserver_definitions(definitions.map(definition).to_vec(), &references);
    let names: Vec<_> = sorted.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["z", "c", "a", "b", "y", "x"]);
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
                data: ClickHouseExportData::Rows,
            }],
            views: vec![ClickHouseExportRelation {
                name: "events_view".to_string(),
                relation_kind: ClickHouseExportRelationKind::View,
                ddl: "CREATE VIEW `analytics`.`events_view` AS SELECT id FROM `analytics`.`events`"
                    .to_string(),
                data: ClickHouseExportData::None,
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

fn clickhouse_row(
    name: &str,
    uuid: &str,
    engine: &str,
    ddl: &str,
    as_select: &str,
) -> ClickHouseExportTableRow {
    let is_view = matches!(engine, "View" | "MaterializedView");
    ClickHouseExportTableRow {
        name: name.into(),
        object_type: if is_view { "VIEW" } else { "TABLE" }.into(),
        uuid: uuid.into(),
        engine: engine.into(),
        // 表函数建的表没有引擎定义。
        engine_full: if is_view || ddl.contains(") AS ") {
            ""
        } else {
            engine
        }
        .into(),
        create_table_query: ddl.into(),
        as_select: as_select.into(),
    }
}

fn clickhouse_data(metadata: &ClickHouseExportMetadata) -> Vec<(&str, ClickHouseExportData)> {
    metadata
        .tables
        .iter()
        .chain(&metadata.views)
        .map(|relation| (relation.name.as_str(), relation.data.clone()))
        .collect()
}

#[test]
fn clickhouse_materialized_views_own_the_rows_of_their_inner_tables() {
    use ClickHouseExportData::{None, Rows};
    let nil = "00000000-0000-0000-0000-000000000000";
    let view = |name, uuid, ddl| clickhouse_row(name, uuid, "MaterializedView", ddl, "");
    let table = |name| clickhouse_row(name, "t", "MergeTree", "CREATE TABLE", "");
    let metadata = build_clickhouse_export_metadata(
        "d",
        Option::None,
        vec![
            table(".inner.old"),
            table(".inner_id.u1"),
            table(".inner_id.gone"),
            table(".tmp.inner_id.u2"),
            table("src"),
            // 引用按名称整体匹配：`d.b2` 不是对 `d.b` 的引用。
            view("a", "u1", "CREATE ... FROM d.b2 JOIN `d`.`c\\`d`"),
            view("b", "u2", "CREATE ... TO d.src ... FROM d.a"),
            view("b2", "u3", "CREATE ... FROM d.src"),
            view("c`d", "u4", "CREATE ... FROM d.src"),
            view("old", nil, "CREATE ... FROM d.src"),
        ],
    );
    assert_eq!(
        clickhouse_data(&metadata),
        [
            // 找不到所属视图的内部表按普通表保留，不丢数据。
            (".inner_id.gone", Rows),
            ("src", Rows),
            ("b2", None),
            ("c`d", None),
            ("a", Rows),
            ("b", None),
            ("old", Rows),
        ]
    );
}

#[test]
fn clickhouse_proxy_tables_export_rows_only_when_chosen() {
    let rows = |engine| {
        vec![clickhouse_row(
            "t",
            "u",
            engine,
            "CREATE TABLE d.t (id Int8)",
            "",
        )]
    };
    let data = |table, rows| {
        let metadata = build_clickhouse_export_metadata("d", table, rows);
        metadata.tables[0].data.clone()
    };
    let structure = |engine: &str| ClickHouseExportData::StructureOnly(engine.into());
    let single = Some("t");
    for engine in ["Distributed", "Merge", "Buffer", "MySQL", "S3"] {
        assert_eq!(data(None, rows(engine)), structure(engine));
        assert_eq!(data(single, rows(engine)), ClickHouseExportData::Rows);
    }
    // 读取会消费消息，单表导出也不读。
    assert_eq!(data(None, rows("Kafka")), structure("Kafka"));
    assert_eq!(data(single, rows("Kafka")), structure("Kafka"));
    for engine in ["ReplicatedMergeTree", "Memory", "Log", "Join", "NewEngine"] {
        assert_eq!(data(None, rows(engine)), ClickHouseExportData::Rows);
    }
    let function = "CREATE TABLE d.t (`id` Int8) AS remote('h', 'd', 's')";
    let function = vec![clickhouse_row("t", "u", "StorageProxy", function, "")];
    assert_eq!(data(None, function), structure("StorageProxy"));
}

#[test]
fn clickhouse_refreshable_views_skip_the_refresh_on_creation() {
    let ddl = |name: &str, ddl: &str, select: &str| {
        let row = clickhouse_row(name, "u", "MaterializedView", ddl, select);
        let metadata = build_clickhouse_export_metadata("d", None, vec![row]);
        metadata.views[0].ddl.clone()
    };
    let select = "SELECT 1 AS id";
    for (name, before, after) in [
        (
            "r",
            "CREATE MATERIALIZED VIEW d.r REFRESH EVERY 1 HOUR (`id` UInt8) ENGINE = Log",
            " DEFINER = t SQL SECURITY DEFINER AS SELECT 1 AS id",
        ),
        (
            "r s",
            "CREATE MATERIALIZED VIEW d.`r s` REFRESH AFTER 1 HOUR APPEND TO d.t (`id` UInt8)",
            " AS (SELECT 1 AS id) COMMENT 'x AS y'",
        ),
    ] {
        assert_eq!(
            ddl(name, &format!("{before}{after}"), select),
            format!("{before} EMPTY{after}")
        );
    }
    let plain =
        "CREATE MATERIALIZED VIEW d.r TO d.t (`id` UInt8 COMMENT ' REFRESH ') AS SELECT 1 AS id";
    assert_eq!(ddl("r", plain, select), plain);
}

#[test]
fn clickhouse_export_script_creates_views_after_the_rows_they_would_copy() {
    let ddl = |name: &str| format!("CREATE {name}");
    let relation = |name: &str, relation_kind, data| ClickHouseExportRelation {
        name: name.into(),
        relation_kind,
        ddl: ddl(name),
        data,
    };
    use ClickHouseExportRelationKind::{Table, View};
    let metadata = ClickHouseExportMetadata {
        database: "d".into(),
        tables: vec![
            relation(
                "dist",
                Table,
                ClickHouseExportData::StructureOnly("Distributed".into()),
            ),
            relation("src", Table, ClickHouseExportData::Rows),
        ],
        views: vec![
            relation("mv", View, ClickHouseExportData::Rows),
            relation("chained", View, ClickHouseExportData::None),
        ],
    };
    let blocks = ["src", "mv"].map(|table| ClickHouseExportDataBlock {
        table: table.into(),
        rows_sql: "(1)".into(),
        row_count: 1,
    });
    let script = |include_data| {
        let token = QueryCancellation::default();
        build_clickhouse_export_script(&metadata, &blocks, include_data, 100, &token).unwrap()
    };
    let with_data = script(true);
    let positions: Vec<_> = [
        "CREATE dist;",
        "CREATE src;",
        "INSERT INTO `d`.`src`",
        "CREATE mv;",
        "INSERT INTO `d`.`mv`",
        "CREATE chained;",
    ]
    .iter()
    .map(|part| {
        with_data
            .find(part)
            .unwrap_or_else(|| panic!("{part}\n{with_data}"))
    })
    .collect();
    assert!(positions.is_sorted(), "{with_data}");
    assert!(
        with_data.contains("`dist` 的 Distributed 引擎"),
        "{with_data}"
    );
    assert!(!script(false).contains("INSERT INTO"));
}
