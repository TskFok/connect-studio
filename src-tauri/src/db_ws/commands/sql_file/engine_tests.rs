//! 各引擎的导入导出：通过真实的命令验证脚本内容、统计、进度、事务、取消和只读防护。

use super::*;
use crate::db_ws::db::clickhouse::build_clickhouse_client;
use crate::db_ws::db::connection::{ActiveConnection, DatabasePoolHandle};
use crate::db_ws::models::types::{
    ConnectionConfig, ExportSqlFileResult, ImportSqlFileResult, SqlExecuteResult,
};
use crate::db_ws::AppState;
use crate::shared::local_paths::LocalPathGrants;
use parking_lot::Mutex;
use serde_json::{json, Value as JsonValue};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::test::MockRuntime;
use tauri::{Listener, Manager, State};

const READ_ONLY_ERROR: &str = "当前连接为只读模式，不允许执行写操作";
const CLICKHOUSE_TRANSACTION_ERROR: &str =
    "ClickHouse 不支持整体事务回滚，请取消勾选「失败或中断时整体回滚」后重试。";

struct Fixture {
    app: tauri::App<MockRuntime>,
    id: String,
    dir: tempfile::TempDir,
    events: Arc<Mutex<Vec<(&'static str, JsonValue)>>>,
}

struct Exported {
    result: ExportSqlFileResult,
    script: String,
    /// 每个进度事件的 `(current, total)`。
    progress: Vec<(u64, u64)>,
}

impl Fixture {
    fn new() -> Self {
        let app = tauri::test::mock_builder()
            .manage(AppState::new())
            .manage(LocalPathGrants::default())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        for name in ["sql-import-progress", "sql-export-progress"] {
            let events = events.clone();
            app.listen(name, move |event| {
                let payload = serde_json::from_str(event.payload()).unwrap();
                events.lock().push((name, payload));
            });
        }
        Self {
            app,
            id: String::new(),
            dir: tempfile::tempdir().unwrap(),
            events,
        }
    }

    async fn connect(config: JsonValue) -> Self {
        let mut fixture = Self::new();
        let config: ConnectionConfig = serde_json::from_value(config).unwrap();
        let state = fixture.state();
        let connected = state.connection_manager.lock().await.connect(config).await;
        fixture.id = connected.unwrap();
        fixture
    }

    fn state(&self) -> State<'_, AppState> {
        self.app.state()
    }

    async fn exec(&self, sql: &str) -> SqlExecuteResult {
        let adapter = self
            .state()
            .connection_manager
            .lock()
            .await
            .get_adapter_and_touch(&self.id)
            .unwrap();
        let result = adapter.execute_sql(None, sql, false, None).await;
        result.unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    /// 第一列的全部值，统一成文本。
    async fn column(&self, sql: &str) -> Vec<String> {
        let rows = self.exec(sql).await.rows.unwrap();
        rows.iter()
            .map(|row| match &row[0] {
                JsonValue::String(text) => text.clone(),
                value => value.to_string(),
            })
            .collect()
    }

    async fn export(
        &self,
        database: &str,
        table: Option<&str>,
        include_data: bool,
        max_rows: u32,
        export_id: Option<&str>,
    ) -> Result<Exported, String> {
        let targets = tempfile::tempdir().unwrap();
        let path = targets.path().join("out.sql");
        let grants = self.app.state::<LocalPathGrants>();
        grants.grant_save_file(&path).unwrap();
        self.events.lock().clear();
        let result = export_database_to_file(
            self.app.handle().clone(),
            self.state(),
            grants,
            self.id.clone(),
            database.into(),
            path.to_string_lossy().into_owned(),
            include_data,
            max_rows,
            export_id.map(Into::into),
            table.map(Into::into),
        )
        .await;
        let files = std::fs::read_dir(targets.path()).unwrap().count();
        match result {
            Ok(result) => {
                assert_eq!(files, 1, "只留下目标文件");
                assert!(result.file_path.ends_with("out.sql"));
                Ok(Exported {
                    result,
                    script: std::fs::read_to_string(&path).unwrap(),
                    progress: self.export_progress(),
                })
            }
            Err(error) => {
                assert_eq!(files, 0, "失败后不留下目标文件和临时文件");
                Err(error)
            }
        }
    }

    fn export_progress(&self) -> Vec<(u64, u64)> {
        let events = self.events.lock();
        let export = events
            .iter()
            .filter(|(name, _)| *name == "sql-export-progress");
        export
            .map(|(_, event)| {
                let number = |key: &str| event[key].as_u64().unwrap();
                (number("current"), number("total"))
            })
            .collect()
    }

    async fn import(
        &self,
        database: &str,
        script: &str,
        transactional: bool,
        import_id: &str,
    ) -> Result<ImportSqlFileResult, String> {
        let path = self.dir.path().join(format!("{import_id}.sql"));
        std::fs::write(&path, script).unwrap();
        let grants = self.app.state::<LocalPathGrants>();
        grants.grant_read_file(&path).unwrap();
        self.events.lock().clear();
        import_sql_file(
            self.app.handle().clone(),
            self.state(),
            grants,
            self.id.clone(),
            Some(database.into()),
            path.to_string_lossy().into_owned(),
            Some(import_id.into()),
            Some(transactional),
        )
        .await
    }

    /// 导入一个未经对话框授权的文件：先失败的检查决定返回的错误。
    async fn import_ungranted(&self, transactional: bool) -> String {
        let path = self.dir.path().join("ungranted.sql");
        std::fs::write(&path, "SELECT 1;").unwrap();
        let result = import_sql_file(
            self.app.handle().clone(),
            self.state(),
            self.app.state(),
            self.id.clone(),
            None,
            path.to_string_lossy().into_owned(),
            None,
            Some(transactional),
        );
        result.await.unwrap_err()
    }
}

async fn eventually(what: &str, condition: impl AsyncFn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition().await {
        assert!(Instant::now() < deadline, "等待超时：{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

struct Engine {
    kind: &'static str,
    /// 测试独占的库；PostgreSQL 与 SQL Server 为 schema。
    database: &'static str,
    drop: &'static [&'static str],
    create: &'static [&'static str],
    whole: Whole,
    /// 单表导出 `parent` 的进度；MySQL 单表导出不上报进度。
    table_progress: &'static [(u64, u64)],
    missing_table_error: &'static str,
    separator: &'static str,
    items: &'static str,
    /// 导入脚本中的表名；除 SQL Server 与 SQLite 外依赖导入前切换到目标库。
    import_items: &'static str,
    server: Option<Server>,
}

struct Whole {
    /// 表、视图、例程、触发器、事件。
    counts: [u32; 5],
    progress: &'static [(u64, u64)],
    contains: &'static [&'static str],
}

/// 只有服务器型数据库才需要确认取消已到达服务器。
struct Server {
    /// 统计正在执行、内容包含 `{}` 的其他会话的语句。
    running: &'static str,
    slow: &'static str,
    /// `slow` 语句的特征片段。
    slow_marker: &'static str,
    transactions: Option<Transactions>,
    round_trip: RoundTrip,
}

/// 导出后重新导入空库，内容与源库一致。SQL 中的 `{}` 替换为源库或目标库的名称。
struct RoundTrip {
    /// 在 `Engine::create` 之外补充的对象，其中 `types` 表同时用于单表导出。
    create: &'static [&'static str],
    target: &'static str,
    /// `Engine::drop` 删除源库和目标库之后，准备空的目标库。
    create_target: &'static [&'static str],
    /// 导出或导入之后执行，验证触发器等对象可用。
    exercise: &'static [&'static str],
    /// `types` 表的内容，单表导入后也要一致。
    table: &'static [&'static str],
    whole: &'static [&'static str],
}

struct Transactions {
    /// 锁住 `parent` 并保持，使导出停在服务器上；前面几条之后接 `slow`。
    lock: &'static [&'static str],
    /// 被锁阻塞的导出语句的特征片段。
    blocked_marker: &'static str,
    /// 归还连接池的会话不得留在事务中。
    session_clean: (&'static str, &'static str),
}

impl Engine {
    async fn prepare(&self, live: &Fixture) {
        for sql in self.drop.iter().chain(self.create) {
            live.exec(sql).await;
        }
    }

    async fn cleanup(&self, live: &Fixture) {
        for sql in self.drop {
            live.exec(sql).await;
        }
    }

    fn script(&self, statements: &[&str]) -> String {
        statements
            .iter()
            .map(|statement| format!("{statement}{}", self.separator))
            .collect()
    }

    fn insert(&self, id: u32) -> String {
        format!("INSERT INTO {} VALUES ({id})", self.import_items)
    }

    async fn ids(&self, live: &Fixture) -> Vec<String> {
        live.column(&format!("SELECT id FROM {} ORDER BY id", self.items))
            .await
    }

    async fn assert_export(&self, live: &Fixture) {
        let counts = |exported: &Exported| {
            let result = &exported.result;
            [
                result.tables_exported,
                result.views_exported,
                result.routines_exported,
                result.triggers_exported,
                result.events_exported,
            ]
        };
        let whole = live
            .export(self.database, None, true, 100, None)
            .await
            .unwrap();
        assert_eq!(counts(&whole), self.whole.counts, "{}", self.kind);
        assert_eq!(whole.result.insert_rows, 4);
        assert_eq!(whole.progress, self.whole.progress, "{}", self.kind);
        for part in self.whole.contains {
            assert!(whole.script.contains(part), "{part}\n{}", whole.script);
        }

        let structure = live
            .export(self.database, None, false, 100, None)
            .await
            .unwrap();
        assert_eq!(counts(&structure), self.whole.counts);
        assert_eq!(structure.result.insert_rows, 0);
        assert!(!structure.script.contains("INSERT INTO"));
        assert!(structure.script.contains("child"));

        let table = live
            .export(self.database, Some("parent"), true, 100, None)
            .await
            .unwrap();
        assert_eq!(counts(&table), [1, 0, 0, 0, 0]);
        assert_eq!(table.result.insert_rows, 3);
        assert_eq!(table.progress, self.table_progress, "{}", self.kind);
        assert!(table.script.contains("INSERT INTO"));
        assert!(!table.script.contains("child"), "{}", table.script);
        let capped = live
            .export(self.database, Some("parent"), true, 2, None)
            .await;
        assert_eq!(capped.unwrap().result.insert_rows, 2);
        let capped = live
            .export(self.database, None, true, 1, None)
            .await
            .unwrap();
        assert_eq!(capped.result.insert_rows, 2, "上限按表计算");

        let missing = live
            .export(self.database, Some("missing"), true, 100, None)
            .await;
        let missing = missing.map(|_| ()).unwrap_err();
        assert!(missing.contains(self.missing_table_error), "{missing}");

        // 第一个进度事件在元数据之后、数据之前。
        let registry = live.state().running_sql_files.clone();
        let id = "cancel-on-progress";
        live.app.once("sql-export-progress", move |_| {
            assert!(registry.cancel("export", id));
        });
        let cancelled = live.export(self.database, None, true, 100, Some(id)).await;
        assert_eq!(cancelled.map(|_| ()).unwrap_err(), "导出已取消");
        let again = live
            .export(self.database, None, true, 100, None)
            .await
            .unwrap();
        assert_eq!(again.script, whole.script, "取消后仍可导出");
    }

    async fn running(&self, live: &Fixture, server: &Server, marker: &str) -> bool {
        let sql = server.running.replace("{}", marker);
        live.column(&sql).await != ["0"]
    }

    /// 导出语句被表锁阻塞时取消：命令及时返回，服务器上的语句也终止。
    async fn assert_blocked_export_cancel(&self, live: &Fixture, server: &Server) {
        let Some(transactions) = &server.transactions else {
            return;
        };
        let mut lock = transactions.lock.to_vec();
        lock.push(server.slow);
        let lock = self.script(&lock);
        let locker = live.import(self.database, &lock, false, "locker");
        let blocked = async {
            eventually("持有表锁", async || {
                self.running(live, server, server.slow_marker).await
            })
            .await;
            let started = Instant::now();
            let export = live.export(self.database, None, true, 100, Some("blocked"));
            let cancel = async {
                eventually("导出被阻塞", async || {
                    self.running(live, server, transactions.blocked_marker)
                        .await
                })
                .await;
                cancel_sql_export(live.state(), "blocked".into()).await
            };
            let (export, cancelled) = tokio::join!(export, cancel);
            assert_eq!(cancelled, Ok(true));
            assert_eq!(export.map(|_| ()).unwrap_err(), "导出已取消");
            eventually("服务器终止导出语句", async || {
                !self
                    .running(live, server, transactions.blocked_marker)
                    .await
            })
            .await;
            assert!(started.elapsed() < Duration::from_secs(15));
            assert!(
                self.running(live, server, server.slow_marker).await,
                "此时表锁仍在，说明导出语句不是自然结束的"
            );
            cancel_sql_import(live.state(), "locker".into()).await
        };
        let (locker, cancelled) = tokio::join!(locker, blocked);
        assert_eq!(cancelled, Ok(true));
        assert!(locker.unwrap().cancelled);
        let after = live
            .export(self.database, None, true, 100, None)
            .await
            .unwrap();
        assert_eq!(after.result.views_exported, 1, "连接池仍可使用");
    }

    async fn assert_import(&self, live: &Fixture, server: &Server) {
        let insert = |id| self.insert(id);
        let missing = "INSERT INTO sql_file_missing VALUES (1)";

        let script = self.script(&[&insert(1), missing, &insert(2)]);
        let partial = live
            .import(self.database, &script, false, "partial")
            .await
            .unwrap();
        assert_eq!((partial.statements_ok, partial.statements_failed), (2, 1));
        assert_eq!(partial.statements_total, 3);
        assert_eq!(partial.failures[0].statement_index, 2);
        assert_eq!(partial.failures[0].statement_preview, missing);
        assert!(!partial.failures[0].error.is_empty());
        assert!(!partial.cancelled && !partial.rolled_back && !partial.stopped_before_eof);
        assert_eq!(self.ids(live).await, ["1", "2"]);
        let progress = live.events.lock().clone();
        let size = script.len();
        let first = insert(1).len() + self.separator.len();
        assert_eq!(progress.len(), 4, "{progress:?}");
        assert_eq!(
            progress[0].1,
            json!({"current": 0, "total": 0, "bytes_read": 0})
        );
        assert_eq!(
            progress[1].1,
            json!({"current": 0, "total": 0, "bytes_read": 0, "bytes_total": size})
        );
        assert_eq!(progress[2].1["current"], 1);
        assert!(progress[2].1["bytes_read"].as_u64().unwrap() <= first as u64);
        assert_eq!(
            progress[3].1,
            json!({"current": 3, "total": 3, "bytes_read": size, "bytes_total": size})
        );

        let Some(transactions) = &server.transactions else {
            let script = self.script(&[&insert(3)]);
            let rejected = live.import(self.database, &script, true, "rejected").await;
            assert_eq!(rejected.unwrap_err(), CLICKHOUSE_TRANSACTION_ERROR);
            assert_eq!(self.ids(live).await, ["1", "2"]);
            self.assert_import_cancel(live, server, false).await;
            assert_eq!(self.ids(live).await, ["1", "2", "9"]);
            return;
        };

        let script = self.script(&[&insert(3), &insert(4)]);
        let committed = live
            .import(self.database, &script, true, "committed")
            .await
            .unwrap();
        assert_eq!(
            (committed.statements_ok, committed.statements_failed),
            (2, 0)
        );
        assert!(!committed.rolled_back && !committed.cancelled);
        let saved = ["1", "2", "3", "4"];
        assert_eq!(self.ids(live).await, saved);
        self.assert_clean_session(live, transactions).await;

        let script = self.script(&[&insert(5), missing, &insert(6)]);
        let failed = live
            .import(self.database, &script, true, "failed")
            .await
            .unwrap();
        assert!(failed.rolled_back && failed.stopped_before_eof && !failed.cancelled);
        assert_eq!(failed.rollback_error, None);
        assert_eq!((failed.statements_ok, failed.statements_failed), (1, 1));
        assert_eq!(self.ids(live).await, saved);
        self.assert_clean_session(live, transactions).await;

        let script = self.script(&["COMMIT", &insert(7)]);
        let first = live.import(self.database, &script, true, "explicit").await;
        let first = first.unwrap_err();
        assert!(first.contains("第 1 条：COMMIT），请移除"), "{first}");
        let script = self.script(&[&insert(7), "COMMIT", &insert(8)]);
        let middle = live.import(self.database, &script, true, "middle").await;
        let middle = middle.unwrap_err();
        assert!(
            middle.contains("第 2 条：COMMIT），已回滚此前已执行的语句"),
            "{middle}"
        );
        assert_eq!(self.ids(live).await, saved);
        self.assert_clean_session(live, transactions).await;

        self.assert_import_cancel(live, server, true).await;
        assert_eq!(self.ids(live).await, saved);
        self.assert_clean_session(live, transactions).await;
        self.assert_import_cancel(live, server, false).await;
        assert_eq!(self.ids(live).await, ["1", "2", "3", "4", "9"]);
        self.assert_clean_session(live, transactions).await;
    }

    /// 第二条语句在服务器上执行时中断，第三条不会执行。
    async fn assert_import_cancel(&self, live: &Fixture, server: &Server, transactional: bool) {
        let script = self.script(&[&self.insert(9), server.slow, &self.insert(10)]);
        let id = format!("interrupted-{transactional}");
        let started = Instant::now();
        let import = live.import(self.database, &script, transactional, &id);
        let cancel = async {
            eventually("慢语句开始执行", async || {
                self.running(live, server, server.slow_marker).await
            })
            .await;
            cancel_sql_import(live.state(), id.clone()).await
        };
        let (import, cancelled) = tokio::join!(import, cancel);
        assert_eq!(cancelled, Ok(true));
        let import = import.unwrap();
        assert!(started.elapsed() < Duration::from_secs(15));
        assert!(import.cancelled && import.stopped_before_eof);
        assert_eq!(import.rolled_back, transactional);
        assert_eq!((import.statements_ok, import.statements_failed), (1, 0));
        // ClickHouse 只断开 HTTP 请求，不终止服务器上的语句。
        if server.transactions.is_some() {
            eventually("服务器终止慢语句", async || {
                !self.running(live, server, server.slow_marker).await
            })
            .await;
        }
    }

    async fn assert_round_trip(&self, live: &Fixture, round_trip: &RoundTrip) {
        self.prepare(live).await;
        for sql in round_trip.create {
            live.exec(sql).await;
        }
        let whole = live.export(self.database, None, true, 100, None).await;
        let table = live
            .export(self.database, Some("types"), true, 100, None)
            .await;
        let (whole, table) = (whole.unwrap().script, table.unwrap().script);

        let contents = async |database: &str, queries: &[&str]| {
            let mut contents = Vec::new();
            for sql in queries {
                contents.push(live.column(&sql.replace("{}", database)).await);
            }
            contents
        };
        let exercise = async |database: &str| {
            for sql in round_trip.exercise {
                live.exec(&sql.replace("{}", database)).await;
            }
        };
        let import = async |script: &str, id: &str| {
            for sql in self.drop.iter().chain(round_trip.create_target) {
                live.exec(sql).await;
            }
            let result = live
                .import(round_trip.target, script, false, id)
                .await
                .unwrap();
            let failures: Vec<_> = result
                .failures
                .iter()
                .map(|failure| (&failure.statement_preview, &failure.error))
                .collect();
            assert_eq!(result.statements_failed, 0, "{failures:#?}\n{script}");
        };

        exercise(self.database).await;
        let expected_table = contents(self.database, round_trip.table).await;
        let expected_whole = contents(self.database, round_trip.whole).await;

        import(&whole, "whole-again").await;
        exercise(round_trip.target).await;
        let actual = contents(round_trip.target, round_trip.table).await;
        assert_eq!(actual, expected_table, "{whole}");
        let actual = contents(round_trip.target, round_trip.whole).await;
        assert_eq!(actual, expected_whole, "{whole}");

        import(&table, "table-again").await;
        let actual = contents(round_trip.target, round_trip.table).await;
        assert_eq!(actual, expected_table, "{table}");
    }

    async fn assert_clean_session(&self, live: &Fixture, transactions: &Transactions) {
        let (sql, expected) = transactions.session_clean;
        assert_eq!(live.column(sql).await, [expected], "{}", self.kind);
    }

    async fn assert_live(&self, url: &str) {
        let live = Fixture::connect(live_config(self.kind, url, false)).await;
        let server = self.server.as_ref().unwrap();
        self.prepare(&live).await;
        self.assert_export(&live).await;
        self.assert_blocked_export_cancel(&live, server).await;
        self.assert_import(&live, server).await;

        let read_only = Fixture::connect(live_config(self.kind, url, true)).await;
        let script = self.script(&[&self.insert(11)]);
        for transactional in [false, true] {
            let id = format!("read-only-{transactional}");
            let rejected = read_only
                .import(self.database, &script, transactional, &id)
                .await;
            assert_eq!(rejected.unwrap_err(), READ_ONLY_ERROR);
        }
        let exported = read_only.export(self.database, None, true, 100, None).await;
        assert_eq!(
            exported.unwrap().result.views_exported,
            1,
            "只读连接可以导出"
        );
        assert!(!self.ids(&live).await.contains(&"11".to_string()));
        self.assert_round_trip(&live, &server.round_trip).await;
        self.cleanup(&live).await;
    }
}

fn live_config(kind: &str, url: &str, read_only: bool) -> JsonValue {
    let url = reqwest::Url::parse(url).unwrap();
    json!({
        "database_type": kind,
        "name": "t",
        "host": url.host_str().unwrap(),
        "port": url.port().unwrap(),
        "username": url.username(),
        "password": url.password(),
        "database": url.path().trim_start_matches('/'),
        "ssl_mode": (kind == "sqlserver").then_some("required_insecure"),
        "read_only": read_only,
    })
}

fn live_url(name: &str) -> String {
    std::env::var(name).expect("需要隔离测试数据库")
}

const SQLITE: Engine = Engine {
    kind: "sqlite",
    database: "main",
    drop: &[],
    create: &[
        "CREATE TABLE parent (id INTEGER PRIMARY KEY, name TEXT, raw BLOB)",
        "CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES parent (id))",
        "INSERT INTO parent VALUES (1, 'it''s', x'00FF'), (2, NULL, NULL), (3, '中文', NULL)",
        "INSERT INTO child VALUES (1, 1)",
        "CREATE INDEX child_parent ON child (parent_id)",
        "CREATE VIEW parent_names AS SELECT name FROM parent",
        "CREATE TRIGGER child_ai AFTER INSERT ON child BEGIN SELECT 1; END",
    ],
    whole: Whole {
        counts: [2, 1, 0, 1, 0],
        progress: &[(0, 7), (7, 7)],
        contains: &[],
    },
    table_progress: &[(0, 2), (2, 2)],
    missing_table_error: "找不到可导出的表「missing」",
    separator: ";\n",
    items: "items",
    import_items: "items",
    server: None,
};

const MYSQL: Engine = Engine {
    kind: "mysql",
    database: "sql_file_it",
    drop: &["DROP DATABASE IF EXISTS sql_file_it", "DROP DATABASE IF EXISTS sql_file_it_copy"],
    create: &[
        "CREATE DATABASE sql_file_it DEFAULT CHARACTER SET utf8mb4",
        "CREATE TABLE sql_file_it.parent (id INT PRIMARY KEY, name VARCHAR(50), \
         raw VARBINARY(8), amount DECIMAL(10,2), created DATETIME, \
         doubled INT GENERATED ALWAYS AS (id * 2) STORED)",
        "CREATE TABLE sql_file_it.child (id INT PRIMARY KEY, parent_id INT, \
         KEY child_parent (parent_id), \
         CONSTRAINT child_fk FOREIGN KEY (parent_id) REFERENCES sql_file_it.parent (id))",
        "INSERT INTO sql_file_it.parent (id, name, raw, amount, created) VALUES \
         (1, 'it''s \\\\ \\n', x'00FF', 1.50, '2024-01-02 03:04:05'), \
         (2, NULL, NULL, NULL, NULL), (3, '中文', NULL, -2, '2024-01-02')",
        "INSERT INTO sql_file_it.child VALUES (1, 1)",
        "CREATE VIEW sql_file_it.parent_names AS SELECT name FROM sql_file_it.parent",
        "CREATE TRIGGER sql_file_it.child_bi BEFORE INSERT ON sql_file_it.child \
         FOR EACH ROW SET NEW.id = NEW.id",
        "CREATE PROCEDURE sql_file_it.touch() SELECT 1",
        "CREATE EVENT sql_file_it.later ON SCHEDULE AT '2037-01-01 00:00:00' DO SELECT 1",
        "CREATE TABLE sql_file_it.zz_items (id INT PRIMARY KEY) ENGINE = InnoDB",
    ],
    whole: Whole {
        counts: [3, 1, 1, 1, 1],
        progress: &[
            (0, 7),
            (1, 7),
            (2, 7),
            (3, 7),
            (4, 7),
            (5, 7),
            (6, 7),
            (7, 7),
            (7, 7),
        ],
        contains: &[
            "-- Source database (metadata only): sql_file_it | include_data: true | max_rows_per_table: 100",
            "CREATE TABLE `parent`",
            "INSERT INTO `parent` (`id`, `name`, `raw`, `amount`, `created`) VALUES ('1', ",
            "/* procedure `touch` */",
            "/* trigger `child_bi` */",
            "/* event `later` */",
            "SET FOREIGN_KEY_CHECKS=1;",
        ],
    },
    table_progress: &[],
    missing_table_error: "SHOW CREATE TABLE `missing` 失败",
    separator: ";\n",
    items: "sql_file_it.zz_items",
    import_items: "zz_items",
    server: Some(Server {
        running: "SELECT count(*) FROM information_schema.processlist \
                  WHERE info LIKE '%{}%' AND id <> CONNECTION_ID()",
        slow: "SELECT SLEEP(30), 'slow_marker'",
        slow_marker: "slow_marker",
        transactions: Some(Transactions {
            lock: &["LOCK TABLES parent WRITE"],
            blocked_marker: "`sql_file_it`.`parent`",
            session_clean: ("SELECT @@autocommit", "1"),
        }),
        round_trip: RoundTrip {
            create: &[
                "CREATE TABLE sql_file_it.types (id INT AUTO_INCREMENT PRIMARY KEY, price DECIMAL(10,2), \
                 total DECIMAL(12,2) GENERATED ALWAYS AS (price * 2) STORED, note VARCHAR(50), \
                 label VARCHAR(60) GENERATED ALWAYS AS (CONCAT('#', note)) VIRTUAL)",
                "INSERT INTO sql_file_it.types (price, note) VALUES \
                 (1.25, 'sql_file_it.child; it''s'), (NULL, NULL)",
                "CREATE TRIGGER sql_file_it.child_bu BEFORE UPDATE ON sql_file_it.child FOR EACH ROW \
                 SET NEW.parent_id = (SELECT MAX(id) FROM sql_file_it.parent)",
                "CREATE EVENT sql_file_it.purge ON SCHEDULE AT '2037-01-01 00:00:00' \
                 DO DELETE FROM sql_file_it.zz_items",
                "CREATE TRIGGER sql_file_it.child_au AFTER UPDATE ON sql_file_it.child FOR EACH ROW \
                 BEGIN\n  DECLARE note VARCHAR(20) DEFAULT 'a;b;;c'; -- 分号; 与 ;;\n  \
                 IF NEW.id > 1 THEN\n    INSERT INTO sql_file_it.zz_items VALUES (CHAR_LENGTH(note));\n    \
                 INSERT INTO sql_file_it.zz_items VALUES (CASE NEW.id WHEN 2 THEN 20 ELSE 30 END);\n  \
                 END IF;\nEND",
                "CREATE EVENT sql_file_it.sweep ON SCHEDULE AT '2037-01-01 00:00:00' DO \
                 BEGIN\n  DELETE FROM sql_file_it.zz_items;\n  \
                 DELETE FROM sql_file_it.child WHERE id < 0;\nEND",
                // 自增列中的 0 导入后不得变成新的自增值。
                "UPDATE sql_file_it.types SET id = 0 WHERE note IS NULL",
                // 名称排在前面的视图引用后面的视图和函数。
                "CREATE FUNCTION sql_file_it.twice(n INT) RETURNS INT DETERMINISTIC \
                 BEGIN\n  DECLARE r INT DEFAULT n;\n  RETURN r * 2;\nEND",
                "CREATE VIEW sql_file_it.z_ids AS SELECT id AS a_twice FROM sql_file_it.parent",
                "CREATE VIEW sql_file_it.a_twice AS \
                 SELECT sql_file_it.twice(z.a_twice) AS id FROM sql_file_it.z_ids z",
                "CREATE PROCEDURE sql_file_it.refill(IN n INT) \
                 BEGIN\n  DELETE FROM sql_file_it.zz_items;\n  \
                 INSERT INTO sql_file_it.zz_items VALUES (n), (sql_file_it.twice(n));\nEND",
            ],
            target: "sql_file_it_copy",
            create_target: &["CREATE DATABASE sql_file_it_copy DEFAULT CHARACTER SET utf8mb4"],
            exercise: &["CALL {}.refill(100)", "UPDATE {}.child SET id = 2"],
            table: &["SELECT CONCAT_WS('|', id, price, total, note, label) FROM {}.types ORDER BY id"],
            whole: &[
                "SELECT CONCAT_WS('|', id, name, HEX(raw), amount, created, doubled) \
                 FROM {}.parent ORDER BY id",
                "SELECT CONCAT_WS('|', id, parent_id) FROM {}.child",
                "SELECT name FROM {}.parent_names ORDER BY name",
                "SELECT id FROM {}.a_twice ORDER BY id",
                "SELECT CONCAT(routine_name, '|', REPLACE(routine_definition, '{}.', '')) \
                 FROM information_schema.routines \
                 WHERE routine_schema = '{}' ORDER BY routine_name",
                "SELECT id FROM {}.zz_items ORDER BY id",
                "SELECT CONCAT(trigger_name, '|', REPLACE(action_statement, '{}.', '')) \
                 FROM information_schema.triggers \
                 WHERE trigger_schema = '{}' ORDER BY trigger_name",
                "SELECT REPLACE(event_definition, '{}.', '') FROM information_schema.events \
                 WHERE event_schema = '{}' ORDER BY event_name",
                "SELECT COUNT(*) FROM information_schema.events \
                 WHERE event_schema = 'sql_file_it_copy' AND event_definition LIKE '%sql_file_it%'",
            ],
        },
    }),
};

const POSTGRES: Engine = Engine {
    kind: "postgres",
    database: "sql_file_it",
    drop: &["DROP SCHEMA IF EXISTS sql_file_it CASCADE"],
    create: &[
        "CREATE SCHEMA sql_file_it",
        "CREATE TABLE sql_file_it.parent (id serial PRIMARY KEY, name text, raw bytea, \
         amount numeric(10,2), created timestamp, \
         doubled int GENERATED ALWAYS AS (length(name) * 2) STORED)",
        "CREATE TABLE sql_file_it.child (id int PRIMARY KEY, \
         parent_id int CONSTRAINT child_fk REFERENCES sql_file_it.parent (id))",
        "INSERT INTO sql_file_it.parent (name, raw, amount, created) VALUES \
         ('it''s \\', '\\x00ff', 1.5, '2024-01-02 03:04:05'), (NULL, NULL, NULL, NULL), \
         ('中文', NULL, -2, '2024-01-02')",
        "INSERT INTO sql_file_it.child VALUES (1, 1)",
        "CREATE INDEX child_parent ON sql_file_it.child (parent_id)",
        "CREATE VIEW sql_file_it.parent_names AS SELECT name FROM sql_file_it.parent",
        "CREATE FUNCTION sql_file_it.touch() RETURNS trigger LANGUAGE plpgsql \
         AS $$ BEGIN RETURN NEW; END; $$",
        "CREATE TRIGGER child_bi BEFORE INSERT ON sql_file_it.child \
         FOR EACH ROW EXECUTE FUNCTION sql_file_it.touch()",
        "CREATE TABLE sql_file_it.zz_items (id int PRIMARY KEY)",
    ],
    whole: Whole {
        counts: [3, 1, 1, 1, 0],
        progress: &[(0, 11), (11, 11)],
        contains: &[
            "CREATE SCHEMA IF NOT EXISTS \"sql_file_it\";",
            "CREATE SEQUENCE parent_id_seq ",
            "CREATE TABLE \"parent\"",
            "/* routine touch() */",
            "INSERT INTO \"parent\" (\"id\", \"name\", \"raw\", \"amount\", \"created\") OVERRIDING SYSTEM VALUE VALUES ('1', ",
            "/* constraint \"child_fk\" */",
            "/* trigger \"child_bi\" */",
        ],
    },
    table_progress: &[(0, 2), (2, 2)],
    missing_table_error: "找不到可导出的表「missing」",
    separator: ";\n",
    items: "sql_file_it.zz_items",
    import_items: "zz_items",
    server: Some(Server {
        running: "SELECT count(*) FROM pg_stat_activity \
                  WHERE state = 'active' AND query LIKE '%{}%' AND pid <> pg_backend_pid()",
        slow: "SELECT pg_sleep(30), 'slow_marker'",
        slow_marker: "slow_marker",
        transactions: Some(Transactions {
            lock: &["BEGIN", "LOCK TABLE parent IN ACCESS EXCLUSIVE MODE"],
            // 读取列默认值和索引定义时就会等待表锁。
            blocked_marker: "FROM pg_catalog.pg_",
            session_clean: ("SELECT (now() = statement_timestamp())::text", "true"),
        }),
        round_trip: RoundTrip {
            create: &[
                "CREATE TABLE sql_file_it.types (id smallserial PRIMARY KEY, \
                 always int GENERATED ALWAYS AS IDENTITY, by_default int GENERATED BY DEFAULT AS IDENTITY, \
                 note text, label text GENERATED ALWAYS AS ('#' || note) STORED)",
                "INSERT INTO sql_file_it.types (note) VALUES ('sql_file_it.child; it''s \\'), (NULL)",
                // 不属于任何列的序列，建表语句同样会引用它。
                "CREATE SEQUENCE sql_file_it.\"Shared Seq\" INCREMENT BY 5 START WITH 10",
                "CREATE SEQUENCE sql_file_it.unused",
                "CREATE TABLE sql_file_it.shared \
                 (id bigint DEFAULT nextval('sql_file_it.\"Shared Seq\"') PRIMARY KEY, note text)",
                "INSERT INTO sql_file_it.shared (note) VALUES ('a'), ('b')",
                "CREATE TYPE sql_file_it.\"Order State\" AS ENUM ('new', 'it''s \\', 'done')",
                "ALTER TYPE sql_file_it.\"Order State\" ADD VALUE 'paid' BEFORE 'done'",
                "CREATE FUNCTION sql_file_it.positive(int) RETURNS boolean LANGUAGE sql IMMUTABLE \
                 AS $$ SELECT $1 > 0 $$",
                "CREATE TABLE sql_file_it.orders (id bigint GENERATED ALWAYS AS IDENTITY, region text, \
                 state sql_file_it.\"Order State\" DEFAULT 'new', qty int, \
                 parent_id int CONSTRAINT orders_parent REFERENCES sql_file_it.parent (id), \
                 CONSTRAINT orders_qty CHECK (sql_file_it.positive(qty)), PRIMARY KEY (region, id)) \
                 PARTITION BY LIST (region)",
                // 名称排在父表之前，且自身继续分区。
                "CREATE TABLE sql_file_it.archive PARTITION OF sql_file_it.orders DEFAULT \
                 PARTITION BY RANGE (id)",
                "CREATE TABLE sql_file_it.archive_low PARTITION OF sql_file_it.archive \
                 FOR VALUES FROM (MINVALUE) TO (3)",
                "CREATE TABLE sql_file_it.archive_high PARTITION OF sql_file_it.archive \
                 FOR VALUES FROM (3) TO (MAXVALUE)",
                "CREATE TABLE sql_file_it.orders_a PARTITION OF sql_file_it.orders \
                 (CONSTRAINT orders_a_state CHECK (state <> 'paid')) FOR VALUES IN ('a', 'it''s')",
                "CREATE INDEX orders_state ON sql_file_it.orders (state)",
                "CREATE UNIQUE INDEX orders_qty_key ON sql_file_it.orders (region, id, qty)",
                "CREATE INDEX orders_a_qty ON sql_file_it.orders_a (qty)",
                "CREATE TRIGGER orders_bi BEFORE INSERT ON sql_file_it.orders \
                 FOR EACH ROW EXECUTE FUNCTION sql_file_it.touch()",
                // 各级分区上的触发器副本可以有自己的启用状态；父表的修改会传给所有下级。
                "ALTER TABLE sql_file_it.orders DISABLE TRIGGER orders_bi",
                "ALTER TABLE sql_file_it.archive ENABLE ALWAYS TRIGGER orders_bi",
                "ALTER TABLE sql_file_it.archive_low ENABLE REPLICA TRIGGER orders_bi",
                "ALTER TABLE sql_file_it.orders_a ENABLE TRIGGER orders_bi",
                "CREATE TRIGGER \"Own; Trigger\" BEFORE INSERT ON sql_file_it.orders_a \
                 FOR EACH ROW EXECUTE FUNCTION sql_file_it.touch()",
                "ALTER TABLE sql_file_it.orders_a ENABLE REPLICA TRIGGER \"Own; Trigger\"",
                "ALTER TABLE sql_file_it.child DISABLE TRIGGER child_bi",
                "CREATE TRIGGER child_always BEFORE UPDATE ON sql_file_it.child \
                 FOR EACH ROW EXECUTE FUNCTION sql_file_it.touch()",
                "ALTER TABLE sql_file_it.child ENABLE ALWAYS TRIGGER child_always",
                "INSERT INTO sql_file_it.orders (region, state, qty, parent_id) VALUES \
                 ('b', 'paid', 1, 1), ('a', 'it''s \\', 2, NULL), ('b', 'done', 3, 2)",
                "CREATE TABLE sql_file_it.items (id int, region text, order_id bigint, \
                 CONSTRAINT items_order FOREIGN KEY (region, order_id) REFERENCES sql_file_it.orders)",
                "INSERT INTO sql_file_it.items VALUES (1, 'a', 2), (2, 'b', 3)",
                // 已有的行不满足约束。
                "ALTER TABLE sql_file_it.child ADD CONSTRAINT child_id CHECK (id > 100) NOT VALID",
                "CREATE VIEW sql_file_it.z_base AS SELECT id, state FROM sql_file_it.orders",
                "CREATE MATERIALIZED VIEW sql_file_it.m_middle AS SELECT id, state FROM sql_file_it.z_base",
                "CREATE INDEX m_middle_id ON sql_file_it.m_middle (id)",
                "CREATE VIEW sql_file_it.a_top AS SELECT m.id, z.state FROM sql_file_it.m_middle m \
                 JOIN sql_file_it.z_base z USING (id)",
                "COMMENT ON TABLE sql_file_it.orders IS '订单; it''s \\ sql_file_it.orders'",
                "COMMENT ON TABLE sql_file_it.orders_a IS '分区'",
                "COMMENT ON COLUMN sql_file_it.orders.state IS '状态'",
                "COMMENT ON TYPE sql_file_it.\"Order State\" IS '类型'",
                "COMMENT ON CONSTRAINT orders_qty ON sql_file_it.orders IS '检查约束'",
                "COMMENT ON CONSTRAINT items_order ON sql_file_it.items IS '外键'",
                "COMMENT ON CONSTRAINT orders_pkey ON sql_file_it.orders IS '主键'",
                "COMMENT ON INDEX sql_file_it.orders_a_qty IS '索引'",
                "COMMENT ON SEQUENCE sql_file_it.\"Shared Seq\" IS '序列'",
                "COMMENT ON FUNCTION sql_file_it.positive(int) IS '函数'",
                "COMMENT ON TRIGGER orders_bi ON sql_file_it.orders IS '触发器'",
                "COMMENT ON VIEW sql_file_it.a_top IS '视图'",
                "COMMENT ON COLUMN sql_file_it.a_top.id IS '视图列'",
                "COMMENT ON MATERIALIZED VIEW sql_file_it.m_middle IS '物化视图'",
                "COMMENT ON COLUMN sql_file_it.types.note IS '单表导出的列'",
                "ALTER TABLE sql_file_it.types ADD CONSTRAINT types_note CHECK (note <> 'it''s; x')",
                "COMMENT ON TABLE sql_file_it.types IS '单表'",
                // 类型、函数、表和视图互相引用，名称顺序与依赖顺序相反。
                "CREATE FUNCTION sql_file_it.zz_check(numeric) RETURNS boolean LANGUAGE sql IMMUTABLE \
                 AS $$ SELECT $1 > 0 $$",
                "CREATE DOMAIN sql_file_it.price AS numeric(10,2) DEFAULT 1.5 NOT NULL \
                 CONSTRAINT price_positive CHECK (sql_file_it.zz_check(VALUE)) CHECK (VALUE < 1000)",
                "CREATE DOMAIN sql_file_it.code AS text COLLATE \"C\"",
                "CREATE DOMAIN sql_file_it.legacy AS int",
                "CREATE TYPE sql_file_it.\"A Pair\" AS (state sql_file_it.\"Order State\", \
                 price sql_file_it.price, codes sql_file_it.code[], note text COLLATE \"C\")",
                "CREATE FUNCTION sql_file_it.zz_next() RETURNS int LANGUAGE plpgsql \
                 AS $$ BEGIN RETURN 7; END; $$",
                "CREATE FUNCTION sql_file_it.zz_total(sql_file_it.\"A Pair\") RETURNS numeric \
                 LANGUAGE sql IMMUTABLE AS $$ SELECT ($1).price * 2 $$",
                "CREATE TABLE sql_file_it.aa_typed (id int DEFAULT sql_file_it.zz_next(), \
                 pair sql_file_it.\"A Pair\", pairs sql_file_it.\"A Pair\"[], old sql_file_it.legacy, \
                 total numeric GENERATED ALWAYS AS (sql_file_it.zz_total(pair)) STORED)",
                "INSERT INTO sql_file_it.aa_typed (pair, pairs, old) VALUES \
                 (ROW('paid', 2.5, '{a,\"b,\\\"\"}', 'it''s'), \
                 ARRAY[ROW('new', 1, NULL, NULL)]::sql_file_it.\"A Pair\"[], -1)",
                "ALTER DOMAIN sql_file_it.legacy ADD CONSTRAINT legacy_positive CHECK (VALUE > 0) NOT VALID",
                "CREATE FUNCTION sql_file_it.aa_rows() RETURNS SETOF sql_file_it.aa_typed LANGUAGE sql \
                 AS $$ SELECT * FROM sql_file_it.aa_typed $$",
                "CREATE VIEW sql_file_it.aa_view AS SELECT id, total FROM sql_file_it.aa_rows()",
                "CREATE FUNCTION sql_file_it.aa_view_rows() RETURNS SETOF sql_file_it.aa_view LANGUAGE sql \
                 AS $$ SELECT * FROM sql_file_it.aa_view $$",
                "CREATE MATERIALIZED VIEW sql_file_it.aa_empty AS SELECT * FROM sql_file_it.aa_view_rows() \
                 WITH NO DATA",
                "COMMENT ON DOMAIN sql_file_it.price IS '域'",
                "COMMENT ON CONSTRAINT price_positive ON DOMAIN sql_file_it.price IS '域约束'",
                "COMMENT ON TYPE sql_file_it.\"A Pair\" IS '复合类型'",
                "COMMENT ON COLUMN sql_file_it.\"A Pair\".note IS '复合类型的列'",
                "CREATE TABLE sql_file_it.booking (during int4range, code text, \
                 CONSTRAINT booking_during EXCLUDE USING gist (during WITH &&) WHERE (code <> 'x'), \
                 CONSTRAINT booking_code UNIQUE (code) DEFERRABLE INITIALLY DEFERRED)",
                "CREATE INDEX booking_gist ON sql_file_it.booking USING gist (during)",
                "INSERT INTO sql_file_it.booking VALUES ('[1,5)', 'a'), ('[5,9)', 'b')",
                "COMMENT ON CONSTRAINT booking_code ON sql_file_it.booking IS '唯一约束'",
                "ALTER TABLE sql_file_it.orders ADD CONSTRAINT orders_unique UNIQUE (id, region)",
                "CREATE TABLE sql_file_it.z_base_table (id serial PRIMARY KEY, note text DEFAULT 'x', \
                 extra int, amount int DEFAULT 3, CONSTRAINT base_note CHECK (note <> ''), \
                 CONSTRAINT base_own CHECK (id < 100) NO INHERIT)",
                "CREATE TABLE sql_file_it.m_other (tag text)",
                "CREATE TABLE sql_file_it.b_child (own int, CONSTRAINT child_own CHECK (own > 0)) \
                 INHERITS (sql_file_it.z_base_table)",
                "ALTER TABLE sql_file_it.b_child ALTER note DROP DEFAULT, ALTER amount SET NOT NULL, \
                 ADD PRIMARY KEY (id)",
                "CREATE TABLE sql_file_it.a_grand (id int, last int) \
                 INHERITS (sql_file_it.b_child, sql_file_it.m_other)",
                "INSERT INTO sql_file_it.z_base_table (note) VALUES ('base')",
                "INSERT INTO sql_file_it.b_child (note, own) VALUES ('child', 1)",
                "INSERT INTO sql_file_it.a_grand (note, own, tag, last) VALUES ('grand', 1, 't', 2)",
            ],
            target: "sql_file_it",
            create_target: &[],
            exercise: &[
                "INSERT INTO {}.parent (name) VALUES ('next')",
                "INSERT INTO {}.shared (note) VALUES ('next')",
                "INSERT INTO {}.orders (region, qty) VALUES ('a', 5), ('other', 6)",
                "INSERT INTO {}.aa_typed (pair) VALUES (NULL)",
                "INSERT INTO {}.b_child (own) VALUES (2)",
                // 子表中继承来的列随父表一起删除。
                "ALTER TABLE {}.z_base_table DROP COLUMN extra",
            ],
            table: &[
                "SELECT concat_ws('|', id, always, by_default, note, label) FROM {}.types ORDER BY id",
                "SELECT nextval(pg_get_serial_sequence('{}.types', c))::text \
                 FROM unnest(ARRAY['id', 'always', 'by_default']) AS c",
                "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
                 WHERE conrelid = '{}.types'::regclass AND contype = 'c'",
                "SELECT concat_ws('|', objsubid, description) FROM pg_description \
                 WHERE objoid = '{}.types'::regclass ORDER BY objsubid",
            ],
            whole: &[
                "SELECT concat_ws('|', id, name, raw, amount, created, doubled) \
                 FROM {}.parent ORDER BY id",
                "SELECT concat_ws('|', id, parent_id) FROM {}.child",
                "SELECT concat_ws('|', id, note) FROM {}.shared ORDER BY id",
                "SELECT nextval('{}.unused')::text",
                "SELECT concat_ws('|', sequencename, data_type, start_value, increment_by, last_value) \
                 FROM pg_sequences WHERE schemaname = '{}' ORDER BY sequencename",
                "SELECT pg_get_serial_sequence('{}.parent', 'id')",
                "SELECT count(*)::text FROM {}.parent_names",
                "SELECT enum_range(NULL::{}.\"Order State\")::text",
                "SELECT concat_ws('|', tableoid::regclass, id, region, state, qty, parent_id) \
                 FROM {}.orders ORDER BY id",
                "SELECT concat_ws('|', id, region, order_id) FROM {}.items ORDER BY id",
                "SELECT concat_ws('|', p.relid, p.parentrelid, pg_get_partkeydef(c.oid), \
                 pg_get_expr(c.relpartbound, c.oid)) FROM pg_partition_tree('{}.orders') p \
                 JOIN pg_class c ON c.oid = p.relid ORDER BY 1",
                "SELECT concat_ws('|', conrelid::regclass, conname, convalidated, conislocal, coninhcount, \
                 pg_get_constraintdef(oid)) FROM pg_constraint \
                 WHERE connamespace = '{}'::regnamespace ORDER BY 1",
                "SELECT concat_ws('|', i.indexrelid::regclass, i.indisvalid, h.inhparent::regclass, \
                 pg_get_indexdef(i.indexrelid)) FROM pg_index i \
                 JOIN pg_class c ON c.oid = i.indexrelid \
                 LEFT JOIN pg_inherits h ON h.inhrelid = i.indexrelid \
                 WHERE c.relnamespace = '{}'::regnamespace ORDER BY 1",
                "SELECT concat_ws('|', t.tgrelid::regclass, t.tgname, t.tgenabled, t.tgparentid <> 0) \
                 FROM pg_trigger t \
                 JOIN pg_class c ON c.oid = t.tgrelid \
                 WHERE c.relnamespace = '{}'::regnamespace AND NOT t.tgisinternal ORDER BY 1",
                "SELECT concat_ws('|', id, state) FROM {}.a_top ORDER BY id",
                "SELECT concat_ws('|', id, pair, pairs, old, total) FROM {}.aa_typed ORDER BY id, total",
                "SELECT concat_ws('|', id, total) FROM {}.aa_view_rows() ORDER BY 1",
                "SELECT relispopulated::text FROM pg_class WHERE relname IN ('aa_empty', 'm_middle') \
                 AND relnamespace = '{}'::regnamespace ORDER BY relname",
                "SELECT concat_ws('|', t.typname, format_type(t.typbasetype, t.typtypmod), t.typnotnull, \
                 t.typdefault, t.typcollation::regcollation) FROM pg_type t \
                 WHERE t.typtype = 'd' AND t.typnamespace = '{}'::regnamespace ORDER BY 1",
                "SELECT concat_ws('|', tableoid::regclass, id, note, amount) \
                 FROM {}.z_base_table ORDER BY id",
                "SELECT concat_ws('|', a.attrelid::regclass, a.attname, format_type(a.atttypid, a.atttypmod), \
                 a.attnotnull, a.attislocal, a.attinhcount, pg_get_expr(d.adbin, d.adrelid)) \
                 FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid \
                 LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
                 WHERE c.relnamespace = '{}'::regnamespace AND c.relkind IN ('c', 'r', 'p') \
                 AND NOT c.relispartition AND a.attnum > 0 AND NOT a.attisdropped ORDER BY 1",
                "SELECT concat_ws('|', o.type, o.identity, d.description) FROM pg_description d \
                 CROSS JOIN LATERAL pg_identify_object(d.classoid, d.objoid, d.objsubid) o \
                 WHERE o.identity LIKE '%{}.%' ORDER BY 1",
            ],
        },
    }),
};

const SQLSERVER: Engine = Engine {
    kind: "sqlserver",
    database: "sql_file_it",
    drop: &[
        "DROP TABLE IF EXISTS sql_file_it.a_calc",
        "DROP FUNCTION IF EXISTS sql_file_it.a_bound, sql_file_it.a_inline, sql_file_it.a_total, \
         sql_file_it.z_count, sql_file_it.z_twice",
        "DROP VIEW IF EXISTS sql_file_it.parent_names, sql_file_it.a_dep, sql_file_it.b_inline, \
         sql_file_it.y_total, sql_file_it.z_base, sql_file_it.z_bound",
        "DROP PROCEDURE IF EXISTS sql_file_it.touch",
        "DROP TABLE IF EXISTS sql_file_it.member, sql_file_it.account, sql_file_it.child, sql_file_it.parent, \
         sql_file_it.zz_items, sql_file_it.types",
        "DROP FUNCTION IF EXISTS sql_file_it.is_known",
        "DROP TYPE IF EXISTS dbo.sql_file_it_alias",
        "DROP SCHEMA IF EXISTS sql_file_it",
    ],
    create: &[
        "EXEC(N'CREATE SCHEMA sql_file_it')",
        "CREATE TABLE sql_file_it.parent (id int IDENTITY(1,1) \
         CONSTRAINT parent_pk PRIMARY KEY, name nvarchar(50), raw varbinary(8), \
         amount decimal(10,2) CONSTRAINT parent_amount DEFAULT 0, created datetime2(0), \
         doubled AS (id * 2))",
        "CREATE TABLE sql_file_it.child (id int CONSTRAINT child_pk PRIMARY KEY, \
         parent_id int CONSTRAINT child_fk REFERENCES sql_file_it.parent (id))",
        "INSERT INTO sql_file_it.parent (name, raw, amount, created) VALUES \
         (N'it''s', 0x00FF, 1.5, '2024-01-02T03:04:05'), (NULL, NULL, NULL, NULL), \
         (N'中文', NULL, -2, '2024-01-02')",
        "INSERT INTO sql_file_it.child VALUES (1, 1)",
        "CREATE INDEX child_parent ON sql_file_it.child (parent_id)",
        "EXEC(N'CREATE VIEW sql_file_it.parent_names AS SELECT name FROM sql_file_it.parent')",
        "EXEC(N'CREATE PROCEDURE sql_file_it.touch AS SELECT 1')",
        "EXEC(N'CREATE TRIGGER sql_file_it.child_ai ON sql_file_it.child \
         AFTER INSERT AS SET NOCOUNT ON')",
        "CREATE TABLE sql_file_it.zz_items (id int CONSTRAINT zz_items_pk PRIMARY KEY)",
    ],
    whole: Whole {
        counts: [3, 1, 1, 1, 0],
        progress: &[(0, 11), (11, 11)],
        contains: &[
            "IF SCHEMA_ID(N'sql_file_it') IS NULL EXEC(N'CREATE SCHEMA [sql_file_it]');",
            "CREATE TABLE [sql_file_it].[parent]",
            "INSERT INTO [sql_file_it].[parent] ([id], [name], [raw], [amount], [created]) VALUES (1, ",
            "/* view [parent_names] */",
            "CREATE NONCLUSTERED INDEX [child_parent] ON [sql_file_it].[child] ([parent_id] ASC);",
            "/* routine touch */",
            "/* foreign key [child_fk] */",
            "/* trigger [child_ai] */",
        ],
    },
    table_progress: &[(0, 2), (2, 2)],
    missing_table_error: "找不到可导出的表「missing」",
    separator: "\nGO\n",
    items: "sql_file_it.zz_items",
    import_items: "sql_file_it.zz_items",
    server: Some(Server {
        running: "SELECT count(*) FROM sys.dm_exec_requests r \
                  CROSS APPLY sys.dm_exec_sql_text(r.sql_handle) t \
                  WHERE t.text LIKE '%{}%' AND r.session_id <> @@SPID",
        slow: "/* slow_marker */ WAITFOR DELAY '00:00:30'",
        slow_marker: "slow_marker",
        transactions: Some(Transactions {
            // 未提交的结构变更会阻塞其他会话读取该表的元数据。
            lock: &[
                "BEGIN TRANSACTION",
                "ALTER TABLE sql_file_it.parent ADD locked int NULL",
            ],
            blocked_marker: "o.is_ms_shipped = 0",
            session_clean: ("SELECT @@TRANCOUNT", "0"),
        }),
        round_trip: RoundTrip {
            create: &[
                "CREATE TABLE sql_file_it.types (id bigint IDENTITY(10,5) CONSTRAINT types_pk PRIMARY KEY, \
                 flag bit, tiny tinyint, big bigint, dec decimal(38,10), cash money, small_cash smallmoney, \
                 r real, f float, d date, t time(7), dt datetime, dt2 datetime2(7), sdt smalldatetime, \
                 dto datetimeoffset(7), c char(5), vc varchar(max) COLLATE Latin1_General_BIN, \
                 nvc nvarchar(max) COLLATE Chinese_PRC_CI_AS, sys sysname NULL, txt text, ntxt ntext, x xml, \
                 u uniqueidentifier, b binary(4), vb varbinary(max), img image, ver rowversion, \
                 h hierarchyid, geo geography, geom geometry, twice AS (tiny * 2) PERSISTED, \
                 CONSTRAINT types_big UNIQUE (big, id DESC), CONSTRAINT types_tiny CHECK (tiny > 0))",
                "INSERT INTO sql_file_it.types (flag, tiny, big, dec, cash, small_cash, r, f, d, t, dt, dt2, \
                 sdt, dto, c, vc, nvc, sys, txt, ntxt, x, u, b, vb, img, h, geo, geom) VALUES \
                 (1, 255, -9223372036854775808, 1234567890123456789012345678.0123456789, \
                 -922337203685477.5808, 1.2345, 3.4028235E38, 0.1E0 + 0.2E0, '0001-01-01', \
                 '23:59:59.9999999', '2024-01-02T03:04:05.997', '9999-12-31T23:59:59.9999999', \
                 '2024-01-02T03:04:00', '2024-01-02T03:04:05.1234567+08:00', 'ab', 'it''s', \
                 N'中文' + NCHAR(13) + NCHAR(10) + N'GO' + NCHAR(10) + N'a''b＇; -- 😀', N'sys', 'text', N'长文本', \
                 N'<a b=\"1\">''</a>', '6F9619FF-8B86-D011-B42D-00C04FC964FF', 0x01, 0x00FF, 0x, \
                 '/1/2/', geography::Point(1.5, 2.5, 4326), geometry::STGeomFromText('POINT(1 2)', 5))",
                "INSERT INTO sql_file_it.types (nvc) VALUES (N''), (NULL)",
                "CREATE TYPE dbo.sql_file_it_alias FROM varchar(10)",
                // 主键把聚集索引让给普通索引；按二进制区分大小写的唯一约束依赖列排序规则。
                "CREATE TABLE sql_file_it.account (id int CONSTRAINT account_pk PRIMARY KEY NONCLUSTERED, \
                 code varchar(10) COLLATE Latin1_General_BIN NOT NULL CONSTRAINT account_code UNIQUE, \
                 name varchar(10) COLLATE Chinese_PRC_CI_AS, region int, \
                 alias sql_file_it_alias)",
                "CREATE CLUSTERED INDEX account_region ON sql_file_it.account (region)",
                "INSERT INTO sql_file_it.account VALUES (1, 'a', N'中文', 2, 'x'), (2, 'A', NULL, 1, NULL)",
                // 聚集索引属于唯一约束，外键引用的也是唯一约束。
                "CREATE TABLE sql_file_it.member (id int CONSTRAINT member_pk PRIMARY KEY NONCLUSTERED, \
                 account_code varchar(10) COLLATE Latin1_General_BIN \
                 CONSTRAINT member_account REFERENCES sql_file_it.account (code), \
                 seat int CONSTRAINT member_seat CHECK (seat > 0), note nvarchar(20), \
                 CONSTRAINT member_seat_account UNIQUE CLUSTERED (seat DESC, account_code), \
                 CONSTRAINT member_note CHECK (note <> N'it''s; 中文' OR seat < 10))",
                "INSERT INTO sql_file_it.member VALUES (1, 'a', 1, N'x'), (2, 'A', 1, NULL), (3, 'a', 2, N'bad')",
                // 引用函数的约束；以及已有数据不满足的未受信任约束和已停用约束。
                "EXEC(N'CREATE FUNCTION sql_file_it.is_known (@id int) RETURNS bit AS BEGIN \
                 RETURN IIF(EXISTS (SELECT 1 FROM sql_file_it.member WHERE id = @id), 1, 0) END')",
                "ALTER TABLE sql_file_it.member ADD CONSTRAINT member_known \
                 CHECK (sql_file_it.is_known(id) = 1)",
                "ALTER TABLE sql_file_it.member WITH NOCHECK ADD CONSTRAINT member_untrusted CHECK (note <> N'bad')",
                "ALTER TABLE sql_file_it.member WITH NOCHECK ADD CONSTRAINT member_disabled CHECK (id > 100)",
                "ALTER TABLE sql_file_it.member NOCHECK CONSTRAINT member_disabled",
                // 外键同样有未受信任和已停用两种状态；member 的 3 在 account 中不存在。
                "ALTER TABLE sql_file_it.member WITH NOCHECK ADD CONSTRAINT member_fk_untrusted \
                 FOREIGN KEY (id) REFERENCES sql_file_it.account (id) ON DELETE CASCADE",
                "ALTER TABLE sql_file_it.member ADD CONSTRAINT member_fk_disabled \
                 FOREIGN KEY (seat) REFERENCES sql_file_it.parent (id)",
                "ALTER TABLE sql_file_it.member NOCHECK CONSTRAINT member_fk_disabled",
                // 视图、内联函数和绑定架构的函数在创建时就要求被引用的对象存在，与名称顺序相反。
                "EXEC(N'CREATE VIEW sql_file_it.z_base AS SELECT name FROM sql_file_it.parent')",
                "EXEC(N'CREATE VIEW sql_file_it.a_dep AS SELECT name FROM z_base')",
                "EXEC(N'CREATE FUNCTION sql_file_it.a_inline () RETURNS TABLE AS \
                 RETURN SELECT name FROM sql_file_it.a_dep')",
                "EXEC(N'CREATE VIEW sql_file_it.b_inline AS SELECT name FROM sql_file_it.a_inline()')",
                "EXEC(N'CREATE VIEW sql_file_it.z_bound WITH SCHEMABINDING AS SELECT id FROM sql_file_it.parent')",
                "EXEC(N'CREATE FUNCTION sql_file_it.a_bound () RETURNS int WITH SCHEMABINDING AS BEGIN \
                 RETURN (SELECT COUNT(*) FROM sql_file_it.z_bound) END')",
                // 普通函数执行时才解析引用，与视图互相引用时必须先创建函数。
                "EXEC(N'CREATE FUNCTION sql_file_it.a_total () RETURNS int AS BEGIN \
                 RETURN (SELECT COUNT(*) FROM sql_file_it.y_total) END')",
                "EXEC(N'CREATE VIEW sql_file_it.y_total AS SELECT sql_file_it.a_total() AS total')",
                "EXEC(N'CREATE TRIGGER sql_file_it.[parent]]off] ON sql_file_it.parent \
                 AFTER INSERT AS THROW 50000, ''已禁用'', 1 -- 结尾注释')",
                "ALTER TABLE sql_file_it.parent DISABLE TRIGGER [parent]]off]",
                "EXEC(N'CREATE TRIGGER sql_file_it.base_insert ON sql_file_it.z_base \
                 INSTEAD OF INSERT AS SET NOCOUNT ON')",
                "EXEC(N'CREATE TRIGGER sql_file_it.base_delete ON sql_file_it.z_base \
                 INSTEAD OF DELETE AS SET NOCOUNT ON')",
                "DISABLE TRIGGER sql_file_it.base_delete ON sql_file_it.z_base",
                // 默认值和计算列用到的函数须先于表创建，绑定架构的函数又须后于它读取的表。
                "EXEC(N'CREATE FUNCTION sql_file_it.z_count () RETURNS int WITH SCHEMABINDING AS BEGIN \
                 RETURN (SELECT COUNT(*) FROM sql_file_it.parent) END')",
                "EXEC(N'CREATE FUNCTION sql_file_it.z_twice (@value int) RETURNS int AS BEGIN \
                 RETURN @value * 2 END')",
                "CREATE TABLE sql_file_it.a_calc (id int CONSTRAINT a_calc_pk PRIMARY KEY, \
                 total int CONSTRAINT a_calc_total DEFAULT sql_file_it.z_count(), \
                 twice AS sql_file_it.z_twice(id))",
                "INSERT INTO sql_file_it.a_calc (id) VALUES (4)",
            ],
            target: "sql_file_it",
            create_target: &["CREATE TYPE dbo.sql_file_it_alias FROM varchar(10)"],
            exercise: &["INSERT INTO {}.parent (name) VALUES (N'next')"],
            table: &[
                "SELECT CONCAT_WS('|', id, flag, tiny, big, dec, CONVERT(varchar(40), cash, 2), \
                 CONVERT(varchar(40), small_cash, 2), CONVERT(varchar(40), CAST(r AS binary(4)), 1), \
                 CONVERT(varchar(40), CAST(f AS binary(8)), 1), d, t, CONVERT(varchar(40), dt, 126), dt2, \
                 CONVERT(varchar(40), sdt, 126), dto, twice) FROM {}.types ORDER BY id",
                "SELECT CONCAT_WS('|', id, c COLLATE DATABASE_DEFAULT, vc COLLATE DATABASE_DEFAULT, \
                 CASE nvc WHEN N'' THEN N'empty' ELSE nvc END COLLATE DATABASE_DEFAULT, sys, \
                 CAST(txt AS varchar(max)), CAST(ntxt AS nvarchar(max)), CAST(x AS nvarchar(max)), u, \
                 CONVERT(varchar(max), b, 1), CONVERT(varchar(max), vb, 1), \
                 CONVERT(varchar(max), CAST(img AS varbinary(max)), 1), h.ToString(), geo.STSrid, \
                 geo.ToString(), geom.STSrid, geom.ToString()) FROM {}.types ORDER BY id",
                "SELECT CONVERT(varchar(20), IDENT_CURRENT('{}.types'))",
                "SELECT CONCAT_WS('|', name, collation_name) FROM sys.columns \
                 WHERE object_id = OBJECT_ID('{}.types') ORDER BY column_id",
                "SELECT CONCAT_WS('|', i.name, i.type_desc COLLATE DATABASE_DEFAULT, i.is_primary_key, i.is_unique_constraint, \
                 ic.key_ordinal, ic.is_descending_key, COL_NAME(ic.object_id, ic.column_id)) FROM sys.indexes i \
                 JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
                 WHERE i.object_id = OBJECT_ID('{}.types') ORDER BY i.name, ic.key_ordinal",
                "SELECT CONCAT_WS('|', name, definition, is_disabled, is_not_trusted) \
                 FROM sys.check_constraints WHERE parent_object_id = OBJECT_ID('{}.types')",
            ],
            whole: &[
                "SELECT CONCAT_WS('|', id, name, CONVERT(varchar(20), raw, 1), amount, created, doubled) \
                 FROM {}.parent ORDER BY id",
                "SELECT CONCAT_WS('|', id, parent_id) FROM {}.child",
                "SELECT name FROM {}.parent_names ORDER BY name",
                "SELECT name FROM sys.objects WHERE schema_id = SCHEMA_ID('{}') ORDER BY name",
                "SELECT CONCAT_WS('|', id, code COLLATE DATABASE_DEFAULT, \
                 CAST(name AS nvarchar(10)) COLLATE DATABASE_DEFAULT, region, alias) FROM {}.account ORDER BY id",
                "SELECT CONCAT_WS('|', id, account_code COLLATE DATABASE_DEFAULT, seat, note) FROM {}.member ORDER BY id",
                "SELECT CONCAT_WS('|', t.name, c.name, c.collation_name) FROM sys.tables t \
                 JOIN sys.columns c ON c.object_id = t.object_id \
                 WHERE t.schema_id = SCHEMA_ID('{}') ORDER BY t.name, c.column_id",
                "SELECT CONCAT_WS('|', t.name, i.name, i.type_desc COLLATE DATABASE_DEFAULT, i.is_primary_key, i.is_unique_constraint, \
                 ic.key_ordinal, ic.is_descending_key, COL_NAME(ic.object_id, ic.column_id)) FROM sys.tables t \
                 JOIN sys.indexes i ON i.object_id = t.object_id \
                 JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
                 WHERE t.schema_id = SCHEMA_ID('{}') ORDER BY t.name, i.name, ic.key_ordinal",
                "SELECT CONCAT_WS('|', OBJECT_NAME(parent_object_id), name, definition, is_disabled, is_not_trusted) \
                 FROM sys.check_constraints WHERE schema_id = SCHEMA_ID('{}') ORDER BY name",
                "SELECT CONCAT_WS('|', OBJECT_NAME(parent_object_id), name, OBJECT_NAME(referenced_object_id), \
                 delete_referential_action, update_referential_action, is_disabled, is_not_trusted) \
                 FROM sys.foreign_keys WHERE schema_id = SCHEMA_ID('{}') ORDER BY name",
                "SELECT CONCAT_WS('|', name, {}.a_bound()) FROM {}.b_inline ORDER BY name",
                "SELECT CONCAT_WS('|', id, total, twice) FROM {}.a_calc",
                "SELECT CONCAT_WS('|', OBJECT_NAME(parent_id), name, is_disabled) FROM sys.triggers \
                 WHERE OBJECT_SCHEMA_NAME(object_id) = '{}' ORDER BY name",
            ],
        },
    }),
};

const CLICKHOUSE: Engine = Engine {
    kind: "clickhouse",
    database: "sql_file_it",
    drop: &["DROP DATABASE IF EXISTS sql_file_it SYNC"],
    create: &[
        "CREATE DATABASE sql_file_it",
        "CREATE TABLE sql_file_it.parent (id Int32, name Nullable(String), created DateTime('UTC')) \
         ENGINE = MergeTree ORDER BY id",
        "CREATE TABLE sql_file_it.child (id Int32, parent_id Int32) ENGINE = MergeTree ORDER BY id",
        "INSERT INTO sql_file_it.parent VALUES (1, 'it\\'s (1)', '2024-01-02 03:04:05'), \
         (2, NULL, '2024-01-02 00:00:00'), (3, '中文', '2024-01-02 00:00:00')",
        "INSERT INTO sql_file_it.child VALUES (1, 1)",
        "CREATE VIEW sql_file_it.parent_names AS SELECT name FROM sql_file_it.parent",
        "CREATE TABLE sql_file_it.zz_items (id Int32) ENGINE = MergeTree ORDER BY id",
    ],
    whole: Whole {
        counts: [3, 1, 0, 0, 0],
        progress: &[(0, 7), (5, 7), (6, 7), (7, 7), (7, 7)],
        contains: &[
            "CREATE DATABASE IF NOT EXISTS `sql_file_it`;",
            "/* table `parent` */",
            "/* view `parent_names` */",
            "/* `parent` rows: 3 */",
            "INSERT INTO `sql_file_it`.`parent` FORMAT Values",
        ],
    },
    table_progress: &[(0, 2), (2, 2)],
    missing_table_error: "找不到可导出的表「missing」",
    separator: ";\n",
    items: "sql_file_it.zz_items",
    import_items: "zz_items",
    server: Some(Server {
        running: "SELECT count() FROM system.processes \
                  WHERE query LIKE '%{}%' AND query NOT LIKE '%system.processes%'",
        slow: "SELECT sleepEachRow(1), 'slow_marker' FROM numbers(20) SETTINGS max_block_size = 1",
        slow_marker: "slow_marker",
        transactions: None,
        round_trip: RoundTrip {
            create: &[
                "CREATE TABLE sql_file_it.types (id Int32, note Nullable(String), price Decimal(10, 2)) \
                 ENGINE = MergeTree ORDER BY id",
                "INSERT INTO sql_file_it.types VALUES (1, 'it\\'s; (1)', 1.25), (2, NULL, 0)",
            ],
            target: "sql_file_it",
            // 脚本自带建库语句，但导入前要先切换到目标库。
            create_target: &["CREATE DATABASE sql_file_it"],
            exercise: &[],
            table: &["SELECT concat(toString(id), '|', ifNull(note, 'NULL'), '|', toString(price)) \
                      FROM {}.types ORDER BY id"],
            whole: &[
                "SELECT concat(toString(id), '|', ifNull(name, 'NULL'), '|', toString(created)) \
                 FROM {}.parent ORDER BY id",
                "SELECT concat(toString(id), '|', toString(parent_id)) FROM {}.child",
                "SELECT ifNull(name, 'NULL') FROM {}.parent_names ORDER BY name",
            ],
        },
    }),
};

async fn sqlite_fixture(dir: &tempfile::TempDir, read_only: bool) -> Fixture {
    let path = dir.path().join("db.sqlite");
    Fixture::connect(json!({
        "database_type": "sqlite", "sqlite_path": path, "name": "t",
        "host": "", "port": 0, "username": "", "read_only": read_only,
    }))
    .await
}

#[tokio::test]
async fn sqlite_export_command_covers_scopes_limits_and_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    rusqlite::Connection::open(dir.path().join("db.sqlite")).unwrap();
    let live = sqlite_fixture(&dir, false).await;
    SQLITE.prepare(&live).await;
    SQLITE.assert_export(&live).await;

    let parent = live
        .export("main", Some("parent"), true, 2, None)
        .await
        .unwrap();
    assert_eq!(
        parent.script,
        "-- DB Connect SQLite export\n\
         PRAGMA foreign_keys=OFF;\n\
         BEGIN TRANSACTION;\n\
         CREATE TABLE parent (id INTEGER PRIMARY KEY, name TEXT, raw BLOB);\n\
         INSERT INTO \"parent\" (\"id\", \"name\", \"raw\") VALUES (1, 'it''s', X'00FF');\n\
         INSERT INTO \"parent\" (\"id\", \"name\", \"raw\") VALUES (2, NULL, NULL);\n\
         COMMIT;\n\
         PRAGMA foreign_keys=ON;\n"
    );
}

/// 表数超过一条复合查询的上限、列数超过表达式深度时，导出的脚本仍可完整还原，无穷大也不丢失。
#[tokio::test]
async fn sqlite_export_round_trips_many_tables_wide_rows_and_infinity() {
    let (source_dir, target_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let source_db = rusqlite::Connection::open(source_dir.path().join("db.sqlite")).unwrap();
    let target_db = rusqlite::Connection::open(target_dir.path().join("db.sqlite")).unwrap();
    let columns: Vec<_> = (0..600).map(|index| format!("c{index} REAL")).collect();
    let mut setup = String::from("BEGIN;");
    for index in 0..501 {
        setup.push_str(&format!(
            "CREATE TABLE t{index:03} (v INTEGER); INSERT INTO t{index:03} VALUES ({index});"
        ));
    }
    setup.push_str(&format!(
        "CREATE TABLE wide ({}); INSERT INTO wide (c0, c598, c599) VALUES (1.5, 9e999, -9e999); COMMIT;",
        columns.join(", ")
    ));
    source_db.execute_batch(&setup).unwrap();

    let source = sqlite_fixture(&source_dir, false).await;
    let exported = source.export("main", None, true, 10, None).await.unwrap();
    let target = sqlite_fixture(&target_dir, false).await;
    let imported = target.import("main", &exported.script, false, "many").await;
    assert_eq!(imported.unwrap().statements_failed, 0);

    for index in [0, 250, 500] {
        let sql = format!("SELECT v FROM t{index:03}");
        assert_eq!(target_db.query_row(&sql, [], |row| row.get(0)), Ok(index));
    }
    let restored = target_db.query_row(
        "SELECT (SELECT count(*) FROM sqlite_schema), c0, c1, c598, c599 FROM wide",
        [],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        },
    );
    let expected = (502, 1.5, None::<f64>, f64::INFINITY, f64::NEG_INFINITY);
    assert_eq!(restored, Ok(expected));
}

#[tokio::test]
async fn sqlite_import_command_continues_after_failures_unless_transactional() {
    let dir = tempfile::tempdir().unwrap();
    rusqlite::Connection::open(dir.path().join("db.sqlite")).unwrap();
    let live = sqlite_fixture(&dir, false).await;
    live.exec("CREATE TABLE items (id INTEGER)").await;
    let (first, second) = (SQLITE.insert(1), SQLITE.insert(2));
    let script = SQLITE.script(&[&first, "INSERT INTO missing VALUES (1)", &second]);

    let partial = live.import("main", &script, false, "partial").await;
    let partial = partial.unwrap();
    assert_eq!((partial.statements_ok, partial.statements_failed), (2, 1));
    assert_eq!(partial.failures[0].statement_index, 2);
    assert_eq!(
        partial.failures[0].error,
        "导入 SQL 失败: no such table: missing"
    );
    assert!(!partial.stopped_before_eof && !partial.rolled_back);
    assert_eq!(SQLITE.ids(&live).await, ["1", "2"]);

    let script = SQLITE.script(&[&SQLITE.insert(3), "COMMIT", &SQLITE.insert(4)]);
    let explicit = live.import("main", &script, true, "explicit").await;
    let explicit = explicit.unwrap_err();
    assert!(
        explicit.contains("第 2 条：COMMIT），已回滚此前已执行的语句"),
        "{explicit}"
    );
    assert_eq!(SQLITE.ids(&live).await, ["1", "2"]);
}

/// 新建一个 SQLite 数据库文件并连接，再另开一个不经过连接池的连接，用来观察真正提交的数据。
async fn sqlite_with_observer(dir: &tempfile::TempDir) -> (Fixture, rusqlite::Connection) {
    let observer = rusqlite::Connection::open(dir.path().join("db.sqlite")).unwrap();
    observer.busy_timeout(Duration::ZERO).unwrap();
    observer
        .execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY)")
        .unwrap();
    (sqlite_fixture(dir, false).await, observer)
}

fn committed_ids(observer: &rusqlite::Connection) -> Vec<i64> {
    let mut query = observer.prepare("SELECT id FROM t ORDER BY id").unwrap();
    let ids = query.query_map([], |row| row.get(0)).unwrap();
    ids.map(Result::unwrap).collect()
}

#[tokio::test]
async fn sqlite_import_reports_and_rolls_back_unfinished_transactions() {
    let dir = tempfile::tempdir().unwrap();
    let (live, observer) = sqlite_with_observer(&dir).await;
    // 脚本、成功条数、未提交而回滚的条数、失败条数、导入后真正提交的行。
    let cases: [(&str, u32, u32, u32, &[i64]); 6] = [
        ("BEGIN; INSERT INTO t VALUES (100);", 0, 2, 0, &[]),
        ("SAVEPOINT s; INSERT INTO t VALUES (100);", 0, 2, 0, &[]),
        (
            "INSERT INTO t VALUES (1); BEGIN; INSERT INTO t VALUES (2); COMMIT;
             BEGIN; INSERT INTO t VALUES (3); INSERT INTO missing VALUES (1);",
            4,
            2,
            1,
            &[1, 2],
        ),
        // 失败的语句使 SQLite 自行回滚事务，此后的语句不在事务中。
        (
            "BEGIN; INSERT INTO t VALUES (4);
             INSERT OR ROLLBACK INTO t VALUES (1); INSERT INTO t VALUES (5);",
            1,
            2,
            1,
            &[1, 2, 5],
        ),
        (
            "BEGIN; INSERT INTO t VALUES (6); ROLLBACK;",
            3,
            0,
            0,
            &[1, 2, 5],
        ),
        (
            "BEGIN; INSERT INTO t VALUES (6); COMMIT;",
            3,
            0,
            0,
            &[1, 2, 5, 6],
        ),
    ];
    for (index, (script, ok, uncommitted, failed, ids)) in cases.into_iter().enumerate() {
        let id = format!("open-{index}");
        let result = live.import("main", script, false, &id).await.unwrap();
        assert_eq!(
            (
                result.statements_ok,
                result.uncommitted_rolled_back,
                result.statements_failed
            ),
            (ok, uncommitted, failed),
            "{script}"
        );
        assert_eq!(result.statements_total, ok + uncommitted + failed);
        assert!(!result.cancelled && !result.rolled_back && !result.stopped_before_eof);
        assert_eq!(committed_ids(&observer), ids, "{script}");
    }

    // 之后的写入直接提交，也不会占用写锁。
    let adapter = live
        .state()
        .connection_manager
        .lock()
        .await
        .get_adapter_for_write(&live.id)
        .unwrap();
    let row = std::collections::HashMap::from([("id".to_string(), json!(7))]);
    assert_eq!(adapter.insert_row("main", "t", row).await, Ok(1));
    observer.execute("INSERT INTO t VALUES (8)", []).unwrap();
    assert_eq!(committed_ids(&observer), [1, 2, 5, 6, 7, 8]);
}

#[tokio::test]
async fn sqlite_import_reports_uncommitted_statements_when_interrupted_or_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    let (live, observer) = sqlite_with_observer(&dir).await;
    let script = "INSERT INTO t VALUES (1); BEGIN; INSERT INTO t VALUES (2);
         WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n) SELECT count(*) FROM n;";
    let import = live.import("main", script, false, "stopped");
    let cancel = async {
        // 第一条语句自动提交时也会短暂占用写锁，磁盘慢时会被误认为事务已开始。
        // 先确认它已提交，此后另一个连接无法写入，才说明事务内的写入取得了写锁。
        eventually("导入开始事务", async || {
            let committed = observer.query_row("SELECT count(*) FROM t", [], |row| row.get(0));
            committed == Ok(1) && observer.execute_batch("BEGIN IMMEDIATE; ROLLBACK").is_err()
        })
        .await;
        // 留出时间让事务内的写入返回、慢语句开始执行；慢语句不会自行结束。
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel_sql_import(live.state(), "stopped".into()).await
    };
    let (import, cancelled) = tokio::join!(import, cancel);
    assert_eq!(cancelled, Ok(true));
    let import = import.unwrap();
    assert!(import.cancelled && !import.rolled_back);
    assert_eq!(
        (import.statements_ok, import.uncommitted_rolled_back),
        (1, 2)
    );
    assert_eq!(committed_ids(&observer), [1]);

    let path = live.dir.path().join("broken.sql");
    let mut script = b"BEGIN; INSERT INTO t VALUES (3);\n".to_vec();
    // 边读边执行，损坏的内容要离开头足够远。
    script.extend(std::iter::repeat_n(b' ', 256 * 1024));
    script.extend_from_slice(b"INSERT INTO t VALUES ('\xff');");
    std::fs::write(&path, script).unwrap();
    let grants = live.app.state::<LocalPathGrants>();
    grants.grant_read_file(&path).unwrap();
    let error = import_sql_file(
        live.app.handle().clone(),
        live.state(),
        grants,
        live.id.clone(),
        None,
        path.to_string_lossy().into_owned(),
        None,
        Some(false),
    )
    .await
    .unwrap_err();
    assert!(error.contains("UTF-8"), "{error}");
    assert!(error.contains("事务未提交，已自动回滚"), "{error}");
    assert_eq!(committed_ids(&observer), [1]);
}

/// 脚本自己控制事务时的一次导入，表 `t` 每次都从空表开始。
struct ScriptCase {
    /// 按引擎的分隔符连接成脚本。
    statements: &'static [&'static str],
    ok: u32,
    uncommitted: u32,
    failed: u32,
    /// 导入后真正提交的行。
    ids: &'static [&'static str],
}

const fn case(
    statements: &'static [&'static str],
    [ok, uncommitted, failed]: [u32; 3],
    ids: &'static [&'static str],
) -> ScriptCase {
    ScriptCase {
        statements,
        ok,
        uncommitted,
        failed,
        ids,
    }
}

/// 库（或 schema）`sql_file_tx` 中的表 `t`、`parent`、`child` 由调用者创建和删除。
/// 用独立的连接观察，避免读到导入所用会话中未提交的数据。
struct ScriptTransactions {
    live: Fixture,
    observer: Fixture,
    separator: &'static str,
}

impl ScriptTransactions {
    async fn new(kind: &str, url: &str, separator: &'static str, setup: &[&str]) -> Self {
        let live = Fixture::connect(live_config(kind, url, false)).await;
        let observer = Fixture::connect(live_config(kind, url, false)).await;
        for sql in setup {
            observer.exec(sql).await;
        }
        Self {
            live,
            observer,
            separator,
        }
    }

    async fn ids(&self) -> Vec<String> {
        let ids = self
            .observer
            .column("SELECT id FROM sql_file_tx.t ORDER BY id");
        // 遗留的事务持有锁时，SQL Server 的读取会一直等待。
        tokio::time::timeout(Duration::from_secs(10), ids)
            .await
            .expect("导入结束后仍有事务持有锁")
    }

    /// 返回不符合预期的地方，便于一次看到所有用例的结果。
    async fn check(&self, cases: &[ScriptCase]) {
        let mut wrong = Vec::new();
        for (index, case) in cases.iter().enumerate() {
            let truncate = self.observer.exec("TRUNCATE TABLE sql_file_tx.t");
            tokio::time::timeout(Duration::from_secs(10), truncate)
                .await
                .expect("导入结束后仍有事务持有锁");
            let script = case.statements.join(self.separator);
            let id = format!("script-{index}");
            let result = self.live.import("sql_file_tx", &script, false, &id).await;
            let result = result.unwrap();
            assert!(!result.cancelled && !result.rolled_back && !result.stopped_before_eof);
            let actual = (
                result.statements_ok,
                result.uncommitted_rolled_back,
                result.statements_failed,
                self.ids().await,
            );
            let expected = (
                case.ok,
                case.uncommitted,
                case.failed,
                case.ids.iter().map(|id| id.to_string()).collect::<Vec<_>>(),
            );
            if actual != expected {
                wrong.push(format!(
                    "{:?}\n  预期 {expected:?}\n  实际 {actual:?}\n  {:?}",
                    case.statements, result.failures
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// 事务中的慢语句执行时中断，以及读到损坏的内容：事务中的语句都不算成功。
    async fn check_interrupted(&self, begin: &str, server: &Server) {
        self.observer.exec("TRUNCATE TABLE sql_file_tx.t").await;
        let insert = |id: u32| format!("INSERT INTO sql_file_tx.t VALUES ({id})");
        let script = [&insert(1), begin, &insert(2), server.slow].join(self.separator);
        let import = self.live.import("sql_file_tx", &script, false, "stopped");
        let cancel = async {
            eventually("慢语句开始执行", async || {
                let sql = server.running.replace("{}", server.slow_marker);
                self.observer.column(&sql).await != ["0"]
            })
            .await;
            cancel_sql_import(self.live.state(), "stopped".into()).await
        };
        let (import, cancelled) = tokio::join!(import, cancel);
        assert_eq!(cancelled, Ok(true));
        let import = import.unwrap();
        assert!(import.cancelled && !import.rolled_back);
        assert_eq!(
            (import.statements_ok, import.uncommitted_rolled_back),
            (1, 2)
        );
        assert_eq!(self.ids().await, ["1"]);

        let path = self.live.dir.path().join("broken.sql");
        let mut script = [begin, &insert(3), ""].join(self.separator).into_bytes();
        // 边读边执行，损坏的内容要离开头足够远。
        script.extend(std::iter::repeat_n(b' ', 256 * 1024));
        script.extend_from_slice(b"INSERT INTO t VALUES ('\xff');");
        std::fs::write(&path, script).unwrap();
        let grants = self.live.app.state::<LocalPathGrants>();
        grants.grant_read_file(&path).unwrap();
        let error = import_sql_file(
            self.live.app.handle().clone(),
            self.live.state(),
            grants,
            self.live.id.clone(),
            Some("sql_file_tx".into()),
            path.to_string_lossy().into_owned(),
            None,
            Some(false),
        )
        .await
        .unwrap_err();
        assert!(error.contains("UTF-8"), "{error}");
        assert!(error.contains("事务未提交，已自动回滚"), "{error}");
        assert_eq!(self.ids().await, ["1"]);
    }
}

const ONE: &str = "INSERT INTO sql_file_tx.t VALUES (1)";
const TWO: &str = "INSERT INTO sql_file_tx.t VALUES (2)";
const THREE: &str = "INSERT INTO sql_file_tx.t VALUES (3)";
const TX_MISSING: &str = "INSERT INTO sql_file_tx.missing VALUES (1)";

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_import_reports_uncommitted_transactions() {
    let drop = "DROP SCHEMA IF EXISTS sql_file_tx CASCADE";
    let url = live_url("DB_CONNECT_TEST_POSTGRES_URL");
    let setup = [
        drop,
        "CREATE SCHEMA sql_file_tx",
        "CREATE TABLE sql_file_tx.t (id int PRIMARY KEY)",
        "CREATE TABLE sql_file_tx.parent (id int PRIMARY KEY)",
        "CREATE TABLE sql_file_tx.child (id int REFERENCES sql_file_tx.parent (id) \
         DEFERRABLE INITIALLY DEFERRED)",
    ];
    let test = ScriptTransactions::new("postgres", &url, ";\n", &setup).await;
    test.check(&[
        case(&["BEGIN", ONE], [0, 2, 0], &[]),
        case(&["/* /* c */ */ start transaction", ONE], [0, 2, 0], &[]),
        case(
            &[ONE, "BEGIN", TWO, "COMMIT", "BEGIN", THREE],
            [4, 2, 0],
            &["1", "2"],
        ),
        case(&["BEGIN", ONE, "END"], [3, 0, 0], &["1"]),
        // 事务中有语句失败后，COMMIT 会执行成功，但实际是回滚。
        case(
            &["BEGIN", ONE, TX_MISSING, TWO, "COMMIT", THREE],
            [1, 3, 2],
            &["3"],
        ),
        case(
            &["BEGIN", ONE, TX_MISSING, "COMMIT AND CHAIN", TWO, "COMMIT"],
            [2, 3, 1],
            &["2"],
        ),
        case(
            &[
                "BEGIN",
                ONE,
                "SAVEPOINT s",
                TX_MISSING,
                "ROLLBACK TO s",
                TWO,
                "COMMIT",
            ],
            [6, 0, 1],
            &["1", "2"],
        ),
        case(
            &[
                "BEGIN",
                ONE,
                "SAVEPOINT s",
                TX_MISSING,
                "ROLLBACK WORK TO SAVEPOINT s",
                TWO,
            ],
            [0, 5, 1],
            &[],
        ),
        // COMMIT 时才检查的约束失败，整个事务回滚。
        case(
            &[
                "BEGIN",
                ONE,
                "INSERT INTO sql_file_tx.child VALUES (1)",
                "COMMIT",
                TWO,
            ],
            [1, 3, 1],
            &["2"],
        ),
        // 语法错误的 COMMIT 不会结束事务。
        case(
            &["BEGIN", ONE, "COMMIT nonsense", TWO, "COMMIT"],
            [0, 3, 2],
            &[],
        ),
        case(&["BEGIN", ONE, "COMMIT AND CHAIN", TWO], [3, 1, 0], &["1"]),
        case(
            &["BEGIN", ONE, "COMMIT AND NO CHAIN", TWO],
            [4, 0, 0],
            &["1", "2"],
        ),
        // 默认配置不允许两阶段提交，失败时事务已回滚。
        case(
            &["BEGIN", ONE, "PREPARE TRANSACTION 'x'", TWO],
            [1, 2, 1],
            &["2"],
        ),
        // 脚本要求的回滚不是意外丢失的改动。
        case(&["BEGIN", ONE, "ROLLBACK", TWO], [4, 0, 0], &["2"]),
        case(&["BEGIN", ONE, "ABORT AND CHAIN", TWO], [3, 1, 0], &[]),
        case(
            &["BEGIN", ONE, TX_MISSING, "ROLLBACK", TWO],
            [4, 0, 1],
            &["2"],
        ),
        // 多余的 BEGIN 和 COMMIT 只产生警告。
        case(
            &["COMMIT", "BEGIN", ONE, "BEGIN", TWO, "COMMIT"],
            [6, 0, 0],
            &["1", "2"],
        ),
        case(&[TX_MISSING, ONE], [1, 0, 1], &["1"]),
    ])
    .await;
    test.check_interrupted("BEGIN", POSTGRES.server.as_ref().unwrap())
        .await;
    test.observer.exec(drop).await;
}

/// 脚本若能结束整体事务，之后的语句会逐条提交，无法再整体回滚。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_transactional_import_rejects_transaction_control() {
    let drop = "DROP SCHEMA IF EXISTS sql_file_tx CASCADE";
    let url = live_url("DB_CONNECT_TEST_POSTGRES_URL");
    let setup = [
        drop,
        "CREATE SCHEMA sql_file_tx",
        "CREATE TABLE sql_file_tx.t (id int PRIMARY KEY)",
    ];
    let test = ScriptTransactions::new("postgres", &url, ";\n", &setup).await;
    let mut wrong = Vec::new();
    for (index, control) in [
        "ABORT",
        "ABORT AND CHAIN",
        "END AND CHAIN",
        "/* a /* b */ c */ COMMIT",
        "PREPARE TRANSACTION 'sql_file_tx'",
    ]
    .into_iter()
    .enumerate()
    {
        test.observer.exec("TRUNCATE TABLE sql_file_tx.t").await;
        let script = [ONE, control, TWO].join(";\n");
        let result = test
            .live
            .import("sql_file_tx", &script, true, &format!("whole-{index}"))
            .await;
        let ids = test.ids().await;
        let rejected = matches!(&result, Err(error) if error.contains("显式事务控制语句"));
        if !rejected || !ids.is_empty() {
            wrong.push(format!("{control}\n  已提交 {ids:?}\n  {result:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    test.observer.exec(drop).await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_import_reports_uncommitted_transactions() {
    let drop = "DROP DATABASE IF EXISTS sql_file_tx";
    let url = live_url("DB_CONNECT_TEST_MYSQL_URL");
    let setup = [
        drop,
        "CREATE DATABASE sql_file_tx",
        "CREATE TABLE sql_file_tx.t (id INT PRIMARY KEY) ENGINE = InnoDB",
        "CREATE TABLE sql_file_tx.busy (id INT PRIMARY KEY, n INT) ENGINE = InnoDB",
        "INSERT INTO sql_file_tx.busy VALUES (1, 0), (2, 0), (3, 0), (4, 0), (5, 0)",
    ];
    let test = ScriptTransactions::new("mysql", &url, ";\n", &setup).await;
    const DDL: &str = "CREATE OR REPLACE VIEW sql_file_tx.v AS SELECT 1 AS id";
    const EXISTS: &str = "CREATE TABLE sql_file_tx.t (id INT)";
    const MANUAL: &str = "SET autocommit = 0";
    test.check(&[
        case(&["BEGIN", ONE], [0, 2, 0], &[]),
        case(
            &[ONE, "START TRANSACTION", TWO, "COMMIT", "BEGIN", THREE],
            [4, 2, 0],
            &["1", "2"],
        ),
        // 语句失败不会中止事务。
        case(
            &["BEGIN", ONE, TX_MISSING, TWO, "COMMIT"],
            [4, 0, 1],
            &["1", "2"],
        ),
        case(&["BEGIN", ONE, TX_MISSING, TWO], [0, 3, 1], &[]),
        // DDL 隐式提交，执行失败时也一样。
        case(&["BEGIN", ONE, DDL, TWO], [4, 0, 0], &["1", "2"]),
        case(&["BEGIN", ONE, EXISTS, TWO], [3, 0, 1], &["1", "2"]),
        case(&[MANUAL, ONE], [1, 1, 0], &[]),
        case(&[MANUAL, ONE, "COMMIT", TWO], [3, 1, 0], &["1"]),
        case(&[MANUAL, ONE, DDL, TWO], [3, 1, 0], &["1"]),
        case(&[MANUAL, ONE, EXISTS, TWO], [2, 1, 1], &["1"]),
        case(
            &[MANUAL, ONE, "SET autocommit = 1", TWO],
            [4, 0, 0],
            &["1", "2"],
        ),
        // 关闭自动提交后，查询也会开启事务，但没有需要提交的改动。
        case(
            &[MANUAL, ONE, "COMMIT", "SELECT * FROM sql_file_tx.t"],
            [4, 0, 0],
            &["1"],
        ),
        case(
            &[
                MANUAL,
                "DELIMITER //\nSELECT 1; INSERT INTO sql_file_tx.t VALUES (1)//",
            ],
            [1, 1, 0],
            &[],
        ),
        // 事务中再次 BEGIN 会提交前面的改动。
        case(&["BEGIN", ONE, "BEGIN", TWO], [2, 2, 0], &["1"]),
        case(&["BEGIN", ONE, "COMMIT AND CHAIN", TWO], [3, 1, 0], &["1"]),
        case(&["BEGIN", ONE, "ROLLBACK", TWO], [4, 0, 0], &["2"]),
        case(
            &["BEGIN", ONE, "SAVEPOINT s", TWO, "ROLLBACK TO s", THREE],
            [0, 6, 0],
            &[],
        ),
        // 自定义分隔符之间的多条语句算作一条。
        case(
            &["DELIMITER //\nBEGIN; INSERT INTO sql_file_tx.t VALUES (1)//"],
            [0, 1, 0],
            &[],
        ),
        case(
            &[
                "BEGIN",
                ONE,
                "DELIMITER //\nSELECT 1; COMMIT; BEGIN; INSERT INTO sql_file_tx.t VALUES (2)//",
            ],
            [2, 1, 0],
            &["1"],
        ),
        case(
            &["DELIMITER //\nCREATE OR REPLACE VIEW sql_file_tx.v AS SELECT 1; BEGIN; COMMIT//"],
            [1, 0, 0],
            &[],
        ),
    ])
    .await;
    test.check_interrupted("BEGIN", MYSQL.server.as_ref().unwrap())
        .await;

    // 死锁时服务器回滚整个事务，之后的语句不在事务中。
    test.observer.exec("TRUNCATE TABLE sql_file_tx.t").await;
    let script = "BEGIN; INSERT INTO sql_file_tx.t VALUES (1);
        UPDATE sql_file_tx.busy SET n = 1 WHERE id = 1; DO SLEEP(2);
        UPDATE sql_file_tx.busy SET n = 1 WHERE id = 5;
        INSERT INTO sql_file_tx.t VALUES (2);";
    // 改动的行更多，因此不会被选为牺牲者。
    let other = "BEGIN; UPDATE sql_file_tx.busy SET n = 2 WHERE id > 1; DO SLEEP(1); \
        UPDATE sql_file_tx.busy SET n = 2 WHERE id = 1; COMMIT;";
    let (import, other) = tokio::join!(
        test.live.import("sql_file_tx", script, false, "deadlock"),
        test.observer.import("sql_file_tx", other, false, "other"),
    );
    assert_eq!(other.unwrap().statements_failed, 0);
    let import = import.unwrap();
    assert!(import.failures[0].error.contains("1213"), "{import:?}");
    assert_eq!(
        (
            import.statements_ok,
            import.uncommitted_rolled_back,
            import.statements_failed
        ),
        (1, 4, 1)
    );
    assert_eq!(test.ids().await, ["2"]);
    assert_eq!(test.live.column("SELECT @@autocommit").await, ["1"]);
    test.observer.exec(drop).await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_import_reports_uncommitted_transactions() {
    let drop = [
        "DROP TABLE IF EXISTS sql_file_tx.t",
        "DROP SCHEMA IF EXISTS sql_file_tx",
    ];
    let url = live_url("DB_CONNECT_TEST_SQLSERVER_URL");
    let setup = [
        drop[0],
        drop[1],
        "CREATE SCHEMA sql_file_tx",
        "CREATE TABLE sql_file_tx.t (id int PRIMARY KEY)",
    ];
    let test = ScriptTransactions::new("sqlserver", &url, "\nGO\n", &setup).await;
    const IMPLICIT: &str = "SET IMPLICIT_TRANSACTIONS ON";
    test.check(&[
        case(&["BEGIN TRAN", ONE], [0, 2, 0], &[]),
        case(
            &["BEGIN TRANSACTION; INSERT INTO sql_file_tx.t VALUES (1)"],
            [0, 1, 0],
            &[],
        ),
        case(
            &[ONE, "BEGIN TRAN", TWO, "COMMIT", "BEGIN TRAN", THREE],
            [4, 2, 0],
            &["1", "2"],
        ),
        // 嵌套事务只有最外层的 COMMIT 才会提交。
        case(
            &["BEGIN TRAN", ONE, "BEGIN TRAN", TWO, "COMMIT"],
            [0, 5, 0],
            &[],
        ),
        case(
            &["BEGIN TRAN", ONE, "BEGIN TRAN", TWO, "COMMIT", "COMMIT"],
            [6, 0, 0],
            &["1", "2"],
        ),
        // 默认情况下语句失败不会中止事务。
        case(
            &["BEGIN TRAN", ONE, TX_MISSING, TWO, "COMMIT"],
            [4, 0, 1],
            &["1", "2"],
        ),
        // 开启 XACT_ABORT 后，出错时服务器回滚整个事务，之后的语句不在事务中。
        case(
            &["SET XACT_ABORT ON", "BEGIN TRAN", ONE, ONE, TWO, "COMMIT"],
            [2, 2, 2],
            &["2"],
        ),
        case(&["BEGIN TRAN", ONE, "ROLLBACK", TWO], [4, 0, 0], &["2"]),
        case(
            &[
                "BEGIN TRAN",
                ONE,
                "SAVE TRAN s",
                TWO,
                "ROLLBACK TRAN s",
                THREE,
            ],
            [0, 6, 0],
            &[],
        ),
        case(
            &[
                "BEGIN TRAN",
                ONE,
                "SAVE TRAN s",
                TWO,
                "ROLLBACK TRAN s",
                THREE,
                "COMMIT",
            ],
            [7, 0, 0],
            &["1", "3"],
        ),
        case(
            &[
                "BEGIN TRAN",
                ONE,
                "COMMIT; BEGIN TRAN; INSERT INTO sql_file_tx.t VALUES (2)",
            ],
            [2, 1, 0],
            &["1"],
        ),
        case(
            &[
                "BEGIN TRY BEGIN TRAN; INSERT INTO sql_file_tx.t VALUES (1), (1); COMMIT; END TRY \
               BEGIN CATCH ROLLBACK; END CATCH",
                TWO,
            ],
            [2, 0, 0],
            &["2"],
        ),
        case(&[IMPLICIT, ONE], [1, 1, 0], &[]),
        case(
            &["SELECT 1 BEGIN TRAN INSERT INTO sql_file_tx.t VALUES (1)"],
            [0, 1, 0],
            &[],
        ),
        case(
            &[IMPLICIT, ONE, "COMMIT", "SELECT * FROM sql_file_tx.t"],
            [4, 0, 0],
            &["1"],
        ),
    ])
    .await;
    // 归还连接池的会话不保留脚本的事务和设置。
    let options = "SELECT CAST(@@TRANCOUNT + (@@OPTIONS & 2) AS int)";
    assert_eq!(test.live.column(options).await, ["0"]);
    test.check_interrupted("BEGIN TRAN", SQLSERVER.server.as_ref().unwrap())
        .await;
    for sql in drop {
        test.observer.exec(sql).await;
    }
}

#[tokio::test]
async fn sqlite_import_leaves_no_session_state_in_the_pool() {
    let dir = tempfile::tempdir().unwrap();
    let (live, _observer) = sqlite_with_observer(&dir).await;
    let other = dir.path().join("other.sqlite");
    for transactional in [false, true] {
        let attach = format!("ATTACH '{}' AS other;", other.display());
        let script = format!(
            "{} PRAGMA case_sensitive_like = ON; PRAGMA recursive_triggers = ON;
             CREATE TEMP TABLE t (id INTEGER);",
            if transactional { "" } else { &attach }
        );
        let result = live
            .import(
                "main",
                &script,
                transactional,
                &format!("state-{transactional}"),
            )
            .await;
        let result = result.unwrap();
        assert_eq!(result.statements_failed, 0, "{:?}", result.failures);
        assert_eq!(live.column("SELECT 'A' LIKE 'a'").await, ["1"]);
        assert_eq!(live.column("PRAGMA recursive_triggers").await, ["0"]);
        assert_eq!(
            live.column("SELECT name FROM pragma_database_list").await,
            ["main"]
        );
        let temp = "SELECT count(*) FROM sqlite_temp_schema";
        assert_eq!(live.column(temp).await, ["0"]);
    }
}

/// 触发器体内的语句不得在导入时单独执行。
#[tokio::test]
async fn sqlite_import_keeps_trigger_bodies_whole() {
    let dir = tempfile::tempdir().unwrap();
    rusqlite::Connection::open(dir.path().join("db.sqlite")).unwrap();
    let live = sqlite_fixture(&dir, false).await;
    for sql in [
        "CREATE TABLE t (id INTEGER)",
        "CREATE TABLE keep (id INTEGER)",
        "INSERT INTO keep VALUES (1)",
    ] {
        live.exec(sql).await;
    }
    let script = "CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; DELETE FROM keep; END;";
    let result = live.import("main", script, false, "trigger").await.unwrap();
    assert_eq!((result.statements_ok, result.statements_failed), (1, 0));
    assert_eq!(live.column("SELECT id FROM keep").await, ["1"]);
    live.exec("INSERT INTO t VALUES (1)").await;
    assert!(live.column("SELECT id FROM keep").await.is_empty());
}

#[tokio::test]
async fn sqlite_triggers_survive_export_and_import() {
    let triggers = [
        "CREATE TRIGGER t_ai AFTER INSERT ON t WHEN new.id > 0 BEGIN\n  \
         INSERT INTO log VALUES ('add;' || CASE new.id WHEN 1 THEN 'one' ELSE 'it''s; END;' END);\n  \
         SELECT CASE WHEN 1 THEN 2 END; -- 注释; END;\n  \
         /* ; END; */ UPDATE t SET n = CASE WHEN n IS NULL THEN 0 ELSE n END;\nEND",
        "CREATE TRIGGER \"t;bd\" BEFORE DELETE ON t BEGIN DELETE FROM log; END",
    ];
    let definitions = "SELECT sql FROM sqlite_master WHERE type = 'trigger' ORDER BY name DESC";
    let source_dir = tempfile::tempdir().unwrap();
    rusqlite::Connection::open(source_dir.path().join("db.sqlite")).unwrap();
    let source = sqlite_fixture(&source_dir, false).await;
    source.exec("CREATE TABLE t (id INTEGER, n INTEGER)").await;
    source.exec("CREATE TABLE log (note TEXT)").await;
    for trigger in triggers {
        source.exec(trigger).await;
    }
    source.exec("INSERT INTO t (id) VALUES (1), (2)").await;
    let mut expected = source.column(definitions).await;
    expected.sort();
    let mut created = triggers.map(String::from).to_vec();
    created.sort();
    assert_eq!(expected, created);
    let exported = source.export("main", None, true, 100, None).await.unwrap();

    for transactional in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        rusqlite::Connection::open(dir.path().join("db.sqlite")).unwrap();
        let target = sqlite_fixture(&dir, false).await;
        // 脚本自带事务语句，不能再套一层整体事务。
        let script = if transactional {
            let script = exported.script.replace("BEGIN TRANSACTION;\n", "");
            script.replace("COMMIT;\n", "")
        } else {
            exported.script.clone()
        };
        let imported = target.import("main", &script, transactional, "round").await;
        let imported = imported.unwrap();
        assert_eq!(imported.statements_failed, 0, "{:?}", imported.failures);
        let mut actual = target.column(definitions).await;
        actual.sort();
        assert_eq!(actual, expected);
        let log = "SELECT note FROM log ORDER BY note";
        assert_eq!(target.column(log).await, ["add;it's; END;", "add;one"]);
        target.exec("DELETE FROM t WHERE id = 1").await;
        assert!(target.column(log).await.is_empty());
    }
}

/// 把 `setup` 建立的库整库导出，导入新库后返回两边的只读观察连接。
async fn sqlite_round_trip(
    dirs: &[tempfile::TempDir; 2],
    setup: &str,
    max_rows: u32,
) -> Result<(rusqlite::Connection, rusqlite::Connection, String), String> {
    let source = rusqlite::Connection::open(dirs[0].path().join("db.sqlite")).unwrap();
    source.execute_batch(setup).unwrap();
    let live = sqlite_fixture(&dirs[0], false).await;
    let exported = live.export("main", None, true, max_rows, None).await?;
    let target = rusqlite::Connection::open(dirs[1].path().join("db.sqlite")).unwrap();
    let live = sqlite_fixture(&dirs[1], false).await;
    let imported = live
        .import("main", &exported.script, false, "round")
        .await?;
    assert_eq!(imported.statements_failed, 0, "{:?}", imported.failures);
    assert_eq!(imported.uncommitted_rolled_back, 0);
    Ok((source, target, exported.script))
}

/// 查询结果的全部值，按 `quote` 的形式比较。
fn dump(db: &rusqlite::Connection, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let mut query = db.prepare(sql).unwrap();
    let width = query.column_count();
    let rows = query.query_map([], |row| (0..width).map(|i| row.get(i)).collect());
    rows.unwrap().map(Result::unwrap).collect()
}

#[tokio::test]
async fn sqlite_virtual_tables_survive_export_and_import() {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let setup = "
        CREATE VIRTUAL TABLE docs USING fts5(title, body UNINDEXED, tokenize = 'porter');
        INSERT INTO docs(rowid, title, body) VALUES (7, 'running fast', 'it''s'), (9, 'slow', NULL);
        INSERT INTO docs(docs, rank) VALUES ('rank', 'bm25(10.0)'), ('automerge', 6);
        CREATE TABLE docs_notes (docs_data TEXT);
        INSERT INTO docs_notes VALUES ('普通表');
        CREATE TABLE \"docs-content\" (id INTEGER);
        INSERT INTO \"docs-content\" VALUES (1);
        CREATE VIRTUAL TABLE docs_terms USING fts5vocab('docs', 'row');

        CREATE TABLE posts (id INTEGER PRIMARY KEY, title TEXT);
        CREATE VIRTUAL TABLE a_posts USING fts5(title, content = 'posts', content_rowid = 'id');
        CREATE TRIGGER posts_ai AFTER INSERT ON posts BEGIN
            INSERT INTO a_posts(rowid, title) VALUES (new.id, new.title);
        END;
        INSERT INTO posts VALUES (3, 'external apple'), (4, 'banana');
        CREATE VIEW post_view AS SELECT id AS rowid, upper(title) AS title FROM posts;
        CREATE VIRTUAL TABLE viewed USING fts5(title, content = [post_view]);
        INSERT INTO viewed(viewed) VALUES ('rebuild');

        CREATE VIRTUAL TABLE bare USING fts5(title, content = '');
        INSERT INTO bare(rowid, title) VALUES (11, 'contentless pear'), (12, 'plum');
        CREATE VIRTUAL TABLE removable USING fts5(title, content = \"\", contentless_delete = 1);
        INSERT INTO removable(rowid, title) VALUES (21, 'gone'), (22, 'kept');
        DELETE FROM removable WHERE rowid = 21;

        CREATE VIRTUAL TABLE old3 USING fts3(title);
        INSERT INTO old3(docid, title) VALUES (31, 'third');
        CREATE VIRTUAL TABLE old4 USING fts4(title, content=\"posts\");
        INSERT INTO old4(old4) VALUES ('rebuild');
        CREATE VIRTUAL TABLE bare4 USING fts4(title, content='');
        INSERT INTO bare4(docid, title) VALUES (41, 'fourth');
        CREATE VIRTUAL TABLE langs USING fts4(title, languageid=\"lid\");
        INSERT INTO langs(docid, title, lid) VALUES (51, 'bonjour', 2);

        CREATE VIRTUAL TABLE boxes USING rtree(id, x0, x1, +label);
        WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 300)
        INSERT INTO boxes SELECT i, i * 0.1, i * 0.1 + 0.7, 'box ' || i FROM n;";
    let (source, target, script) = sqlite_round_trip(&dirs, setup, 1000).await.unwrap();

    for query in [
        "SELECT type, name, sql FROM sqlite_schema ORDER BY type, name",
        "SELECT rowid, * FROM docs ORDER BY rowid",
        "SELECT rowid, rank FROM docs WHERE docs MATCH 'run'",
        "SELECT * FROM docs_config ORDER BY k",
        "SELECT * FROM docs_terms ORDER BY term",
        "SELECT * FROM docs_notes",
        "SELECT * FROM \"docs-content\"",
        "SELECT rowid, * FROM a_posts WHERE a_posts MATCH 'apple'",
        "SELECT rowid, * FROM viewed WHERE viewed MATCH 'banana'",
        "SELECT rowid, rank FROM bare WHERE bare MATCH 'pear OR plum' ORDER BY rowid",
        "SELECT rowid FROM removable WHERE removable MATCH 'gone OR kept'",
        "SELECT docid, title FROM old3 WHERE old3 MATCH 'third'",
        "SELECT docid, title FROM old4 WHERE old4 MATCH 'apple'",
        "SELECT docid FROM bare4 WHERE bare4 MATCH 'fourth'",
        "SELECT docid, title, lid FROM langs WHERE langs MATCH 'bonjour' AND lid = 2",
        "SELECT * FROM boxes ORDER BY id",
        "SELECT id FROM boxes WHERE x0 > 10 AND x1 < 12 ORDER BY id",
        "SELECT rtreecheck('boxes')",
    ] {
        let rows = dump(&source, query);
        assert!(!rows.is_empty(), "{query}");
        assert_eq!(dump(&target, query), rows, "{query}\n{script}");
    }
    // 导入后索引仍可写入，并通过完整性检查。
    target
        .execute_batch(
            "INSERT INTO posts VALUES (5, 'cherry');
             INSERT INTO bare(rowid, title) VALUES (13, 'fig');
             DELETE FROM removable WHERE rowid = 22;
             INSERT INTO docs(docs, rank) VALUES ('integrity-check', 1);
             INSERT INTO a_posts(a_posts, rank) VALUES ('integrity-check', 1);
             INSERT INTO bare(bare) VALUES ('integrity-check');
             INSERT INTO old3(old3) VALUES ('integrity-check');",
        )
        .unwrap();
    for query in [
        "SELECT rowid FROM a_posts WHERE a_posts MATCH 'cherry'",
        "SELECT rowid FROM bare WHERE bare MATCH 'fig'",
    ] {
        assert_eq!(dump(&target, query).len(), 1, "{query}");
    }
}

#[tokio::test]
async fn sqlite_export_refuses_virtual_tables_it_cannot_keep_intact() {
    let dir = tempfile::tempdir().unwrap();
    let db = rusqlite::Connection::open(dir.path().join("db.sqlite")).unwrap();
    db.execute_batch(
        "CREATE VIRTUAL TABLE bare USING fts5(title, content = '');
         INSERT INTO bare(rowid, title) VALUES (1, 'a'), (2, 'b'), (3, 'c');
         CREATE TABLE plain (id INTEGER);
         CREATE VIRTUAL TABLE posts_index USING fts5(title, content = 'posts');",
    )
    .unwrap();
    let live = sqlite_fixture(&dir, false).await;
    let export = async |table, include_data, max_rows| {
        live.export("main", table, include_data, max_rows, None)
            .await
            .map(|exported| exported.script)
    };
    let truncated = export(Some("bare"), true, 2).await.unwrap_err();
    assert!(truncated.contains("超过每表上限 2"), "{truncated}");
    let bare = export(Some("bare"), true, 100).await.unwrap();
    assert!(bare.contains("DELETE FROM \"bare_data\";"), "{bare}");
    let definition = export(Some("bare"), false, 2).await.unwrap();
    assert!(!definition.contains("bare_data"), "{definition}");
    let shadow = export(Some("bare_data"), true, 100).await.unwrap_err();
    assert!(shadow.contains("虚拟表的内部表"), "{shadow}");
    let external = export(Some("posts_index"), true, 100).await.unwrap();
    assert!(external.contains("请先导入内容表"), "{external}");
    let external = export(Some("posts_index"), false, 100).await.unwrap();
    assert!(!external.contains("rebuild"), "{external}");

    // 应用没有加载的扩展模块。
    db.execute_batch(
        "PRAGMA writable_schema = ON;
         INSERT INTO sqlite_schema VALUES
            ('table', 'places', 'places', 0, 'CREATE VIRTUAL TABLE places USING \"Spatial\"(x)');",
    )
    .unwrap();
    let live = sqlite_fixture(&dir, false).await;
    let unknown = live.export("main", None, true, 100, None).await;
    let unknown = unknown.err().unwrap();
    assert!(
        unknown.contains("虚拟表「places」使用的模块 spatial 不受支持"),
        "{unknown}"
    );
    live.export("main", Some("plain"), true, 100, None)
        .await
        .unwrap();
}

#[tokio::test]
async fn sqlite_export_keeps_the_bytes_of_unusual_text() {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let setup = "
        CREATE TABLE texts (id INTEGER PRIMARY KEY, value);
        INSERT INTO texts VALUES
            (1, CAST(x'ff' AS TEXT)), (2, CAST(x'61C328' AS TEXT)), (3, 'a' || char(0) || 'b'),
            (4, 'it''s \\ 正常'), (5, ''), (6, x'ff00'), (7, 0.1), (8, NULL);";
    let (source, target, _) = sqlite_round_trip(&dirs, setup, 100).await.unwrap();
    let query = "SELECT id, typeof(value), hex(value) FROM texts ORDER BY id";
    assert_eq!(dump(&source, query).len(), 8);
    assert_eq!(dump(&target, query), dump(&source, query));
}

#[tokio::test]
async fn read_only_connections_reject_import_before_path_authorization() {
    let dir = tempfile::tempdir().unwrap();
    rusqlite::Connection::open(dir.path().join("db.sqlite")).unwrap();
    let read_only = sqlite_fixture(&dir, true).await;
    for transactional in [false, true] {
        let error = read_only.import_ungranted(transactional).await;
        assert_eq!(error, READ_ONLY_ERROR);
    }
}

/// 惰性客户端不发起网络连接。
async fn clickhouse_offline(read_only: bool) -> Fixture {
    let mut fixture = Fixture::new();
    fixture.id = "clickhouse".into();
    let config = live_config(
        "clickhouse",
        "http://default@127.0.0.1:1/default",
        read_only,
    );
    let config: ConnectionConfig = serde_json::from_value(config).unwrap();
    let handle = build_clickhouse_client("127.0.0.1", 1, &config).unwrap();
    let state = fixture.state();
    state.connection_manager.lock().await.register(
        fixture.id.clone(),
        ActiveConnection {
            database: DatabasePoolHandle::ClickHouse(handle),
            ssh_tunnel: None,
            config,
            last_activity: Instant::now(),
        },
    );
    fixture
}

#[tokio::test]
async fn clickhouse_rejects_transactional_import_before_path_authorization() {
    let writable = clickhouse_offline(false).await;
    assert_eq!(
        writable.import_ungranted(true).await,
        CLICKHOUSE_TRANSACTION_ERROR
    );
    let ungranted = writable.import_ungranted(false).await;
    assert!(ungranted.contains("未授权读取"), "{ungranted}");

    let read_only = clickhouse_offline(true).await;
    assert_eq!(read_only.import_ungranted(true).await, READ_ONLY_ERROR);
}

#[tokio::test]
async fn export_checks_arguments_and_path_before_the_connection() {
    let fixture = Fixture::new();
    let error = fixture.export(" ", None, true, 1, None).await;
    assert_eq!(error.map(|_| ()).unwrap_err(), "请选择要导出的数据库");
    let error = fixture.export("main", Some(""), true, 1, None).await;
    assert_eq!(error.map(|_| ()).unwrap_err(), "请选择要导出的表");
    // 连接不存在时，已创建的临时文件也要清理。
    let error = fixture.export("main", None, true, 1, None).await;
    assert_eq!(error.map(|_| ()).unwrap_err(), "连接不存在");
}

/// 摘自 `mysqldump --triggers --events --routines` 5.7 的输出。
const MYSQLDUMP: &str = r"-- MySQL dump 10.13  Distrib 5.7.44
/*!40101 SET @OLD_SQL_MODE=@@SQL_MODE, SQL_MODE='NO_AUTO_VALUE_ON_ZERO' */;
CREATE TABLE `log` (`id` int(11) NOT NULL AUTO_INCREMENT PRIMARY KEY, `note` varchar(20));
CREATE TABLE `t` (`id` int(11) NOT NULL PRIMARY KEY, `n` int(11));

LOCK TABLES `t` WRITE;
/*!40000 ALTER TABLE `t` DISABLE KEYS */;
INSERT INTO `t` VALUES (1,1);
/*!40000 ALTER TABLE `t` ENABLE KEYS */;
UNLOCK TABLES;
/*!50003 SET @saved_sql_mode       = @@sql_mode */ ;
DELIMITER ;;
/*!50003 CREATE*/ /*!50003 TRIGGER t_ai AFTER INSERT ON t FOR EACH ROW BEGIN IF NEW.n > 0 THEN INSERT INTO log(note) VALUES ('a;;b'); END IF; END */;;
DELIMITER ;
/*!50003 SET sql_mode              = @saved_sql_mode */ ;

--
-- Dumping events for database 'dumpme'
--
/*!50106 DROP EVENT IF EXISTS `sweep` */;
DELIMITER ;;
/*!50003 SET @saved_time_zone      = @@time_zone */ ;;
/*!50106 CREATE*/ /*!50106 EVENT `sweep` ON SCHEDULE AT '2037-01-01 00:00:00' ON COMPLETION NOT PRESERVE ENABLE DO BEGIN DELETE FROM log; DELETE FROM t WHERE id < 0; END */ ;;
/*!50003 SET time_zone             = @saved_time_zone */ ;;
DELIMITER ;

--
-- Dumping routines for database 'dumpme'
--
/*!50003 DROP PROCEDURE IF EXISTS `p` */;
DELIMITER ;;
CREATE PROCEDURE `p`()
BEGIN SELECT 1; SELECT 2; END ;;
DELIMITER ;
/*!40101 SET SQL_MODE=@OLD_SQL_MODE */;

-- Dump completed on 2026-12-25  5:34:21
";

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_import_and_export() {
    let url = live_url("DB_CONNECT_TEST_MYSQL_URL");
    MYSQL.assert_live(&url).await;

    let live = Fixture::connect(live_config("mysql", &url, false)).await;
    let missing = live
        .import("sql_file_absent", "SELECT 1;", false, "absent")
        .await;
    let missing = missing.unwrap_err();
    assert!(missing.starts_with("切换数据库失败: "), "{missing}");

    live.exec("CREATE DATABASE sql_file_it").await;
    let dump = live
        .import("sql_file_it", MYSQLDUMP, false, "mysqldump")
        .await
        .unwrap();
    assert_eq!(dump.statements_failed, 0, "{:#?}", dump.failures);
    let programs = "SELECT trigger_name FROM information_schema.triggers \
                    WHERE trigger_schema = 'sql_file_it' UNION ALL \
                    SELECT event_name FROM information_schema.events \
                    WHERE event_schema = 'sql_file_it' UNION ALL \
                    SELECT routine_name FROM information_schema.routines \
                    WHERE routine_schema = 'sql_file_it'";
    assert_eq!(live.column(programs).await, ["t_ai", "sweep", "p"]);
    live.exec("INSERT INTO sql_file_it.t VALUES (2, 1)").await;
    let log = live.column("SELECT note FROM sql_file_it.log").await;
    assert_eq!(log, ["a;;b"]);

    // 分隔符之间的多条语句都会执行，后面的语句出错也要上报。
    let batch = "DELIMITER //\nSELECT 1; INSERT INTO t VALUES (3, 0)//\n\
                 SELECT 1; INSERT INTO t VALUES (3, 0)//";
    let batch = live.import("sql_file_it", batch, false, "batch").await;
    let batch = batch.unwrap();
    assert_eq!((batch.statements_ok, batch.statements_failed), (1, 1));
    let commit = "DELIMITER //\nINSERT INTO t VALUES (4, 0); COMMIT//";
    let commit = live.import("sql_file_it", commit, true, "batch-tx").await;
    assert!(commit.unwrap_err().contains("显式事务控制语句"));
    let ids = live
        .column("SELECT id FROM sql_file_it.t ORDER BY id")
        .await;
    assert_eq!(ids, ["1", "2", "3"]);
    MYSQL.cleanup(&live).await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库（需 root）"]
async fn mysql_live_export_never_drops_routines_silently() {
    let url = live_url("DB_CONNECT_TEST_MYSQL_URL");
    let live = Fixture::connect(live_config("mysql", &url, false)).await;
    let cleanup = async || {
        for sql in [
            "DROP DATABASE IF EXISTS export_routines",
            "DROP USER IF EXISTS export_reader",
        ] {
            live.exec(sql).await;
        }
    };
    cleanup().await;
    for sql in [
        "CREATE DATABASE export_routines",
        "CREATE TABLE export_routines.t (id INT PRIMARY KEY)",
        "CREATE PROCEDURE export_routines.hidden() SELECT 1",
        "CREATE USER export_reader IDENTIFIED BY 'reader'",
        "GRANT SELECT, TRIGGER, EVENT, EXECUTE ON export_routines.* TO export_reader",
    ] {
        live.exec(sql).await;
    }

    // 有执行权限的账号能列出例程，但读不到定义。
    let mut reader_url = reqwest::Url::parse(&url).unwrap();
    reader_url.set_username("export_reader").unwrap();
    reader_url.set_password(Some("reader")).unwrap();
    reader_url.set_path("export_routines");
    let reader = Fixture::connect(live_config("mysql", reader_url.as_str(), true)).await;
    let denied = reader
        .export("export_routines", None, true, 100, None)
        .await;
    let denied = denied.map(|_| ()).unwrap_err();
    assert!(denied.contains("无权查看例程 `hidden` 的定义"), "{denied}");
    let table = reader
        .export("export_routines", Some("t"), true, 100, None)
        .await;
    assert_eq!(table.unwrap().result.routines_exported, 0);

    // 库名区分大小写时，不能把另一个库的例程算进来。
    if live.column("SELECT @@lower_case_table_names").await == ["0"] {
        live.exec("DROP DATABASE IF EXISTS EXPORT_ROUTINES").await;
        live.exec("CREATE DATABASE EXPORT_ROUTINES").await;
        live.exec("CREATE FUNCTION EXPORT_ROUTINES.other() RETURNS INT DETERMINISTIC RETURN 1")
            .await;
        let exported = live.export("export_routines", None, true, 100, None).await;
        live.exec("DROP DATABASE EXPORT_ROUTINES").await;
        let exported = exported.unwrap();
        assert_eq!(exported.result.routines_exported, 1);
        assert!(!exported.script.contains("other"), "{}", exported.script);
    }
    // MariaDB 的 PACKAGE 无法导出，须报错而不是漏掉。
    let version = live.column("SELECT VERSION()").await;
    if version[0].contains("MariaDB") {
        let package = "SET sql_mode = 'ORACLE';\nDELIMITER //\n\
                       CREATE PACKAGE pkg AS FUNCTION f RETURN INT; END//\nDELIMITER ;";
        let created = live.import("export_routines", package, false, "package");
        assert_eq!(created.await.unwrap().statements_failed, 0);
        let refused = live.export("export_routines", None, true, 100, None).await;
        let refused = refused.map(|_| ()).unwrap_err();
        assert!(refused.contains("PACKAGE `pkg`"), "{refused}");
    }
    cleanup().await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_stored_programs_keep_their_sql_mode() {
    let url = live_url("DB_CONNECT_TEST_MYSQL_URL");
    let live = Fixture::connect(live_config("mysql", &url, false)).await;
    let cleanup = async || {
        live.exec("DROP DATABASE IF EXISTS sql_mode_it").await;
        live.exec("DROP DATABASE IF EXISTS sql_mode_it_copy").await;
    };
    cleanup().await;
    live.exec("CREATE DATABASE sql_mode_it").await;
    live.exec("CREATE DATABASE sql_mode_it_copy").await;
    // 同一脚本在一个会话中执行，`sql_mode` 才会作用于随后新建的对象。
    let source = "SET sql_mode = 'ANSI_QUOTES,PIPES_AS_CONCAT,NO_BACKSLASH_ESCAPES';\n\
        CREATE TABLE \"t\" (\"id\" INT, \"note\" VARCHAR(20));\n\
        CREATE FUNCTION \"j\"() RETURNS VARCHAR(20) DETERMINISTIC RETURN 'a\\n' || 'b';\n\
        CREATE PROCEDURE \"p\"() INSERT INTO \"sql_mode_it\".\"t\" VALUES (1, \"sql_mode_it\".\"j\"());\n\
        CREATE TRIGGER \"tr\" BEFORE INSERT ON \"sql_mode_it\".\"t\" FOR EACH ROW \
        SET NEW.\"note\" = NEW.\"note\" || '!';\n\
        CREATE EVENT \"ev\" ON SCHEDULE AT '2037-01-01 00:00:00' DO \
        DELETE FROM \"sql_mode_it\".\"t\" WHERE \"note\" = 'x' || 'y';\n\
        SET sql_mode = '';\n\
        CREATE FUNCTION plain() RETURNS VARCHAR(20) DETERMINISTIC RETURN 'a' || 'b';\n";
    let created = live.import("sql_mode_it", source, false, "modes").await;
    let created = created.unwrap();
    assert_eq!(created.statements_failed, 0, "{:#?}", created.failures);

    let exported = live.export("sql_mode_it", None, true, 100, None).await;
    let script = exported.unwrap().script;
    let import = live.import("sql_mode_it_copy", &script, false, "again");
    let imported = import.await.unwrap();
    assert_eq!(
        imported.statements_failed, 0,
        "{:#?}\n{script}",
        imported.failures
    );

    let modes = |database: &str| {
        format!(
            "SELECT CONCAT_WS('|', routine_name, sql_mode) FROM information_schema.routines \
             WHERE routine_schema = '{database}' UNION ALL \
             SELECT CONCAT_WS('|', trigger_name, sql_mode) FROM information_schema.triggers \
             WHERE trigger_schema = '{database}' UNION ALL \
             SELECT CONCAT_WS('|', event_name, sql_mode) FROM information_schema.events \
             WHERE event_schema = '{database}' ORDER BY 1"
        )
    };
    let expected = live.column(&modes("sql_mode_it")).await;
    assert_eq!(expected.len(), 5);
    assert_eq!(live.column(&modes("sql_mode_it_copy")).await, expected);
    // 过程、触发器和函数都作用于目标库，不再引用源库。
    live.exec("CALL sql_mode_it_copy.p()").await;
    let notes = "SELECT note FROM sql_mode_it_copy.t";
    assert_eq!(live.column(notes).await, ["a\\nb!"]);
    let source_rows = "SELECT COUNT(*) FROM sql_mode_it.t";
    assert_eq!(live.column(source_rows).await, ["0"]);
    let plain = "SELECT sql_mode_it_copy.plain()";
    assert_eq!(live.column(plain).await, ["0"]);
    let event = "SELECT COUNT(*) FROM information_schema.events \
                 WHERE event_schema = 'sql_mode_it_copy' AND event_definition LIKE '%sql_mode_it%'";
    assert_eq!(live.column(event).await, ["0"]);
    cleanup().await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_export_keeps_timestamps_across_time_zones() {
    let url = live_url("DB_CONNECT_TEST_MYSQL_URL");
    let connect = async |time_zone: &str| {
        let mut config = live_config("mysql", &url, false);
        config["session_init_commands"] = json!([format!("SET time_zone = '{time_zone}'")]);
        Fixture::connect(config).await
    };
    let source = connect("+08:00").await;
    let target = connect("-05:00").await;
    let cleanup = async || {
        for database in ["time_zone_it", "time_zone_it_copy"] {
            let drop = format!("DROP DATABASE IF EXISTS {database}");
            source.exec(&drop).await;
        }
    };
    cleanup().await;
    for sql in [
        "CREATE DATABASE time_zone_it",
        "CREATE TABLE time_zone_it.t (id INT PRIMARY KEY, \
         ts TIMESTAMP(3) NOT NULL DEFAULT '2024-01-01 08:00:00.000', \
         dt DATETIME NOT NULL DEFAULT '2024-01-01 08:00:00')",
        "INSERT INTO time_zone_it.t VALUES \
         (1, '2024-06-01 12:30:00.125', '2024-06-01 12:30:00')",
        "INSERT INTO time_zone_it.t (id) VALUES (2)",
        "CREATE EVENT time_zone_it.fixed ON SCHEDULE EVERY 1 DAY \
         STARTS '2037-01-01 00:00:00' DO SELECT 1",
        "CREATE TRIGGER time_zone_it.t_bi BEFORE INSERT ON time_zone_it.t \
         FOR EACH ROW SET NEW.id = NEW.id",
    ] {
        source.exec(sql).await;
    }
    // 事件记录的是创建时的会话时区，与导出所用的会话无关。
    let system = live_config("mysql", &url, false);
    let system = Fixture::connect(system).await;
    let create = "SET time_zone = 'SYSTEM';\nCREATE EVENT later \
                  ON SCHEDULE AT '2037-01-01 00:00:00' DO SELECT 1;";
    let created = system.import("time_zone_it", create, false, "event").await;
    assert_eq!(created.unwrap().statements_failed, 0);

    let rows = |database: &str| {
        format!("SELECT CONCAT_WS('|', id, UNIX_TIMESTAMP(ts), dt) FROM {database}.t ORDER BY id")
    };
    let events = |database: &str| {
        format!(
            "SELECT CONCAT_WS('|', event_name, time_zone, IFNULL(execute_at, starts)) \
             FROM information_schema.events WHERE event_schema = '{database}' ORDER BY event_name"
        )
    };
    let expected = source.column(&rows("time_zone_it")).await;
    assert_eq!(
        expected,
        [
            "1|1717216200.125|2024-06-01 12:30:00",
            "2|1704067200.000|2024-01-01 08:00:00"
        ]
    );
    let expected_events = target.column(&events("time_zone_it")).await;
    assert_eq!(expected_events.len(), 2, "{expected_events:?}");

    for (table, include_data) in [(None, true), (Some("t"), true), (None, false)] {
        let exported = source
            .export("time_zone_it", table, include_data, 100, None)
            .await;
        let script = exported.unwrap().script;
        for sql in [
            "DROP DATABASE IF EXISTS time_zone_it_copy",
            "CREATE DATABASE time_zone_it_copy",
        ] {
            target.exec(sql).await;
        }
        // 脚本执行完毕后会话时区恢复，后面的语句不受影响。
        let probe = format!(
            "{script}\nCREATE TABLE probe (tz VARCHAR(64));\nINSERT INTO probe VALUES (@@time_zone);"
        );
        let id = format!("time-zone-{table:?}-{include_data}");
        let imported = target.import("time_zone_it_copy", &probe, false, &id).await;
        let imported = imported.unwrap();
        assert_eq!(
            imported.statements_failed, 0,
            "{:#?}\n{script}",
            imported.failures
        );
        let probe = "SELECT tz FROM time_zone_it_copy.probe";
        assert_eq!(target.column(probe).await, ["-05:00"]);

        // 默认值也表示同一时刻。
        target
            .exec("INSERT INTO time_zone_it_copy.t (id) VALUES (3)")
            .await;
        let default = "3|1704067200.000|2024-01-01 08:00:00".to_string();
        let mut rows_expected = if include_data {
            expected.clone()
        } else {
            vec![]
        };
        rows_expected.push(default);
        assert_eq!(
            target.column(&rows("time_zone_it_copy")).await,
            rows_expected,
            "{script}"
        );
        if table.is_none() {
            let copied = target.column(&events("time_zone_it_copy")).await;
            assert_eq!(copied, expected_events, "{script}");
        }
        // 归还连接池的会话恢复为用户设置的时区。
        for (live, time_zone) in [(&source, "+08:00"), (&target, "-05:00")] {
            assert_eq!(live.column("SELECT @@time_zone").await, [time_zone]);
        }
    }
    let missing = source
        .export("time_zone_it", Some("missing"), true, 100, None)
        .await;
    assert!(missing.is_err());
    assert_eq!(source.column("SELECT @@time_zone").await, ["+08:00"]);
    cleanup().await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_export_keeps_float_values() {
    let url = live_url("DB_CONNECT_TEST_MYSQL_URL");
    let live = Fixture::connect(live_config("mysql", &url, false)).await;
    let cleanup = async || {
        for database in ["float_it", "float_it_copy"] {
            live.exec(&format!("DROP DATABASE IF EXISTS {database}"))
                .await;
        }
    };
    cleanup().await;
    for sql in [
        "CREATE DATABASE float_it",
        "CREATE DATABASE float_it_copy",
        // 列名开头的空格和反引号也要原样保留。
        "CREATE TABLE float_it.t (id INT PRIMARY KEY, ` f``` FLOAT, \
         u FLOAT UNSIGNED, z FLOAT UNSIGNED ZEROFILL, md FLOAT(10,3), \
         d DOUBLE, n DECIMAL(20,6), s VARCHAR(20), g FLOAT AS (u) STORED)",
        "INSERT INTO float_it.t (id, ` f```, u, z, md, d, n, s) VALUES \
         (1, 16777216, 16777216, 16777216, 16777.216, 16777217, 16777217.5, '16777217'), \
         (2, 123456.789, 123456.789, 123456.789, 123456.789, 123456.789, 123456.789, '1.50'), \
         (3, NULL, NULL, NULL, NULL, NULL, NULL, NULL), \
         (4, 3.4028234663852886e38, 3.4028234663852886e38, 3.4028234663852886e38, \
          999999.999, 1.7976931348623157e308, 99999999999999.999999, ''), \
         (5, -3.4028234663852886e38, 0, 0, -999999.999, -1.7976931348623157e308, 0, ''), \
         (6, 1.401298464324817e-45, 1.401298464324817e-45, 1.1754943508222875e-38, \
          0.001, 2.2250738585072014e-308, 0.000001, ''), \
         (7, -1.401298464324817e-45, 0.1, 0.1, -0.001, 0.1, -0.1, ''), \
         (8, '-0', 0, 0, '-0', '-0', 0, '-0'), \
         (9, -8388607.5, 0.33333334, 1.0000001, -0.125, 1e23, 1, '')",
    ] {
        live.exec(sql).await;
    }

    // FLOAT 能精确转成双精度，双精度的文本能精确还原；`ATAN2` 用来区分正负零。
    let rows = |database: &str| {
        let exact = ["` f```", "u", "z", "md", "d", "g"]
            .map(|c| format!("IFNULL(CONCAT({c} * 1e0, '/', ATAN2({c}, -1)), 'NULL')"));
        format!(
            "SELECT CONCAT_WS('|', id, {}, IFNULL(n, 'NULL'), IFNULL(s, 'NULL')) \
             FROM {database}.t ORDER BY id",
            exact.join(", ")
        )
    };
    let expected = live.column(&rows("float_it")).await;
    assert_eq!(expected.len(), 9);
    assert!(expected[0].starts_with("1|16777216/"), "{expected:?}");
    assert!(expected[1].starts_with("2|123456.7890625/"), "{expected:?}");

    for table in [None, Some("t")] {
        let exported = live.export("float_it", table, true, 100, None).await;
        let script = exported.unwrap().script;
        let names = "INSERT INTO `t` (`id`, ` f```, `u`, `z`, `md`, `d`, `n`, `s`) VALUES ";
        assert!(script.contains(names), "{script}");
        // 其他类型仍是服务器给出的文本。
        let first = "('1', '16777216', '16777216', '16777216', '16777.217', \
                     '16777217', '16777217.500000', '16777217')";
        assert!(script.contains(first), "{script}");

        live.exec("DROP TABLE IF EXISTS float_it_copy.t").await;
        let id = format!("float-{table:?}");
        let imported = live.import("float_it_copy", &script, false, &id).await;
        let imported = imported.unwrap();
        assert_eq!(
            imported.statements_failed, 0,
            "{:#?}\n{script}",
            imported.failures
        );
        assert_eq!(
            live.column(&rows("float_it_copy")).await,
            expected,
            "{script}"
        );
    }
    cleanup().await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_import_and_export() {
    POSTGRES
        .assert_live(&live_url("DB_CONNECT_TEST_POSTGRES_URL"))
        .await;
}

/// 只导出了部分分区或子表时不重建分区与继承关系，表按普通表导出，数据和约束仍须完整。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_export_keeps_incomplete_table_trees_as_plain_tables() {
    let url = live_url("DB_CONNECT_TEST_POSTGRES_URL");
    let live = Fixture::connect(live_config("postgres", &url, false)).await;
    // 架构与表同名，去除架构限定时不能连表名一起去掉。
    let schema = "Sql File Parts";
    let drop = [
        r#"DROP SCHEMA IF EXISTS "Sql File Parts" CASCADE"#,
        "DROP SCHEMA IF EXISTS sql_file_parts_other CASCADE",
    ];
    let create = [
        r#"CREATE SCHEMA "Sql File Parts""#,
        "CREATE SCHEMA sql_file_parts_other",
        r#"CREATE TABLE "Sql File Parts"."Sql File Parts"
           (id int PRIMARY KEY, CONSTRAINT id_positive CHECK (id > 0)) PARTITION BY RANGE (id)"#,
        r#"COMMENT ON COLUMN "Sql File Parts"."Sql File Parts".id IS 'x'"#,
        r#"CREATE TABLE "Sql File Parts".low PARTITION OF "Sql File Parts"."Sql File Parts"
           FOR VALUES FROM (0) TO (10)"#,
        r#"CREATE TABLE sql_file_parts_other.high PARTITION OF "Sql File Parts"."Sql File Parts"
           FOR VALUES FROM (10) TO (20)"#,
        r#"INSERT INTO "Sql File Parts"."Sql File Parts" VALUES (1), (11)"#,
        r#"CREATE TABLE "Sql File Parts".base (id int, CONSTRAINT id_positive CHECK (id > 0))"#,
        r#"CREATE TABLE "Sql File Parts".child () INHERITS ("Sql File Parts".base)"#,
        r#"CREATE TABLE sql_file_parts_other.child () INHERITS ("Sql File Parts".base)"#,
        r#"INSERT INTO "Sql File Parts".base VALUES (1)"#,
        r#"INSERT INTO "Sql File Parts".child VALUES (2)"#,
        "INSERT INTO sql_file_parts_other.child VALUES (3)",
    ];
    for sql in drop.iter().chain(&create) {
        live.exec(sql).await;
    }

    let parent = ("Sql File Parts", vec!["1", "11"]);
    let low = ("low", vec!["1"]);
    let base = ("base", vec!["1", "2", "3"]);
    let child = ("child", vec!["2"]);
    let cases = [
        (
            None,
            vec![parent.clone(), low.clone(), base.clone(), child.clone()],
        ),
        (Some("base"), vec![base]),
        (Some("child"), vec![child]),
        (Some("Sql File Parts"), vec![parent]),
        (Some("low"), vec![low]),
    ];
    let mut exports = Vec::new();
    for (table, expected) in cases {
        let exported = live.export(schema, table, true, 100, None).await.unwrap();
        exports.push((exported.script, expected));
    }
    for (index, (script, tables)) in exports.into_iter().enumerate() {
        for sql in drop {
            live.exec(sql).await;
        }
        // 事务中任意语句失败都会报错。
        let id = format!("parts-{index}");
        live.import("public", &script, true, &id).await.unwrap();
        for (table, ids) in tables {
            let sql = format!(r#"SELECT id FROM "{schema}"."{table}" ORDER BY id"#);
            assert_eq!(live.column(&sql).await, ids, "{script}");
            let sql = format!(
                "SELECT conname FROM pg_constraint \
                 WHERE conrelid = '\"{schema}\".\"{table}\"'::regclass AND contype = 'c'"
            );
            assert_eq!(live.column(&sql).await, ["id_positive"], "{script}");
        }
    }
    for sql in drop {
        live.exec(sql).await;
    }
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_import_and_export() {
    SQLSERVER
        .assert_live(&live_url("DB_CONNECT_TEST_SQLSERVER_URL"))
        .await;
}

/// 读取 sys.sql_expression_dependencies 默认需要 db_owner，只能查看定义的账号也要能导出并得到正确的顺序。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库（需 sysadmin），须加 --test-threads=1"]
async fn sqlserver_live_export_orders_objects_without_db_owner() {
    let url = live_url("DB_CONNECT_TEST_SQLSERVER_URL");
    let config = live_config("sqlserver", &url, false);
    let live = Fixture::connect(config.clone()).await;
    let password = config["password"].as_str().unwrap().replace('\'', "''");
    let drop_schema = [
        "DROP VIEW IF EXISTS sql_file_reader.a_dep, sql_file_reader.z_base",
        "DROP TABLE IF EXISTS sql_file_reader.a_items",
        "DROP FUNCTION IF EXISTS sql_file_reader.z_one",
        "DROP SCHEMA IF EXISTS sql_file_reader",
    ];
    let drop_user = "DROP USER IF EXISTS sql_file_reader";
    let drop_login = "IF SUSER_ID(N'sql_file_reader') IS NOT NULL DROP LOGIN sql_file_reader";
    for sql in drop_schema.into_iter().chain([drop_user, drop_login]) {
        live.exec(sql).await;
    }
    for sql in [
        &format!("CREATE LOGIN sql_file_reader WITH PASSWORD = N'{password}'"),
        "CREATE USER sql_file_reader FOR LOGIN sql_file_reader",
        "CREATE SCHEMA sql_file_reader",
        "CREATE VIEW sql_file_reader.z_base AS SELECT 1 AS id",
        "CREATE VIEW sql_file_reader.a_dep AS SELECT id FROM sql_file_reader.z_base",
        "CREATE FUNCTION sql_file_reader.z_one () RETURNS int AS BEGIN RETURN 1 END",
        "CREATE TABLE sql_file_reader.a_items (id int DEFAULT sql_file_reader.z_one())",
        "GRANT SELECT, VIEW DEFINITION ON SCHEMA::sql_file_reader TO sql_file_reader",
    ] {
        live.exec(sql).await;
    }

    let mut reader_config = config;
    reader_config["username"] = "sql_file_reader".into();
    let reader = Fixture::connect(reader_config).await;
    let exported = reader
        .export("sql_file_reader", None, true, 100, None)
        .await
        .unwrap();
    let state = reader.state();
    let mut manager = state.connection_manager.lock().await;
    manager.disconnect(&reader.id).await.unwrap();
    drop(manager);

    for sql in drop_schema.into_iter().chain([drop_user]) {
        live.exec(sql).await;
    }
    let sessions =
        "SELECT count(*) FROM sys.dm_exec_sessions WHERE login_name = N'sql_file_reader'";
    eventually("登录的连接关闭", async || {
        live.column(sessions).await == ["0"]
    })
    .await;
    live.exec(drop_login).await;

    assert_eq!(exported.result.views_exported, 2);
    let imported = live
        .import("sql_file_reader", &exported.script, false, "reader")
        .await
        .unwrap();
    assert_eq!(imported.statements_failed, 0, "{}", exported.script);
    assert_eq!(
        live.column("SELECT id FROM sql_file_reader.a_dep").await,
        ["1"]
    );
    live.exec("INSERT INTO sql_file_reader.a_items DEFAULT VALUES")
        .await;
    assert_eq!(
        live.column("SELECT id FROM sql_file_reader.a_items").await,
        ["1"]
    );
    for sql in drop_schema {
        live.exec(sql).await;
    }
}

#[tokio::test]
#[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
async fn clickhouse_live_import_and_export() {
    CLICKHOUSE.assert_live(&clickhouse_live_url()).await;
}

fn clickhouse_live_url() -> String {
    let mut url = reqwest::Url::parse(&live_url("CLICKHOUSE_URL")).unwrap();
    let user = std::env::var("CLICKHOUSE_USER").unwrap_or_else(|_| "default".into());
    url.set_username(&user).unwrap();
    let password = std::env::var("CLICKHOUSE_PASSWORD").unwrap_or_default();
    url.set_password(Some(&password)).unwrap();
    url.set_path("default");
    url.into()
}

/// 库中每个对象及其行数；内部表的名称含 UUID，重建后会变，统一写作 `.inner`。
/// Kafka 表不可读取，只列出名称。
async fn clickhouse_row_counts(live: &Fixture, database: &str) -> Vec<String> {
    let names =
        format!("SELECT name FROM system.tables WHERE database = '{database}' ORDER BY name");
    let mut counts = Vec::new();
    for name in live.column(&names).await {
        let count = if name == "kafka" {
            "-".into()
        } else {
            let count = format!("SELECT toString(count()) FROM {database}.`{name}`");
            live.column(&count).await.remove(0)
        };
        let shown = if name.starts_with(".inner_id.") {
            ".inner"
        } else {
            &name
        };
        counts.push(format!("{shown}|{count}"));
    }
    counts.sort();
    counts
}

#[tokio::test]
#[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
async fn clickhouse_live_export_restores_every_row_once() {
    let live = Fixture::connect(live_config("clickhouse", &clickhouse_live_url(), false)).await;
    let drop = "DROP DATABASE IF EXISTS sql_file_rows SYNC";
    live.exec(drop).await;
    for sql in [
        "CREATE DATABASE sql_file_rows",
        "CREATE TABLE sql_file_rows.src (id Int32) ENGINE = MergeTree ORDER BY id",
        "CREATE TABLE sql_file_rows.tgt (id Int32) ENGINE = MergeTree ORDER BY id",
        "CREATE TABLE sql_file_rows.mem (id Int32) ENGINE = Memory",
        // 视图存在之前的行：内部表的行数与来源表不同，只能靠自己的数据恢复。
        "INSERT INTO sql_file_rows.src VALUES (1), (2), (3)",
        "INSERT INTO sql_file_rows.mem VALUES (1)",
        "CREATE MATERIALIZED VIEW sql_file_rows.to_tgt TO sql_file_rows.tgt \
         AS SELECT id FROM sql_file_rows.src",
        "CREATE MATERIALIZED VIEW sql_file_rows.z_own ENGINE = MergeTree ORDER BY id \
         AS SELECT id FROM sql_file_rows.src",
        "CREATE VIEW sql_file_rows.y_ids AS SELECT id FROM sql_file_rows.z_own",
        // 名称排在前面，创建时却需要后面的视图已存在。
        "CREATE MATERIALIZED VIEW sql_file_rows.a_chain ENGINE = MergeTree ORDER BY id \
         AS SELECT z.id AS id FROM sql_file_rows.z_own z \
         LEFT JOIN sql_file_rows.y_ids y ON y.id = z.id",
        "CREATE MATERIALIZED VIEW sql_file_rows.refreshed REFRESH EVERY 1 YEAR \
         ENGINE = MergeTree ORDER BY id EMPTY AS SELECT id FROM sql_file_rows.src",
        "CREATE MATERIALIZED VIEW sql_file_rows.appended REFRESH EVERY 1 YEAR APPEND \
         TO sql_file_rows.tgt EMPTY AS SELECT id FROM sql_file_rows.src",
        "INSERT INTO sql_file_rows.src VALUES (4), (5)",
        "INSERT INTO sql_file_rows.a_chain VALUES (7)",
        "INSERT INTO sql_file_rows.refreshed VALUES (8), (9)",
        "CREATE TABLE sql_file_rows.dist AS sql_file_rows.src \
         ENGINE = Distributed('default', 'sql_file_rows', 'src')",
        "CREATE TABLE sql_file_rows.merged AS sql_file_rows.src \
         ENGINE = Merge('sql_file_rows', '^(src|tgt)$')",
        "CREATE TABLE sql_file_rows.buffered AS sql_file_rows.src \
         ENGINE = Buffer('sql_file_rows', 'src', 1, 10, 100, 10000, 1000000, 10000000, 100000000)",
        "CREATE TABLE sql_file_rows.func AS numbers(5)",
        "CREATE TABLE sql_file_rows.kafka (id Int32) ENGINE = Kafka SETTINGS \
         kafka_broker_list = '127.0.0.1:1', kafka_topic_list = 't', \
         kafka_group_name = 'g', kafka_format = 'CSV'",
    ] {
        live.exec(sql).await;
    }
    let expected = clickhouse_row_counts(&live, "sql_file_rows").await;
    for part in [
        "src|5",
        "tgt|2",
        "z_own|2",
        "a_chain|1",
        "refreshed|2",
        "dist|5",
    ] {
        assert!(expected.contains(&part.to_string()), "{part} {expected:?}");
    }

    let whole = live.export("sql_file_rows", None, true, 100, None).await;
    let whole = whole.unwrap();
    // 内部表随视图重建，不单独计数。
    assert_eq!(whole.result.tables_exported, 8);
    assert_eq!(whole.result.views_exported, 6);
    // src 5、tgt 2、mem 1，以及三个自有数据的物化视图 2 + 1 + 2。
    assert_eq!(whole.result.insert_rows, 13);
    // 14 个对象的结构，加 6 份数据。
    let mut progress = vec![(0, 20)];
    progress.extend((15..=20).map(|current| (current, 20)));
    progress.push((20, 20));
    assert_eq!(whole.progress, progress);
    let capped = live.export("sql_file_rows", None, true, 1, None).await;
    let capped = capped.unwrap();
    assert_eq!(capped.result.insert_rows, 6);

    // 用户明确选择的表带数据导出；读取会消费消息的表除外。
    let mut singles = Vec::new();
    for table in ["dist", "kafka"] {
        let single = live
            .export("sql_file_rows", Some(table), true, 100, None)
            .await;
        let single = single.unwrap().result;
        singles.push((single.tables_exported, single.insert_rows));
    }
    assert_eq!(singles, [(1, 5), (1, 0)]);

    let import = async |script: &str, id: &str| {
        live.exec(drop).await;
        live.exec("CREATE DATABASE sql_file_rows").await;
        let imported = live.import("sql_file_rows", script, false, id).await;
        let imported = imported.unwrap();
        assert_eq!(
            imported.statements_failed, 0,
            "{:#?}\n{script}",
            imported.failures
        );
        // 若创建时会刷新，留出时间让它写入。
        live.exec("SELECT sleep(1)").await;
    };
    import(&whole.script, "rows").await;
    assert_eq!(
        clickhouse_row_counts(&live, "sql_file_rows").await,
        expected
    );
    // 导入后的视图照常工作，每行只写入一次。
    live.exec("INSERT INTO sql_file_rows.src VALUES (6)").await;
    let counts = clickhouse_row_counts(&live, "sql_file_rows").await;
    for part in ["src|6", "tgt|3", "z_own|3"] {
        assert!(counts.contains(&part.to_string()), "{part} {counts:?}");
    }

    // 截断按每个对象自己的行数计算，不会由来源表的写入带出更多行。
    import(&capped.script, "capped").await;
    let counts = clickhouse_row_counts(&live, "sql_file_rows").await;
    for part in [
        "src|1",
        "tgt|1",
        "z_own|1",
        "a_chain|1",
        "refreshed|1",
        "dist|1",
    ] {
        assert!(counts.contains(&part.to_string()), "{part} {counts:?}");
    }
    live.exec(drop).await;
}

/// `Ordinary` 与 `Memory` 库的对象没有 UUID，内部表按视图名命名为 `.inner.<视图名>`。
/// 前者已弃用且默认不能创建，这里用后者。
#[tokio::test]
#[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
async fn clickhouse_live_export_restores_views_without_uuids() {
    let live = Fixture::connect(live_config("clickhouse", &clickhouse_live_url(), false)).await;
    let drop = "DROP DATABASE IF EXISTS sql_file_no_uuid SYNC";
    for sql in [
        drop,
        "CREATE DATABASE sql_file_no_uuid ENGINE = Memory",
        "CREATE TABLE sql_file_no_uuid.src (id Int32) ENGINE = Memory",
        "CREATE MATERIALIZED VIEW sql_file_no_uuid.own ENGINE = Memory \
         AS SELECT id FROM sql_file_no_uuid.src",
        "INSERT INTO sql_file_no_uuid.src VALUES (1), (2)",
    ] {
        live.exec(sql).await;
    }
    let counts = clickhouse_row_counts(&live, "sql_file_no_uuid").await;
    assert_eq!(counts, [".inner.own|2", "own|2", "src|2"]);
    let exported = live.export("sql_file_no_uuid", None, true, 100, None).await;
    let exported = exported.unwrap();
    assert_eq!(exported.result.tables_exported, 1);
    assert_eq!(exported.result.insert_rows, 4);

    live.exec(drop).await;
    live.exec("CREATE DATABASE sql_file_no_uuid").await;
    let imported = live
        .import("sql_file_no_uuid", &exported.script, false, "no-uuid")
        .await;
    let imported = imported.unwrap();
    assert_eq!(imported.statements_failed, 0, "{:#?}", imported.failures);
    let counts = clickhouse_row_counts(&live, "sql_file_no_uuid").await;
    assert_eq!(counts, [".inner|2", "own|2", "src|2"]);
    live.exec(drop).await;
}
