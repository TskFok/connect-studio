//! 各引擎的导入导出：通过真实的命令验证脚本内容、统计、进度、事务、取消和只读防护。

use super::*;
use crate::db_ws::db::adapter::ClickHouseDatabaseAdapter;
use crate::db_ws::db::clickhouse::build_clickhouse_client;
use crate::db_ws::db::connection::{
    ActiveConnection, ActiveDatabaseConnection, ClickHouseActiveConnection,
};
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
    /// `None` 表示导出找不到任何表：SQL Server 的 `sys.objects.type` 是 `char(2)`，
    /// 导出却拿它与 `U` 比较。这是已知缺陷，修复后应改为与其他引擎相同的预期。
    table_progress: Option<&'static [(u64, u64)]>,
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
        let exports_tables = self.table_progress.is_some();
        let rows = |count: u64| if exports_tables { count } else { 0 };
        assert_eq!(whole.result.insert_rows, rows(4));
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
            .await;
        if let Some(progress) = self.table_progress {
            let table = table.unwrap();
            assert_eq!(counts(&table), [1, 0, 0, 0]);
            assert_eq!(table.result.insert_rows, 3);
            assert_eq!(table.progress, progress, "{}", self.kind);
            assert!(table.script.contains("INSERT INTO"));
            assert!(!table.script.contains("child"), "{}", table.script);
            let capped = live
                .export(self.database, Some("parent"), true, 2, None)
                .await;
            assert_eq!(capped.unwrap().result.insert_rows, 2);
        } else {
            let error = table.map(|_| ()).unwrap_err();
            assert_eq!(error, "找不到可导出的表「parent」");
        }
        let capped = live
            .export(self.database, None, true, 1, None)
            .await
            .unwrap();
        assert_eq!(capped.result.insert_rows, rows(2), "上限按表计算");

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
    table_progress: Some(&[(0, 2), (2, 2)]),
    missing_table_error: "找不到可导出的表「missing」",
    separator: ";\n",
    items: "items",
    import_items: "items",
    server: None,
};

const MYSQL: Engine = Engine {
    kind: "mysql",
    database: "sql_file_it",
    drop: &["DROP DATABASE IF EXISTS sql_file_it"],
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
            "INSERT INTO `parent` (`id`, `name`, `raw`, `amount`, `created`, `doubled`) VALUES ('1', ",
            "/* trigger `child_bi` */",
            "/* event `later` */",
            "SET FOREIGN_KEY_CHECKS=1;",
        ],
    },
    table_progress: Some(&[]),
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
            "CREATE TABLE \"parent\"",
            "/* routine touch() */",
            "INSERT INTO \"parent\" (\"id\", \"name\", \"raw\", \"amount\", \"created\", \"doubled\") VALUES ('1', ",
            "/* foreign key \"child_fk\" */",
            "/* trigger \"child_bi\" */",
        ],
    },
    table_progress: Some(&[(0, 2), (2, 2)]),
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
    }),
};

const SQLSERVER: Engine = Engine {
    kind: "sqlserver",
    database: "sql_file_it",
    drop: &[
        "DROP VIEW IF EXISTS sql_file_it.parent_names",
        "DROP PROCEDURE IF EXISTS sql_file_it.touch",
        "DROP TABLE IF EXISTS sql_file_it.child, sql_file_it.parent, sql_file_it.zz_items",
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
        counts: [0, 1, 1, 0],
        progress: &[(0, 5), (5, 5)],
        contains: &[
            "IF SCHEMA_ID(N'sql_file_it') IS NULL EXEC(N'CREATE SCHEMA [sql_file_it]');",
            "/* view [parent_names] */",
            "CREATE NONCLUSTERED INDEX [child_parent] ON [sql_file_it].[child] ([parent_id] ASC);",
            "/* routine touch */",
            "/* foreign key [child_fk] */",
            "/* trigger [child_ai] */",
        ],
    },
    table_progress: None,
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
    table_progress: Some(&[(0, 2), (2, 2)]),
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
            database: ActiveDatabaseConnection::ClickHouse(ClickHouseActiveConnection {
                adapter: ClickHouseDatabaseAdapter::new(handle),
                ssh_tunnel: None,
            }),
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
