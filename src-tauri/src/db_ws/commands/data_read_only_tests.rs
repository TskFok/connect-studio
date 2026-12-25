//! 只读连接：通过真实的命令验证 SQL 编辑器里的写语句和表格的增删改都不会执行。

use super::{
    batch_update_rows, delete_rows, execute_sql, explain_sql, insert_row, update_row,
    MYSQL_READ_ONLY_ERROR, POSTGRES_READ_ONLY_ERROR,
};
use crate::db_ws::db::adapter::{
    MySqlDatabaseAdapter, PostgresDatabaseAdapter, SqlServerDatabaseAdapter, SqliteDatabaseAdapter,
};
use crate::db_ws::db::connection::{
    ActiveConnection, ActiveDatabaseConnection, MySqlActiveConnection, PostgresActiveConnection,
    SqlServerActiveConnection, SqliteActiveConnection,
};
use crate::db_ws::db::postgres::PostgresCancelTls;
use crate::db_ws::db::sqlserver::build_sqlserver_pool;
use crate::db_ws::models::types::SqlExecuteResult;
use crate::db_ws::DbAppState;
use tauri::test::MockRuntime;
use tauri::{App, Manager};

/// 端口 1 无人监听：能走到建立连接的语句会得到连接错误，而不是只读错误。
const UNREACHABLE_POSTGRES: &str = "postgres://u@127.0.0.1:1/d?connect_timeout=1";

struct Fixture(App<MockRuntime>);

impl Fixture {
    async fn new(kind: &str, database: ActiveDatabaseConnection, read_only: bool) -> Self {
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
            "c".into(),
            ActiveConnection {
                database,
                config,
                last_activity: std::time::Instant::now(),
            },
        );
        let app = tauri::test::mock_builder()
            .manage(state)
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        Self(app)
    }

    async fn execute(&self, sql: &str) -> Result<SqlExecuteResult, String> {
        execute_sql(self.0.state(), "c".into(), None, sql.into(), None).await
    }

    async fn explain(&self, sql: &str, analyze: bool) -> Result<SqlExecuteResult, String> {
        explain_sql(self.0.state(), "c".into(), None, sql.into(), analyze).await
    }
}

fn postgres_pool(url: &str) -> deadpool_postgres::Pool {
    let mut config = deadpool_postgres::Config::new();
    config.url = Some(url.to_string());
    config
        .create_pool(
            Some(deadpool_postgres::Runtime::Tokio1),
            tokio_postgres::NoTls,
        )
        .unwrap()
}

fn postgres(pool: deadpool_postgres::Pool) -> ActiveDatabaseConnection {
    ActiveDatabaseConnection::Postgres(PostgresActiveConnection {
        adapter: PostgresDatabaseAdapter::new(pool),
        ssh_tunnel: None,
        cancel_tls: PostgresCancelTls::NoTls,
    })
}

fn mysql(opts: mysql_async::Opts) -> ActiveDatabaseConnection {
    ActiveDatabaseConnection::MySql(MySqlActiveConnection {
        adapter: MySqlDatabaseAdapter::new(mysql_async::Pool::new(opts)),
        ssh_tunnel: None,
    })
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
        pg.execute("EXPLAIN ANALYZE DELETE FROM t").await,
    ] {
        assert_eq!(rejection(result), POSTGRES_READ_ONLY_ERROR);
    }

    let mysql = Fixture::new("mysql", mysql(mysql_async::Opts::default()), true).await;
    for result in [
        mysql.explain("SELECT 1; DELETE FROM t", false).await,
        mysql.execute("EXPLAIN SELECT 1; DELETE FROM t").await,
    ] {
        assert_eq!(rejection(result), MYSQL_READ_ONLY_ERROR);
    }
}

/// 参数全部为空：只读检查先于参数校验，也先于建立连接。
#[tokio::test]
async fn read_only_commands_reject_row_edits_before_validation() {
    let app = Fixture::new("mysql", mysql(mysql_async::Opts::default()), true)
        .await
        .0;
    let target = || ("c".to_string(), "d".to_string(), "t".to_string());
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
    let mut pool = deadpool_sqlite::Config::new(":memory:");
    pool.pool = Some(deadpool_sqlite::PoolConfig::new(1));
    let pool = pool.create_pool(deadpool_sqlite::Runtime::Tokio1).unwrap();
    let conn = pool.get().await.unwrap();
    conn.interact(|c| c.execute_batch("CREATE TABLE t (id); INSERT INTO t VALUES (1);"))
        .await
        .unwrap()
        .unwrap();
    drop(conn);
    let sqlite = Fixture::new(
        "sqlite",
        ActiveDatabaseConnection::Sqlite(SqliteActiveConnection {
            adapter: SqliteDatabaseAdapter::new(pool),
        }),
        true,
    )
    .await;

    assert!(sqlite.explain("DELETE FROM t", false).await.is_ok());
    // 多条语句可能报错也可能只处理第一条，两种结果都不得写入。
    let _ = sqlite.explain("SELECT 1; DELETE FROM t", false).await;
    let _ = sqlite.execute("EXPLAIN SELECT 1; DELETE FROM t").await;
    let rows = sqlite.execute("SELECT count(*) FROM t").await.unwrap().rows;
    assert_eq!(rows, Some(vec![vec![serde_json::json!(1)]]));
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
    assert_eq!(count().await, 0);

    client
        .batch_execute("DROP TABLE read_only_explain")
        .await
        .unwrap();
}

/// 每条写语句在可写连接上确实会清空表，在只读连接上被拒绝且数据不变。
async fn assert_writes_rejected(
    kind: &str,
    connect: impl Fn() -> ActiveDatabaseConnection,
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
        // SQL Server 的 EXPLAIN 报错后仍会执行后面的语句，因此只看数据。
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
    let url = reqwest::Url::parse(&url).unwrap();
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
    assert_writes_rejected(
        "sqlserver",
        || {
            let handle = build_sqlserver_pool(host, port, &config).unwrap();
            ActiveDatabaseConnection::SqlServer(SqlServerActiveConnection {
                adapter: SqlServerDatabaseAdapter::new(handle.pool),
                ssh_tunnel: None,
            })
        },
        &[
            "SELECT 1 DELETE FROM read_only_guard",
            "SELECT 1; DELETE FROM read_only_guard",
            "SELECT 1 EXEC('DELETE FROM read_only_guard')",
            "EXPLAIN DELETE FROM read_only_guard",
        ],
    )
    .await;
}
