use super::*;
use crate::db_ws::db::sql_script::{split_sql_statements_for_dialect, SqlImportDialect};
use crate::db_ws::models::types::DatabaseType;

fn split_sqlserver_batches(sql: &str) -> Vec<String> {
    split_sql_statements_for_dialect(SqlImportDialect::SqlServer, sql)
}

#[test]
fn permission_denied_hint_in_message() {
    let e = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "test");
    let s = format_fs_err("创建导出文件失败", e);
    assert!(s.contains("权限"), "{}", s);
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
fn sqlserver_import_preview_detects_dangerous_go_batches() {
    let sql = "\
TRUNCATE TABLE [dbo].[users]\n\
GO\n\
SELECT N'TRUNCATE TABLE is only string data';\n\
GO\n\
DROP SCHEMA [old_schema]\n";

    let preview = preview_sql_file_dangerous_statements(SqlImportDialect::SqlServer, sql);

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

    let statements = split_sql_statements_for_dialect(SqlImportDialect::ClickHouse, sql);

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

    let preview = preview_sql_file_dangerous_statements(SqlImportDialect::ClickHouse, sql);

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
fn mysql_import_preview_looks_inside_custom_delimiter_batches() {
    let sql = "DELIMITER //\nSELECT 'DROP DATABASE a;'; DROP DATABASE b; TRUNCATE c//\nSELECT 1; SELECT 2//\n\
               DELIMITER ;\nTRUNCATE t;";

    let preview = preview_sql_file_dangerous_statements(SqlImportDialect::MySql, sql);

    assert_eq!(preview.statements_total, 3);
    let dangerous: Vec<_> = preview
        .dangerous_statements
        .iter()
        .map(|s| (s.statement_index, s.statement_preview.as_str()))
        .collect();
    assert_eq!(
        dangerous,
        [(1, "DROP DATABASE b"), (1, "TRUNCATE c"), (3, "TRUNCATE t")]
    );
    assert_eq!(preview.dangerous_statements_total, 3);
}

/// 与前端 `dangerousSql.test.ts` 共用用例，保证导入预检与 SQL 编辑器规则一致。
#[test]
fn import_preview_matches_shared_dangerous_sql_cases() {
    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        dialects: Vec<DatabaseType>,
        sql: String,
        dangerous: Vec<String>,
    }
    let cases: Vec<Case> = serde_json::from_str(include_str!(
        "../../../../../src/workspaces/db/__tests__/dangerousSqlCases.json"
    ))
    .unwrap();

    let mut mismatches = Vec::new();
    for case in &cases {
        for dialect in case.dialects.iter().copied().map(SqlImportDialect::from) {
            // MySQL 用例可含多个分号，用自定义分隔符保持为一条。
            let sql = if dialect == SqlImportDialect::MySql {
                format!("DELIMITER $$\n{}", case.sql)
            } else {
                case.sql.clone()
            };
            let preview = preview_sql_file_dangerous_statements(dialect, &sql);
            let actual: Vec<_> = preview
                .dangerous_statements
                .into_iter()
                .map(|s| s.statement_preview)
                .collect();
            if actual != case.dangerous
                || preview.dangerous_statements_total as usize != case.dangerous.len()
            {
                mismatches.push(format!("{dialect:?} {}: {actual:?}", case.name));
            }
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:#?}");
}

/// 与前端 `dangerousSql.test.ts` 共用用例：切分后仍能提示其中的高危语句。
#[test]
fn import_preview_matches_shared_split_cases() {
    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        dialects: Vec<DatabaseType>,
        sql: String,
        dangerous: Vec<String>,
    }
    let cases: Vec<Case> = serde_json::from_str(include_str!(
        "../../../../../src/workspaces/db/__tests__/splitSqlCases.json"
    ))
    .unwrap();
    for case in &cases {
        for dialect in case.dialects.iter().copied().map(SqlImportDialect::from) {
            let actual: Vec<_> = preview_sql_file_dangerous_statements(dialect, &case.sql)
                .dangerous_statements
                .into_iter()
                .map(|s| s.statement_preview)
                .collect();
            assert_eq!(actual, case.dangerous, "{dialect:?} {}", case.name);
        }
    }
}

#[test]
fn import_preview_keeps_statement_index_and_total_with_comments() {
    let sql =
        "SELECT 1;\n/* a; b */ DROP DATABASE x;\n-- DROP DATABASE y;\nSELECT 2;\n-- c\nTRUNCATE t;\n-- 完成\n";
    let preview = preview_sql_file_dangerous_statements(SqlImportDialect::MySql, sql);
    assert_eq!(preview.statements_total, 4);
    assert_eq!(preview.dangerous_statements_total, 2);
    let dangerous: Vec<_> = preview
        .dangerous_statements
        .iter()
        .map(|s| (s.statement_index, s.statement_preview.as_str()))
        .collect();
    assert_eq!(dangerous, [(2, "DROP DATABASE x"), (4, "TRUNCATE t")]);

    let sql = "SELECT 1\nGO\nPRINT 'x'; TRUNCATE TABLE a\nDROP SCHEMA s\nGO 2\nSELECT 2\n";
    let preview = preview_sql_file_dangerous_statements(SqlImportDialect::SqlServer, sql);
    assert_eq!(preview.statements_total, 4);
    assert_eq!(preview.dangerous_statements_total, 4);
    let indexes: Vec<_> = preview
        .dangerous_statements
        .iter()
        .map(|s| s.statement_index)
        .collect();
    assert_eq!(indexes, [2, 2, 3, 3]);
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
