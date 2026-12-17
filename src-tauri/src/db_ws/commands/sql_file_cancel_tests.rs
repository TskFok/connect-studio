use super::*;
use tauri::{Listener, Manager};

fn app() -> tauri::App<tauri::test::MockRuntime> {
    tauri::test::mock_builder()
        .manage(AppState::new())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap()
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
        "missing".into(),
        None,
        "missing.sql".into(),
        Some("early".into()),
    )
    .await
    .unwrap();
    assert!(result.cancelled);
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
        conn_id,
        None,
        script.to_string_lossy().into_owned(),
        Some("active".into()),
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
    assert_eq!(
        (
            result.statements_total,
            result.statements_ok,
            result.statements_failed
        ),
        (27, 24, 1)
    );
    assert_eq!(result.failures[0].statement_index, 2);
    let last = rx.try_recv().unwrap();
    assert_eq!(last, serde_json::json!({"current":25,"total":27}));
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

#[tokio::test]
async fn async_import_cancels_pending_statement_without_counting_it_or_running_next() {
    let registry = crate::db_ws::db::table_query::QueryRegistry::default();
    let guard = registry
        .register_with_message("import", Some("id"), "导入已中断")
        .unwrap();
    let statements = vec!["first".into(), "slow".into(), "skipped".into()];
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
    let result = run_import_statements(
        &statements,
        &guard.cancellation,
        &mut executor,
        |stmt, _| recorded.borrow_mut().push(stmt.to_owned()),
    );
    let result = tokio::time::timeout(std::time::Duration::from_secs(1), result)
        .await
        .unwrap();
    assert_eq!(result.unwrap_err(), "导入已中断");
    assert_eq!(executor.processed, ["first", "slow"]);
    assert_eq!(*recorded.borrow(), ["first"]);
}
