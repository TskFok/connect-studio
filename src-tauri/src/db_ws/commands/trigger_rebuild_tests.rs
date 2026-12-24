//! 触发器重建：通过真实命令验证失败时保留旧触发器。真实库测试默认忽略，须指向隔离数据库。

use super::trigger::*;
use crate::db_ws::db::adapter::{
    MySqlDatabaseAdapter, PostgresDatabaseAdapter, SqlServerDatabaseAdapter, SqliteDatabaseAdapter,
};
use crate::db_ws::db::connection::{
    ActiveConnection, ActiveDatabaseConnection, MySqlActiveConnection, PostgresActiveConnection,
    SqlServerActiveConnection, SqliteActiveConnection,
};
use crate::db_ws::db::postgres::PostgresCancelTls;
use crate::db_ws::db::sqlserver::build_sqlserver_pool;
use crate::db_ws::models::types::{CreateTriggerRequest, TriggerInfo};
use crate::db_ws::DbAppState;
use mysql_async::prelude::*;
use tauri::test::MockRuntime;
use tauri::{App, Manager, State};

struct Fixture {
    app: App<MockRuntime>,
    conn_id: String,
    database: &'static str,
}

impl Fixture {
    async fn new(
        database: &'static str,
        connection: ActiveDatabaseConnection,
        read_only: bool,
    ) -> Self {
        let state = DbAppState::new();
        let conn_id = uuid::Uuid::new_v4().to_string();
        let config = serde_json::from_value(serde_json::json!({
            "database_type": "mysql",
            "name": "t",
            "host": "",
            "port": 0,
            "username": "",
            "read_only": read_only,
        }))
        .unwrap();
        state.connection_manager.lock().await.register(
            conn_id.clone(),
            ActiveConnection {
                database: connection,
                config,
                last_activity: std::time::Instant::now(),
            },
        );
        let app = tauri::test::mock_builder()
            .manage(state)
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        Self {
            app,
            conn_id,
            database,
        }
    }

    fn state(&self) -> State<'_, DbAppState> {
        self.app.state()
    }

    async fn create(&self, name: &str, body: &str) -> Result<(), String> {
        let (id, database) = (self.conn_id.clone(), self.database.into());
        create_trigger(
            self.state(),
            id,
            database,
            "items".into(),
            request(name, body),
        )
        .await
    }

    async fn rebuild(&self, original: &str, name: &str, body: &str) -> Result<(), String> {
        rebuild_trigger(
            self.state(),
            self.conn_id.clone(),
            self.database.into(),
            "items".into(),
            original.into(),
            request(name, body),
        )
        .await
    }

    /// 创建时间在恢复后必然变化，不参与比较。
    async fn triggers(&self) -> Vec<TriggerInfo> {
        let (id, database) = (self.conn_id.clone(), self.database.into());
        let mut triggers = list_triggers(self.state(), id, database, Some("items".into()))
            .await
            .unwrap();
        for trigger in &mut triggers {
            trigger.created = None;
        }
        triggers
    }

    async fn snapshot(&self) -> String {
        format!("{:?}", self.triggers().await)
    }

    /// 已存在触发器 `trg_old`；`invalid` 能通过参数校验但会被数据库拒绝。
    async fn assert_rebuild_keeps_original_on_failure(&self, valid: &str, invalid: &str) {
        let before = self.snapshot().await;
        assert!(before.contains("trg_old"), "{before}");
        for name in ["trg_old", "trg_new"] {
            let error = self.rebuild("trg_old", name, invalid).await.unwrap_err();
            assert!(error.contains("修改触发器失败"), "{error}");
            assert_eq!(self.snapshot().await, before);
        }
        for (original, name) in [("trg_old", "trg_old"), ("trg_old", "trg_new")] {
            self.rebuild(original, name, valid).await.unwrap();
            let triggers = self.triggers().await;
            assert_eq!(triggers.len(), 1, "{triggers:?}");
            assert_eq!(triggers[0].name, name);
            assert!(triggers[0].statement.contains(valid), "{triggers:?}");
        }
    }
}

fn request(name: &str, body: &str) -> CreateTriggerRequest {
    CreateTriggerRequest {
        name: name.into(),
        timing: "AFTER".into(),
        event: "INSERT".into(),
        body: body.into(),
    }
}

async fn sqlite_fixture(read_only: bool) -> Fixture {
    let mut config = deadpool_sqlite::Config::new(":memory:");
    config.pool = Some(deadpool_sqlite::PoolConfig::new(1));
    let pool = config
        .create_pool(deadpool_sqlite::Runtime::Tokio1)
        .unwrap();
    pool.get()
        .await
        .unwrap()
        .interact(|conn| conn.execute_batch("CREATE TABLE items (id INTEGER)"))
        .await
        .unwrap()
        .unwrap();
    let adapter = SqliteDatabaseAdapter::new(pool);
    let connection = ActiveDatabaseConnection::Sqlite(SqliteActiveConnection { adapter });
    Fixture::new("main", connection, read_only).await
}

#[tokio::test]
async fn sqlite_trigger_rebuild_keeps_original_on_failure() {
    let fixture = sqlite_fixture(false).await;
    let original = "BEGIN SELECT 1; END";
    fixture.create("trg_old", original).await.unwrap();
    fixture
        .assert_rebuild_keeps_original_on_failure("BEGIN SELECT 2; END", "BEGIN SELEC 2; END")
        .await;
    // 参数错误在执行前返回；旧触发器不存在时也不会新建。
    let before = fixture.snapshot().await;
    assert_eq!(
        fixture.rebuild("trg_new", "trg_new", " ").await,
        Err("触发器语句体不能为空".to_string())
    );
    assert!(fixture.rebuild("missing", "x", original).await.is_err());
    assert_eq!(fixture.snapshot().await, before);
}

#[tokio::test]
async fn trigger_rebuild_is_rejected_on_read_only_connections() {
    let fixture = sqlite_fixture(true).await;
    assert_eq!(
        fixture.rebuild("a", "b", "BEGIN SELECT 1; END").await,
        Err("当前连接为只读模式，不允许执行写操作".to_string())
    );
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_trigger_rebuild_keeps_original_on_failure() {
    let mut config = deadpool_postgres::Config::new();
    config.url = Some(std::env::var("DB_CONNECT_TEST_POSTGRES_URL").unwrap());
    config.pool = Some(deadpool_postgres::PoolConfig::new(1));
    let runtime = Some(deadpool_postgres::Runtime::Tokio1);
    let pool = config.create_pool(runtime, tokio_postgres::NoTls).unwrap();
    let execute = |sql: &'static str| {
        let pool = pool.clone();
        async move { pool.get().await.unwrap().batch_execute(sql).await.unwrap() }
    };
    execute(
        "CREATE SCHEMA trigger_rebuild;
         CREATE TABLE trigger_rebuild.items (id int);
         CREATE FUNCTION trigger_rebuild.f() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN RETURN NULL; END $$;",
    )
    .await;
    let connection = ActiveDatabaseConnection::Postgres(PostgresActiveConnection {
        adapter: PostgresDatabaseAdapter::new(pool.clone()),
        ssh_tunnel: None,
        cancel_tls: PostgresCancelTls::NoTls,
    });
    let fixture = Fixture::new("trigger_rebuild", connection, false).await;
    let original = "EXECUTE FUNCTION trigger_rebuild.f('old')";
    fixture.create("trg_old", original).await.unwrap();
    fixture
        .assert_rebuild_keeps_original_on_failure(
            "EXECUTE FUNCTION trigger_rebuild.f('new')",
            "EXECUTE FUNCTION trigger_rebuild.missing()",
        )
        .await;
    execute("DROP SCHEMA trigger_rebuild CASCADE").await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_trigger_rebuild_keeps_original_on_failure() {
    let url = std::env::var("DB_CONNECT_TEST_SQLSERVER_URL").unwrap();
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
    let pool = build_sqlserver_pool(host, port, &config).unwrap().pool;
    let execute = |sql: &'static str| {
        let pool = pool.clone();
        async move {
            let mut client = pool.get().await.unwrap();
            let stream = client.simple_query(sql).await.unwrap();
            stream.into_results().await.unwrap();
        }
    };
    execute("CREATE SCHEMA trigger_rebuild").await;
    execute("CREATE TABLE trigger_rebuild.items (id int)").await;
    let connection = ActiveDatabaseConnection::SqlServer(SqlServerActiveConnection {
        adapter: SqlServerDatabaseAdapter::new(pool.clone()),
        ssh_tunnel: None,
    });
    let fixture = Fixture::new("trigger_rebuild", connection, false).await;
    fixture.create("trg_old", "SELECT 1;").await.unwrap();
    fixture
        .assert_rebuild_keeps_original_on_failure("SELECT 2;", "INSERT INTO;")
        .await;
    execute("DROP TABLE trigger_rebuild.items").await;
    execute("DROP SCHEMA trigger_rebuild").await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库（需 root）"]
async fn mysql_live_trigger_rebuild_restores_original_on_failure() {
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").unwrap();
    let opts = mysql_async::Opts::from_url(&url).unwrap();
    let mut root = mysql_async::Conn::new(opts.clone()).await.unwrap();
    // 旧触发器使用不同的 sql_mode、排序规则和定义者，且定义中的表名不带库名。
    for sql in [
        "CREATE DATABASE trigger_rebuild",
        "USE trigger_rebuild",
        "CREATE TABLE items (id int, name varchar(20))",
        "CREATE TABLE logs (name varchar(20))",
        "SET SESSION sql_mode = 'ANSI_QUOTES', collation_connection = 'utf8mb4_bin'",
        "CREATE DEFINER = 'someone'@'%' TRIGGER trg_old AFTER INSERT ON items FOR EACH ROW \
         INSERT INTO \"logs\" VALUES ('旧')",
    ] {
        root.query_drop(sql).await.unwrap();
    }
    let fixture = |opts: mysql_async::OptsBuilder| {
        // 只有一个连接：恢复时改变的会话设置若被还回连接池，后续操作必然受影响。
        let constraints = mysql_async::PoolConstraints::new(0, 1).unwrap();
        let pool_opts = mysql_async::PoolOpts::default().with_constraints(constraints);
        let pool = mysql_async::Pool::new(opts.pool_opts(pool_opts));
        let connection = ActiveDatabaseConnection::MySql(MySqlActiveConnection {
            adapter: MySqlDatabaseAdapter::new(pool),
            ssh_tunnel: None,
        });
        Fixture::new("trigger_rebuild", connection, false)
    };
    let base = || mysql_async::OptsBuilder::from_opts(opts.clone());
    let invalid = "INSERT INTO";
    let admin = fixture(base()).await;
    let before = admin.triggers().await;
    assert_eq!(before[0].sql_mode, "ANSI_QUOTES");
    assert_eq!(before[0].definer, "someone@%");
    let error = admin.rebuild("trg_old", "trg_new", invalid).await;
    let error = error.unwrap_err();
    assert!(error.contains("已恢复原触发器"), "{error}");
    let collation: Option<(String, String, String, String, String)> = root
        .query_first("SHOW CREATE TRIGGER trigger_rebuild.trg_old")
        .await
        .map(|row: Option<mysql_async::Row>| {
            row.map(|row| {
                let text = |i: usize| row.get::<String, _>(i).unwrap();
                (text(0), text(1), text(2), text(3), text(4))
            })
        })
        .unwrap();
    assert_eq!(collation.unwrap().4, "utf8mb4_bin");
    let error = admin.rebuild("missing", "trg_new", "SET @x = 1").await;
    assert!(error.unwrap_err().contains("查询触发器定义失败"));

    // 无权重建他人定义的触发器时恢复失败，错误中须给出完整的原定义。
    for sql in [
        "CREATE USER 'limited'@'%' IDENTIFIED BY 'limited'",
        "GRANT ALL ON trigger_rebuild.* TO 'limited'@'%'",
    ] {
        root.query_drop(sql).await.unwrap();
    }
    let limited = fixture(
        base()
            .user(Some("limited"))
            .pass(Some("limited"))
            .db_name(Some("trigger_rebuild")),
    )
    .await;
    let error = limited.rebuild("trg_old", "trg_old", invalid).await;
    let error = error.unwrap_err();
    assert!(error.contains("未能恢复"), "{error}");
    assert!(error.contains("\"logs\" VALUES ('旧')"), "{error}");
    assert!(limited.triggers().await.is_empty());

    admin.create("trg_old", "SET @x = 1").await.unwrap();
    admin
        .assert_rebuild_keeps_original_on_failure("SET @x = 2", invalid)
        .await;
    for sql in ["DROP DATABASE trigger_rebuild", "DROP USER 'limited'@'%'"] {
        root.query_drop(sql).await.unwrap();
    }
}
