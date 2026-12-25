//! 触发器重建：通过真实命令验证失败时保留旧触发器。真实库测试默认忽略，须指向隔离数据库。

use super::trigger::*;
use crate::db_ws::db::adapter::{
    MySqlDatabaseAdapter, PostgresDatabaseAdapter, SqlServerDatabaseAdapter, SqliteDatabaseAdapter,
};
use crate::db_ws::db::connection::{
    ActiveConnection, ActiveDatabaseConnection, MySqlActiveConnection, PostgresActiveConnection,
    SqlServerActiveConnection, SqliteActiveConnection,
};
use crate::db_ws::db::postgres::{PostgresCancelTls, PostgresPoolHandle};
use crate::db_ws::db::sqlserver::{build_sqlserver_pool, SqlServerPool};
use crate::db_ws::models::types::{CreateTriggerRequest, TriggerInfo};
use crate::db_ws::DbAppState;
use mysql_async::prelude::*;
use tauri::test::MockRuntime;
use tauri::{App, Manager, State};

struct Fixture {
    app: App<MockRuntime>,
    conn_id: String,
    database: &'static str,
    /// SQLite 和 SQL Server 保存执行的原文；MySQL 会补上定义者，PostgreSQL 由目录生成定义。
    stores_sql_verbatim: bool,
}

impl Fixture {
    async fn new(
        database: &'static str,
        connection: ActiveDatabaseConnection,
        read_only: bool,
    ) -> Self {
        let stores_sql_verbatim = matches!(
            connection,
            ActiveDatabaseConnection::Sqlite(_) | ActiveDatabaseConnection::SqlServer(_)
        );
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
            stores_sql_verbatim,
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

    /// 模拟打开编辑器后不改直接保存，返回重建后的完整定义。
    async fn rebuild_unedited(&self, trigger: &TriggerInfo) -> String {
        assert_eq!(trigger.edit_blocked_reason, None, "{trigger:?}");
        let (id, database) = (self.conn_id.clone(), self.database.to_string());
        let (table, name) = (trigger.table_name.clone(), trigger.name.clone());
        let request = CreateTriggerRequest {
            name: name.clone(),
            timing: trigger.timing.clone(),
            event: trigger.event.clone(),
            body: trigger.statement.clone(),
        };
        let preview = preview_trigger(
            self.state(),
            id.clone(),
            database.clone(),
            table.clone(),
            request.clone(),
            Some(name.clone()),
        )
        .await
        .unwrap();
        rebuild_trigger(
            self.state(),
            id.clone(),
            database.clone(),
            table.clone(),
            name.clone(),
            request,
        )
        .await
        .unwrap_or_else(|error| panic!("{error}: {preview:?}"));
        let definition = get_trigger_definition(self.state(), id, database, name, Some(table))
            .await
            .unwrap();
        if self.stores_sql_verbatim {
            assert_eq!(definition, preview[1]);
        }
        definition
    }

    /// 原样重建两次，列表内容不变，且第二次的完整定义与第一次相同。
    async fn assert_unedited_rebuild_is_stable(&self) {
        let before = self.triggers().await;
        let mut definitions = [Vec::new(), Vec::new()];
        for round in &mut definitions {
            for trigger in self.triggers().await {
                round.push(self.rebuild_unedited(&trigger).await);
            }
            assert_eq!(
                format!("{before:#?}"),
                format!("{:#?}", self.triggers().await)
            );
        }
        assert_eq!(definitions[0], definitions[1]);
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
    sqlite_fixture_with_pool(read_only).await.0
}

async fn sqlite_fixture_with_pool(read_only: bool) -> (Fixture, deadpool_sqlite::Pool) {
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
    let adapter = SqliteDatabaseAdapter::new(pool.clone());
    let connection = ActiveDatabaseConnection::Sqlite(SqliteActiveConnection { adapter });
    let fixture = Fixture::new("main", connection, read_only).await;
    (fixture, pool)
}

async fn sqlite_run<T: Send + 'static>(
    pool: &deadpool_sqlite::Pool,
    action: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static,
) -> T {
    let conn = pool.get().await.unwrap();
    conn.interact(|conn| action(conn)).await.unwrap().unwrap()
}

#[tokio::test]
async fn sqlite_unedited_trigger_rebuild_is_equivalent() {
    let (fixture, pool) = sqlite_fixture_with_pool(false).await;
    sqlite_run(&pool, |conn| {
        conn.execute_batch(
            r#"CREATE TABLE logs (message TEXT);
            CREATE TRIGGER IF NOT EXISTS main.before /* AFTER UPDATE ON x */ INSERT ON items -- 备注
              FOR EACH ROW WHEN NEW.id > 1
            BEGIN INSERT INTO logs VALUES ('before ' || NEW.id); END;
            create trigger "trg ""ON"" BEGIN" after
              update on main . [items]
              when new.id <> 'BEGIN ON' begin
                insert into logs values ('-- it''s ' || new.id); /* END */ select 1;
              end;
            CREATE TRIGGER `a``b`AFTER DELETE ON"items"BEGIN INSERT INTO logs VALUES ('deleted'); END;"#,
        )
    })
    .await;
    let fire = || {
        sqlite_run(&pool, |conn| {
            conn.execute_batch(
                "DELETE FROM logs;
                 INSERT INTO items VALUES (1), (2);
                 UPDATE items SET id = id + 1;
                 DELETE FROM items;",
            )?;
            conn.prepare("SELECT message FROM logs")?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()
        })
    };
    let triggers = fixture.triggers().await;
    let fields: Vec<_> = triggers
        .iter()
        .map(|t| (t.name.as_str(), t.timing.as_str(), t.event.as_str()))
        .collect();
    assert_eq!(
        fields,
        [
            ("a`b", "AFTER", "DELETE"),
            // 省略时机等同于 BEFORE。
            ("before", "BEFORE", "INSERT"),
            ("trg \"ON\" BEGIN", "AFTER", "UPDATE"),
        ]
    );
    assert!(triggers[1]
        .statement
        .starts_with("/* AFTER UPDATE ON x */\n-- 备注\n              FOR EACH ROW WHEN"));

    let logs = fire().await;
    assert_eq!(
        logs,
        ["before 2", "-- it's 2", "-- it's 3", "deleted", "deleted"]
    );
    fixture.assert_unedited_rebuild_is_stable().await;
    assert_eq!(fire().await, logs);
}

#[tokio::test]
async fn sqlite_triggers_beyond_the_form_cannot_be_edited() {
    let (fixture, pool) = sqlite_fixture_with_pool(false).await;
    sqlite_run(&pool, |conn| {
        conn.execute_batch(
            r#"CREATE TABLE begin (id INTEGER, "on" INTEGER);
            CREATE VIEW v AS SELECT id FROM items;
            CREATE TRIGGER columns AFTER UPDATE OF id, "on" ON begin BEGIN SELECT 1; END;
            CREATE TRIGGER plain AFTER UPDATE ON begin BEGIN SELECT 2; END;
            CREATE TRIGGER view_insert INSTEAD OF INSERT ON v BEGIN SELECT 3; END;"#,
        )
    })
    .await;
    let (id, database) = (fixture.conn_id.clone(), fixture.database.into());
    let triggers = list_triggers(fixture.state(), id, database, None)
        .await
        .unwrap();
    for (trigger, (timing, statement, feature)) in triggers.iter().zip([
        ("AFTER", "BEGIN SELECT 1; END", Some("UPDATE OF 列")),
        ("AFTER", "BEGIN SELECT 2; END", None),
        ("INSTEAD OF", "BEGIN SELECT 3; END", Some("INSTEAD OF")),
    ]) {
        assert_eq!(trigger.timing, timing);
        assert_eq!(trigger.statement, statement);
        assert_edit_blocked_by(trigger, feature);
    }
}

fn assert_edit_blocked_by(trigger: &TriggerInfo, feature: Option<&str>) {
    let reason = trigger.edit_blocked_reason.as_deref();
    match feature {
        Some(feature) => assert!(
            reason.is_some_and(|reason| reason.contains(&format!("（{feature}）"))),
            "{trigger:?}"
        ),
        None => assert_eq!(reason, None, "{trigger:?}"),
    }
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

/// 在新建的架构 `schema` 中准备 `items`、`logs` 表和写日志的触发器函数 `f`。连接池只有一个连接。
async fn postgres_fixture(schema: &'static str) -> (Fixture, deadpool_postgres::Pool) {
    let mut config = deadpool_postgres::Config::new();
    config.url = Some(std::env::var("DB_CONNECT_TEST_POSTGRES_URL").unwrap());
    config.pool = Some(deadpool_postgres::PoolConfig::new(1));
    let runtime = Some(deadpool_postgres::Runtime::Tokio1);
    let pool = config.create_pool(runtime, tokio_postgres::NoTls).unwrap();
    postgres_execute(
        &pool,
        &format!(
            "CREATE SCHEMA {schema};
             CREATE TABLE {schema}.items (id int, name text);
             CREATE TABLE {schema}.logs (position serial, message text);
             CREATE FUNCTION {schema}.f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
               INSERT INTO {schema}.logs (message)
               VALUES (concat_ws(' ', TG_NAME, TG_WHEN, TG_OP, TG_LEVEL, TG_ARGV::text));
               IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
               RETURN NEW;
             END $$;"
        ),
    )
    .await;
    let connection = ActiveDatabaseConnection::Postgres(PostgresActiveConnection {
        adapter: PostgresDatabaseAdapter::new(PostgresPoolHandle {
            pool: pool.clone(),
            cancel_tls: PostgresCancelTls::NoTls,
        }),
        ssh_tunnel: None,
    });
    (Fixture::new(schema, connection, false).await, pool)
}

async fn postgres_execute(pool: &deadpool_postgres::Pool, sql: &str) {
    let client = pool.get().await.unwrap();
    client
        .batch_execute(sql)
        .await
        .unwrap_or_else(|error| panic!("{error:?}: {sql}"));
}

/// 返回第一列。
async fn postgres_query(pool: &deadpool_postgres::Pool, sql: &str) -> Vec<String> {
    let client = pool.get().await.unwrap();
    let rows = client.query(sql, &[]).await.unwrap();
    rows.iter().map(|row| row.get(0)).collect()
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_trigger_rebuild_keeps_original_on_failure() {
    let (fixture, pool) = postgres_fixture("trigger_rebuild").await;
    let original = "EXECUTE FUNCTION trigger_rebuild.f('old')";
    fixture.create("trg_old", original).await.unwrap();
    fixture
        .assert_rebuild_keeps_original_on_failure(
            "EXECUTE FUNCTION trigger_rebuild.f('new')",
            "EXECUTE FUNCTION trigger_rebuild.missing()",
        )
        .await;
    postgres_execute(&pool, "DROP SCHEMA trigger_rebuild CASCADE").await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_unedited_trigger_rebuild_is_equivalent() {
    let (fixture, pool) = postgres_fixture("trigger_edit").await;
    postgres_execute(
        &pool,
        r#"CREATE FUNCTION trigger_edit."EXECUTE FUNCTION g"() RETURNS trigger LANGUAGE plpgsql
           AS $$ BEGIN INSERT INTO trigger_edit.logs (message) VALUES ('g'); RETURN NULL; END $$;
           CREATE TRIGGER "a EXECUTE ""x""" BEFORE INSERT ON trigger_edit.items FOR EACH ROW
             EXECUTE FUNCTION trigger_edit.f('it''s \ EXECUTE ', '', '中文', E'换\n行', 10);
           CREATE TRIGGER b AFTER UPDATE ON trigger_edit.items FOR EACH ROW
             EXECUTE FUNCTION trigger_edit."EXECUTE FUNCTION g"();
           CREATE TRIGGER c BEFORE DELETE ON trigger_edit.items FOR EACH ROW
             EXECUTE PROCEDURE trigger_edit.f('');
           CREATE TRIGGER d AFTER TRUNCATE ON trigger_edit.items
             EXECUTE FUNCTION trigger_edit.f();"#,
    )
    .await;
    let definitions = "SELECT pg_get_triggerdef(oid) FROM pg_trigger
         WHERE tgrelid = 'trigger_edit.items'::regclass ORDER BY tgname";
    let fire = || async {
        postgres_execute(
            &pool,
            "TRUNCATE trigger_edit.logs RESTART IDENTITY;
             INSERT INTO trigger_edit.items VALUES (1), (2);
             UPDATE trigger_edit.items SET id = id + 1;
             DELETE FROM trigger_edit.items WHERE id = 2;
             TRUNCATE trigger_edit.items;",
        )
        .await;
        let logs = "SELECT message FROM trigger_edit.logs ORDER BY position";
        postgres_query(&pool, logs).await
    };
    let logs = fire().await;
    assert_eq!(logs.len(), 6, "{logs:?}");
    let before = postgres_query(&pool, definitions).await;
    // 函数在 search_path 中时，pg_get_triggerdef 会省略架构；保存的语句不能依赖它。
    postgres_execute(&pool, "SET search_path TO trigger_edit").await;
    for trigger in fixture.triggers().await {
        let prefix = "EXECUTE FUNCTION trigger_edit.";
        assert!(trigger.statement.starts_with(prefix), "{trigger:?}");
    }
    postgres_execute(&pool, "RESET search_path").await;
    fixture.assert_unedited_rebuild_is_stable().await;
    assert_eq!(postgres_query(&pool, definitions).await, before);
    assert_eq!(fire().await, logs);
    postgres_execute(&pool, "DROP SCHEMA trigger_edit CASCADE").await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_triggers_beyond_the_form_cannot_be_edited() {
    let (fixture, pool) = postgres_fixture("trigger_blocked").await;
    let state = "已禁用、REPLICA 或 ALWAYS 状态";
    // 依次为名称之后到执行动作之前的定义、建好后执行的语句和拒绝原因。
    let cases = [
        ("AFTER INSERT ON items FOR EACH ROW", "", None),
        (
            "AFTER INSERT OR DELETE ON items FOR EACH ROW",
            "",
            Some("多个触发事件"),
        ),
        (
            "AFTER INSERT ON items FOR EACH STATEMENT",
            "",
            Some("FOR EACH STATEMENT"),
        ),
        (
            "AFTER UPDATE OF id, name ON items FOR EACH ROW",
            "",
            Some("UPDATE OF 列"),
        ),
        (
            "AFTER UPDATE ON items FOR EACH ROW WHEN (NEW.name <> 'EXECUTE FUNCTION x()')",
            "",
            Some("WHEN 条件"),
        ),
        (
            "AFTER INSERT ON items REFERENCING NEW TABLE AS added FOR EACH ROW",
            "",
            Some("REFERENCING 过渡表"),
        ),
        (
            "AFTER DELETE ON items REFERENCING OLD TABLE AS removed FOR EACH ROW",
            "",
            Some("REFERENCING 过渡表"),
        ),
        (
            "AFTER INSERT ON items DEFERRABLE INITIALLY DEFERRED FOR EACH ROW",
            "",
            Some("CONSTRAINT 触发器"),
        ),
        (
            "AFTER INSERT ON items FOR EACH ROW",
            "ALTER TABLE items DISABLE TRIGGER",
            Some(state),
        ),
        (
            "AFTER INSERT ON items FOR EACH ROW",
            "ALTER TABLE items ENABLE REPLICA TRIGGER",
            Some(state),
        ),
        (
            "AFTER INSERT ON items FOR EACH ROW",
            "ALTER TABLE items ENABLE ALWAYS TRIGGER",
            Some(state),
        ),
        (
            "AFTER INSERT ON items FOR EACH ROW",
            "COMMENT",
            Some("触发器注释"),
        ),
    ];
    let mut script = String::from("SET search_path TO trigger_blocked;");
    for (index, (definition, after, feature)) in cases.iter().enumerate() {
        let constraint = match feature {
            Some("CONSTRAINT 触发器") => "CONSTRAINT",
            _ => "",
        };
        script += &format!(
            "CREATE {constraint} TRIGGER t{index:02} {definition} EXECUTE FUNCTION f('EXECUTE ');"
        );
        script += &match *after {
            "" => String::new(),
            "COMMENT" => format!("COMMENT ON TRIGGER t{index:02} ON items IS '说明';"),
            alter => format!("{alter} t{index:02};"),
        };
    }
    // 分区表：`own_state` 在下层分区上单独禁用。
    script += "CREATE TABLE parts (id int) PARTITION BY RANGE (id);
        CREATE TABLE parts_1 PARTITION OF parts FOR VALUES FROM (0) TO (10) PARTITION BY RANGE (id);
        CREATE TABLE parts_1_1 PARTITION OF parts_1 FOR VALUES FROM (0) TO (5);
        CREATE TRIGGER own_state AFTER INSERT ON parts FOR EACH ROW EXECUTE FUNCTION f();
        CREATE TRIGGER plain AFTER INSERT ON parts FOR EACH ROW EXECUTE FUNCTION f();
        ALTER TABLE parts_1_1 DISABLE TRIGGER own_state;
        CREATE VIEW v AS SELECT 1 AS id;
        CREATE TRIGGER instead INSTEAD OF INSERT ON v FOR EACH ROW EXECUTE FUNCTION f();
        RESET search_path;";
    postgres_execute(&pool, &script).await;

    let triggers = fixture.triggers().await;
    assert_eq!(triggers.len(), cases.len());
    for (trigger, (_, _, feature)) in triggers.iter().zip(cases) {
        assert_edit_blocked_by(trigger, feature);
        assert_eq!(
            trigger.statement,
            "EXECUTE FUNCTION trigger_blocked.f('EXECUTE ')"
        );
    }
    let (id, database) = (fixture.conn_id.clone(), fixture.database.into());
    let triggers = list_triggers(fixture.state(), id, database, None)
        .await
        .unwrap();
    let find = |table: &str, name: &str| {
        let mut triggers = triggers.iter();
        triggers
            .find(|t| t.table_name == table && t.name == name)
            .unwrap()
    };
    let inherited = Some("继承自分区父表");
    for (table, name, feature) in [
        ("parts", "own_state", Some("分区上单独设置的启用状态")),
        ("parts", "plain", None),
        ("parts_1", "plain", inherited),
        ("parts_1_1", "plain", inherited),
        ("v", "instead", None),
    ] {
        assert_edit_blocked_by(find(table, name), feature);
    }
    for (table, name) in [("parts", "plain"), ("v", "instead")] {
        fixture.rebuild_unedited(find(table, name)).await;
    }
    postgres_execute(&pool, "DROP SCHEMA trigger_blocked CASCADE").await;
}

/// 在新建的架构 `schema` 中准备 `items` 和 `logs` 表。
async fn sqlserver_fixture(schema: &'static str) -> (Fixture, SqlServerPool) {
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
    for sql in [
        format!("CREATE SCHEMA {schema}"),
        format!("CREATE TABLE {schema}.items (id int)"),
        format!("CREATE TABLE {schema}.logs (message nvarchar(100))"),
    ] {
        sqlserver_query(&pool, &sql).await;
    }
    let connection = ActiveDatabaseConnection::SqlServer(SqlServerActiveConnection {
        adapter: SqlServerDatabaseAdapter::new(pool.clone()),
        ssh_tunnel: None,
    });
    (Fixture::new(schema, connection, false).await, pool)
}

/// 返回最后一个结果集的第一列。
async fn sqlserver_query(pool: &SqlServerPool, sql: &str) -> Vec<String> {
    let mut client = pool.get().await.unwrap();
    let results = async { client.simple_query(sql).await?.into_results().await }
        .await
        .unwrap_or_else(|error| panic!("{error}: {sql}"));
    results
        .last()
        .into_iter()
        .flatten()
        .map(|row| row.get::<&str, _>(0).unwrap().to_string())
        .collect()
}

async fn sqlserver_drop_schema(pool: &SqlServerPool, schema: &str) {
    for sql in [
        format!("DROP TABLE {schema}.items, {schema}.logs"),
        format!("DROP SCHEMA {schema}"),
    ] {
        sqlserver_query(pool, &sql).await;
    }
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_trigger_rebuild_keeps_original_on_failure() {
    let (fixture, pool) = sqlserver_fixture("trigger_rebuild").await;
    fixture.create("trg_old", "SELECT 1;").await.unwrap();
    fixture
        .assert_rebuild_keeps_original_on_failure("SELECT 2;", "INSERT INTO;")
        .await;
    sqlserver_drop_schema(&pool, "trigger_rebuild").await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_unedited_trigger_rebuild_is_equivalent() {
    let (fixture, pool) = sqlserver_fixture("trigger_edit").await;
    for sql in [
        // 语句体不以 BEGIN 开头；块注释可以嵌套。
        "-- 作者 /* AS\n/* 说明 /* AS */ ON */\n\
         CREATE OR ALTER TRIGGER trigger_edit.[a]]b AS] ON trigger_edit . \"items\"\n\
         FOR INSERT AS -- 备注\r\n\
         INSERT INTO trigger_edit.logs SELECT CONCAT('AS ''x'' ', id) FROM inserted\n-- 结尾\n",
        // 以 BEGIN 开头，其后还有语句。
        "create trigger trigger_edit.tail on trigger_edit.items after update as begin\n\
         insert into trigger_edit.logs values ('first') end\n\
         insert into trigger_edit.logs values ('second')",
        "CREATE TRIGGER trigger_edit.try_catch ON trigger_edit.items AFTER DELETE AS\n\
         BEGIN TRY INSERT INTO trigger_edit.logs VALUES ('try') END TRY\n\
         BEGIN CATCH THROW END CATCH",
    ] {
        sqlserver_query(&pool, sql).await;
    }
    // 由本应用新建、带自动补上的外壳。
    fixture
        .create(
            "wrapped",
            "INSERT INTO trigger_edit.logs VALUES ('wrapped')",
        )
        .await
        .unwrap();
    let triggers = fixture.triggers().await;
    assert_eq!(triggers.len(), 4);
    assert!(
        triggers[0]
            .statement
            .starts_with("-- 作者 /* AS\n/* 说明 /* AS */ ON */\n-- 备注\r\nINSERT INTO"),
        "{triggers:?}"
    );

    let fire = || async {
        for sql in [
            "DELETE FROM trigger_edit.logs",
            "INSERT INTO trigger_edit.items VALUES (1), (2)",
            "UPDATE trigger_edit.items SET id = id + 1",
            "DELETE FROM trigger_edit.items",
        ] {
            sqlserver_query(&pool, sql).await;
        }
        sqlserver_query(
            &pool,
            "SELECT message FROM trigger_edit.logs ORDER BY message",
        )
        .await
    };
    let logs = fire().await;
    assert_eq!(
        logs,
        ["AS 'x' 1", "AS 'x' 2", "first", "second", "try", "wrapped"]
    );
    fixture.assert_unedited_rebuild_is_stable().await;
    assert_eq!(fire().await, logs);
    // 外壳既不会嵌套，也不会加到原本没有外壳的触发器上。
    for (trigger, count) in fixture.triggers().await.iter().zip([0, 0, 0, 1]) {
        let actual = trigger.statement.matches("SET NOCOUNT ON").count();
        assert_eq!(actual, count, "{trigger:?}");
    }
    sqlserver_drop_schema(&pool, "trigger_edit").await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_triggers_beyond_the_form_cannot_be_edited() {
    let (fixture, pool) = sqlserver_fixture("trigger_blocked").await;
    let options = "WITH 或 NOT FOR REPLICATION 选项";
    let cases = [
        ("AFTER INSERT AS SELECT 1", None),
        ("AFTER INSERT, UPDATE AS SELECT 1", Some("多个触发事件")),
        (
            "WITH EXECUTE AS SELF AFTER INSERT AS SELECT 1",
            Some(options),
        ),
        (
            "AFTER INSERT NOT FOR REPLICATION AS SELECT 1",
            Some(options),
        ),
        ("INSTEAD OF INSERT AS SELECT 1", Some("INSTEAD OF")),
        (
            "WITH ENCRYPTION AFTER INSERT AS SELECT 1",
            Some("定义已加密或无权查看"),
        ),
        ("AFTER INSERT AS SELECT 1", Some("已禁用状态")),
        ("AFTER INSERT AS SELECT 1", Some("First/Last 触发顺序")),
        (
            "AFTER INSERT AS SELECT \"1\"",
            Some("关闭的 QUOTED_IDENTIFIER 或 ANSI_NULLS"),
        ),
    ];
    for (index, (definition, feature)) in cases.iter().enumerate() {
        let name = format!("trigger_blocked.t{index}");
        let create = format!("CREATE TRIGGER {name} ON trigger_blocked.items {definition}");
        let sqls = match *feature {
            Some("已禁用状态") => vec![
                create,
                format!("DISABLE TRIGGER {name} ON trigger_blocked.items"),
            ],
            Some("First/Last 触发顺序") => vec![
                create,
                format!("EXEC sp_settriggerorder '{name}', 'Last', 'INSERT'"),
            ],
            // 该设置在解析时生效，放在 EXEC 中以免影响连接池里的会话。
            Some("关闭的 QUOTED_IDENTIFIER 或 ANSI_NULLS") => vec![format!(
                "EXEC('SET QUOTED_IDENTIFIER OFF; EXEC(''{create}'')')"
            )],
            _ => vec![create],
        };
        for sql in sqls {
            sqlserver_query(&pool, &sql).await;
        }
    }
    let triggers = fixture.triggers().await;
    assert_eq!(triggers.len(), cases.len());
    for (trigger, (_, feature)) in triggers.iter().zip(cases) {
        assert_edit_blocked_by(trigger, feature);
        let encrypted = feature == Some("定义已加密或无权查看");
        assert_eq!(trigger.statement.is_empty(), encrypted, "{trigger:?}");
        assert!(!trigger.statement.contains("CREATE"), "{trigger:?}");
    }
    sqlserver_drop_schema(&pool, "trigger_blocked").await;
}

async fn mysql_fixture(database: &'static str, opts: mysql_async::OptsBuilder) -> Fixture {
    // 只有一个连接：重建时改变的会话设置若被还回连接池，后续操作必然受影响。
    let constraints = mysql_async::PoolConstraints::new(0, 1).unwrap();
    let pool_opts = mysql_async::PoolOpts::default().with_constraints(constraints);
    let pool = mysql_async::Pool::new(opts.pool_opts(pool_opts));
    let connection = ActiveDatabaseConnection::MySql(MySqlActiveConnection {
        adapter: MySqlDatabaseAdapter::new(pool),
        ssh_tunnel: None,
    });
    Fixture::new(database, connection, false).await
}

/// 新建 `database` 和 `items`、`logs` 表，返回 root 连接和被测连接。
async fn mysql_database(database: &'static str) -> (mysql_async::Conn, Fixture) {
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").unwrap();
    let opts = mysql_async::Opts::from_url(&url).unwrap();
    let mut root = mysql_async::Conn::new(opts.clone()).await.unwrap();
    mysql_execute(
        &mut root,
        &[
            &format!("CREATE DATABASE {database} CHARACTER SET utf8mb4 COLLATE utf8mb4_bin"),
            &format!("USE {database}"),
            "CREATE TABLE items (id int, name varchar(20))",
            "CREATE TABLE logs (id int AUTO_INCREMENT PRIMARY KEY, message varchar(200))",
        ],
    )
    .await;
    let opts = mysql_async::OptsBuilder::from_opts(opts);
    (root, mysql_fixture(database, opts).await)
}

async fn mysql_execute(conn: &mut mysql_async::Conn, sqls: &[&str]) {
    for sql in sqls {
        conn.query_drop(*sql)
            .await
            .unwrap_or_else(|error| panic!("{error}: {sql}"));
    }
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库（需 root）"]
async fn mysql_live_unedited_trigger_rebuild_is_equivalent() {
    let (mut root, fixture) = mysql_database("trigger_edit").await;
    mysql_execute(
        &mut root,
        &[
            "SET SESSION sql_mode = 'ANSI_QUOTES,PIPES_AS_CONCAT', \
             collation_connection = 'utf8mb4_bin'",
            r#"CREATE TRIGGER `a FOR EACH ROW` /* FOR EACH ROW */ BEFORE INSERT ON "items" -- it's
               FOR EACH ROW BEGIN
                 DECLARE v varchar(10) DEFAULT 'x';
                 INSERT INTO "logs" (message) VALUES
                   ('it''s \\ "q" \n中' || NEW.id), (concat('A' = 'a', collation(v))),
                   (collation(_latin1'x')), (hex(_binary'\'')), (current_user()); # 结尾 '
               END"#,
            "SET SESSION sql_mode = 'NO_BACKSLASH_ESCAPES', \
             collation_connection = 'latin1_swedish_ci'",
            r"CREATE TRIGGER b AFTER UPDATE ON trigger_edit.items FOR EACH ROW
              INSERT INTO logs (message) VALUES ('\'), (concat('A' = 'a', collation('x'))), ('1' || 0)",
        ],
    )
    .await;
    // 由本应用新建，使用服务器默认设置。
    fixture
        .create("c", "INSERT INTO logs (message) VALUES ('c')")
        .await
        .unwrap();

    async fn fire(root: &mut mysql_async::Conn) -> Vec<String> {
        mysql_execute(
            root,
            &[
                "TRUNCATE logs",
                "INSERT INTO items VALUES (1, 'x')",
                "UPDATE items SET id = 2",
                "DELETE FROM items",
            ],
        )
        .await;
        let sql = "SELECT message FROM logs ORDER BY id";
        root.query(sql).await.unwrap()
    }
    // 名称、sql_mode、字符集、排序规则和定义者等，不含完整定义和创建时间。
    async fn attributes(root: &mut mysql_async::Conn) -> Vec<Vec<String>> {
        let mut result = Vec::new();
        for name in ["a FOR EACH ROW", "b", "c"] {
            let sql = format!("SHOW CREATE TRIGGER trigger_edit.`{name}`");
            let row: mysql_async::Row = root.query_first(sql).await.unwrap().unwrap();
            let mut fields: Vec<String> = [0, 1, 3, 4, 5].map(|i| row.get(i).unwrap()).into();
            let sql: String = row.get(2).unwrap();
            fields.push(sql.split_whitespace().nth(1).unwrap().to_string());
            result.push(fields);
        }
        result
    }
    let logs = fire(&mut root).await;
    assert_eq!(logs[0], "it's \\ \"q\" \n中1");
    assert_eq!(logs[1], "0utf8mb4_bin");
    assert_eq!(logs[6], "\\");
    assert_eq!(logs[7], "1latin1_swedish_ci");
    let before = attributes(&mut root).await;
    fixture.assert_unedited_rebuild_is_stable().await;
    assert_eq!(attributes(&mut root).await, before);
    assert_eq!(fire(&mut root).await, logs);
    mysql_execute(&mut root, &["DROP DATABASE trigger_edit"]).await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库（需 root）"]
async fn mysql_live_triggers_beyond_the_form_cannot_be_edited() {
    let (mut root, fixture) = mysql_database("trigger_blocked").await;
    mysql_execute(
        &mut root,
        &[
            "CREATE TRIGGER last BEFORE INSERT ON items FOR EACH ROW SET @x = 1",
            "CREATE TRIGGER first BEFORE INSERT ON items FOR EACH ROW PRECEDES last SET @x = 2",
            "CREATE TRIGGER plain AFTER INSERT ON items FOR EACH ROW SET @x = 3",
            "CREATE DEFINER = 'someone'@'%' TRIGGER definer AFTER UPDATE ON items \
             FOR EACH ROW SET @x = 4",
            "CREATE TRIGGER comment AFTER DELETE ON items # for each row\n FOR EACH ROW SET @x = 5",
        ],
    )
    .await;
    let assert_blocked = |expected: Vec<(&'static str, Option<&'static str>)>| async {
        let triggers = fixture.triggers().await;
        assert_eq!(triggers.len(), expected.len());
        for (name, feature) in expected {
            let trigger = triggers.iter().find(|t| t.name == name).unwrap();
            assert_edit_blocked_by(trigger, feature);
        }
    };
    assert_blocked(vec![
        ("first", Some("先于其他触发器执行的顺序")),
        ("last", None),
        ("plain", None),
        ("definer", Some("定义者不是当前用户")),
        ("comment", Some("无法识别的定义")),
    ])
    .await;
    mysql_execute(
        &mut root,
        &[
            "DROP TRIGGER first",
            "DROP TRIGGER definer",
            "DROP TRIGGER comment",
            "ALTER DATABASE trigger_blocked COLLATE utf8mb4_general_ci",
        ],
    )
    .await;
    let collation = Some("与数据库当前设置不同的默认排序规则");
    assert_blocked(vec![("last", collation), ("plain", collation)]).await;
    mysql_execute(&mut root, &["DROP DATABASE trigger_blocked"]).await;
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
    let fixture = |opts| mysql_fixture("trigger_rebuild", opts);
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
