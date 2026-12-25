//! 各引擎的导入导出：通过真实的命令验证脚本内容、统计、进度、事务、取消和只读防护。

use super::*;
use crate::db_ws::db::clickhouse::build_clickhouse_client;
use crate::db_ws::db::connection::{ActiveConnection, DatabasePoolHandle};
use crate::db_ws::models::types::{
    ConnectionConfig, ExportSqlFileResult, ImportSqlFileResult, SqlExecuteResult,
};
use crate::db_ws::AppState;
use crate::local_paths::LocalPathGrants;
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
    counts: [u32; 4],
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
        assert_eq!(counts(&table), [1, 0, 0, 0]);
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
        counts: [2, 1, 1, 0],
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
        "CREATE EVENT sql_file_it.later ON SCHEDULE AT '2037-01-01 00:00:00' DO SELECT 1",
        "CREATE TABLE sql_file_it.zz_items (id INT PRIMARY KEY) ENGINE = InnoDB",
    ],
    whole: Whole {
        counts: [3, 1, 1, 1],
        progress: &[
            (0, 6),
            (1, 6),
            (2, 6),
            (3, 6),
            (4, 6),
            (5, 6),
            (6, 6),
            (6, 6),
        ],
        contains: &[
            "-- Source database (metadata only): sql_file_it | include_data: true | max_rows_per_table: 100",
            "CREATE TABLE `parent`",
            "INSERT INTO `parent` (`id`, `name`, `raw`, `amount`, `created`) VALUES ('1', ",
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
            ],
            target: "sql_file_it_copy",
            create_target: &["CREATE DATABASE sql_file_it_copy DEFAULT CHARACTER SET utf8mb4"],
            exercise: &["UPDATE {}.child SET id = 2"],
            table: &["SELECT CONCAT_WS('|', id, price, total, note, label) FROM {}.types ORDER BY id"],
            whole: &[
                "SELECT CONCAT_WS('|', id, name, HEX(raw), amount, created, doubled) \
                 FROM {}.parent ORDER BY id",
                "SELECT CONCAT_WS('|', id, parent_id) FROM {}.child",
                "SELECT name FROM {}.parent_names ORDER BY name",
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
        counts: [3, 1, 1, 0],
        progress: &[(0, 11), (11, 11)],
        contains: &[
            "CREATE SCHEMA IF NOT EXISTS \"sql_file_it\";",
            "CREATE SEQUENCE parent_id_seq ",
            "CREATE TABLE \"parent\"",
            "/* routine touch() */",
            "INSERT INTO \"parent\" (\"id\", \"name\", \"raw\", \"amount\", \"created\") OVERRIDING SYSTEM VALUE VALUES ('1', ",
            "/* foreign key \"child_fk\" */",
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
            ],
            target: "sql_file_it",
            create_target: &[],
            exercise: &[
                "INSERT INTO {}.parent (name) VALUES ('next')",
                "INSERT INTO {}.shared (note) VALUES ('next')",
            ],
            table: &[
                "SELECT concat_ws('|', id, always, by_default, note, label) FROM {}.types ORDER BY id",
                "SELECT nextval(pg_get_serial_sequence('{}.types', c))::text \
                 FROM unnest(ARRAY['id', 'always', 'by_default']) AS c",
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
            ],
        },
    }),
};

const SQLSERVER: Engine = Engine {
    kind: "sqlserver",
    database: "sql_file_it",
    drop: &[
        "DROP VIEW IF EXISTS sql_file_it.parent_names",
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
        counts: [3, 1, 1, 0],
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
        counts: [3, 1, 0, 0],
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
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_import_and_export() {
    POSTGRES
        .assert_live(&live_url("DB_CONNECT_TEST_POSTGRES_URL"))
        .await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_import_and_export() {
    SQLSERVER
        .assert_live(&live_url("DB_CONNECT_TEST_SQLSERVER_URL"))
        .await;
}

#[tokio::test]
#[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
async fn clickhouse_live_import_and_export() {
    let mut url = reqwest::Url::parse(&live_url("CLICKHOUSE_URL")).unwrap();
    let user = std::env::var("CLICKHOUSE_USER").unwrap_or_else(|_| "default".into());
    url.set_username(&user).unwrap();
    let password = std::env::var("CLICKHOUSE_PASSWORD").unwrap_or_default();
    url.set_password(Some(&password)).unwrap();
    url.set_path("default");
    CLICKHOUSE.assert_live(url.as_str()).await;
}
