use super::runner::{
    run_import_statements, run_transactional_import_statements, AsyncStatementSource,
    ImportExecutor, TransactionalImportExecutor,
};
use super::statements::{
    is_explicit_transaction_statement, transaction_controls, TransactionControl,
};
use super::*;

struct VecStatementSource {
    items: std::collections::VecDeque<Result<StreamedSqlStatement, String>>,
}

impl VecStatementSource {
    fn from_sqls(sqls: Vec<&str>) -> Self {
        let mut offset = 0u64;
        let items = sqls
            .into_iter()
            .map(|sql| {
                offset += sql.len() as u64 + 1;
                Ok(StreamedSqlStatement {
                    sql: sql.to_string(),
                    bytes_consumed: offset,
                })
            })
            .collect();
        Self { items }
    }
}

impl AsyncStatementSource for VecStatementSource {
    async fn next_statement(&mut self) -> Result<Option<StreamedSqlStatement>, String> {
        match self.items.pop_front() {
            Some(Ok(stmt)) => Ok(Some(stmt)),
            Some(Err(err)) => Err(err),
            None => Ok(None),
        }
    }
}

#[tokio::test]
async fn async_import_cancels_pending_statement_without_counting_it_or_running_next() {
    let registry = crate::db_ws::db::table_query::QueryRegistry::default();
    let guard = registry
        .register_with_message("import", Some("id"), "导入已中断")
        .unwrap();
    let gate = CommitGate::new(guard);
    let mut source = VecStatementSource::from_sqls(vec!["first", "slow", "skipped"]);
    struct SlowExecutor {
        processed: Vec<String>,
        registry: crate::db_ws::db::table_query::QueryRegistry,
    }
    impl ImportExecutor for SlowExecutor {
        async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
            self.processed.push(stmt.to_owned());
            if stmt == "slow" {
                assert!(self.registry.cancel("import", "id"));
                return std::future::pending().await;
            }
            Ok(())
        }
    }
    let mut executor = SlowExecutor {
        processed: Vec::new(),
        registry,
    };
    let recorded = std::cell::RefCell::new(Vec::new());
    let eof = std::cell::Cell::new(false);
    let result = run_import_statements(
        &mut source,
        &gate,
        &mut executor,
        |stmt, _| recorded.borrow_mut().push(stmt.sql.clone()),
        || eof.set(true),
    );
    let result = tokio::time::timeout(std::time::Duration::from_secs(1), result)
        .await
        .unwrap();
    assert_eq!(result.unwrap_err(), "导入已中断");
    assert!(!eof.get());
    assert_eq!(executor.processed, ["first", "slow"]);
    assert_eq!(*recorded.borrow(), ["first"]);
}

#[test]
fn mysql_explicit_transaction_detection_looks_inside_custom_delimiter_batches() {
    for batch in [
        "INSERT INTO t VALUES (';'); COMMIT",
        "SELECT 1; -- c\nSTART TRANSACTION; SELECT 2",
        "SELECT 1; SET autocommit = 1;",
    ] {
        assert!(
            is_explicit_transaction_statement(SqlImportDialect::MySql, batch),
            "{batch}"
        );
    }
    for batch in [
        "INSERT INTO t VALUES ('; COMMIT'); SELECT 2",
        "/* t */ CREATE DEFINER=`root`@`%` TRIGGER t_ai AFTER INSERT ON t FOR EACH ROW \
         BEGIN SET @a = 1; SET @b = 2; END",
        "CREATE DEFINER=root@localhost PROCEDURE p() BEGIN START TRANSACTION; COMMIT; END",
        "/*!50003 CREATE*/ /*!50106 EVENT e ON SCHEDULE EVERY 1 DAY DO BEGIN SELECT 1; END */",
    ] {
        assert!(
            !is_explicit_transaction_statement(SqlImportDialect::MySql, batch),
            "{batch}"
        );
    }
}

#[test]
fn postgres_explicit_transaction_detection_covers_every_way_to_end_a_transaction() {
    for sql in [
        "ABORT",
        "abort work",
        "END AND CHAIN",
        "PREPARE TRANSACTION 'x'",
        "COMMIT PREPARED 'x'",
        "/* a /* b */ c */ COMMIT",
    ] {
        assert!(
            is_explicit_transaction_statement(SqlImportDialect::Postgres, sql),
            "{sql}"
        );
    }
    for sql in [
        "PREPARE p AS SELECT 1",
        "PREPARE transaction_report AS SELECT 1",
        "/* a /* b */ COMMIT */ SELECT 1",
        "RELEASE SAVEPOINT s",
    ] {
        assert!(
            !is_explicit_transaction_statement(SqlImportDialect::Postgres, sql),
            "{sql}"
        );
    }
}

#[test]
fn transaction_controls_follow_each_dialect() {
    use SqlImportDialect::{MySql, Postgres};
    use TransactionControl::*;
    let commit = Some(Commit { chain: false });
    let rollback = Some(Rollback { chain: false });
    for (dialect, sql, expected) in [
        (
            Postgres,
            "/* c */ begin isolation level serializable",
            Some(Begin),
        ),
        (Postgres, "START TRANSACTION", Some(Begin)),
        (Postgres, "END", commit),
        (Postgres, "COMMIT AND CHAIN", Some(Commit { chain: true })),
        (Postgres, "COMMIT WORK AND NO CHAIN", commit),
        (Postgres, "PREPARE TRANSACTION 'x'", commit),
        (Postgres, "COMMIT PREPARED 'x'", None),
        (Postgres, "PREPARE p AS SELECT 1", None),
        (Postgres, "ABORT", rollback),
        (
            Postgres,
            "ROLLBACK TRANSACTION AND CHAIN",
            Some(Rollback { chain: true }),
        ),
        (
            Postgres,
            "ROLLBACK TO SAVEPOINT a",
            Some(RollbackToSavepoint),
        ),
        (Postgres, "SAVEPOINT a", None),
        (MySql, "ROLLBACK WORK TO a", Some(RollbackToSavepoint)),
        (MySql, "BEGIN NOT ATOMIC SELECT 1; END", None),
        (MySql, "START SLAVE", None),
    ] {
        assert_eq!(
            transaction_controls(dialect, sql).first(),
            Some(&expected),
            "{sql}"
        );
    }
    assert_eq!(
        transaction_controls(
            MySql,
            "SELECT 1; COMMIT; BEGIN; INSERT INTO t VALUES ('; COMMIT')"
        ),
        [None, commit, Some(Begin), None]
    );
}

#[test]
fn explicit_transaction_statement_detection_handles_dialects_and_avoids_false_positives() {
    // 应识别的显式事务控制语句
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::Sqlite,
        "BEGIN TRANSACTION"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::Sqlite,
        "-- comment\nBEGIN IMMEDIATE"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::Postgres,
        "/* c */ BEGIN"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::Postgres,
        "START TRANSACTION"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::Postgres,
        "END TRANSACTION"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::Postgres,
        "COMMIT"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::Postgres,
        "ROLLBACK"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::MySql,
        "START TRANSACTION"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::MySql,
        "SET autocommit = 1"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::MySql,
        "SET SESSION autocommit = 0"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::MySql,
        "SET @@autocommit = 1"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::SqlServer,
        "INSERT INTO t VALUES (1);\nBEGIN TRAN;\nINSERT INTO t VALUES (2);"
    ));
    assert!(is_explicit_transaction_statement(
        SqlImportDialect::SqlServer,
        "INSERT INTO t VALUES (1)\nCOMMIT TRANSACTION"
    ));

    // 不应误判的正常语句
    assert!(!is_explicit_transaction_statement(
        SqlImportDialect::Sqlite,
        "CREATE TRIGGER t AFTER INSERT ON items BEGIN INSERT INTO log VALUES (1); END"
    ));
    assert!(!is_explicit_transaction_statement(
        SqlImportDialect::Postgres,
        "CREATE FUNCTION f() RETURNS trigger AS $$ BEGIN RETURN NEW; END; $$ LANGUAGE plpgsql"
    ));
    assert!(!is_explicit_transaction_statement(
        SqlImportDialect::Postgres,
        "DO $$ BEGIN INSERT INTO items VALUES (1); END $$"
    ));
    assert!(!is_explicit_transaction_statement(
        SqlImportDialect::Postgres,
        "SAVEPOINT sp1"
    ));
    assert!(!is_explicit_transaction_statement(
        SqlImportDialect::Postgres,
        "ROLLBACK TO SAVEPOINT sp1"
    ));
    assert!(!is_explicit_transaction_statement(
        SqlImportDialect::Postgres,
        "ROLLBACK TRANSACTION TO sp1"
    ));
    assert!(!is_explicit_transaction_statement(
        SqlImportDialect::MySql,
        "SET NAMES utf8mb4"
    ));
    assert!(!is_explicit_transaction_statement(
        SqlImportDialect::MySql,
        "SET FOREIGN_KEY_CHECKS = 0"
    ));
    assert!(!is_explicit_transaction_statement(
        SqlImportDialect::SqlServer,
        "IF EXISTS (SELECT 1) BEGIN INSERT INTO t VALUES ('COMMIT'); END"
    ));
    assert!(!is_explicit_transaction_statement(
        SqlImportDialect::SqlServer,
        "BEGIN TRY INSERT INTO t VALUES (1); END TRY BEGIN CATCH SELECT 1; END CATCH"
    ));
    assert!(!is_explicit_transaction_statement(
        SqlImportDialect::SqlServer,
        "CREATE OR ALTER PROCEDURE dbo.p AS BEGIN BEGIN TRAN; INSERT INTO t VALUES (1); COMMIT TRAN; END"
    ));
}

struct MockTxExecutor {
    events: Vec<String>,
    fail_on: Option<&'static str>,
    cancel_on: Option<&'static str>,
    cancel_after: Option<&'static str>,
    fail_rollback: bool,
    registry: crate::db_ws::db::table_query::QueryRegistry,
}

impl ImportExecutor for MockTxExecutor {
    async fn run_statement(&mut self, stmt: &str) -> Result<(), String> {
        self.events.push(format!("run:{stmt}"));
        if self.cancel_on == Some(stmt) {
            assert!(self.registry.cancel("import", "id"));
            return std::future::pending().await;
        }
        if self.cancel_after == Some(stmt) {
            assert!(self.registry.cancel("import", "id"));
            return Ok(());
        }
        if self.fail_on == Some(stmt) {
            return Err(format!("boom:{stmt}"));
        }
        Ok(())
    }
}

impl TransactionalImportExecutor for MockTxExecutor {
    async fn begin_transaction(&mut self) -> Result<(), String> {
        self.events.push("begin".into());
        Ok(())
    }

    async fn commit_transaction(&mut self) -> Result<(), String> {
        self.events.push("commit".into());
        Ok(())
    }

    async fn rollback_transaction(&mut self) -> Result<(), String> {
        self.events.push("rollback".into());
        if self.fail_rollback {
            Err("rollback failed".into())
        } else {
            Ok(())
        }
    }
}

#[tokio::test]
async fn async_transactional_import_commits_when_all_statements_succeed() {
    let registry = crate::db_ws::db::table_query::QueryRegistry::default();
    let guard = registry
        .register_with_message("import", Some("id"), "导入已中断")
        .unwrap();
    let gate = CommitGate::new(guard);
    let mut executor = MockTxExecutor {
        events: Vec::new(),
        fail_on: None,
        cancel_on: None,
        cancel_after: None,
        fail_rollback: false,
        registry: registry.clone(),
    };
    let mut source = VecStatementSource::from_sqls(vec!["s1", "s2"]);
    let recorded = std::cell::RefCell::new(Vec::new());
    let eof = std::cell::Cell::new(false);
    let outcome = run_transactional_import_statements(
        SqlImportDialect::Postgres,
        &mut source,
        &gate,
        &mut executor,
        |stmt, r| recorded.borrow_mut().push((stmt.sql.clone(), r.is_ok())),
        || eof.set(true),
    )
    .await
    .unwrap();
    assert_eq!(outcome, TxRunOutcome::Committed);
    assert!(eof.get());
    assert_eq!(executor.events, ["begin", "run:s1", "run:s2", "commit"]);
    assert_eq!(
        *recorded.borrow(),
        vec![("s1".into(), true), ("s2".into(), true)]
    );
    assert!(!registry.cancel("import", "id"));
}

#[tokio::test]
async fn async_transactional_import_stops_and_rolls_back_on_statement_failure() {
    let registry = crate::db_ws::db::table_query::QueryRegistry::default();
    let guard = registry
        .register_with_message("import", Some("id"), "导入已中断")
        .unwrap();
    let gate = CommitGate::new(guard);
    let mut executor = MockTxExecutor {
        events: Vec::new(),
        fail_on: Some("s2"),
        cancel_on: None,
        cancel_after: None,
        fail_rollback: false,
        registry,
    };
    let mut source = VecStatementSource::from_sqls(vec!["s1", "s2", "s3"]);
    let recorded = std::cell::RefCell::new(Vec::new());
    let eof = std::cell::Cell::new(false);
    let outcome = run_transactional_import_statements(
        SqlImportDialect::Postgres,
        &mut source,
        &gate,
        &mut executor,
        |stmt, r| recorded.borrow_mut().push((stmt.sql.clone(), r.is_ok())),
        || eof.set(true),
    )
    .await
    .unwrap();
    assert_eq!(outcome, TxRunOutcome::RolledBackOnError);
    assert!(!eof.get());
    assert_eq!(executor.events, ["begin", "run:s1", "run:s2", "rollback"]);
    assert_eq!(
        *recorded.borrow(),
        vec![("s1".into(), true), ("s2".into(), false)]
    );
}

#[tokio::test]
async fn async_transactional_import_rolls_back_when_cancelled_between_statements() {
    let registry = crate::db_ws::db::table_query::QueryRegistry::default();
    let guard = registry
        .register_with_message("import", Some("id"), "导入已中断")
        .unwrap();
    let gate = CommitGate::new(guard);
    let mut executor = MockTxExecutor {
        events: Vec::new(),
        fail_on: None,
        cancel_on: None,
        cancel_after: None,
        fail_rollback: false,
        registry: registry.clone(),
    };
    let mut source = VecStatementSource::from_sqls(vec!["s1", "s2"]);
    let recorded = std::cell::RefCell::new(Vec::new());
    let outcome = run_transactional_import_statements(
        SqlImportDialect::Postgres,
        &mut source,
        &gate,
        &mut executor,
        |stmt, r| {
            recorded.borrow_mut().push((stmt.sql.clone(), r.is_ok()));
            if stmt.sql == "s1" {
                assert!(registry.cancel("import", "id"));
            }
        },
        || {},
    )
    .await
    .unwrap();
    assert_eq!(outcome, TxRunOutcome::RolledBackOnCancel);
    assert_eq!(executor.events, ["begin", "run:s1", "rollback"]);
    assert_eq!(*recorded.borrow(), vec![("s1".into(), true)]);
}

#[tokio::test]
async fn async_transactional_import_rolls_back_when_cancelled_right_before_commit() {
    let registry = crate::db_ws::db::table_query::QueryRegistry::default();
    let guard = registry
        .register_with_message("import", Some("id"), "导入已中断")
        .unwrap();
    let gate = CommitGate::new(guard);
    let mut executor = MockTxExecutor {
        events: Vec::new(),
        fail_on: None,
        cancel_on: None,
        cancel_after: None,
        fail_rollback: false,
        registry: registry.clone(),
    };
    let mut source = VecStatementSource::from_sqls(vec!["s1"]);
    let eof = std::cell::Cell::new(false);
    let outcome = run_transactional_import_statements(
        SqlImportDialect::Postgres,
        &mut source,
        &gate,
        &mut executor,
        |_, _| {
            assert!(registry.cancel("import", "id"));
        },
        || eof.set(true),
    )
    .await
    .unwrap();
    assert_eq!(outcome, TxRunOutcome::RolledBackOnCancel);
    assert_eq!(executor.events, ["begin", "run:s1", "rollback"]);
}

#[tokio::test]
async fn async_transactional_import_marks_in_flight_cancel_without_reusing_stream() {
    let registry = crate::db_ws::db::table_query::QueryRegistry::default();
    let guard = registry
        .register_with_message("import", Some("id"), "导入已中断")
        .unwrap();
    let gate = CommitGate::new(guard);
    let mut executor = MockTxExecutor {
        events: Vec::new(),
        fail_on: None,
        cancel_on: Some("slow"),
        cancel_after: None,
        fail_rollback: false,
        registry,
    };
    let mut source = VecStatementSource::from_sqls(vec!["s1", "slow", "skipped"]);
    let recorded = std::cell::RefCell::new(Vec::new());
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        run_transactional_import_statements(
            SqlImportDialect::Postgres,
            &mut source,
            &gate,
            &mut executor,
            |stmt, _| recorded.borrow_mut().push(stmt.sql.clone()),
            || {},
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(outcome, TxRunOutcome::InterruptedInFlight);
    assert_eq!(executor.events, ["begin", "run:s1", "run:slow"]);
    assert_eq!(*recorded.borrow(), ["s1"]);
}

#[tokio::test]
async fn async_transactional_import_reports_rollback_failure() {
    let registry = crate::db_ws::db::table_query::QueryRegistry::default();
    let guard = registry
        .register_with_message("import", Some("id"), "导入已中断")
        .unwrap();
    let gate = CommitGate::new(guard);
    let mut executor = MockTxExecutor {
        events: Vec::new(),
        fail_on: Some("s2"),
        cancel_on: None,
        cancel_after: None,
        fail_rollback: true,
        registry,
    };
    let mut source = VecStatementSource::from_sqls(vec!["s1", "s2", "s3"]);
    let outcome = run_transactional_import_statements(
        SqlImportDialect::Postgres,
        &mut source,
        &gate,
        &mut executor,
        |_, _| {},
        || {},
    )
    .await
    .unwrap();
    assert_eq!(
        outcome,
        TxRunOutcome::RollbackFailed {
            cancelled: false,
            error: "rollback failed".into(),
        }
    );
    assert_eq!(executor.events, ["begin", "run:s1", "run:s2", "rollback"]);
}

#[tokio::test]
async fn async_transactional_streaming_import_rolls_back_on_explicit_tx_and_stream_error() {
    let registry = crate::db_ws::db::table_query::QueryRegistry::default();
    let guard = registry
        .register_with_message("import", Some("tx-mid"), "导入已中断")
        .unwrap();
    let gate = CommitGate::new(guard);
    let mut executor = MockTxExecutor {
        events: Vec::new(),
        fail_on: None,
        cancel_on: None,
        cancel_after: None,
        fail_rollback: false,
        registry: registry.clone(),
    };
    let mut source = VecStatementSource::from_sqls(vec!["INSERT INTO t VALUES (1)", "COMMIT"]);
    let outcome = run_transactional_import_statements(
        SqlImportDialect::Postgres,
        &mut source,
        &gate,
        &mut executor,
        |_, _| {},
        || {},
    )
    .await
    .unwrap();
    match outcome {
        TxRunOutcome::AbortedRolledBack(msg) => {
            assert!(msg.contains("显式事务控制语句"), "{msg}");
            assert!(msg.contains("第 2 条"), "{msg}");
        }
        other => panic!("expected AbortedRolledBack, got {other:?}"),
    }
    assert_eq!(
        executor.events,
        ["begin", "run:INSERT INTO t VALUES (1)", "rollback"]
    );

    let guard = registry
        .register_with_message("import", Some("stream-err"), "导入已中断")
        .unwrap();
    let gate = CommitGate::new(guard);
    let mut executor = MockTxExecutor {
        events: Vec::new(),
        fail_on: None,
        cancel_on: None,
        cancel_after: None,
        fail_rollback: false,
        registry,
    };
    let mut source = VecStatementSource {
        items: std::collections::VecDeque::from([
            Ok(StreamedSqlStatement {
                sql: "INSERT INTO t VALUES (1)".into(),
                bytes_consumed: 25,
            }),
            Err("文件不是有效 UTF-8 文本".into()),
        ]),
    };
    let outcome = run_transactional_import_statements(
        SqlImportDialect::Postgres,
        &mut source,
        &gate,
        &mut executor,
        |_, _| {},
        || {},
    )
    .await
    .unwrap();
    match outcome {
        TxRunOutcome::AbortedRolledBack(msg) => {
            assert!(msg.contains("文件不是有效 UTF-8 文本"), "{msg}");
            assert!(msg.contains("已回滚"), "{msg}");
        }
        other => panic!("expected AbortedRolledBack, got {other:?}"),
    }
    assert_eq!(
        executor.events,
        ["begin", "run:INSERT INTO t VALUES (1)", "rollback"]
    );
}
