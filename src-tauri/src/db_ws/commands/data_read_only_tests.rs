//! 只读连接：通过真实的命令验证 SQL 编辑器里的写语句和表格的增删改都不会执行。

use super::{batch_update_rows, delete_rows, execute_sql, explain_sql, insert_row, update_row};
use crate::db_ws::db::connection::{ActiveConnection, DatabasePoolHandle};
use crate::db_ws::db::mysql_sql::MYSQL_READ_ONLY_ERROR;
use crate::db_ws::db::postgres::{PostgresCancelTls, PostgresPoolHandle, POSTGRES_READ_ONLY_ERROR};
use crate::db_ws::db::sqlite::SqlitePoolHandle;
use crate::db_ws::db::sqlserver::build_sqlserver_pool;
use crate::db_ws::models::types::SqlExecuteResult;
use crate::db_ws::DbAppState;
use tauri::test::MockRuntime;
use tauri::{App, Manager};

/// 端口 1 无人监听：能走到建立连接的语句会得到连接错误，而不是只读错误。
const UNREACHABLE_POSTGRES: &str = "postgres://u@127.0.0.1:1/d?connect_timeout=1";

pub(super) struct Fixture {
    pub(super) app: App<MockRuntime>,
    /// 分页元数据缓存是进程级的，每个连接使用独立标识以免测试互相清理。
    pub(super) id: String,
}

impl Fixture {
    pub(super) async fn new(kind: &str, database: DatabasePoolHandle, read_only: bool) -> Self {
        let id = uuid::Uuid::new_v4().to_string();
        let state = DbAppState::new();
        let config = serde_json::from_value(serde_json::json!({
            "database_type": kind,
            "name": "t",
            "host": "",
            "port": 0,
            "username": "",
            "read_only": read_only,
        }))
        .unwrap();
        state.connection_manager.lock().await.register(
            id.clone(),
            ActiveConnection {
                database,
                ssh_tunnel: None,
                config,
                last_activity: std::time::Instant::now(),
            },
        );
        let app = tauri::test::mock_builder()
            .manage(state)
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        Self { app, id }
    }

    pub(super) async fn execute(&self, sql: &str) -> Result<SqlExecuteResult, String> {
        execute_sql(self.app.state(), self.id.clone(), None, sql.into(), None).await
    }

    pub(super) async fn explain(
        &self,
        sql: &str,
        analyze: bool,
    ) -> Result<SqlExecuteResult, String> {
        explain_sql(self.app.state(), self.id.clone(), None, sql.into(), analyze).await
    }
}

pub(super) fn postgres_pool(url: &str) -> deadpool_postgres::Pool {
    let mut config = deadpool_postgres::Config::new();
    config.url = Some(url.to_string());
    config
        .create_pool(
            Some(deadpool_postgres::Runtime::Tokio1),
            tokio_postgres::NoTls,
        )
        .unwrap()
}

pub(super) fn postgres(pool: deadpool_postgres::Pool) -> DatabasePoolHandle {
    DatabasePoolHandle::Postgres(PostgresPoolHandle {
        pool,
        cancel_tls: PostgresCancelTls::NoTls,
    })
}

pub(super) fn mysql(opts: mysql_async::Opts) -> DatabasePoolHandle {
    DatabasePoolHandle::MySql(mysql_async::Pool::new(opts))
}

/// 只有一个连接的内存库，并执行初始化脚本。
pub(super) async fn sqlite(script: &str) -> DatabasePoolHandle {
    let pool = sqlite_config(script).builder(deadpool_sqlite::Runtime::Tokio1);
    let pool = pool.unwrap().max_size(1).build().unwrap();
    DatabasePoolHandle::Sqlite(SqlitePoolHandle { pool })
}

/// 共享缓存的内存库：编辑器执行写语句后会关闭所用连接，数据须在连接之间保留。
pub(super) fn sqlite_config(script: &str) -> deadpool_sqlite::Config {
    let uri = format!("file:{}?mode=memory&cache=shared", uuid::Uuid::new_v4());
    let anchor = rusqlite::Connection::open(&uri).unwrap();
    anchor.execute_batch(script).unwrap();
    // 最后一个连接关闭时内存库随之消失，因此让这个连接存活到测试进程结束。
    std::mem::forget(anchor);
    deadpool_sqlite::Config::new(uri)
}

pub(super) fn sqlserver(url: &str) -> DatabasePoolHandle {
    let url = reqwest::Url::parse(url).unwrap();
    let (host, port) = (url.host_str().unwrap(), url.port().unwrap());
    let config = serde_json::from_value(serde_json::json!({
        "database_type": "sqlserver",
        "name": "t",
        "host": host,
        "port": port,
        "username": url.username(),
        "password": url.password().unwrap(),
        "database": url.path().trim_start_matches('/'),
        "ssl_mode": "required_insecure",
    }))
    .unwrap();
    let handle = build_sqlserver_pool(host, port, &config).unwrap();
    DatabasePoolHandle::SqlServer(handle)
}

fn rejection(result: Result<SqlExecuteResult, String>) -> String {
    result.map(|r| r.message).unwrap_err()
}

#[tokio::test]
async fn read_only_commands_reject_writing_explain_before_connecting() {
    let pg = Fixture::new(
        "postgres",
        postgres(postgres_pool(UNREACHABLE_POSTGRES)),
        true,
    )
    .await;
    for result in [
        pg.explain("DELETE FROM t", true).await,
        pg.explain("ANALYZE DELETE FROM t", false).await,
        pg.explain("EXPLAIN (ANALYZE, BUFFERS) DELETE FROM t", false)
            .await,
        pg.explain("SELECT 1; DELETE FROM t", false).await,
        pg.explain("-- c\nDELETE FROM t", true).await,
        pg.explain("-- c\nEXPLAIN ANALYZE DELETE FROM t", false)
            .await,
        pg.explain(
            "/* a /* b */ */ -- c\nEXPLAIN (ANALYZE) DELETE FROM t",
            false,
        )
        .await,
        pg.explain("-- c\nEXPLAIN SELECT 1; DELETE FROM t", false)
            .await,
        // PostgreSQL 的行注释到回车为止，后面的 EXPLAIN 是表的别名。
        pg.explain("-- c\rDELETE FROM t\nEXPLAIN", false).await,
        pg.execute("EXPLAIN ANALYZE DELETE FROM t").await,
    ] {
        assert_eq!(rejection(result), POSTGRES_READ_ONLY_ERROR);
    }

    let mysql = Fixture::new("mysql", mysql(mysql_async::Opts::default()), true).await;
    for result in [
        mysql.explain("SELECT 1; DELETE FROM t", false).await,
        mysql
            .explain("-- c\nEXPLAIN SELECT 1; DELETE FROM t", false)
            .await,
        mysql
            .explain("# c\nEXPLAIN SELECT 1 /*!; DELETE FROM t */", false)
            .await,
        mysql.execute("EXPLAIN SELECT 1; DELETE FROM t").await,
    ] {
        assert_eq!(rejection(result), MYSQL_READ_ONLY_ERROR);
    }
}

/// 参数全部为空：只读检查先于参数校验，也先于建立连接。
#[tokio::test]
async fn read_only_commands_reject_row_edits_before_validation() {
    let Fixture { app, id } =
        Fixture::new("mysql", mysql(mysql_async::Opts::default()), true).await;
    let target = || (id.clone(), "d".to_string(), "t".to_string());
    let (id, db, table) = target();
    let inserted = insert_row(app.state(), id, db, table, Default::default()).await;
    let (id, db, table) = target();
    let updated = update_row(
        app.state(),
        id,
        db,
        table,
        Default::default(),
        Default::default(),
    )
    .await;
    let (id, db, table) = target();
    let batch_updated = batch_update_rows(app.state(), id, db, table, vec![]).await;
    let (id, db, table) = target();
    let deleted = delete_rows(app.state(), id, db, table, vec![]).await;
    for result in [inserted, updated, batch_updated, deleted] {
        assert_eq!(
            result,
            Err("当前连接为只读模式，不允许执行写操作".to_string())
        );
    }
}

/// SQLite 的 EXPLAIN 不需要只读检查：不执行语句，也不会执行同一次提交里的后续语句。
#[tokio::test]
async fn sqlite_explain_never_executes_statements() {
    let database = sqlite("CREATE TABLE t (id); INSERT INTO t VALUES (1);").await;
    let sqlite = Fixture::new("sqlite", database, true).await;

    for sql in [
        "DELETE FROM t",
        "-- c\nDELETE FROM t",
        "-- c\nEXPLAIN DELETE FROM t",
        "/* a */ /* b */\nEXPLAIN QUERY PLAN DELETE FROM t",
    ] {
        let plan = sqlite.explain(sql, false).await;
        assert_eq!(plan.unwrap().result_type, "select", "{sql}");
    }
    // 多条语句可能报错也可能只处理第一条，两种结果都不得写入。
    let _ = sqlite.explain("SELECT 1; DELETE FROM t", false).await;
    let _ = sqlite.execute("EXPLAIN SELECT 1; DELETE FROM t").await;
    let rows = sqlite.execute("SELECT count(*) FROM t").await.unwrap().rows;
    assert_eq!(rows, Some(vec![vec![serde_json::json!(1)]]));
}

/// 只读检查按此拒绝这种写法：SQLite 的语法不允许 CTE 之后的主查询加括号。
#[tokio::test]
async fn sqlite_does_not_support_parenthesized_queries_after_ctes() {
    let writable = Fixture::new("sqlite", sqlite("").await, false).await;
    for main in [
        "(SELECT * FROM c)",
        "((SELECT * FROM c))",
        "(SELECT * FROM c) UNION ALL (SELECT 2)",
    ] {
        let sql = format!("WITH c AS (SELECT 1 n) {main}");
        let error = rejection(writable.execute(&sql).await);
        assert!(error.contains("syntax error"), "{sql}: {error}");
    }
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_read_only_explain_keeps_rows() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let pool = postgres_pool(&url);
    let client = pool.get().await.unwrap();
    client
        .batch_execute(
            "DROP TABLE IF EXISTS read_only_explain;
             CREATE TABLE read_only_explain (id int);
             INSERT INTO read_only_explain VALUES (1), (2);",
        )
        .await
        .unwrap();
    let count = || async {
        let row = client
            .query_one("SELECT count(*) FROM read_only_explain", &[])
            .await
            .unwrap();
        row.get::<_, i64>(0)
    };
    let delete = "DELETE FROM read_only_explain";

    let read_only = Fixture::new("postgres", postgres(pool.clone()), true).await;
    let _ = read_only.explain(delete, true).await;
    assert_eq!(count().await, 2, "explain_sql 不得在只读连接上删除数据");
    let _ = read_only
        .execute(&format!("EXPLAIN (ANALYZE, BUFFERS) {delete}"))
        .await;
    assert_eq!(count().await, 2, "execute_sql 不得在只读连接上删除数据");

    // 只生成计划和分析查询仍然可用。
    let plan = read_only.explain(delete, false).await.unwrap();
    assert_eq!(plan.result_type, "select");
    let query = "SELECT * FROM read_only_explain";
    assert!(read_only.explain(query, true).await.is_ok());
    assert_eq!(count().await, 2);

    // 可写连接照常执行；没有结果列的写语句报告影响行数。
    let writable = Fixture::new("postgres", postgres(pool.clone()), false).await;
    let inserted = writable
        .execute(
            "WITH x AS (DELETE FROM read_only_explain RETURNING id)
             INSERT INTO read_only_explain SELECT id FROM x",
        )
        .await
        .unwrap();
    assert_eq!(
        (inserted.result_type.as_str(), inserted.affected_rows),
        ("modify", Some(2))
    );
    let analyzed = writable.explain(delete, true).await.unwrap();
    assert_eq!(analyzed.result_type, "select");
    assert_eq!(count().await, 2, "执行计划不得改变数据，写语句执行后回滚");

    client
        .batch_execute("DROP TABLE read_only_explain")
        .await
        .unwrap();
}

/// 每条写语句在可写连接上确实会清空表，在只读连接上被拒绝且数据不变。
async fn assert_writes_rejected(
    kind: &str,
    connect: impl Fn() -> DatabasePoolHandle,
    writes: &[&str],
) {
    let writable = Fixture::new(kind, connect(), false).await;
    let read_only = Fixture::new(kind, connect(), true).await;
    let count = || async {
        let result = read_only.execute("SELECT count(*) FROM read_only_guard");
        let rows = result.await.unwrap().rows.unwrap();
        rows[0][0].to_string().trim_matches('"').to_string()
    };
    writable
        .execute("CREATE TABLE read_only_guard (id int)")
        .await
        .unwrap();
    for sql in writes {
        writable
            .execute("INSERT INTO read_only_guard VALUES (1), (2)")
            .await
            .unwrap();
        let error = rejection(read_only.execute(sql).await);
        assert!(error.contains("只读模式"), "{sql}: {error}");
        assert_eq!(count().await, "2", "{sql}");
        // 只看数据，不关心语句本身是否报错。
        let _ = writable.execute(sql).await;
        assert_eq!(count().await, "0", "{sql}");
    }
    writable
        .execute("DROP TABLE read_only_guard")
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_read_only_rejects_writes() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    assert_writes_rejected(
        "postgres",
        || postgres(postgres_pool(&url)),
        &[
            "WITH x AS (SELECT 1) DELETE FROM read_only_guard",
            "WITH x AS (WITH y AS (SELECT 1) DELETE FROM read_only_guard RETURNING *) \
             SELECT * FROM x",
            "SELECT 1; DELETE FROM read_only_guard",
        ],
    )
    .await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_read_only_rejects_writes() {
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    assert_writes_rejected(
        "mysql",
        || mysql(mysql_async::Opts::from_url(&url).unwrap()),
        &[
            "SELECT 1; DELETE FROM read_only_guard",
            "EXPLAIN SELECT 1; DELETE FROM read_only_guard",
        ],
    )
    .await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
async fn sqlserver_live_read_only_rejects_writes() {
    let url = std::env::var("DB_CONNECT_TEST_SQLSERVER_URL").expect("isolated SQL Server URL");
    assert_writes_rejected(
        "sqlserver",
        || sqlserver(&url),
        &[
            "SELECT 1 DELETE FROM read_only_guard",
            "SELECT 1; DELETE FROM read_only_guard",
            "SELECT 1 EXEC('DELETE FROM read_only_guard')",
            "WITH XMLNAMESPACES ('urn:a' AS a) DELETE FROM read_only_guard",
            "WITH XMLNAMESPACES ('urn:a' AS a), c AS (SELECT 1 n) DELETE FROM read_only_guard",
            "WITH XMLNAMESPACES ('urn:a' AS a) MERGE read_only_guard USING (SELECT 1 n) s \
             ON 1 = 1 WHEN MATCHED THEN DELETE;",
            "WITH XMLNAMESPACES ('urn:a' AS a) SELECT 1 DELETE FROM read_only_guard",
            "WITH XMLNAMESPACES ('urn:a' AS a) SELECT 1; DELETE FROM read_only_guard",
            "WITH XMLNAMESPACES ('urn:) SELECT 1' AS a /* ) SELECT 1 */) DELETE FROM read_only_guard",
            "WITH c AS (SELECT 1 n) DELETE FROM read_only_guard",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c) DELETE FROM read_only_guard",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c); DELETE FROM read_only_guard",
            "WITH c AS (SELECT 1 n) ((SELECT * FROM c) UNION ALL (SELECT 2)) ORDER BY n \
             DELETE FROM read_only_guard",
            "WITH c AS (SELECT ') (SELECT 1)' n /* ) (SELECT 1) */) DELETE FROM read_only_guard",
            "WITH XMLNAMESPACES ('urn:a' AS a) (SELECT 1 AS n) DELETE FROM read_only_guard",
        ],
    )
    .await;
    // EXPLAIN 被当作存储过程调用并报错。编辑器出错即停止，后面的 DELETE 不会执行，但只读连接仍须拒绝。
    let read_only = Fixture::new("sqlserver", sqlserver(&url), true).await;
    let error = rejection(read_only.execute("EXPLAIN DELETE FROM t").await);
    assert!(error.contains("只读模式"), "{error}");
}

/// 编辑器查询首行首列的文本。
async fn first_value(fixture: &Fixture, sql: &str) -> String {
    let result = fixture.execute(sql).await;
    let rows = result.unwrap_or_else(|e| panic!("{sql}: {e}")).rows;
    match &rows.unwrap()[0][0] {
        serde_json::Value::String(text) => text.clone(),
        value => value.to_string(),
    }
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库"]
async fn sqlserver_live_read_only_allows_queries() {
    let url = std::env::var("DB_CONNECT_TEST_SQLSERVER_URL").expect("isolated SQL Server URL");
    let writable = Fixture::new("sqlserver", sqlserver(&url), false).await;
    let read_only = Fixture::new("sqlserver", sqlserver(&url), true).await;
    writable
        .execute(
            "CREATE TABLE read_only_订单 (名称 nvarchar(40), x xml);
             INSERT INTO read_only_订单 VALUES (N'insert into t', '<b xmlns=\"urn:a\">7</b>')",
        )
        .await
        .unwrap();

    for (sql, expected) in [
        (
            "WITH XMLNAMESPACES ('urn:a' AS a) SELECT x.value('(/a:b)[1]', 'int') FROM read_only_订单",
            "7",
        ),
        (
            "WITH XMLNAMESPACES (DEFAULT 'urn:a') SELECT 1 AS n FOR XML PATH('r')",
            r#"<r xmlns="urn:a"><n>1</n></r>"#,
        ),
        (
            "WITH XMLNAMESPACES ('urn:a' AS a), c AS (SELECT 1 n) SELECT * FROM c",
            "1",
        ),
        (
            "with/* ( */xmlnamespaces -- )\n(DEFAULT 'urn:d', 'urn:)' as a -- )\n) select 2 as [a:n] for xml path('r')",
            r#"<r xmlns:a="urn:)" xmlns="urn:d"><a:n>2</a:n></r>"#,
        ),
        (
            "WITH XMLNAMESPACES ('urn:a' AS a), [XMLNAMESPACES] (n) AS (SELECT 3) SELECT n FROM [XMLNAMESPACES]",
            "3",
        ),
        (
            "SELECT 名称 FROM read_only_订单 WHERE 名称 = 'insert into t'",
            "insert into t",
        ),
        (
            "WITH 订单 (列) AS (SELECT ' as (delete '), 明细 AS (SELECT 2 a) SELECT 列 FROM 订单, 明细",
            " as (delete ",
        ),
        ("WITH recursive AS (SELECT 1 a) SELECT * FROM recursive", "1"),
        ("WITH c AS (SELECT 1 n) (SELECT * FROM c)", "1"),
        ("WITH XMLNAMESPACES ('urn:a' AS a) (SELECT 1 AS n)", "1"),
        (
            "WITH XMLNAMESPACES ('urn:a' AS a), c AS (SELECT 1 n) (SELECT * FROM c) FOR XML PATH('r')",
            r#"<r xmlns:a="urn:a"><n>1</n></r>"#,
        ),
        ("WITH c AS (SELECT 1 n) (((SELECT * FROM c)))", "1"),
        (
            "WITH c AS (SELECT 1 n) (SELECT * FROM c) UNION ALL (SELECT 2) ORDER BY n DESC",
            "2",
        ),
        (
            "WITH c AS (SELECT 1 n) ((SELECT * FROM c) UNION ALL (SELECT 2)) EXCEPT (SELECT 1)",
            "2",
        ),
        (
            "WITH c AS (SELECT 1 n)/* ) */(-- (\n(SELECT ') DELETE FROM t' [)] FROM c))",
            ") DELETE FROM t",
        ),
        ("SELECT 'a' [a into b]", "a"),
        ("　SELECT　1", "1"),
        // 与 Service Broker 语句同名的列、别名和表名。
        ("SELECT CASE WHEN 1 = 1 THEN 'x' END conversation", "x"),
        (
            "SELECT CASE WHEN 1 = 1 THEN CASE WHEN 1 = 1 THEN 'x' END END conversation, 1 receive \
             UNION SELECT 'y' move, 2 conversation ORDER BY receive",
            "x",
        ),
        (
            "SELECT receive.move conversation FROM (SELECT 'y' move) receive \
             JOIN (SELECT 1 conversation) send ON conversation = 1",
            "y",
        ),
        (
            "SELECT 1 a, 'ADD' [add], 'END CONVERSATION' \"trigger\" -- CHECKPOINT",
            "1",
        ),
        ("SELECT CAST(0xADD AS int)", "2781"),
    ] {
        assert_eq!(first_value(&read_only, sql).await, expected, "{sql}");
        assert_eq!(first_value(&writable, sql).await, expected, "{sql}");
    }

    let copied = "SELECT count(*) FROM sys.tables WHERE name = 'read_only_copy'";
    for select_into in [
        "WITH XMLNAMESPACES ('urn:a' AS a) SELECT 名称 INTO read_only_copy FROM read_only_订单",
        "WITH c AS (SELECT 1 n) (SELECT * INTO read_only_copy FROM c)",
    ] {
        let error = rejection(read_only.execute(select_into).await);
        assert!(error.contains("只读模式"), "{select_into}: {error}");
        assert_eq!(first_value(&read_only, copied).await, "0", "{select_into}");
        writable.execute(select_into).await.unwrap();
        assert_eq!(first_value(&read_only, copied).await, "1", "{select_into}");
        writable.execute("DROP TABLE read_only_copy").await.unwrap();
    }

    writable.execute("DROP TABLE read_only_订单").await.unwrap();
}

/// 查询之后不写分号也会执行的语句，在只读连接上被拒绝且状态不变，在可写连接上确实会改变状态。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向启用 Service Broker 的隔离测试数据库"]
async fn sqlserver_live_read_only_rejects_statements_without_separator() {
    let url = std::env::var("DB_CONNECT_TEST_SQLSERVER_URL").expect("isolated SQL Server URL");
    let writable = Fixture::new("sqlserver", sqlserver(&url), false).await;
    let read_only = Fixture::new("sqlserver", sqlserver(&url), true).await;
    let password = format!("Aa1!{}", uuid::Uuid::new_v4());
    for sql in [
        "CREATE TABLE read_only_target (id int)",
        "CREATE TABLE read_only_log (at datetime, process nvarchar(100), message nvarchar(max))",
        "CREATE TRIGGER read_only_trigger ON read_only_target AFTER INSERT AS RETURN",
        "CREATE PROCEDURE read_only_procedure AS RETURN",
        &format!(
            "CREATE CERTIFICATE read_only_certificate ENCRYPTION BY PASSWORD = '{password}' \
             WITH SUBJECT = 'test'"
        ),
        "CREATE USER read_only_user WITHOUT LOGIN",
        "CREATE QUEUE read_only_queue",
        "CREATE SERVICE read_only_service ON QUEUE read_only_queue ([DEFAULT])",
        // 供 MOVE CONVERSATION 使用的另一个会话组。
        "DECLARE @h uniqueidentifier BEGIN DIALOG @h FROM SERVICE read_only_service \
         TO SERVICE 'read_only_service' WITH ENCRYPTION = OFF",
    ] {
        let result = writable.execute(sql).await;
        result.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    let handle = "DECLARE @h uniqueidentifier = (SELECT max(conversation_handle) \
                  FROM sys.conversation_endpoints WHERE is_initiator = 1)";
    let sensitivity = "SELECT count(*) FROM sys.sensitivity_classifications";
    let signatures = "SELECT count(*) FROM sys.crypt_properties";
    let endpoints = "SELECT count(*) FROM sys.conversation_endpoints WHERE is_initiator = 1";
    let timers = "SELECT count(*) FROM sys.conversation_endpoints WHERE dialog_timer > '2000'";
    let groups = "SELECT count(DISTINCT conversation_group_id) FROM sys.conversation_endpoints \
                  WHERE is_initiator = 1";
    let messages = "SELECT count(*) FROM read_only_queue";
    let trigger = "SELECT is_disabled FROM sys.triggers WHERE name = 'read_only_trigger'";
    for (sql, state) in [
        (
            "SELECT 1 ADD SENSITIVITY CLASSIFICATION TO dbo.read_only_target.id WITH (LABEL = 'x')".into(),
            sensitivity,
        ),
        (
            format!(
                "SELECT 1 a ADD SIGNATURE TO read_only_procedure \
                 BY CERTIFICATE read_only_certificate WITH PASSWORD = '{password}'"
            ),
            signatures,
        ),
        (
            "SELECT 1 a DECLARE @h uniqueidentifier BEGIN DIALOG @h FROM SERVICE read_only_service \
             TO SERVICE 'read_only_service' WITH ENCRYPTION = OFF"
                .into(),
            endpoints,
        ),
        (
            format!("SELECT 1 a {handle} BEGIN CONVERSATION TIMER (@h) TIMEOUT = 600"),
            timers,
        ),
        (
            format!("SELECT 1 a {handle} IF 1 = 1 SEND ON CONVERSATION @h ('m')"),
            messages,
        ),
        (
            format!("SELECT 1 a {handle} BEGIN SEND ON CONVERSATION (@h) ('m') END"),
            messages,
        ),
        (
            "SELECT 1 a IF 1 = 1RECEIVE TOP (1) * FROM read_only_queue".into(),
            messages,
        ),
        (
            "SELECT 1 a WAITFOR (RECEIVE TOP (1) * FROM read_only_queue), TIMEOUT 1000".into(),
            messages,
        ),
        (
            format!(
                "SELECT 1 a {handle} DECLARE @g uniqueidentifier = (SELECT min(conversation_group_id) \
                 FROM sys.conversation_endpoints WHERE is_initiator = 1 AND conversation_handle <> @h) \
                 WHILE 1 = 1 BEGIN MOVE CONVERSATION @h TO @g BREAK END"
            ),
            groups,
        ),
        (
            format!("SELECT 1 a {handle} END CONVERSATION @h WITH CLEANUP"),
            endpoints,
        ),
        (
            format!(
                "SELECT CASE WHEN 1 = 1 THEN 1 END conversation {handle} \
                 END CONVERSATION CAST(@h AS uniqueidentifier) WITH CLEANUP"
            ),
            endpoints,
        ),
        (
            "SELECT 1 a BEGIN DISABLE TRIGGER read_only_trigger ON read_only_target END".into(),
            trigger,
        ),
        (
            "SELECT 1 a IF 1 = 0 SELECT 2 ELSE ENABLE TRIGGER read_only_trigger ON read_only_target"
                .into(),
            trigger,
        ),
    ] {
        let before = first_value(&read_only, state).await;
        let error = rejection(read_only.execute(&sql).await);
        assert!(error.contains("只读模式"), "{sql}: {error}");
        assert_eq!(first_value(&read_only, state).await, before, "{sql}");
        let result = writable.execute(&sql).await;
        result.unwrap_or_else(|e| panic!("{sql}: {e}"));
        assert_ne!(first_value(&read_only, state).await, before, "{sql}");
    }

    let marker = uuid::Uuid::new_v4().to_string();
    let logged = || async {
        let sql = format!("INSERT read_only_log EXEC sp_readerrorlog 0, 1, '{marker}'");
        writable.execute(&sql).await.unwrap();
        first_value(&writable, "SELECT count(*) FROM read_only_log").await
    };
    let log = format!("SELECT 1 a RAISERROR('{marker}', 1, 1) WITH NOWAIT, LOG");
    let error = rejection(read_only.execute(&log).await);
    assert!(error.contains("只读模式"), "{error}");
    assert_eq!(logged().await, "0");
    writable.execute(&log).await.unwrap();
    assert_eq!(logged().await, "1");

    for sql in [
        "SELECT 1 a CHECKPOINT",
        "SELECT 1 a SETUSER 'read_only_user'",
    ] {
        let error = rejection(read_only.execute(sql).await);
        assert!(error.contains("只读模式"), "{sql}: {error}");
        writable.execute(sql).await.unwrap();
    }
    // 切换过身份的连接不能留给后续查询使用。
    for fixture in [&read_only, &writable] {
        assert_eq!(first_value(fixture, "SELECT user_name()").await, "dbo");
    }

    for sql in [
        "DROP SERVICE read_only_service",
        "DROP QUEUE read_only_queue",
        "DROP USER read_only_user",
        "DROP PROCEDURE read_only_procedure",
        "DROP CERTIFICATE read_only_certificate",
        "DROP TABLE read_only_target, read_only_log",
    ] {
        let result = writable.execute(sql).await;
        result.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
}
