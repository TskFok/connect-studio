//! 查询与执行命令：通过真实的命令验证各引擎的结果、只读防护、登记时机与取消行为。

use super::read_only_tests::{
    mysql, postgres, postgres_pool, sqlite, sqlite_config, sqlserver, Fixture,
};
use super::{
    cancel_query, cancel_table_query, delete_rows, execute_sql, execute_sql_script, explain_sql,
    get_session_info, query_full_rows, query_table_count, query_table_data, stop_sql_script,
    update_row, TableSortField,
};
use crate::db_ws::db::clickhouse::build_clickhouse_client;
use crate::db_ws::db::connection::{ConnectionManager, DatabasePoolHandle};
use crate::db_ws::db::sql_utils::MAX_SQL_LENGTH;
use crate::db_ws::db::sqlite::SqlitePoolHandle;
use crate::db_ws::models::types::{
    QueryResult, SessionInfo, SqlExecuteResult, SqlScriptSummary, TablePageNavigation,
    TablePageResult,
};
use crate::db_ws::DbAppState;
use rusqlite::functions::FunctionFlags;
use serde_json::{json, Value as JsonValue};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{Manager, State};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TABLE: &str = "adapter_query";
const ROLLED_BACK: Option<&str> =
    Some("事务未提交，已自动回滚；请把 BEGIN 到 COMMIT 放在同一次执行中");
const TABLE_CANCELLED: &str = "表数据加载已中断";
const SQLSERVER_CANCEL_UNSUPPORTED: &str = "SQL Server 暂不支持取消当前查询";
const CLICKHOUSE_CANCEL_UNSUPPORTED: &str = "ClickHouse 暂不支持主动取消查询";
const MYSQL_READ_ONLY: &str =
    "当前连接为只读模式，仅允许 SELECT/SHOW/DESCRIBE/EXPLAIN/WITH/TABLE 及 USE 等读操作";
const POSTGRES_READ_ONLY: &str =
    "当前连接为只读模式，仅允许 SELECT/SHOW/EXPLAIN/WITH/TABLE/VALUES 等读操作";
const SQLITE_READ_ONLY: &str = "当前连接为只读模式，仅允许 SELECT/EXPLAIN/安全 PRAGMA 等读操作";
const SQLSERVER_READ_ONLY: &str = "当前连接为只读模式，仅允许 SELECT/WITH SELECT/SHOWPLAN 等读操作";
const CLICKHOUSE_READ_ONLY: &str =
    "当前连接为只读模式，仅允许 SELECT/SHOW/DESCRIBE/EXPLAIN/WITH 等读操作";

fn clickhouse(url: &str) -> DatabasePoolHandle {
    let url = reqwest::Url::parse(url).unwrap();
    let config = serde_json::from_value(json!({
        "database_type": "clickhouse",
        "name": "t",
        "host": url.host_str().unwrap(),
        "port": url.port().unwrap(),
        "username": url.username(),
        "password": url.password(),
        "database": url.path().trim_start_matches('/'),
    }))
    .unwrap();
    let handle =
        build_clickhouse_client(url.host_str().unwrap(), url.port().unwrap(), &config).unwrap();
    DatabasePoolHandle::ClickHouse(handle)
}

#[derive(Default)]
struct Page {
    page: u32,
    sort: Vec<(&'static str, &'static str)>,
    filter: Option<&'static str>,
    columns: Option<Vec<String>>,
    skip_count: bool,
    navigation: Option<TablePageNavigation>,
    execution: Option<&'static str>,
}

impl Fixture {
    fn state(&self) -> State<'_, DbAppState> {
        self.app.state()
    }

    async fn count(
        &self,
        database: &str,
        filter: Option<&str>,
        execution: Option<&str>,
    ) -> Result<u64, String> {
        query_table_count(
            self.state(),
            self.id.clone(),
            database.into(),
            TABLE.into(),
            filter.map(Into::into),
            execution.map(Into::into),
        )
        .await
    }

    async fn page(&self, database: &str, page: Page) -> Result<TablePageResult, String> {
        let sort = page.sort.iter().map(|(column, order)| TableSortField {
            column: column.to_string(),
            order: order.to_string(),
        });
        query_table_data(
            self.state(),
            self.id.clone(),
            database.into(),
            TABLE.into(),
            page.page,
            10,
            Some(sort.collect()),
            page.filter.map(Into::into),
            page.columns,
            Some(page.skip_count),
            page.navigation,
            page.execution.map(Into::into),
        )
        .await
    }

    async fn full(
        &self,
        database: &str,
        values: Vec<JsonValue>,
        keys: Option<Vec<HashMap<String, JsonValue>>>,
        columns: Option<Vec<String>>,
    ) -> Result<QueryResult, String> {
        query_full_rows(
            self.state(),
            self.id.clone(),
            database.into(),
            TABLE.into(),
            "id".into(),
            values,
            keys,
            columns,
        )
        .await
    }

    async fn run(
        &self,
        database: Option<&str>,
        sql: &str,
        execution: Option<&str>,
    ) -> Result<SqlExecuteResult, String> {
        execute_sql(
            self.state(),
            self.id.clone(),
            database.map(Into::into),
            sql.into(),
            execution.map(Into::into),
        )
        .await
    }

    /// 执行脚本，返回逐条回传的结果和结束状态。
    async fn script(
        &self,
        database: Option<&str>,
        statements: &[&str],
        execution: Option<&str>,
    ) -> Result<(Vec<JsonValue>, SqlScriptSummary), String> {
        let results = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let sink = results.clone();
        let channel = Channel::new(move |body| {
            let InvokeResponseBody::Json(json) = body else {
                panic!("结果应为 JSON");
            };
            sink.lock().push(serde_json::from_str(&json).unwrap());
            Ok(())
        });
        let summary = execute_sql_script(
            self.state(),
            self.id.clone(),
            database.map(Into::into),
            statements.iter().map(|sql| sql.to_string()).collect(),
            execution.map(Into::into),
            channel,
        )
        .await?;
        let results = std::mem::take(&mut *results.lock());
        assert_eq!(results.len(), summary.completed as usize);
        Ok((results, summary))
    }

    async fn session(&self, database: Option<&str>) -> Result<SessionInfo, String> {
        get_session_info(self.state(), self.id.clone(), database.map(Into::into)).await
    }

    async fn cancel(&self, execution: &str) -> Result<bool, String> {
        cancel_query(self.state(), self.id.clone(), execution.into()).await
    }

    async fn registered(&self, execution: &str) -> bool {
        let queries = self.state().running_queries.clone();
        let queries = queries.lock().await;
        queries.contains_key(execution)
    }
}

/// PostgreSQL 的文本协议和 ClickHouse 的 64 位整数以字符串返回，比较时统一成文本。
fn text(value: &JsonValue) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string)
}

fn ids(result: &QueryResult) -> Vec<i64> {
    let index = result.columns.iter().position(|c| c == "id").unwrap();
    let rows = result.rows.iter();
    rows.map(|row| text(&row[index]).parse().unwrap()).collect()
}

fn single(result: Result<SqlExecuteResult, String>) -> String {
    let result = result.unwrap();
    assert_eq!(result.result_type, "select");
    text(&result.rows.unwrap()[0][0])
}

fn error<T>(result: Result<T, String>) -> String {
    result.map(|_| ()).unwrap_err()
}

struct Engine {
    kind: &'static str,
    /// 测试表所在的库；PostgreSQL 与 SQL Server 为 schema。
    database: &'static str,
    create_table: &'static str,
    /// 游标翻页只有 MySQL 与 PostgreSQL 支持。
    cursor: bool,
    /// 只请求 `name` 时实际返回的列：除 SQLite 外都会补上主键。
    selected: &'static [&'static str],
    read_only_error: &'static str,
    /// 只能在此引擎上执行的读语句和期望值，证明 `database` 参数的效果。
    current_database: Option<(&'static str, &'static str, &'static str)>,
}

const MYSQL: Engine = Engine {
    kind: "mysql",
    database: "t",
    create_table: "CREATE TABLE t.adapter_query (id int PRIMARY KEY, name varchar(32), grp int)",
    cursor: true,
    selected: &["name", "id"],
    read_only_error: MYSQL_READ_ONLY,
    current_database: Some((
        "information_schema",
        "SELECT DATABASE()",
        "information_schema",
    )),
};
const POSTGRES: Engine = Engine {
    kind: "postgres",
    database: "public",
    create_table: "CREATE TABLE adapter_query (id int PRIMARY KEY, name varchar(32), grp int)",
    cursor: true,
    selected: &["name", "id"],
    read_only_error: POSTGRES_READ_ONLY,
    current_database: Some((" pg_catalog ", "SELECT current_schema()", "pg_catalog")),
};
const SQLITE: Engine = Engine {
    kind: "sqlite",
    database: "main",
    create_table: "CREATE TABLE adapter_query (id INTEGER PRIMARY KEY, name TEXT, grp INTEGER)",
    cursor: false,
    selected: &["name"],
    read_only_error: SQLITE_READ_ONLY,
    current_database: None,
};
const SQLSERVER: Engine = Engine {
    kind: "sqlserver",
    database: "dbo",
    create_table: "CREATE TABLE adapter_query (id int PRIMARY KEY, name nvarchar(32), grp int)",
    cursor: false,
    selected: &["name", "id"],
    read_only_error: SQLSERVER_READ_ONLY,
    current_database: None,
};
const CLICKHOUSE: Engine = Engine {
    kind: "clickhouse",
    database: "default",
    create_table: "CREATE TABLE adapter_query (id Int32, name String, grp Int32) \
                   ENGINE = MergeTree ORDER BY id",
    cursor: false,
    selected: &["name", "id"],
    read_only_error: CLICKHOUSE_READ_ONLY,
    current_database: Some((" system ", "SELECT currentDatabase()", "system")),
};

impl Engine {
    async fn create(&self, live: &Fixture) {
        let _ = self
            .exec(live, "DROP TABLE IF EXISTS adapter_query", None)
            .await;
        self.exec(live, self.create_table, None).await.unwrap();
        // id 为 1..=25，grp 为 id 除以 5 的余数。
        let rows = (1..=25).map(|id| format!("({id}, 'n{id}', {})", id % 5));
        let rows = rows.collect::<Vec<_>>().join(", ");
        let insert = format!("INSERT INTO adapter_query (id, name, grp) VALUES {rows}");
        let inserted = self.exec(live, &insert, Some("insert")).await.unwrap();
        assert_eq!(
            (inserted.result_type.as_str(), inserted.affected_rows),
            ("modify", Some(self.affected(25)))
        );
        assert_eq!((inserted.columns, inserted.rows), (None, None));
    }

    async fn exec(
        &self,
        live: &Fixture,
        sql: &str,
        execution: Option<&str>,
    ) -> Result<SqlExecuteResult, String> {
        live.run(Some(self.database), sql, execution).await
    }

    /// ClickHouse 不报告影响行数，固定为 0。
    fn affected(&self, rows: u64) -> u64 {
        if self.kind == "clickhouse" {
            0
        } else {
            rows
        }
    }

    async fn assert_table_reads(&self, live: &Fixture) {
        let db = self.database;
        assert_eq!(live.count(db, None, None).await, Ok(25));
        assert_eq!(live.count(db, Some("id > 20"), Some("c1")).await, Ok(5));
        assert_eq!(live.count(db, Some("  "), None).await, Ok(25));
        for execution in [None, Some("c2")] {
            let rejected = live.count(db, Some("id = 1; SELECT 1"), execution).await;
            assert_eq!(rejected, Err("WHERE 子句包含非法字符".to_string()));
        }

        // 排序、筛选、翻页和总数；ClickHouse 按有没有执行标识走两条路径，结果必须相同。
        for execution in [None, Some("p1")] {
            let page = Page {
                page: 2,
                sort: vec![("grp", "desc"), ("id", "ASC")],
                filter: Some("id > 10"),
                execution,
                ..Page::default()
            };
            let page = live.page(db, page).await.unwrap();
            assert_eq!(page.result.columns, ["id", "name", "grp"]);
            assert_eq!(ids(&page.result), [16, 21, 15, 20, 25], "{execution:?}");
            assert_eq!(text(&page.result.rows[0][1]), "n16");
            assert_eq!(page.result.total, 15);
            assert_eq!(page.executed_sql.is_some(), self.cursor);
            assert!(page.pagination.is_none(), "多列排序不能使用游标");
        }
        let rejected = Page {
            page: 1,
            filter: Some("1=1 -- x"),
            ..Page::default()
        };
        assert_eq!(
            error(live.page(db, rejected).await),
            "WHERE 子句包含非法注释"
        );

        let selected = Page {
            page: 1,
            sort: vec![("id", "DESC")],
            columns: Some(vec!["name".into()]),
            skip_count: true,
            ..Page::default()
        };
        let selected = live.page(db, selected).await.unwrap().result;
        assert_eq!(selected.columns, self.selected);
        assert_eq!(text(&selected.rows[0][0]), "n25");
        assert_eq!((selected.rows.len(), selected.total), (10, 0));
        let empty = Page {
            page: 1,
            filter: Some("id < 0"),
            ..Page::default()
        };
        let empty = live.page(db, empty).await.unwrap().result;
        assert_eq!((empty.rows.len(), empty.total), (0, 0));
        assert_eq!(empty.columns, ["id", "name", "grp"]);

        self.assert_cursor(live).await;
    }

    async fn assert_cursor(&self, live: &Fixture) {
        let go = |page, navigation| {
            live.page(
                self.database,
                Page {
                    page,
                    sort: vec![("id", "ASC")],
                    filter: Some("id > 2"),
                    skip_count: true,
                    navigation,
                    ..Page::default()
                },
            )
        };
        let cursor = |direction: &str, token: Option<String>| {
            Some(TablePageNavigation {
                direction: direction.into(),
                cursor: token.expect("应提供游标"),
            })
        };
        let first = go(1, None).await.unwrap();
        assert_eq!(ids(&first.result), (3..=12).collect::<Vec<_>>());
        if !self.cursor {
            assert!(first.pagination.is_none());
            // 不支持游标的引擎忽略导航参数，仍按页号取数。
            let ignored = go(2, cursor("next", Some("unknown".into()))).await.unwrap();
            assert_eq!(ids(&ignored.result), (13..=22).collect::<Vec<_>>());
            return;
        }
        let uses_offset = |page: &TablePageResult| {
            let sql = page.executed_sql.as_deref().unwrap();
            sql.contains("OFFSET 10") || sql.contains("LIMIT 10, 10")
        };
        let next = first.pagination.unwrap().next_cursor;
        let second = go(2, cursor("next", next.clone())).await.unwrap();
        assert_eq!(ids(&second.result), (13..=22).collect::<Vec<_>>());
        assert!(!uses_offset(&second), "{:?}", second.executed_sql);
        let previous = second.pagination.unwrap().previous_cursor;
        let back = go(1, cursor("previous", previous)).await.unwrap();
        assert_eq!(ids(&back.result), (3..=12).collect::<Vec<_>>());

        // 查询不影响游标；写语句成功后游标随元数据一起失效，退回按页号取数。
        self.exec(live, "SELECT 1", None).await.unwrap();
        let kept = go(2, cursor("next", next.clone())).await.unwrap();
        assert!(!uses_offset(&kept));
        let write = "UPDATE adapter_query SET name = 'n1' WHERE id = 1";
        self.exec(live, write, None).await.unwrap();
        let reset = go(2, cursor("next", next)).await.unwrap();
        assert!(uses_offset(&reset), "{:?}", reset.executed_sql);
        assert_eq!(ids(&reset.result), (13..=22).collect::<Vec<_>>());
    }

    async fn assert_full_rows(&self, live: &Fixture) {
        let db = self.database;
        let all = live.full(db, vec![json!(3), json!(7)], None, None).await;
        let all = all.unwrap();
        assert_eq!(all.columns, ["id", "name", "grp"]);
        assert_eq!((ids(&all), all.total), (vec![3, 7], 2));

        // 只有 MySQL 按 `select_columns` 取列，其余引擎返回整行。
        let selected = Some(vec!["name".to_string()]);
        let partial = live.full(db, vec![json!(3)], None, selected).await.unwrap();
        let expected: &[&str] = if self.kind == "mysql" {
            &["name", "id"]
        } else {
            &["id", "name", "grp"]
        };
        assert_eq!(partial.columns, expected);

        // `primary_keys` 优先于单列主键值。
        let keys = Some(vec![HashMap::from([("id".to_string(), json!(9))])]);
        let by_keys = live.full(db, vec![json!(3)], keys.clone(), None).await;
        assert_eq!(ids(&by_keys.unwrap()), [9]);
        let only_keys = live.full(db, vec![], keys, None).await;
        assert_eq!(ids(&only_keys.unwrap()), [9]);
        assert!(live.full(db, vec![], None, None).await.is_err());
    }

    async fn assert_execution(&self, live: &Fixture) {
        let query = "SELECT id, name FROM adapter_query WHERE id <= 2 ORDER BY id";
        let rows = self.exec(live, query, Some("e1")).await.unwrap();
        assert_eq!(rows.result_type, "select");
        assert_eq!(rows.columns.unwrap(), ["id", "name"]);
        let values = rows.rows.unwrap();
        let values = values.iter().map(|row| (text(&row[0]), text(&row[1])));
        assert_eq!(
            values.collect::<Vec<_>>(),
            [("1".into(), "n1".into()), ("2".into(), "n2".into())]
        );
        assert_eq!(rows.affected_rows, None);
        assert!(rows.message.starts_with("返回 2 行"), "{}", rows.message);

        let failed = self.exec(live, "SELECT * FROM adapter_missing", Some("e2"));
        assert!(failed.await.is_err());
        for finished in ["insert", "e1", "e2"] {
            assert!(!live.registered(finished).await, "{finished} 应已移除");
        }
        if let Some((database, sql, expected)) = self.current_database {
            assert_eq!(single(live.run(Some(database), sql, None).await), expected);
        }

        if self.kind != "clickhouse" {
            let write = "UPDATE adapter_query SET grp = 9 WHERE id > 23";
            let updated = self.exec(live, write, None).await.unwrap();
            assert_eq!(updated.affected_rows, Some(2));
            assert!(updated.message.contains("影响 2 行"));
            let write = "DELETE FROM adapter_query WHERE id = 25";
            let deleted = self.exec(live, write, Some("e3")).await.unwrap();
            assert_eq!(deleted.affected_rows, Some(1));
        }
    }

    /// 读语句可用，写语句被拒绝且没有登记残留。
    async fn assert_read_only(&self, read_only: &Fixture) {
        let count = "SELECT count(*) FROM adapter_query";
        let before = single(self.exec(read_only, count, Some("r1")).await);
        for (sql, execution) in [
            ("INSERT INTO adapter_query (id) VALUES (99)", None),
            ("DROP TABLE adapter_query", Some("r2")),
        ] {
            assert_eq!(
                error(self.exec(read_only, sql, execution).await),
                self.read_only_error
            );
        }
        assert!(!read_only.registered("r2").await);
        assert_eq!(single(self.exec(read_only, count, None).await), before);
        assert!(read_only.count(self.database, None, None).await.is_ok());
    }

    async fn assert_explain(&self, live: &Fixture) {
        let explain = |sql: &str, analyze| {
            explain_sql(
                live.state(),
                live.id.clone(),
                Some(self.database.into()),
                sql.into(),
                analyze,
            )
        };
        let sql = " SELECT * FROM adapter_query WHERE id = 1 ";
        let plan = explain(sql, false).await.unwrap();
        assert_eq!(plan.result_type, "select");
        assert!(!plan.rows.unwrap().is_empty());
        if !matches!(self.kind, "sqlserver") {
            for comment in ["", "-- 说明\n", "/* a */ -- b\n/* c */ "] {
                let prefixed = format!("{comment}explain SELECT * FROM adapter_query");
                let prefixed = explain(&prefixed, false).await;
                assert!(!prefixed.unwrap().rows.unwrap().is_empty());
                let plain = format!("{comment}SELECT * FROM adapter_query");
                let plain = explain(&plain, false).await;
                assert!(!plain.unwrap().rows.unwrap().is_empty());
            }
        }
        // MySQL 5.7 没有 EXPLAIN ANALYZE，因此只断言语句确实带上了 ANALYZE。
        let analyzed = explain(sql, true).await;
        match self.kind {
            "mysql" => {
                if let Err(error) = analyzed {
                    assert!(error.starts_with("执行 SQL 失败"), "{error}");
                }
            }
            "postgres" => {
                let rows = analyzed.unwrap().rows.unwrap();
                assert!(rows.iter().any(|row| text(&row[0]).contains("actual time")));
            }
            "sqlite" => assert_eq!(error(analyzed), "SQLite 暂不支持 EXPLAIN ANALYZE"),
            "sqlserver" => assert_eq!(error(analyzed), "SQL Server 暂不支持 EXPLAIN ANALYZE"),
            _ => assert!(analyzed.is_ok(), "ClickHouse 忽略 analyze"),
        }
        assert!(explain("SELECT * FROM adapter_missing", false)
            .await
            .is_err());
    }

    async fn assert_session(&self, live: &Fixture, read_only: &Fixture) {
        for (fixture, client_read_only) in [(live, false), (read_only, true)] {
            let info = fixture.session(Some(self.database)).await.unwrap();
            assert!(!info.version.is_empty());
            let expected = match self.kind {
                // SQL Server 报告连接所在的数据库，而不是 schema。
                "sqlserver" => single(fixture.execute("SELECT DB_NAME()").await),
                _ => self.database.to_string(),
            };
            assert_eq!(info.database, Some(expected));
            // MySQL 与 PostgreSQL 只报告服务器状态，SQLite 与 SQL Server 把客户端只读也算进去，
            // ClickHouse 只影响写权限。
            let (server_read_only, writable) = match self.kind {
                "mysql" | "postgres" => (false, true),
                "clickhouse" => (false, !client_read_only),
                _ => (client_read_only, !client_read_only),
            };
            assert_eq!(
                (info.server_read_only, info.grant_write_capable),
                (server_read_only, writable)
            );
            let has_connection_id = !matches!(self.kind, "sqlite" | "clickhouse");
            assert_eq!(info.connection_id > 0, has_connection_id);
        }
    }

    async fn assert_all(&self, connect: impl Fn() -> DatabasePoolHandle) {
        let live = Fixture::new(self.kind, connect(), false).await;
        let read_only = Fixture::new(self.kind, connect(), true).await;
        self.assert_commands(&live, &read_only).await;
    }

    async fn assert_commands(&self, live: &Fixture, read_only: &Fixture) {
        self.create(live).await;
        self.assert_table_reads(live).await;
        self.assert_full_rows(live).await;
        self.assert_execution(live).await;
        self.assert_read_only(read_only).await;
        self.assert_explain(live).await;
        self.assert_session(live, read_only).await;
        self.exec(live, "DROP TABLE adapter_query", None)
            .await
            .unwrap();
    }
}

fn live_url(name: &str) -> String {
    std::env::var(name).expect("需要隔离测试数据库")
}

#[tokio::test]
async fn sqlite_query_commands() {
    let live = Fixture::new("sqlite", sqlite("").await, false).await;
    SQLITE.create(&live).await;
    SQLITE.assert_table_reads(&live).await;
    SQLITE.assert_full_rows(&live).await;
    SQLITE.assert_execution(&live).await;
    SQLITE.assert_explain(&live).await;

    let read_only = sqlite("CREATE TABLE adapter_query (id INTEGER PRIMARY KEY)").await;
    let read_only = Fixture::new("sqlite", read_only, true).await;
    SQLITE.assert_read_only(&read_only).await;
    SQLITE.assert_session(&live, &read_only).await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库 t"]
async fn mysql_live_query_commands() {
    let url = live_url("DB_CONNECT_TEST_MYSQL_URL");
    let opts = mysql_async::Opts::from_url(&url).unwrap();
    MYSQL.assert_all(|| mysql(opts.clone())).await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_query_commands() {
    let url = live_url("DB_CONNECT_TEST_POSTGRES_URL");
    POSTGRES.assert_all(|| postgres(postgres_pool(&url))).await;
}

/// 补读的整行必须与表浏览逐值一致：前端用主键值匹配两者，并直接用补读的值生成 INSERT。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_full_rows_match_table_page() {
    let url = live_url("DB_CONNECT_TEST_POSTGRES_URL");
    let live = Fixture::new("postgres", postgres(postgres_pool(&url)), false).await;
    let schema = "full_rows_types";
    let drop_schema = "DROP SCHEMA IF EXISTS full_rows_types CASCADE";
    live.execute(drop_schema).await.unwrap();
    for sql in [
        "CREATE SCHEMA full_rows_types",
        "CREATE TYPE full_rows_types.mood AS ENUM ('ok', 'bad')",
        "CREATE TABLE full_rows_types.adapter_query (\
         code char(6), at timestamptz, ref uuid, amount numeric(30,10), flag bool, \
         note text, big int8, ratio float8, doc jsonb, raw json, tags text[], nums int[], \
         day date, ts timestamp, span interval, bin bytea, ip inet, feel full_rows_types.mood, \
         missing numeric, PRIMARY KEY (note, code, at, ref, amount, flag))",
        r#"INSERT INTO full_rows_types.adapter_query
           SELECT 'ab', '2026-01-02 03:04:05.678+00', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11',
                  12345678901234567890.0000000001, true, note, 9007199254740993, 0.1,
                  '{"a": [1, null]}', '{"b":1}', ARRAY['x,y', NULL, 'q"'], ARRAY[1, 2],
                  '2026-01-02', '2026-01-02 03:04:05', '1 day 02:00:00', '\x00ff', '10.0.0.1',
                  'ok', NULL
           FROM unnest(ARRAY['1.10', 'o''k', 'a\'' OR true --']) AS note"#,
    ] {
        live.execute(sql).await.unwrap();
    }

    let page = query_table_data(
        live.state(),
        live.id.clone(),
        schema.into(),
        TABLE.into(),
        1,
        10,
        None,
        None,
        None,
        None,
        None,
        None,
    );
    let page = page.await.unwrap().result;
    assert_eq!(page.rows.len(), 3);
    let missing = page.columns.iter().position(|c| c == "missing").unwrap();
    let key_columns = ["note", "code", "at", "ref", "amount", "flag"];
    for row in &page.rows {
        for (index, value) in row.iter().enumerate() {
            let column = &page.columns[index];
            assert_eq!(value.is_null(), index == missing, "{column}");
        }
        let values = page.columns.iter().cloned().zip(row.iter().cloned());
        let key: HashMap<_, _> = values
            .filter(|(column, _)| key_columns.contains(&column.as_str()))
            .collect();
        let full = live.full(schema, vec![], Some(vec![key.clone()]), None);
        let full = full.await.unwrap();
        assert_eq!(full.columns, page.columns);
        assert_eq!(full.rows, std::slice::from_ref(row));

        let mut partial = key;
        partial.remove("code");
        let partial = live.full(schema, vec![], Some(vec![partial]), None).await;
        assert_eq!(error(partial), "存在主键信息不完整的行");
    }
    live.execute(drop_schema).await.unwrap();
}

/// 分页走文本协议、整行走二进制协议，两者的值必须一致；二进制主键可以用于定位。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库 t"]
async fn mysql_live_full_rows_match_table_page() {
    let url = live_url("DB_CONNECT_TEST_MYSQL_URL");
    let opts = mysql_async::Opts::from_url(&url).unwrap();
    let live = Fixture::new("mysql", mysql(opts), false).await;
    for sql in [
        "DROP TABLE IF EXISTS t.adapter_query",
        "CREATE TABLE t.adapter_query (id binary(4), part varbinary(8), \
         amount decimal(38,10), price decimal(10,2), at datetime, ts datetime(3), stamp timestamp(6) NULL, \
         day date, span time, ticks time(2), single float, twice double, big bigint unsigned, \
         yr year, note varchar(20), PRIMARY KEY (part, id))",
        "INSERT INTO t.adapter_query VALUES \
         (x'FF00FF01', 'k1', 12345678901234567890.0000000001, 1.50, '2024-01-02', \
          '2024-01-02 03:04:05.120', '2024-01-02 03:04:05.000001', '2024-01-02', '-98:03:04', \
          '01:02:03.4', 1.1, 0.1, 18446744073709551615, 2024, 'a; b -- c'), \
         (x'00000001', x'FE', 0, -2, '2024-01-02 03:04:05', '2024-01-02', '2024-01-02', \
          '2024-01-02', '00:00:00', '00:00:00', -2.5, 1e100, 1, 1999, '')",
    ] {
        live.execute(sql).await.unwrap();
    }
    let page = async |filter: Option<&str>| {
        let page = query_table_data(
            live.state(),
            live.id.clone(),
            "t".into(),
            TABLE.into(),
            1,
            10,
            None,
            filter.map(str::to_string),
            None,
            None,
            None,
            None,
        );
        page.await.unwrap().result
    };
    let all = page(None).await;
    let texts: Vec<_> = all.rows[0].iter().map(text).collect();
    assert_eq!(
        texts,
        [
            "0xFF00FF01",
            "k1",
            "12345678901234567890.0000000001",
            "1.5",
            "2024-01-02 00:00:00",
            "2024-01-02 03:04:05.120",
            "2024-01-02 03:04:05.000001",
            "2024-01-02",
            "-98:03:04",
            "01:02:03.40",
            "1.1",
            "0.1",
            "18446744073709551615",
            "2024",
            "a; b -- c",
        ]
    );
    let key = |row: &[serde_json::Value]| {
        HashMap::from([
            ("id".into(), row[0].clone()),
            ("part".into(), row[1].clone()),
        ])
    };
    for row in &all.rows {
        let full = live.full("t", vec![], Some(vec![key(row)]), None);
        let full = full.await.unwrap();
        assert_eq!(full.columns, all.columns);
        assert_eq!(full.rows, std::slice::from_ref(row));
    }
    // 筛选值中的分号和注释符号只是文本。
    let filtered = page(Some("`note` = 'a; b -- c'")).await;
    assert_eq!(filtered.rows, all.rows[..1]);
    live.execute("DROP TABLE t.adapter_query").await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_query_commands() {
    let url = live_url("DB_CONNECT_TEST_SQLSERVER_URL");
    SQLSERVER.assert_all(|| sqlserver(&url)).await;
}

#[tokio::test]
#[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
async fn clickhouse_live_query_commands() {
    let url = clickhouse_live_url();
    CLICKHOUSE.assert_all(|| clickhouse(&url)).await;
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

async fn eventually(what: &str, condition: impl AsyncFn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition().await {
        assert!(Instant::now() < deadline, "等待超时：{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库 t"]
async fn mysql_live_cancel_query() {
    let url = live_url("DB_CONNECT_TEST_MYSQL_URL");
    let opts = mysql_async::Opts::from_url(&url).unwrap();
    let live = Fixture::new("mysql", mysql(opts), false).await;
    let create = "CREATE TABLE IF NOT EXISTS t.adapter_cancel (id int)";
    live.execute(create).await.unwrap();

    // 早到的取消：语句不会执行。
    assert_eq!(live.cancel("early").await, Ok(true));
    let write = "INSERT INTO t.adapter_cancel VALUES (1)";
    let early = live.run(None, write, Some("early")).await;
    assert_eq!(error(early), "已请求取消查询");
    let rows = single(live.execute("SELECT count(*) FROM t.adapter_cancel").await);
    assert_eq!(rows, "0");

    let started = Instant::now();
    let query = live.run(
        None,
        "SELECT SLEEP(20), 'adapter_cancel_probe'",
        Some("late"),
    );
    let cancel = async {
        eventually("查询开始执行", async || {
            let running = "SELECT count(*) FROM information_schema.processlist \
                           WHERE info LIKE 'SELECT SLEEP(20), ''adapter_cancel_probe%'";
            single(live.execute(running).await) == "1"
        })
        .await;
        live.cancel("late").await
    };
    let (query, cancelled) = tokio::join!(query, cancel);
    assert_eq!(cancelled, Ok(true));
    assert!(query.is_err());
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(live.cancel("late").await, Ok(false), "已完成");
    let reused = live.run(None, "SELECT 1", Some("late")).await;
    assert_eq!(error(reused), "MySQL 查询执行标识已使用");

    live.execute("DROP TABLE t.adapter_cancel").await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_cancel_query() {
    let url = live_url("DB_CONNECT_TEST_POSTGRES_URL");
    let live = Fixture::new("postgres", postgres(postgres_pool(&url)), false).await;
    let started = Instant::now();
    let query = live.run(Some("public"), "SELECT pg_sleep(20)", Some("late"));
    let cancel = async {
        eventually("登记取消句柄", async || live.registered("late").await).await;
        live.cancel("late").await
    };
    let (query, cancelled) = tokio::join!(query, cancel);
    assert_eq!(cancelled, Ok(true));
    assert_eq!(error(query), "查询已取消");
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(live.cancel("late").await, Ok(false), "登记项应已移除");
    // 服务器上的查询也已停止，连接池仍可用。
    let running = "SELECT count(*) FROM pg_stat_activity \
                   WHERE state = 'active' AND query = 'SELECT pg_sleep(20)'";
    eventually("服务器停止查询", async || {
        single(live.execute(running).await) == "0"
    })
    .await;
}

/// 不支持取消的引擎：执行中取消报错，查询照常完成并移除登记项。
async fn assert_cancel_unsupported(live: Fixture, sql: &str, message: &str) {
    let query = live.run(None, sql, Some("late"));
    let cancel = async {
        eventually("登记查询", async || live.registered("late").await).await;
        live.cancel("late").await
    };
    let (query, cancelled) = tokio::join!(query, cancel);
    assert_eq!(cancelled, Err(message.to_string()));
    query.unwrap();
    assert!(!live.registered("late").await);
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_cancel_query_is_unsupported() {
    let url = live_url("DB_CONNECT_TEST_SQLSERVER_URL");
    let live = Fixture::new("sqlserver", sqlserver(&url), false).await;
    let sql = "WAITFOR DELAY '00:00:01'";
    assert_cancel_unsupported(live, sql, SQLSERVER_CANCEL_UNSUPPORTED).await;
}

#[tokio::test]
#[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
async fn clickhouse_live_cancel_query_is_unsupported() {
    let url = clickhouse_live_url();
    let live = Fixture::new("clickhouse", clickhouse(&url), false).await;
    assert_cancel_unsupported(live, "SELECT sleep(1)", CLICKHOUSE_CANCEL_UNSUPPORTED).await;
}

// ─── 离线：登记时机与取消 ───────────────────────────────────────────────

/// 接受连接但从不应答的服务器：命令会一直停在建立连接或等待响应的阶段。
async fn silent_server() -> (u16, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accept = async move {
        let mut open = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            open.push(stream);
        }
    };
    (port, tokio::spawn(accept))
}

fn network_database(kind: &str, port: u16) -> DatabasePoolHandle {
    match kind {
        "mysql" => {
            let url = format!("mysql://u@127.0.0.1:{port}/");
            mysql(mysql_async::Opts::from_url(&url).unwrap())
        }
        "postgres" => postgres(postgres_pool(&format!("postgres://u@127.0.0.1:{port}/d"))),
        "sqlserver" => sqlserver(&format!("mssql://u:p@127.0.0.1:{port}/d")),
        _ => clickhouse(&format!("http://u:p@127.0.0.1:{port}/d")),
    }
}

type Pending<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + 'a>>;

/// 推进命令一段时间，确认它仍在等待服务器。
async fn assert_waiting<T>(query: &mut Pending<'_, T>) {
    let waited = tokio::time::timeout(Duration::from_millis(100), query).await;
    assert!(waited.is_err(), "静默服务器不应让命令完成");
}

async fn finish<T>(query: Pending<'_, T>) -> Result<T, String> {
    tokio::time::timeout(Duration::from_secs(5), query)
        .await
        .expect("取消后应尽快结束")
}

#[tokio::test]
async fn table_queries_can_be_cancelled_before_and_while_waiting() {
    let (port, server) = silent_server().await;
    for engine in [MYSQL, POSTGRES, SQLSERVER, CLICKHOUSE] {
        let kind = engine.kind;
        let fixture = Fixture::new(kind, network_database(kind, port), true).await;
        let cancel = |execution: &str| {
            cancel_table_query(fixture.state(), fixture.id.clone(), execution.into())
        };
        assert_eq!(cancel("early").await, Ok(true));
        assert_eq!(
            fixture.count("d", None, Some("early")).await,
            Err(TABLE_CANCELLED.to_string())
        );

        let mut count: Pending<_> = Box::pin(fixture.count("d", None, Some("count")));
        assert_waiting(&mut count).await;
        assert_eq!(cancel("count").await, Ok(true));
        assert_eq!(
            finish(count).await,
            Err(TABLE_CANCELLED.to_string()),
            "{kind}"
        );
        assert_eq!(cancel("count").await, Ok(false), "{kind} 已完成");

        let page = Page {
            page: 1,
            execution: Some("page"),
            ..Page::default()
        };
        let mut page: Pending<_> = Box::pin(fixture.page("d", page));
        assert_waiting(&mut page).await;
        assert_eq!(cancel("page").await, Ok(true));
        assert_eq!(error(finish(page).await), TABLE_CANCELLED, "{kind}");
    }
    server.abort();
}

#[tokio::test]
async fn cancel_query_without_registration_depends_on_the_engine() {
    for (kind, expected) in [
        ("mysql", Ok(true)),
        ("postgres", Ok(false)),
        ("sqlserver", Err(SQLSERVER_CANCEL_UNSUPPORTED.to_string())),
        ("clickhouse", Ok(false)),
    ] {
        let fixture = Fixture::new(kind, network_database(kind, 1), false).await;
        assert_eq!(fixture.cancel("missing").await, expected, "{kind}");
        let unknown = cancel_query(fixture.state(), "unknown".into(), "missing".into());
        assert_eq!(unknown.await, Ok(false), "{kind}");
    }
    let fixture = Fixture::new("sqlite", sqlite("").await, false).await;
    assert_eq!(fixture.cancel("missing").await, Ok(false));
}

/// 取消不能刷新活跃时间，否则空闲连接不会被断开。
#[tokio::test]
async fn cancel_query_does_not_touch_the_connection() {
    for kind in ["mysql", "postgres", "sqlserver", "clickhouse"] {
        let fixture = Fixture::new(kind, network_database(kind, 1), false).await;
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let _ = fixture.cancel("missing").await;
        let state = fixture.state();
        let mut manager = state.connection_manager.lock().await;
        let closed = manager.check_idle_and_disconnect(&fixture.id, 1).await;
        assert_eq!(closed, Ok(true), "{kind}");
    }
}

/// MySQL 在等待连接之前登记，早到的取消和等待期间的取消都能生效。
#[tokio::test]
async fn mysql_execution_registers_before_connecting() {
    let (port, server) = silent_server().await;
    let fixture = Fixture::new("mysql", network_database("mysql", port), true).await;
    assert_eq!(fixture.cancel("early").await, Ok(true));
    let early: Pending<_> = Box::pin(fixture.run(None, "SELECT 1", Some("early")));
    assert_eq!(error(finish(early).await), "已请求取消查询");

    let mut query: Pending<_> = Box::pin(fixture.run(None, "SELECT 1", Some("late")));
    assert_waiting(&mut query).await;
    assert_eq!(fixture.cancel("late").await, Ok(true));
    assert_eq!(error(finish(query).await), "已请求取消查询");
    assert_eq!(fixture.cancel("late").await, Ok(false));

    // 只读拒绝发生在登记之前，执行标识没有被占用。
    let rejected = fixture.run(None, "DELETE FROM x", Some("rejected")).await;
    assert_eq!(error(rejected), MYSQL_READ_ONLY);
    assert_eq!(fixture.cancel("rejected").await, Ok(true));
    server.abort();
}

/// 只有一个连接的 SQLite，每个新连接都注册 `probe()`：语句执行到它时递增计数，用来确认语句已经开始。
async fn sqlite_with_probe(script: &str) -> (Fixture, deadpool_sqlite::Pool, Arc<AtomicUsize>) {
    let started = Arc::new(AtomicUsize::new(0));
    let probe = started.clone();
    let register = deadpool_sqlite::Hook::async_fn(move |conn, _| {
        let probe = probe.clone();
        Box::pin(async move {
            conn.interact(move |conn| {
                conn.create_scalar_function("probe", 0, FunctionFlags::SQLITE_UTF8, move |_| {
                    probe.fetch_add(1, Ordering::SeqCst);
                    Ok(1)
                })
            })
            .await
            .unwrap()
            .unwrap();
            Ok(())
        })
    });
    let pool = sqlite_config(script).builder(deadpool_sqlite::Runtime::Tokio1);
    let pool = pool.unwrap().max_size(1).post_create(register);
    let pool = pool.build().unwrap();
    let database = DatabasePoolHandle::Sqlite(SqlitePoolHandle { pool: pool.clone() });
    (Fixture::new("sqlite", database, false).await, pool, started)
}

const SQLITE_SLOW_ROWS: &str = "WITH RECURSIVE nums(x) AS (SELECT probe() UNION ALL \
                                SELECT x + 1 FROM nums WHERE x < 100000000)";

/// 等语句真正开始后取消，并确认它很快以取消错误结束。
async fn cancel_running_sqlite(fixture: &Fixture, started: &AtomicUsize, sql: &str, id: &str) {
    let before = started.load(Ordering::SeqCst);
    let query: Pending<_> = Box::pin(fixture.run(None, sql, Some(id)));
    let cancel = async {
        eventually("语句开始执行", async || {
            started.load(Ordering::SeqCst) > before
        })
        .await;
        assert!(fixture.registered(id).await);
        let cancelled_at = Instant::now();
        assert_eq!(fixture.cancel(id).await, Ok(true));
        cancelled_at
    };
    let (query, cancelled_at) = tokio::join!(query, cancel);
    assert_eq!(error(query), "查询已取消");
    assert!(cancelled_at.elapsed() < Duration::from_secs(1), "{sql}");
    assert_eq!(fixture.cancel(id).await, Ok(false), "登记项应已移除");
}

/// SQLite 在等待连接之前登记，等待期间和执行期间的取消都能生效，连接随后可以继续使用。
#[tokio::test]
async fn sqlite_execution_can_be_cancelled_while_waiting_and_running() {
    let (fixture, pool, started) = sqlite_with_probe("CREATE TABLE t (x)").await;

    let held = pool.get().await.unwrap();
    let mut waiting: Pending<_> =
        Box::pin(fixture.run(None, "INSERT INTO t VALUES (probe())", Some("waiting")));
    assert_waiting(&mut waiting).await;
    assert_eq!(fixture.cancel("waiting").await, Ok(true));
    assert_eq!(error(finish(waiting).await), "查询已取消");
    drop(held);
    assert_eq!(started.load(Ordering::SeqCst), 0, "语句不应执行");

    let read = format!("{SQLITE_SLOW_ROWS} SELECT sum(x) FROM nums");
    cancel_running_sqlite(&fixture, &started, &read, "read").await;
    let write = format!("INSERT INTO t {SQLITE_SLOW_ROWS} SELECT x FROM nums");
    cancel_running_sqlite(&fixture, &started, &write, "write").await;

    let rows = single(fixture.execute("SELECT count(*) FROM t").await);
    assert_eq!(rows, "0", "中断的写语句不应留下数据");
}

/// 脚本中的事务在取消后回滚，无论被中断的是查询还是写语句。
#[tokio::test]
async fn sqlite_cancelled_script_rolls_back_its_transaction() {
    let (fixture, _pool, started) = sqlite_with_probe("CREATE TABLE t (x)").await;
    let read = format!("{SQLITE_SLOW_ROWS} SELECT sum(x) FROM nums");
    let write = format!("INSERT INTO t {SQLITE_SLOW_ROWS} SELECT x FROM nums");
    for slow in [&read, &write] {
        let before = started.load(Ordering::SeqCst);
        let statements = ["BEGIN", "INSERT INTO t VALUES (1)", slow, "COMMIT"];
        let script = fixture.script(None, &statements, Some(slow));
        let cancel = async {
            eventually("语句开始执行", async || {
                started.load(Ordering::SeqCst) > before
            })
            .await;
            fixture.cancel(slow).await
        };
        let (script, cancelled) = tokio::join!(script, cancel);
        assert_eq!(cancelled, Ok(true));
        let (results, summary) = script.unwrap();
        assert_eq!((results.len(), summary.completed), (2, 2));
        assert_eq!(summary.error.as_deref(), Some("查询已取消"));
        assert_eq!(summary.notice.as_deref(), ROLLED_BACK, "{slow}");
        let rows = single(fixture.execute("SELECT count(*) FROM t").await);
        assert_eq!(rows, "0", "{slow}");
    }
}

/// PostgreSQL 拿到连接之后才有取消句柄；SQL Server 与 ClickHouse 在执行前就已登记。
#[tokio::test]
async fn other_engines_register_at_their_own_stage() {
    let (port, server) = silent_server().await;
    for (kind, registered, cancelled) in [
        ("postgres", false, Ok(false)),
        (
            "sqlserver",
            true,
            Err(SQLSERVER_CANCEL_UNSUPPORTED.to_string()),
        ),
        (
            "clickhouse",
            true,
            Err(CLICKHOUSE_CANCEL_UNSUPPORTED.to_string()),
        ),
    ] {
        let fixture = Fixture::new(kind, network_database(kind, port), false).await;
        let mut query: Pending<_> = Box::pin(fixture.run(None, "SELECT 1", Some("q")));
        assert_waiting(&mut query).await;
        assert_eq!(fixture.registered("q").await, registered, "{kind}");
        assert_eq!(fixture.cancel("q").await, cancelled, "{kind}");
        // 执行期间连接被移除时仍按登记项判断。
        let unknown = cancel_query(fixture.state(), "unknown".into(), "q".into());
        assert_eq!(unknown.await, cancelled, "{kind}");
        assert_waiting(&mut query).await;
    }
    server.abort();

    // 执行失败同样移除登记项；两个引擎的只读检查都在登记之后。
    for kind in ["sqlserver", "clickhouse"] {
        let fixture = Fixture::new(kind, network_database(kind, 1), true).await;
        let rejected = fixture.run(None, "DROP TABLE x", Some("q")).await;
        assert!(error(rejected).contains("只读模式"), "{kind}");
        assert!(!fixture.registered("q").await, "{kind}");
    }
}

/// ClickHouse 只有带执行标识时才附加 `query_id`，以便取消时终止服务器上的查询。
#[tokio::test]
async fn clickhouse_table_queries_are_tagged_only_when_cancellable() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
    let seen = requests.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buffer = vec![0; 8192];
            let read = stream.read(&mut buffer).await.unwrap();
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            seen.lock().push(request.lines().next().unwrap().into());
            let response = "HTTP/1.1 500 X\r\ncontent-length: 1\r\nconnection: close\r\n\r\nx";
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let database = network_database("clickhouse", port);
    let fixture = Fixture::new("clickhouse", database, false).await;
    for execution in [None, Some("tagged")] {
        assert!(fixture.count("d", None, execution).await.is_err());
        let page = Page {
            page: 1,
            execution: execution.map(|_| "tagged-page"),
            ..Page::default()
        };
        assert!(fixture.page("d", page).await.is_err());
        let requests = std::mem::take(&mut *requests.lock());
        assert_eq!(requests.len(), 2, "{requests:?}");
        for request in requests {
            assert_eq!(
                request.contains("query_id=table-"),
                execution.is_some(),
                "{request}"
            );
        }
    }
    server.abort();
}

/// 语句校验：长度按各引擎实际发送的语句计算，且先于建立连接。
#[tokio::test]
async fn sql_text_is_validated_before_connecting() {
    let blank = "SQL 语句不能为空";
    let too_long = format!("SQL 语句过长，超过最大限制 {MAX_SQL_LENGTH} 字节");
    let at_limit = "x".repeat(MAX_SQL_LENGTH);
    for (kind, prefixed) in [
        ("mysql", true),
        ("postgres", true),
        ("sqlserver", false),
        ("clickhouse", true),
    ] {
        let fixture = Fixture::new(kind, network_database(kind, 1), false).await;
        assert_eq!(error(fixture.execute("  ").await), blank);
        assert_eq!(error(fixture.explain("  ", false).await), blank);
        let over_limit = format!("{at_limit}x");
        assert_eq!(error(fixture.execute(&over_limit).await), too_long);
        assert_eq!(error(fixture.explain(&over_limit, false).await), too_long);
        // 加上 EXPLAIN 前缀后才超限；SQL Server 随后因不支持 ANALYZE 报错，不会去连接。
        let error = error(fixture.explain(&at_limit, true).await);
        assert_eq!(error == too_long, prefixed, "{kind}: {error}");
    }
}

#[tokio::test]
async fn query_commands_report_missing_connections() {
    let fixture = Fixture::new("sqlite", sqlite("").await, false).await;
    let fixture = Fixture {
        id: "missing".into(),
        ..fixture
    };
    let page = Page {
        page: 1,
        ..Page::default()
    };
    for error in [
        error(fixture.count("d", None, None).await),
        error(fixture.page("d", page).await),
        error(fixture.full("d", vec![], None, None).await),
        error(fixture.execute("SELECT 1").await),
        error(fixture.explain("SELECT 1", false).await),
        error(fixture.session(None).await),
    ] {
        assert_eq!(error, "连接不存在");
    }
}

/// 浏览返回的主键原样传回时必须命中同一行；文本不能因为看起来像数字而被改写。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_values_follow_column_types() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let live = Fixture::new("postgres", postgres(postgres_pool(&url)), false).await;
    let schema = "adapter_text_keys";
    for sql in [
        "CREATE SCHEMA adapter_text_keys",
        "CREATE DOMAIN adapter_text_keys.amount AS numeric(12, 2)",
        "CREATE TABLE adapter_text_keys.adapter_query (code text PRIMARY KEY, v text, \
         n numeric(30, 10), price adapter_text_keys.amount, big int8, f float8)",
        "INSERT INTO adapter_text_keys.adapter_query VALUES \
         ('1.10', '1e999', 12345678901234567890.0123456789, 1.50, 9007199254740993, 0.1), \
         ('1.1', '42', 1.5, 2, 7, 'NaN'), ('+86', '007', 0, 0, 0, 0), ('1e3', NULL, 0, 0, 0, 0)",
    ] {
        live.run(None, sql, None).await.unwrap();
    }
    let sorted = || Page {
        page: 1,
        sort: vec![("code", "ASC")],
        ..Page::default()
    };
    let columns = |rows: Vec<Vec<JsonValue>>| {
        let first = rows.iter().find(|row| row[0] == json!("1.10")).cloned();
        let second = rows.iter().find(|row| row[0] == json!("1.1")).cloned();
        (first, second)
    };
    let expected = (
        Some(vec![
            json!("1.10"),
            json!("1e999"),
            json!("12345678901234567890.0123456789"),
            json!(1.5),
            json!("9007199254740993"),
            json!(0.1),
        ]),
        Some(vec![
            json!("1.1"),
            json!("42"),
            json!(1.5),
            json!(2.0),
            json!(7),
            json!("NaN"),
        ]),
    );
    let page = live.page(schema, sorted()).await.unwrap().result;
    assert_eq!(columns(page.rows.clone()), expected);
    let sql = "SELECT * FROM adapter_text_keys.adapter_query";
    let queried = live.run(None, sql, None).await.unwrap();
    assert_eq!(columns(queried.rows.unwrap()), expected);
    // 无法预编译的多条语句没有列类型，全部按文本返回。
    let queried = live.run(None, "SELECT 1; SELECT 2", None).await.unwrap();
    assert_eq!(queried.rows.unwrap(), [[json!("1")], [json!("2")]]);

    for row in &page.rows {
        let key = HashMap::from([("code".to_string(), row[0].clone())]);
        let updates = HashMap::from([("v".to_string(), row[0].clone())]);
        let (state, id) = (live.state(), live.id.clone());
        let updated = update_row(state, id, schema.into(), TABLE.into(), key, updates).await;
        assert_eq!(updated, Ok(1), "{row:?}");
    }
    let key = page
        .rows
        .iter()
        .find(|row| row[0] == json!("1.10"))
        .unwrap()[0]
        .clone();
    let keys = vec![HashMap::from([("code".to_string(), key)])];
    let (state, id) = (live.state(), live.id.clone());
    let deleted = delete_rows(state, id, schema.into(), TABLE.into(), keys).await;
    assert_eq!(deleted, Ok(1));
    let rest = "SELECT string_agg(code || '=' || v, ' ' ORDER BY code COLLATE \"C\") \
                FROM adapter_text_keys.adapter_query";
    let rest = single(live.run(None, rest, None).await);
    live.run(None, "DROP SCHEMA adapter_text_keys CASCADE", None)
        .await
        .unwrap();
    assert_eq!(rest, "+86=+86 1.1=1.1 1e3=1e3");
}

/// 执行计划不得改变数据：拒绝多条语句，ANALYZE 写语句执行后回滚。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_explain_does_not_change_data() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let live = Fixture::new("postgres", postgres(postgres_pool(&url)), false).await;
    for sql in [
        "CREATE SCHEMA adapter_explain",
        "CREATE TABLE adapter_explain.t (id int PRIMARY KEY)",
        "INSERT INTO adapter_explain.t SELECT generate_series(1, 3)",
    ] {
        live.run(None, sql, None).await.unwrap();
    }
    let count = async || {
        let sql = "SELECT count(*) FROM adapter_explain.t";
        single(live.run(None, sql, None).await)
    };
    for (sql, analyze) in [
        ("SELECT 1; DELETE FROM adapter_explain.t", false),
        ("SELECT 1; DELETE FROM adapter_explain.t", true),
        ("EXPLAIN SELECT 1; DELETE FROM adapter_explain.t;", false),
        (
            "-- c\nEXPLAIN SELECT 1; DELETE FROM adapter_explain.t",
            false,
        ),
        ("SELECT 1; COMMIT; DELETE FROM adapter_explain.t", true),
    ] {
        let error = error(live.explain(sql, analyze).await);
        assert!(error.contains("一次只支持一条语句"), "{sql}: {error}");
        assert_eq!(count().await, "3", "{sql}");
    }
    for (sql, analyze) in [
        ("DELETE FROM adapter_explain.t WHERE id = 1", true),
        ("ANALYZE DELETE FROM adapter_explain.t", false),
        (
            "EXPLAIN (ANALYZE, BUFFERS) DELETE FROM adapter_explain.t;",
            false,
        ),
        (
            "/* a /* b */ */ -- c\nEXPLAIN ANALYZE DELETE FROM adapter_explain.t",
            false,
        ),
        (
            "WITH d AS (DELETE FROM adapter_explain.t RETURNING 1) SELECT * FROM d",
            true,
        ),
    ] {
        let plan = live.explain(sql, analyze).await.unwrap();
        assert!(plan.message.contains("已回滚"), "{sql}: {}", plan.message);
        let rows = plan.rows.unwrap();
        assert!(rows.iter().any(|row| text(&row[0]).contains("actual time")));
        assert_eq!(count().await, "3", "{sql}");
    }
    // 只生成计划时不提示回滚；失败后连接池仍可用。
    let plan = live.explain("DELETE FROM adapter_explain.t", false).await;
    assert!(!plan.unwrap().message.contains("回滚"));
    assert!(live
        .explain("DELETE FROM adapter_explain.missing", true)
        .await
        .is_err());
    assert_eq!(count().await, "3");
    live.run(None, "DROP SCHEMA adapter_explain CASCADE", None)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库 t"]
async fn mysql_live_explain_rejects_multiple_statements() {
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let opts = mysql_async::Opts::from_url(&url).unwrap();
    let live = Fixture::new("mysql", mysql(opts), false).await;
    for sql in [
        "CREATE TABLE t.adapter_explain (id int PRIMARY KEY)",
        "INSERT INTO t.adapter_explain VALUES (1), (2)",
    ] {
        live.run(None, sql, None).await.unwrap();
    }
    let mut errors = Vec::new();
    for sql in [
        "SELECT 1; DELETE FROM t.adapter_explain",
        "EXPLAIN SELECT 1; DELETE FROM t.adapter_explain;",
        "# c\nEXPLAIN SELECT 1; DELETE FROM t.adapter_explain",
    ] {
        errors.push(live.explain(sql, false).await.map(|plan| plan.message));
    }
    let plan = live
        .explain("SELECT * FROM t.adapter_explain; -- 说明", false)
        .await;
    let commented = live
        .explain("# a\n-- b\nEXPLAIN SELECT * FROM t.adapter_explain", false)
        .await;
    // 有的版本不支持对写语句使用 ANALYZE；无论是否报错都不得写入。
    for sql in [
        "-- c\nEXPLAIN ANALYZE DELETE FROM t.adapter_explain",
        "-- c\nEXPLAIN ANALYZE DELETE a FROM t.adapter_explain a JOIN t.adapter_explain b USING (id)",
        "/*!99999 EXPLAIN */ DELETE FROM t.adapter_explain",
    ] {
        let _ = live.explain(sql, false).await;
    }
    let count = single(
        live.run(None, "SELECT COUNT(*) FROM t.adapter_explain", None)
            .await,
    );
    live.run(None, "DROP TABLE t.adapter_explain", None)
        .await
        .unwrap();
    assert_eq!(count, "2");
    for plan in [plan, commented] {
        assert!(!plan.unwrap().rows.unwrap().is_empty());
    }
    for error in errors {
        assert!(error.unwrap_err().contains("一次只支持一条语句"));
    }
}

// ─── 脚本会话 ─────────────────────────────────────────────────────────

/// 同一次执行的语句共用会话，结束后会话状态不留给下一次执行；`t` 已有一行。
struct ScriptCase {
    database: Option<&'static str>,
    begin: &'static str,
    /// 设置会话状态，再读出，期望值为 "5"。
    remember: &'static [&'static str],
    insert: &'static str,
    count: &'static str,
}

async fn assert_script_session(live: &Fixture, case: ScriptCase) {
    let db = case.database;
    let count = async || single(live.run(db, case.count, None).await);
    let last = |results: Vec<JsonValue>| text(&results.last().unwrap()["rows"][0][0]);

    let (results, summary) = live.script(db, case.remember, Some("vars")).await.unwrap();
    assert_eq!((summary.error, summary.notice), (None, None));
    assert_eq!(last(results), "5");
    let read = *case.remember.last().unwrap();
    let next = live.run(db, read, None).await;
    assert!(
        next.is_err() || single(next.clone()) != "5",
        "会话状态留给了下一次执行：{next:?}"
    );

    // 显式回滚和提交都按脚本执行，不提示。
    for (end, expected) in [("ROLLBACK", "1"), ("COMMIT", "2")] {
        let statements = [case.begin, case.insert, end];
        let (_, summary) = live.script(db, &statements, Some(end)).await.unwrap();
        assert_eq!((summary.error, summary.notice), (None, None), "{end}");
        assert_eq!(count().await, expected, "{end}");
    }

    // 没有结束的事务：回滚并提示，之后的写入不受影响。
    let open = [case.begin, case.insert, case.count];
    let (results, summary) = live.script(db, &open, Some("open")).await.unwrap();
    assert_eq!(last(results), "3", "事务内应看到自己的写入");
    assert_eq!(summary.error, None);
    assert_eq!(summary.notice.as_deref(), ROLLED_BACK);
    assert_eq!(count().await, "2");
    let begin = live.run(db, case.begin, None).await.unwrap();
    assert!(begin.message.ends_with(ROLLED_BACK.unwrap()), "{begin:?}");
    live.run(db, case.insert, None).await.unwrap();
    assert_eq!(count().await, "3");

    // 出错：停在出错的语句，事务同样回滚。
    let failing = [
        case.begin,
        case.insert,
        "SELECT * FROM missing_table",
        "COMMIT",
    ];
    let (_, summary) = live.script(db, &failing, Some("failing")).await.unwrap();
    assert_eq!(summary.completed, 2);
    assert!(summary.error.is_some());
    assert_eq!(summary.notice.as_deref(), ROLLED_BACK);
    eventually("回滚生效", async || count().await == "3").await;

    // 出错但没有事务：不提示。
    let failing = [case.insert, "SELECT * FROM missing_table"];
    let (_, summary) = live.script(db, &failing, Some("plain")).await.unwrap();
    assert_eq!((summary.completed, summary.notice), (1, None));
    assert_eq!(count().await, "4");
}

/// 标签页关闭或连接断开后，当前语句执行完即停止，遗留的事务回滚。
#[tokio::test]
async fn sqlite_script_stops_between_statements() {
    let (fixture, pool, _) = sqlite_with_probe("CREATE TABLE t (x)").await;
    let statements = ["BEGIN", "INSERT INTO t VALUES (1)", "COMMIT"];
    let held = pool.get().await.unwrap();
    let mut script: Pending<_> = Box::pin(fixture.script(None, &statements, Some("s")));
    assert_waiting(&mut script).await;
    let stopped = stop_sql_script(fixture.state(), fixture.id.clone(), "s".into()).await;
    assert_eq!(stopped, Ok(true));
    drop(held);
    let (results, summary) = finish(script).await.unwrap();
    assert!(results.is_empty());
    assert_eq!(summary.error.as_deref(), Some("已停止执行后续语句"));

    let held = pool.get().await.unwrap();
    let mut script: Pending<_> = Box::pin(fixture.script(None, &statements, Some("closed")));
    assert_waiting(&mut script).await;
    *fixture.state().connection_manager.lock().await = ConnectionManager::new();
    drop(held);
    let (_, summary) = finish(script).await.unwrap();
    assert_eq!(summary.completed, 1, "连接断开后不再执行后续语句");
    assert_eq!(summary.notice.as_deref(), ROLLED_BACK);
}

/// 每个连接都打开同一个文件，才能验证其他连接看到的数据。
#[tokio::test]
async fn sqlite_script_keeps_one_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let seed = rusqlite::Connection::open(&path).unwrap();
    seed.execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (0)")
        .unwrap();
    let pool = deadpool_sqlite::Config::new(&path);
    let pool = pool.create_pool(deadpool_sqlite::Runtime::Tokio1).unwrap();
    let database = DatabasePoolHandle::Sqlite(SqlitePoolHandle { pool });
    let live = Fixture::new("sqlite", database, false).await;
    let case = ScriptCase {
        database: None,
        begin: "BEGIN",
        remember: &[
            "CREATE TEMP TABLE vars AS SELECT 5 AS v",
            "SELECT v FROM temp.vars",
        ],
        insert: "INSERT INTO t VALUES (1)",
        count: "SELECT count(*) FROM t",
    };
    assert_script_session(&live, case).await;
    let outside: i64 = seed
        .query_row("SELECT count(*) FROM t", [], |row| row.get(0))
        .unwrap();
    assert_eq!(outside, 4, "其他连接应看到全部已提交的写入");
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库 t"]
async fn mysql_live_script_keeps_one_session() {
    let url = live_url("DB_CONNECT_TEST_MYSQL_URL");
    let opts = mysql_async::Opts::from_url(&url).unwrap();
    let live = Fixture::new("mysql", mysql(opts), false).await;
    for sql in [
        "DROP DATABASE IF EXISTS adapter_script",
        "CREATE DATABASE adapter_script",
        "DROP TABLE IF EXISTS t.script_rows",
        "CREATE TABLE t.script_rows (x int) ENGINE=InnoDB",
        "INSERT INTO t.script_rows VALUES (0)",
        "CREATE TABLE adapter_script.script_rows (x int) ENGINE=InnoDB",
        "INSERT INTO adapter_script.script_rows VALUES (0)",
    ] {
        live.execute(sql).await.unwrap();
    }
    let case = ScriptCase {
        database: Some("t"),
        begin: "BEGIN",
        remember: &["SET @v = 5", "SELECT @v"],
        insert: "INSERT INTO script_rows VALUES (1)",
        count: "SELECT count(*) FROM script_rows",
    };
    assert_script_session(&live, case).await;

    // USE 对后续语句生效，不再误删下拉框所选库中的同名表。
    let statements = ["USE adapter_script", "DELETE FROM script_rows"];
    let (_, summary) = live.script(Some("t"), &statements, None).await.unwrap();
    assert_eq!((summary.error, summary.notice), (None, None));
    for (table, rows) in [("t.script_rows", "4"), ("adapter_script.script_rows", "0")] {
        let count = format!("SELECT count(*) FROM {table}");
        assert_eq!(single(live.execute(&count).await), rows, "{table}");
    }

    // 没有选库时恢复连接配置的默认库，不沿用上一次执行切换到的库。
    live.script(None, &["USE adapter_script"], None)
        .await
        .unwrap();
    // 连接在后台归还；等它回到连接池，使下一次执行复用同一个连接。
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(single(live.execute("SELECT DATABASE()").await), "t");

    // 执行中取消：事务回滚并提示。
    let statements = [
        "BEGIN",
        "INSERT INTO script_rows VALUES (9)",
        "SELECT SLEEP(20), 'adapter_script_probe'",
    ];
    let script = live.script(Some("t"), &statements, Some("cancel"));
    let cancel = async {
        eventually("查询开始执行", async || {
            let running = "SELECT count(*) FROM information_schema.processlist \
                           WHERE info LIKE 'SELECT SLEEP(20), ''adapter_script_probe%'";
            single(live.execute(running).await) == "1"
        })
        .await;
        live.cancel("cancel").await
    };
    let (script, cancelled) = tokio::join!(script, cancel);
    assert_eq!(cancelled, Ok(true));
    let (_, summary) = script.unwrap();
    assert_eq!(summary.completed, 2);
    assert!(summary.error.is_some());
    assert_eq!(summary.notice.as_deref(), ROLLED_BACK);
    eventually("回滚生效", async || {
        single(live.execute("SELECT count(*) FROM t.script_rows").await) == "4"
    })
    .await;

    live.execute("DROP DATABASE adapter_script").await.unwrap();
    live.execute("DROP TABLE t.script_rows").await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_script_keeps_one_session() {
    let url = live_url("DB_CONNECT_TEST_POSTGRES_URL");
    let live = Fixture::new("postgres", postgres(postgres_pool(&url)), false).await;
    for sql in [
        "DROP SCHEMA IF EXISTS adapter_script CASCADE",
        "CREATE SCHEMA adapter_script",
        "CREATE TABLE adapter_script.t (x int)",
        "INSERT INTO adapter_script.t VALUES (0)",
    ] {
        live.execute(sql).await.unwrap();
    }
    let case = ScriptCase {
        database: Some("adapter_script"),
        begin: "BEGIN",
        remember: &[
            "CREATE TEMP TABLE vars AS SELECT 5 AS v",
            "SELECT v FROM pg_temp.vars",
        ],
        insert: "INSERT INTO t VALUES (1)",
        count: "SELECT count(*) FROM t",
    };
    assert_script_session(&live, case).await;

    // 预编译语句随会话消失，同一脚本可以重复执行。
    for _ in 0..2 {
        let statements = ["PREPARE p AS SELECT 5", "EXECUTE p"];
        let (_, summary) = live.script(None, &statements, None).await.unwrap();
        assert_eq!((summary.error, summary.notice), (None, None));
    }

    // 执行中取消：事务回滚并提示。
    let statements = [
        "BEGIN",
        "INSERT INTO t VALUES (9)",
        "SELECT pg_sleep(20), 'adapter_script_probe'",
    ];
    let script = live.script(Some("adapter_script"), &statements, Some("cancel"));
    let cancel = async {
        eventually("查询开始执行", async || {
            let running = "SELECT count(*) FROM pg_stat_activity WHERE state = 'active' \
                           AND query LIKE 'SELECT pg_sleep(20), ''adapter_script_probe%'";
            single(live.execute(running).await) == "1"
        })
        .await;
        live.cancel("cancel").await
    };
    let (script, cancelled) = tokio::join!(script, cancel);
    assert_eq!(cancelled, Ok(true));
    let (_, summary) = script.unwrap();
    assert_eq!(summary.completed, 2);
    assert_eq!(summary.error.as_deref(), Some("查询已取消"));
    assert_eq!(summary.notice.as_deref(), ROLLED_BACK);
    let count = live.execute("SELECT count(*) FROM adapter_script.t").await;
    assert_eq!(single(count), "4");
    let idle = "SELECT count(*) FROM pg_stat_activity WHERE state LIKE 'idle in transaction%'";
    assert_eq!(single(live.execute(idle).await), "0");
    // 函数体里的分号不影响创建和调用。
    let function = "CREATE FUNCTION adapter_script.f() RETURNS int AS $$\n\
                    BEGIN DELETE FROM adapter_script.t; RETURN 7; END;\n$$ LANGUAGE plpgsql";
    let statements = [
        function,
        "SELECT count(*) FROM adapter_script.t",
        "SELECT adapter_script.f()",
    ];
    let (results, summary) = live.script(None, &statements, None).await.unwrap();
    assert_eq!(summary.error, None);
    assert_eq!(text(&results[1]["rows"][0][0]), "4");
    assert_eq!(text(&results[2]["rows"][0][0]), "7");
    live.execute("DROP SCHEMA adapter_script CASCADE")
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_script_keeps_one_session() {
    let url = live_url("DB_CONNECT_TEST_SQLSERVER_URL");
    let live = Fixture::new("sqlserver", sqlserver(&url), false).await;
    for sql in [
        "DROP TABLE IF EXISTS script_rows",
        "CREATE TABLE script_rows (x int)",
        "INSERT INTO script_rows VALUES (0)",
    ] {
        live.execute(sql).await.unwrap();
    }
    let case = ScriptCase {
        database: None,
        // 单独执行时也不再报错误 266。
        begin: "BEGIN TRANSACTION",
        remember: &[
            "CREATE TABLE #vars (v int)",
            "INSERT INTO #vars VALUES (5)",
            "SELECT v FROM #vars",
        ],
        insert: "INSERT INTO script_rows VALUES (1)",
        count: "SELECT count(*) FROM script_rows",
    };
    assert_script_session(&live, case).await;

    let (results, _) = live
        .script(None, &["USE tempdb", "SELECT DB_NAME()"], None)
        .await
        .unwrap();
    assert_eq!(text(&results[1]["rows"][0][0]), "tempdb");
    assert_eq!(single(live.execute("SELECT DB_NAME()").await), "t");
    // 类型转换错误会中止批处理并由服务器回滚事务，同样需要提示。
    let statements = [
        "BEGIN TRANSACTION",
        "INSERT INTO script_rows VALUES (9)",
        "INSERT INTO script_rows SELECT CONVERT(int, name) FROM sys.objects",
    ];
    let (_, summary) = live.script(None, &statements, None).await.unwrap();
    assert_eq!(summary.completed, 2);
    assert_eq!(summary.notice.as_deref(), ROLLED_BACK);
    let updated = live.execute("UPDATE script_rows SET x = 2").await.unwrap();
    assert_eq!(updated.affected_rows, Some(4));
    live.execute("DROP TABLE script_rows").await.unwrap();
}

/// 每个结果的首个值或影响行数，以及 has_more。
fn result_outline(results: &[serde_json::Value]) -> Vec<(String, bool)> {
    results
        .iter()
        .map(|r| {
            let value = match r["result_type"].as_str() {
                Some("select") => format!("行 {}", text(&r["rows"][0][0])),
                _ => format!("影响 {}", r["affected_rows"]),
            };
            (value, r["has_more"] == true)
        })
        .collect()
}

fn expected_outline(items: &[(&str, bool)]) -> Vec<(String, bool)> {
    items
        .iter()
        .map(|(value, more)| (value.to_string(), *more))
        .collect()
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库 t"]
async fn mysql_live_statement_returns_every_result() {
    let url = live_url("DB_CONNECT_TEST_MYSQL_URL");
    let opts = mysql_async::Opts::from_url(&url).unwrap();
    let live = Fixture::new("mysql", mysql(opts.clone()), false).await;
    for sql in [
        "DROP TABLE IF EXISTS t.result_rows",
        "DROP PROCEDURE IF EXISTS t.result_proc",
        "DROP PROCEDURE IF EXISTS t.result_fail",
        "DROP PROCEDURE IF EXISTS t.result_loop",
        "CREATE TABLE t.result_rows (x int PRIMARY KEY)",
        "INSERT INTO t.result_rows VALUES (1), (2), (3)",
        "CREATE PROCEDURE t.result_proc() BEGIN SELECT 10; SELECT x FROM t.result_rows WHERE x > 9; \
         DELETE FROM t.result_rows WHERE x > 1; END",
        "CREATE PROCEDURE t.result_fail() BEGIN SELECT 10; SELECT 20; \
         SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'stop here'; END",
        "CREATE PROCEDURE t.result_loop() BEGIN WHILE 1 = 1 DO SELECT 1; END WHILE; END",
    ] {
        live.execute(sql).await.unwrap();
    }

    let statements = [
        "-- 说明\nSELECT 1",
        "/* 说明 */ # 说明\n(SELECT 2) UNION (SELECT 3)",
        "CHECK TABLE t.result_rows",
        "SELECT x FROM t.result_rows WHERE x > 9",
        "-- 说明\nUPDATE t.result_rows SET x = x + 10 WHERE x > 1",
        "CALL t.result_proc()",
        "SELECT count(*) FROM t.result_rows",
    ];
    let (results, summary) = live.script(None, &statements, None).await.unwrap();
    assert_eq!((summary.error, summary.notice), (None, None));
    let expected = [
        ("行 1", false),
        ("行 2", false),
        ("行 t.result_rows", false),
        ("行 null", false),
        ("影响 2", false),
        ("行 10", true),
        ("行 12", true),
        ("影响 2", false),
        ("行 1", false),
    ];
    assert_eq!(result_outline(&results), expected_outline(&expected));
    // 没有行的查询仍有列名。
    assert_eq!(results[3]["columns"], serde_json::json!(["x"]));

    // 出错前的结果照常回传，错误不得丢失；后续语句不执行。
    let statements = ["CALL t.result_fail()", "DELETE FROM t.result_rows"];
    let (results, summary) = live.script(None, &statements, None).await.unwrap();
    assert_eq!(
        result_outline(&results),
        expected_outline(&[("行 10", true), ("行 20", true)])
    );
    assert!(summary.error.unwrap().contains("stop here"));
    let count = "SELECT count(*) FROM t.result_rows";
    assert_eq!(single(live.execute(count).await), "1");

    let (results, summary) = live
        .script(None, &["CALL t.result_loop()"], None)
        .await
        .unwrap();
    assert_eq!(results.len(), 1000);
    assert!(summary.error.unwrap().contains("超过 1000 个"));

    // 只读连接可以执行带注释的查询，写语句和存储过程仍被拒绝。
    let read_only = Fixture::new("mysql", mysql(opts), true).await;
    assert_eq!(single(read_only.execute("-- 说明\n(SELECT 1)").await), "1");
    for sql in ["-- 说明\nDELETE FROM t.result_rows", "CALL t.result_proc()"] {
        assert_eq!(error(read_only.execute(sql).await), MYSQL.read_only_error);
    }
    assert_eq!(single(live.execute(count).await), "1");
    for sql in [
        "DROP TABLE t.result_rows",
        "DROP PROCEDURE t.result_proc",
        "DROP PROCEDURE t.result_fail",
        "DROP PROCEDURE t.result_loop",
    ] {
        live.execute(sql).await.unwrap();
    }
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_batch_returns_every_result() {
    let url = live_url("DB_CONNECT_TEST_SQLSERVER_URL");
    let live = Fixture::new("sqlserver", sqlserver(&url), false).await;
    let run = |statements: &'static [&'static str]| {
        let live = &live;
        async move {
            let (results, summary) = live.script(None, statements, None).await.unwrap();
            let results = result_outline(&results);
            (results, summary)
        }
    };
    let count = || async { single(live.execute("SELECT count(*) FROM batch_rows").await) };

    let setup = "DROP TABLE IF EXISTS batch_rows; DROP PROCEDURE IF EXISTS batch_proc; \
                 CREATE TABLE batch_rows (x int PRIMARY KEY); INSERT INTO batch_rows VALUES (1), (2)";
    live.execute(setup).await.unwrap();

    // 存储过程体内的 DELETE 只在调用时执行。
    let create = "CREATE PROCEDURE batch_proc AS SELECT 10; DELETE FROM batch_rows WHERE x > 1;";
    let (results, summary) = run(&[
        "CREATE PROCEDURE batch_proc AS SELECT 10; DELETE FROM batch_rows WHERE x > 1;",
        "SELECT count(*) FROM batch_rows",
        "EXEC batch_proc",
    ])
    .await;
    assert_eq!(summary.error, None);
    let expected = [
        ("影响 0", false),
        ("行 2", false),
        ("行 10", true),
        ("影响 1", false),
    ];
    assert_eq!(results, expected_outline(&expected));
    let body = "SELECT definition FROM sys.sql_modules WHERE object_id = OBJECT_ID('batch_proc')";
    assert_eq!(single(live.execute(body).await), create);

    // 变量在批次内有效；相邻写语句合并，`SELECT @x = ...` 不算写入。
    let (results, _) = run(&[
        "-- 说明\nDECLARE @x int = 5; SELECT @x; SELECT @x = x FROM batch_rows; SELECT @x",
        "INSERT INTO batch_rows VALUES (2); INSERT INTO batch_rows VALUES (3), (4); \
         SELECT max(x) FROM batch_rows; DELETE FROM batch_rows OUTPUT deleted.x WHERE x = 4",
        "DECLARE @y int",
    ])
    .await;
    let expected = [
        ("行 5", true),
        ("行 1", false),
        ("影响 3", true),
        ("行 4", true),
        ("行 4", true),
        ("影响 1", false),
        ("影响 0", false),
    ];
    assert_eq!(results, expected_outline(&expected));

    // 批次中出错即停止：主键冲突之后的 DELETE 不得执行。
    let (results, summary) = run(&[
        "SELECT 1; INSERT INTO batch_rows VALUES (1); DELETE FROM batch_rows",
        "DELETE FROM batch_rows",
    ])
    .await;
    assert_eq!(results, expected_outline(&[("行 1", true)]));
    assert!(summary.error.unwrap().contains("PRIMARY KEY"));
    assert_eq!(count().await, "3");

    // 事务在同一批次内开始并因出错回滚，同样提示；已提交的不提示。
    let (results, summary) = run(&[
        "BEGIN TRANSACTION; INSERT INTO batch_rows VALUES (9); INSERT INTO batch_rows VALUES (1)",
    ])
    .await;
    assert_eq!(results, expected_outline(&[("影响 1", true)]));
    assert_eq!(summary.notice.as_deref(), ROLLED_BACK);
    assert_eq!(count().await, "3");
    let (_, summary) = run(&["BEGIN TRANSACTION; COMMIT; SELECT 1/0"]).await;
    assert!(summary.error.is_some());
    assert_eq!(summary.notice, None);

    // 出错前生效的 DDL 也要回传，否则目录缓存不会失效；出错的查询不回传部分行。
    let (results, summary) =
        run(&["DROP PROCEDURE batch_proc; SELECT 1 / x FROM (VALUES (1), (0)) AS v (x)"]).await;
    assert_eq!(results, expected_outline(&[("影响 0", true)]));
    assert!(summary.error.is_some());

    let (results, summary) = run(&["WHILE 1 = 1 SELECT 1"]).await;
    assert_eq!(results.len(), 1000);
    assert!(summary.error.unwrap().contains("超过 1000 个"));
    // 只有查询的脚本会归还连接，其中不得留下 XACT_ABORT。
    live.execute("DROP TABLE batch_rows").await.unwrap();
    let options = "SELECT @@OPTIONS & 16384";
    assert_eq!(single(live.execute(options).await), "0");
}
