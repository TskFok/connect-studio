//! 只读连接上的 EXPLAIN：通过真实的 `execute_sql` / `explain_sql` 命令验证写语句不会执行。

use super::{execute_sql, explain_sql, MYSQL_READ_ONLY_ERROR, POSTGRES_READ_ONLY_ERROR};
use crate::db_ws::db::adapter::{
    MySqlDatabaseAdapter, PostgresDatabaseAdapter, SqliteDatabaseAdapter,
};
use crate::db_ws::db::connection::{
    ActiveConnection, ActiveDatabaseConnection, MySqlActiveConnection, PostgresActiveConnection,
    SqliteActiveConnection,
};
use crate::db_ws::db::postgres::PostgresCancelTls;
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

    let mysql = Fixture::new(
        "mysql",
        ActiveDatabaseConnection::MySql(MySqlActiveConnection {
            adapter: MySqlDatabaseAdapter::new(
                mysql_async::Pool::new(mysql_async::Opts::default()),
            ),
            ssh_tunnel: None,
        }),
        true,
    )
    .await;
    for result in [
        mysql.explain("SELECT 1; DELETE FROM t", false).await,
        mysql.execute("EXPLAIN SELECT 1; DELETE FROM t").await,
    ] {
        assert_eq!(rejection(result), MYSQL_READ_ONLY_ERROR);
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

    // 可写连接行为不变。
    let writable = Fixture::new("postgres", postgres(pool.clone()), false).await;
    let analyzed = writable.explain(delete, true).await.unwrap();
    assert_eq!(analyzed.result_type, "select");
    assert_eq!(count().await, 0);

    client
        .batch_execute("DROP TABLE read_only_explain")
        .await
        .unwrap();
}
