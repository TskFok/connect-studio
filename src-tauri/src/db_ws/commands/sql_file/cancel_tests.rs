use super::*;
use crate::db_ws::db::sql_script::StreamedSqlStatement;
use crate::db_ws::AppState;
use crate::local_paths::LocalPathGrants;
use std::path::Path;
use tauri::State;
use tauri::{Listener, Manager};

fn app() -> tauri::App<tauri::test::MockRuntime> {
    tauri::test::mock_builder()
        .manage(AppState::new())
        .manage(LocalPathGrants::default())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap()
}

/// 模拟用户经打开对话框选择该文件。
fn read_grant<'a>(
    app: &'a tauri::App<tauri::test::MockRuntime>,
    path: &Path,
) -> State<'a, LocalPathGrants> {
    let grants = app.state::<LocalPathGrants>();
    grants.grant_read_file(path).unwrap();
    grants
}

/// 模拟用户经保存对话框选择该路径（一次性授权）。
fn save_grant<'a>(
    app: &'a tauri::App<tauri::test::MockRuntime>,
    path: &Path,
) -> State<'a, LocalPathGrants> {
    let grants = app.state::<LocalPathGrants>();
    grants.grant_save_file(path).unwrap();
    grants
}

async fn connect_sqlite(state: &AppState, path: &Path) -> String {
    drop(rusqlite::Connection::open(path).unwrap());
    let config = serde_json::from_value(serde_json::json!({
        "database_type": "sqlite", "sqlite_path": path,
        "name": "sqlite", "host": "", "port": 0, "username": ""
    }))
    .unwrap();
    state
        .connection_manager
        .lock()
        .await
        .connect(config)
        .await
        .unwrap()
}

#[tokio::test]
async fn pending_import_skips_file_and_does_not_cancel_export_with_same_id() {
    let app = app();
    let state = app.state::<AppState>();
    assert!(cancel_sql_import(state.clone(), "early".into())
        .await
        .unwrap());
    let result = import_sql_file(
        app.handle().clone(),
        state.clone(),
        app.state::<LocalPathGrants>(),
        "missing".into(),
        None,
        "missing.sql".into(),
        Some("early".into()),
        None,
    )
    .await
    .unwrap();
    assert!(result.cancelled);
    assert!(!result.rolled_back);
    assert_eq!(result.statements_total, 0);
    assert!(!cancel_sql_import(state.clone(), "early".into())
        .await
        .unwrap());
    assert!(cancel_sql_export(state.clone(), "early".into())
        .await
        .unwrap());
    assert!(!cancel_sql_export(state, "early".into()).await.unwrap());
}

#[tokio::test]
async fn sqlite_import_interrupt_keeps_completed_counts_failures_and_final_progress() {
    let app = app();
    let state = app.state::<AppState>();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let conn_id = connect_sqlite(&state, &path).await;
    let script = dir.path().join("import.sql");
    std::fs::write(
        &script,
        format!(
            "CREATE TABLE items(id INTEGER); INSERT INTO missing VALUES (1); {}
        WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 1000000000)
        SELECT sum(x) FROM n; INSERT INTO items VALUES (42);",
            "SELECT 1;".repeat(23)
        ),
    )
    .unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.listen("sql-import-progress", move |event| {
        let progress: serde_json::Value = serde_json::from_str(event.payload()).unwrap();
        tx.send(progress).unwrap();
    });
    let import = import_sql_file(
        app.handle().clone(),
        state.clone(),
        read_grant(&app, &script),
        conn_id,
        None,
        script.to_string_lossy().into_owned(),
        Some("active".into()),
        None,
    );
    let cancel = async {
        while let Some(progress) = rx.recv().await {
            if progress["current"] == 25 {
                break;
            }
        }
        // 第 25 条的进度事件证明前面的成功、失败均已入账，后续长查询不会自然结束。
        assert!(cancel_sql_import(state.clone(), "active".into())
            .await
            .unwrap());
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(import, cancel)
    })
    .await
    .unwrap();
    let result = result.unwrap();
    assert!(result.cancelled);
    assert!(result.stopped_before_eof);
    assert_eq!(
        (
            result.statements_total,
            result.statements_ok,
            result.statements_failed
        ),
        (25, 24, 1)
    );
    assert_eq!(result.failures[0].statement_index, 2);
    let last = rx.try_recv().unwrap();
    assert_eq!(last["current"], 25);
    assert_eq!(last["total"], 0);
    assert!(last["bytes_read"].as_u64().unwrap() > 0);
    assert!(last["bytes_total"].as_u64().unwrap() >= last["bytes_read"].as_u64().unwrap());
    let db = rusqlite::Connection::open(path).unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM items", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
    assert!(!cancel_sql_import(state, "active".into()).await.unwrap());
}

#[tokio::test]
async fn sqlite_export_cancellation_keeps_old_target_and_removes_staging_file() {
    let app = app();
    let state = app.state::<AppState>();
    let dir = tempfile::tempdir().unwrap();
    let conn_id = connect_sqlite(&state, &dir.path().join("db.sqlite")).await;
    let targets = tempfile::tempdir().unwrap();
    let path = targets.path().join("out.sql");
    std::fs::write(&path, "original").unwrap();
    let registry = state.running_sql_files.clone();
    app.once("sql-export-progress", move |_| {
        assert!(registry.cancel("export", "database"));
    });
    let result = export_database_to_file(
        app.handle().clone(),
        state.clone(),
        save_grant(&app, &path),
        conn_id.clone(),
        "main".into(),
        path.to_string_lossy().into_owned(),
        true,
        100,
        Some("database".into()),
        None,
    )
    .await;
    assert_eq!(result.unwrap_err(), "导出已取消");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
    assert_eq!(std::fs::read_dir(targets.path()).unwrap().count(), 1);
    assert!(!cancel_sql_export(state.clone(), "database".into())
        .await
        .unwrap());

    let fresh = targets.path().join("table.sql");
    assert!(cancel_sql_export(state.clone(), "table".into())
        .await
        .unwrap());
    let result = export_database_to_file(
        app.handle().clone(),
        state.clone(),
        save_grant(&app, &fresh),
        conn_id.clone(),
        "main".into(),
        fresh.to_string_lossy().into_owned(),
        false,
        100,
        Some("table".into()),
        Some("items".into()),
    )
    .await;
    assert_eq!(result.unwrap_err(), "导出已取消");
    assert!(!fresh.exists());

    export_database_to_file(
        app.handle().clone(),
        state.clone(),
        save_grant(&app, &path),
        conn_id,
        "main".into(),
        path.to_string_lossy().into_owned(),
        false,
        100,
        Some("success".into()),
        None,
    )
    .await
    .unwrap();
    assert_ne!(std::fs::read_to_string(&path).unwrap(), "original");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[tokio::test]
async fn sqlite_single_table_cancel_after_flush_does_not_publish_file() {
    let app = app();
    let state = app.state::<AppState>();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db.sqlite");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("CREATE TABLE items(id INTEGER); INSERT INTO items VALUES (1);")
        .unwrap();
    let conn_id = connect_sqlite(&state, &db).await;
    let targets = tempfile::tempdir().unwrap();
    let path = targets.path().join("items.sql");
    let registry = state.running_sql_files.clone();
    app.listen("sql-export-progress", move |event| {
        let progress: serde_json::Value = serde_json::from_str(event.payload()).unwrap();
        if progress["current"] == progress["total"] {
            assert!(registry.cancel("export", "after-flush"));
        }
    });
    let result = export_database_to_file(
        app.handle().clone(),
        state.clone(),
        save_grant(&app, &path),
        conn_id,
        "main".into(),
        path.to_string_lossy().into_owned(),
        true,
        100,
        Some("after-flush".into()),
        Some("items".into()),
    )
    .await;
    assert_eq!(result.unwrap_err(), "导出已取消");
    assert_eq!(std::fs::read_dir(targets.path()).unwrap().count(), 0);
}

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
        &guard.cancellation,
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

#[tokio::test]
async fn sqlite_transactional_import_commits_all_on_success() {
    let app = app();
    let state = app.state::<AppState>();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let conn_id = connect_sqlite(&state, &path).await;
    let script = dir.path().join("tx_ok.sql");
    std::fs::write(
        &script,
        "CREATE TABLE items(id INTEGER PRIMARY KEY); INSERT INTO items VALUES (1); INSERT INTO items VALUES (2);",
    )
    .unwrap();

    let result = import_sql_file(
        app.handle().clone(),
        state.clone(),
        read_grant(&app, &script),
        conn_id,
        None,
        script.to_string_lossy().into_owned(),
        Some("tx-ok".into()),
        Some(true),
    )
    .await
    .unwrap();

    assert!(!result.cancelled);
    assert!(!result.rolled_back);
    assert_eq!(result.rollback_error, None);
    assert_eq!(
        (
            result.statements_total,
            result.statements_ok,
            result.statements_failed
        ),
        (3, 3, 0)
    );
    let db = rusqlite::Connection::open(path).unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM items", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 2);
}

#[tokio::test]
async fn sqlite_transactional_import_rolls_back_all_on_statement_failure() {
    let app = app();
    let state = app.state::<AppState>();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let conn_id = connect_sqlite(&state, &path).await;
    let script = dir.path().join("tx_fail.sql");
    std::fs::write(
        &script,
        "CREATE TABLE items(id INTEGER PRIMARY KEY); INSERT INTO items VALUES (1); INSERT INTO missing VALUES (2); INSERT INTO items VALUES (3);",
    )
    .unwrap();

    let result = import_sql_file(
        app.handle().clone(),
        state.clone(),
        read_grant(&app, &script),
        conn_id.clone(),
        None,
        script.to_string_lossy().into_owned(),
        Some("tx-fail".into()),
        Some(true),
    )
    .await
    .unwrap();

    assert!(!result.cancelled);
    assert!(result.rolled_back);
    assert!(result.stopped_before_eof);
    assert_eq!(result.rollback_error, None);
    assert_eq!(
        (
            result.statements_total,
            result.statements_ok,
            result.statements_failed
        ),
        (3, 2, 1)
    );
    assert_eq!(result.failures.len(), 1);
    assert_eq!(result.failures[0].statement_index, 3);

    let db = rusqlite::Connection::open(&path).unwrap();
    let table_exists: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='items'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(table_exists, 0, "失败后应整体回滚，连同此前 DDL 一并撤销");

    // 池内连接应恢复 autocommit，可继续执行后续事务导入。
    let follow_up = dir.path().join("follow_up.sql");
    std::fs::write(&follow_up, "CREATE TABLE ok_after(id INTEGER);").unwrap();
    let second = import_sql_file(
        app.handle().clone(),
        state,
        read_grant(&app, &follow_up),
        conn_id,
        None,
        follow_up.to_string_lossy().into_owned(),
        Some("tx-after-fail".into()),
        Some(true),
    )
    .await
    .unwrap();
    assert!(!second.rolled_back);
    assert_eq!(second.statements_ok, 1);
}

#[tokio::test]
async fn sqlite_transactional_import_rolls_back_all_on_interrupt() {
    let app = app();
    let state = app.state::<AppState>();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let conn_id = connect_sqlite(&state, &path).await;
    let script = dir.path().join("tx_cancel.sql");
    std::fs::write(
        &script,
        format!(
            "CREATE TABLE items(id INTEGER); INSERT INTO items VALUES (1); {}
        WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 1000000000)
        SELECT sum(x) FROM n; INSERT INTO items VALUES (42);",
            "SELECT 1;".repeat(23)
        ),
    )
    .unwrap();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.listen("sql-import-progress", move |event| {
        let progress: serde_json::Value = serde_json::from_str(event.payload()).unwrap();
        tx.send(progress).unwrap();
    });

    let import = import_sql_file(
        app.handle().clone(),
        state.clone(),
        read_grant(&app, &script),
        conn_id.clone(),
        None,
        script.to_string_lossy().into_owned(),
        Some("tx-active".into()),
        Some(true),
    );
    let cancel = async {
        while let Some(progress) = rx.recv().await {
            if progress["current"] == 25 {
                break;
            }
        }
        assert!(cancel_sql_import(state.clone(), "tx-active".into())
            .await
            .unwrap());
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(import, cancel)
    })
    .await
    .unwrap();
    let result = result.unwrap();

    assert!(result.cancelled);
    assert!(result.rolled_back);
    assert!(result.stopped_before_eof);
    assert_eq!(result.rollback_error, None);
    assert_eq!(
        (
            result.statements_total,
            result.statements_ok,
            result.statements_failed
        ),
        (25, 25, 0)
    );

    let db = rusqlite::Connection::open(&path).unwrap();
    let table_exists: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='items'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        table_exists, 0,
        "中断后应整体回滚，已执行的 DDL 和 INSERT 不得保留"
    );

    // 回滚后连接池连接仍可正常复用。
    let follow_up = dir.path().join("after_cancel.sql");
    std::fs::write(&follow_up, "CREATE TABLE recovered(id INTEGER);").unwrap();
    let second = import_sql_file(
        app.handle().clone(),
        state,
        read_grant(&app, &follow_up),
        conn_id,
        None,
        follow_up.to_string_lossy().into_owned(),
        Some("tx-after-cancel".into()),
        Some(true),
    )
    .await
    .unwrap();
    assert!(!second.cancelled);
    assert!(!second.rolled_back);
    assert_eq!(second.statements_ok, 1);
}

#[tokio::test]
async fn sqlite_transactional_import_rejects_explicit_transaction_statements() {
    let app = app();
    let state = app.state::<AppState>();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let conn_id = connect_sqlite(&state, &path).await;
    let script = dir.path().join("exported.sql");
    std::fs::write(
        &script,
        "PRAGMA foreign_keys=OFF;\nBEGIN TRANSACTION;\nCREATE TABLE items(id INTEGER);\nCOMMIT;\n",
    )
    .unwrap();

    let err = import_sql_file(
        app.handle().clone(),
        state,
        read_grant(&app, &script),
        conn_id,
        None,
        script.to_string_lossy().into_owned(),
        Some("tx-explicit".into()),
        Some(true),
    )
    .await
    .unwrap_err();
    assert!(err.contains("显式事务控制语句"));
    assert!(err.contains("第 2 条"));

    let db = rusqlite::Connection::open(path).unwrap();
    let table_exists: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='items'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(table_exists, 0);
}

#[test]
fn explicit_transaction_statement_detection_handles_dialects_and_avoids_false_positives() {
    // 应识别的显式事务控制语句
    assert!(is_explicit_transaction_statement(
        "sqlite",
        "BEGIN TRANSACTION"
    ));
    assert!(is_explicit_transaction_statement(
        "sqlite",
        "-- comment\nBEGIN IMMEDIATE"
    ));
    assert!(is_explicit_transaction_statement(
        "postgres",
        "/* c */ BEGIN"
    ));
    assert!(is_explicit_transaction_statement(
        "postgres",
        "START TRANSACTION"
    ));
    assert!(is_explicit_transaction_statement(
        "postgres",
        "END TRANSACTION"
    ));
    assert!(is_explicit_transaction_statement("postgres", "COMMIT"));
    assert!(is_explicit_transaction_statement("postgres", "ROLLBACK"));
    assert!(is_explicit_transaction_statement(
        "mysql",
        "START TRANSACTION"
    ));
    assert!(is_explicit_transaction_statement(
        "mysql",
        "SET autocommit = 1"
    ));
    assert!(is_explicit_transaction_statement(
        "mysql",
        "SET SESSION autocommit = 0"
    ));
    assert!(is_explicit_transaction_statement(
        "mysql",
        "SET @@autocommit = 1"
    ));
    assert!(is_explicit_transaction_statement(
        "sqlserver",
        "INSERT INTO t VALUES (1);\nBEGIN TRAN;\nINSERT INTO t VALUES (2);"
    ));
    assert!(is_explicit_transaction_statement(
        "sqlserver",
        "INSERT INTO t VALUES (1)\nCOMMIT TRANSACTION"
    ));

    // 不应误判的正常语句
    assert!(!is_explicit_transaction_statement(
        "sqlite",
        "CREATE TRIGGER t AFTER INSERT ON items BEGIN INSERT INTO log VALUES (1); END"
    ));
    assert!(!is_explicit_transaction_statement(
        "postgres",
        "CREATE FUNCTION f() RETURNS trigger AS $$ BEGIN RETURN NEW; END; $$ LANGUAGE plpgsql"
    ));
    assert!(!is_explicit_transaction_statement(
        "postgres",
        "DO $$ BEGIN INSERT INTO items VALUES (1); END $$"
    ));
    assert!(!is_explicit_transaction_statement(
        "postgres",
        "SAVEPOINT sp1"
    ));
    assert!(!is_explicit_transaction_statement(
        "postgres",
        "ROLLBACK TO SAVEPOINT sp1"
    ));
    assert!(!is_explicit_transaction_statement(
        "postgres",
        "ROLLBACK TRANSACTION TO sp1"
    ));
    assert!(!is_explicit_transaction_statement(
        "mysql",
        "SET NAMES utf8mb4"
    ));
    assert!(!is_explicit_transaction_statement(
        "mysql",
        "SET FOREIGN_KEY_CHECKS = 0"
    ));
    assert!(!is_explicit_transaction_statement(
        "sqlserver",
        "IF EXISTS (SELECT 1) BEGIN INSERT INTO t VALUES ('COMMIT'); END"
    ));
    assert!(!is_explicit_transaction_statement(
        "sqlserver",
        "BEGIN TRY INSERT INTO t VALUES (1); END TRY BEGIN CATCH SELECT 1; END CATCH"
    ));
    assert!(!is_explicit_transaction_statement(
        "sqlserver",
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
    let token = gate.token.clone();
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
        "postgres",
        &mut source,
        &token,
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
    let token = gate.token.clone();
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
        "postgres",
        &mut source,
        &token,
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
    let token = gate.token.clone();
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
        "postgres",
        &mut source,
        &token,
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
    let token = gate.token.clone();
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
        "postgres",
        &mut source,
        &token,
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
    let token = gate.token.clone();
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
            "postgres",
            &mut source,
            &token,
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
    let token = gate.token.clone();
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
        "postgres",
        &mut source,
        &token,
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
    let token = gate.token.clone();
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
        "postgres",
        &mut source,
        &token,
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
    let token = gate.token.clone();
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
        "postgres",
        &mut source,
        &token,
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

#[tokio::test]
async fn sqlite_streaming_import_starts_executing_before_reading_corrupt_tail() {
    let app = app();
    let state = app.state::<AppState>();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let conn_id = connect_sqlite(&state, &path).await;
    let script = dir.path().join("stream_tail_corrupt.sql");

    // 前 25 条正常执行，第 26 条进入长查询并在此中断；文件尾部 256 KB 之后放置非法 UTF-8 字节。
    // 若一次性读入整文件，会在第一条执行前就报 UTF-8 错误；流式读取则可立即执行前 25 条并提前中断。
    let mut content = format!(
        "CREATE TABLE items(id INTEGER); INSERT INTO items VALUES (1); {}\n\
        WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 1000000000)\n\
        SELECT sum(x) FROM n;\n",
        "SELECT 1;".repeat(23)
    )
    .into_bytes();
    content.extend(std::iter::repeat_n(b' ', 256 * 1024));
    content.extend_from_slice(&[0xFF, 0xFE, 0xFD]);
    std::fs::write(&script, &content).unwrap();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    app.listen("sql-import-progress", move |event| {
        let progress: serde_json::Value = serde_json::from_str(event.payload()).unwrap();
        tx.send(progress).unwrap();
    });

    let import = import_sql_file(
        app.handle().clone(),
        state.clone(),
        read_grant(&app, &script),
        conn_id,
        None,
        script.to_string_lossy().into_owned(),
        Some("stream-early".into()),
        None,
    );
    let cancel = async {
        while let Some(progress) = rx.recv().await {
            if progress["current"] == 25 {
                break;
            }
        }
        assert!(cancel_sql_import(state.clone(), "stream-early".into())
            .await
            .unwrap());
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(import, cancel)
    })
    .await
    .unwrap();
    let result = result.unwrap();
    assert!(result.cancelled);
    assert!(result.stopped_before_eof);
    assert_eq!(result.statements_ok, 25);
    assert_eq!(result.statements_failed, 0);

    let db = rusqlite::Connection::open(path).unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM items", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1, "边读边执行应在触及尾部损坏数据前完成前面语句");
}

#[tokio::test]
async fn sqlite_transactional_streaming_import_rolls_back_on_mid_file_invalid_utf8() {
    let app = app();
    let state = app.state::<AppState>();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let conn_id = connect_sqlite(&state, &path).await;
    let script = dir.path().join("tx_corrupt_mid.sql");

    let mut content = b"CREATE TABLE items(id INTEGER); INSERT INTO items VALUES (1);\n".to_vec();
    content.extend(std::iter::repeat_n(b' ', 128 * 1024));
    content.extend_from_slice(&[0xFF, 0xFE]);
    std::fs::write(&script, &content).unwrap();

    let err = import_sql_file(
        app.handle().clone(),
        state.clone(),
        read_grant(&app, &script),
        conn_id.clone(),
        None,
        script.to_string_lossy().into_owned(),
        Some("tx-utf8".into()),
        Some(true),
    )
    .await
    .unwrap_err();
    assert!(err.contains("文件不是有效 UTF-8 文本"), "{err}");
    assert!(err.contains("已回滚"), "{err}");

    let db = rusqlite::Connection::open(&path).unwrap();
    let table_exists: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='items'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(table_exists, 0, "流式读取中途遇到非法 UTF-8 应回滚整个事务");

    // 连接池中的连接应可继续执行后续导入。
    let follow_up = dir.path().join("ok.sql");
    std::fs::write(&follow_up, "CREATE TABLE ok_after_utf8(id INTEGER);").unwrap();
    let second = import_sql_file(
        app.handle().clone(),
        state,
        read_grant(&app, &follow_up),
        conn_id,
        None,
        follow_up.to_string_lossy().into_owned(),
        Some("tx-utf8-followup".into()),
        Some(true),
    )
    .await
    .unwrap();
    assert!(!second.stopped_before_eof);
    assert_eq!(second.statements_total, 1);
    assert_eq!(second.statements_ok, 1);
}

#[tokio::test]
async fn preview_sql_file_import_streams_file_with_bom_and_detects_dangerous_statements() {
    let app = app();
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("preview_stream.sql");
    let mut content = String::from("\u{FEFF}CREATE TABLE items(id INTEGER);\n");
    for i in 0..1000 {
        content.push_str(&format!("INSERT INTO items VALUES ({i});\n"));
    }
    content.push_str("TRUNCATE TABLE items;\nDROP DATABASE legacy;\n");
    std::fs::write(&script, content).unwrap();

    let preview = preview_sql_file_import(
        read_grant(&app, &script),
        Some("mysql".to_string()),
        script.to_string_lossy().into_owned(),
    )
    .await
    .unwrap();
    assert_eq!(preview.statements_total, 1003);
    assert_eq!(preview.dangerous_statements_total, 2);
    assert_eq!(preview.dangerous_statements[0].statement_index, 1002);
    assert_eq!(
        preview.dangerous_statements[0].statement_preview,
        "TRUNCATE TABLE items"
    );
    assert_eq!(preview.dangerous_statements[1].statement_index, 1003);
}

#[tokio::test]
async fn sql_file_commands_reject_paths_not_chosen_in_rust_dialogs() {
    let app = app();
    let state = app.state::<AppState>();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db.sqlite");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("CREATE TABLE items(id INTEGER);")
        .unwrap();
    let conn_id = connect_sqlite(&state, &db).await;
    let script = dir.path().join("script.sql");
    std::fs::write(&script, "INSERT INTO items VALUES (1);").unwrap();
    let script_arg = script.to_string_lossy().into_owned();

    let preview =
        preview_sql_file_import(app.state(), Some("sqlite".into()), script_arg.clone()).await;
    assert!(preview.unwrap_err().contains("未授权读取"));
    let import = import_sql_file(
        app.handle().clone(),
        state.clone(),
        app.state(),
        conn_id.clone(),
        None,
        script_arg,
        Some("ungranted-import".into()),
        None,
    )
    .await;
    assert!(import.unwrap_err().contains("未授权读取"));

    let target = dir.path().join("out.sql");
    let export = |grants| {
        export_database_to_file(
            app.handle().clone(),
            state.clone(),
            grants,
            conn_id.clone(),
            "main".into(),
            target.to_string_lossy().into_owned(),
            false,
            100,
            None,
            None,
        )
    };
    assert!(export(app.state())
        .await
        .unwrap_err()
        .contains("未授权写入"));
    assert!(!target.exists());
    // 保存授权只能使用一次。
    export(save_grant(&app, &target)).await.unwrap();
    assert!(target.exists());
    assert!(export(app.state())
        .await
        .unwrap_err()
        .contains("未授权写入"));
}
