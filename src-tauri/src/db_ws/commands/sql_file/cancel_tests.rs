use super::*;
use crate::db_ws::models::types::DatabaseType;
use crate::db_ws::AppState;
use crate::shared::local_paths::LocalPathGrants;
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
        Some(DatabaseType::MySql),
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
async fn preview_without_database_type_uses_mysql_rules() {
    let app = app();
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("preview_default.sql");
    // 只有 MySQL 把 `#` 之后的内容当作注释，其余引擎会在注释里的分号处切开。
    std::fs::write(&script, "# note; DROP DATABASE legacy;\nSELECT 1;").unwrap();
    for (database_type, statements_total, dangerous) in [
        (None, 1, 0),
        (Some(DatabaseType::MySql), 1, 0),
        (Some(DatabaseType::Sqlite), 3, 1),
    ] {
        let preview = preview_sql_file_import(
            read_grant(&app, &script),
            database_type,
            script.to_string_lossy().into_owned(),
        )
        .await
        .unwrap();
        assert_eq!(preview.statements_total, statements_total);
        assert_eq!(preview.dangerous_statements_total, dangerous);
    }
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
        preview_sql_file_import(app.state(), Some(DatabaseType::Sqlite), script_arg.clone()).await;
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
