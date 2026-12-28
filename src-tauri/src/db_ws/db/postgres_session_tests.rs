//! 会话状态、事务内报错、schema 列表与函数导出导入，只连接显式配置的 PostgreSQL 测试库。
//! 运行：DB_CONNECT_TEST_POSTGRES_URL=... cargo test --lib postgres_live_ -- --ignored --test-threads=1
use super::*;
use crate::db_ws::db::schema_compare;
use crate::db_ws::db::sql_execution::test_support;
use crate::db_ws::db::sql_export::{self, SqlExportOptions};
use crate::db_ws::db::sql_import::{
    self, CommitGate, OpenedImportStream, SqlImportRequest, TxRunOutcome,
};
use crate::db_ws::db::sql_script::SqlStatementStream;
use crate::db_ws::db::table_query::{QueryCancellation, QueryRegistry};
use deadpool_postgres::{Manager, ManagerConfig, RecyclingMethod};
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;

/// 只有一个连接的连接池，后一次操作一定会用到前一次归还的连接。
struct Fixture {
    handle: PostgresPoolHandle,
    schema: String,
}

impl Fixture {
    /// `default_path` 是连接原本的 `search_path`。
    async fn new(default_path: &str) -> Self {
        let mut config: tokio_postgres::Config = std::env::var("DB_CONNECT_TEST_POSTGRES_URL")
            .expect("isolated PostgreSQL URL")
            .parse()
            .unwrap();
        config.options(format!("-c search_path={default_path}"));
        let manager_config = ManagerConfig {
            recycling_method: RecyclingMethod::Fast,
        };
        let pool = PgPool::builder(Manager::from_config(config, NoTls, manager_config))
            .max_size(1)
            .build()
            .unwrap();
        let fixture = Self {
            handle: PostgresPoolHandle {
                pool,
                cancel_tls: PostgresCancelTls::NoTls,
            },
            schema: format!("session_test_{}", uuid::Uuid::new_v4().simple()),
        };
        fixture.batch("CREATE SCHEMA {}").await;
        fixture
    }

    /// 直接在池中的连接上执行，`{}` 替换为测试 schema。
    async fn batch(&self, sql: &str) {
        let client = self.handle.pool.get().await.unwrap();
        let sql = sql.replace("{}", &self.schema);
        client
            .batch_execute(&sql)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {}", format_pg_error("执行", e)));
    }

    async fn run(&self, schema: Option<&str>, statements: &[&str]) -> (ScriptOutcome, Vec<Row>) {
        let (script, results) = test_support::script(schema.map(Into::into), statements, false);
        let outcome = execute_script(&self.handle, &script, None).await.unwrap();
        let results = std::mem::take(&mut *results.lock());
        let rows = results.into_iter().filter_map(|result| result.rows);
        (outcome, rows.flatten().collect())
    }

    async fn search_path(&self) -> JsonValue {
        let (outcome, rows) = self.run(None, &["SHOW search_path"]).await;
        assert_eq!(outcome.error, None);
        rows[0][0].clone()
    }

    async fn import(
        &self,
        schema: Option<&str>,
        script: &str,
        transactional: bool,
    ) -> (TxRunOutcome, Vec<String>) {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), script).unwrap();
        let dialect = SqlImportDialect::Postgres;
        let mut stream = SqlStatementStream::new(file.reopen().unwrap(), dialect);
        let first = stream.next_statement().unwrap().unwrap();
        let guard = QueryRegistry::default().register("import", None).unwrap();
        let errors = Arc::new(Mutex::new(Vec::new()));
        let recorded = errors.clone();
        let request = SqlImportRequest {
            database: schema.map(Into::into),
            script: OpenedImportStream {
                dialect,
                first,
                stream,
                bytes_total: script.len() as u64,
            },
            transactional,
            gate: Arc::new(CommitGate::new(guard)),
            record: Box::new(move |statement, result| {
                if let Err(error) = result {
                    recorded.lock().push(format!("{}: {error}", statement.sql));
                }
            }),
            on_eof: Box::new(|| {}),
        };
        let outcome = sql_import::postgres::import(&self.handle, request).await;
        let errors = std::mem::take(&mut *errors.lock());
        (outcome.unwrap(), errors)
    }

    async fn drop_schema(&self) {
        self.batch("DROP SCHEMA IF EXISTS {} CASCADE").await;
    }
}

type Row = Vec<JsonValue>;

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_schema_does_not_leak_into_later_queries() {
    let fixture = Fixture::new("pg_catalog,public").await;
    let default = json!("pg_catalog,public");
    fixture
        .batch("CREATE TABLE {}.only_here AS SELECT 1 AS id")
        .await;
    let schema = Some(fixture.schema.as_str());
    let query = "SELECT id FROM only_here";
    assert_eq!(fixture.search_path().await, default);

    let (outcome, rows) = fixture.run(schema, &[query]).await;
    assert_eq!((outcome.error, rows), (None, vec![vec![json!(1)]]));
    assert_eq!(fixture.search_path().await, default, "查询之后");

    let set_config = format!(
        "SELECT set_config('search_path', '{}', false)",
        fixture.schema
    );
    let (outcome, rows) = fixture.run(None, &[&set_config, query]).await;
    assert_eq!((outcome.error, rows.len()), (None, 2));
    assert_eq!(fixture.search_path().await, default, "set_config 之后");

    let set = format!("SET search_path TO {}", fixture.schema);
    let (outcome, rows) = fixture.run(None, &[&set, query]).await;
    assert_eq!((outcome.error, rows.len()), (None, 1));
    assert_eq!(fixture.search_path().await, default, "SET 之后");

    let (outcome, _) = fixture.run(schema, &["SELECT * FROM missing"]).await;
    assert!(outcome.error.unwrap().contains("missing"));
    assert_eq!(fixture.search_path().await, default, "出错之后");

    let (script, _) = test_support::script(schema.map(Into::into), &["SELECT pg_sleep(30)"], false);
    let client = fixture.handle.pool.get().await.unwrap();
    set_search_path_if_set(&client, schema).await.unwrap();
    let cancel = PostgresCancelHandle::new(client.cancel_token(), PostgresCancelTls::NoTls);
    let (outcome, cancelled) =
        tokio::join!(run_script_on_client(client, &script, &cancel), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            cancel.clone().cancel().await
        });
    assert_eq!(cancelled, Ok(()));
    assert_eq!(outcome.error.as_deref(), Some("查询已取消"));
    assert_eq!(fixture.search_path().await, default, "取消之后");

    for analyze in [false, true] {
        let plan = explain_sql(&fixture.handle, schema, query, analyze, false).await;
        assert!(!plan.unwrap().rows.unwrap().is_empty());
        assert_eq!(fixture.search_path().await, default, "EXPLAIN 之后");
    }
    let plan = explain_sql(
        &fixture.handle,
        schema,
        "SELECT * FROM missing",
        false,
        false,
    )
    .await;
    assert!(plan.unwrap_err().contains("missing"));
    assert_eq!(fixture.search_path().await, default, "EXPLAIN 出错之后");

    let info = get_session_info(&fixture.handle.pool, schema)
        .await
        .unwrap();
    assert_eq!(info.database.as_deref(), schema);
    assert!(info.grant_write_capable);
    assert_eq!(fixture.search_path().await, default, "读取会话信息之后");
    let info = get_session_info(&fixture.handle.pool, None).await.unwrap();
    assert_eq!(info.database.as_deref(), Some("pg_catalog"));

    for transactional in [false, true] {
        let insert = "INSERT INTO only_here VALUES (2);";
        let (_, errors) = fixture.import(schema, insert, transactional).await;
        assert_eq!(errors, [""; 0]);
        assert_eq!(fixture.search_path().await, default, "导入之后");
        let script = format!("{set}; {insert}");
        let (_, errors) = fixture.import(None, &script, transactional).await;
        assert_eq!(errors, [""; 0]);
        assert_eq!(fixture.search_path().await, default, "脚本自行切换之后");
    }
    fixture.drop_schema().await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_transaction_reports_the_original_error() {
    let fixture = Fixture::new("public").await;
    let (outcome, rows) = fixture
        .run(
            None,
            &[
                "BEGIN",
                "SELECT 1 AS a, '1' AS b",
                "SELECT * FROM not_exist",
            ],
        )
        .await;
    assert_eq!(rows, [[json!(1), json!("1")]], "事务内仍识别列类型");
    let error = outcome.error.unwrap();
    assert!(
        error.contains("对象不存在") && error.contains("not_exist"),
        "{error}"
    );
    assert_eq!(outcome.transaction, TransactionEnd::RolledBack);

    // 预编译成功、执行时才出错的语句照常报告执行错误。
    let (outcome, _) = fixture.run(None, &["BEGIN", "SELECT 1 / 0"]).await;
    let error = outcome.error.unwrap();
    assert!(error.contains("division by zero"), "{error}");
    let (outcome, _) = fixture.run(None, &["SELECT * FROM not_exist"]).await;
    let error = outcome.error.unwrap();
    assert!(error.contains("not_exist"), "{error}");
    fixture.drop_schema().await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_lists_user_schemas_that_start_with_pg() {
    let fixture = Fixture::new("public").await;
    let suffix = fixture.schema.trim_start_matches("session_test_");
    // 两个名称分别会被 `pg_%` 和 `pg_toast%` 中的通配符误伤。
    let (queue, toaster) = (format!("pgmq{suffix}"), format!("pg1toast{suffix}"));
    let role = format!("role_{suffix}");
    fixture
        .batch(&format!(
            "CREATE SCHEMA {queue}; CREATE SCHEMA {toaster}; CREATE ROLE {role}; \
             CREATE TEMP TABLE makes_temp_schema (id int)"
        ))
        .await;
    let schemas = list_schemas(&fixture.handle.pool).await.unwrap();
    assert!(
        schemas.contains(&queue) && schemas.contains(&toaster),
        "{schemas:?}"
    );
    assert!(schemas.contains(&"public".to_string()));
    let system = schemas
        .iter()
        .find(|name| name.starts_with("pg_") || *name == "information_schema");
    assert_eq!(system, None);
    // 会话对自己的临时 schema 总有写权限，换一个连接再检查。
    let client = fixture.handle.pool.get().await.unwrap();
    drop(deadpool_postgres::Client::take(client));

    let writable = async || {
        let client = fixture.handle.pool.get().await.unwrap();
        let sql = postgres_grant_write_capable_sql();
        client
            .batch_execute(&format!("SET ROLE {role}"))
            .await
            .unwrap();
        let row = client.query_one(sql, &[]).await.unwrap();
        client.batch_execute("RESET ROLE").await.unwrap();
        row.get::<_, bool>(0)
    };
    assert!(!writable().await);
    fixture
        .batch(&format!("GRANT CREATE ON SCHEMA {toaster} TO {role}"))
        .await;
    assert!(writable().await);
    fixture
        .batch(&format!(
            "DROP SCHEMA {queue}; DROP SCHEMA {toaster}; DROP ROLE {role}"
        ))
        .await;
    fixture.drop_schema().await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向 PostgreSQL 14 以上的隔离测试数据库"]
async fn postgres_live_atomic_routines_survive_export_and_import() {
    let fixture = Fixture::new("public").await;
    fixture
        .batch(
            "CREATE TABLE {}.items (id int PRIMARY KEY, \"end\" text); \
             CREATE FUNCTION {}.classify(n int) RETURNS text LANGUAGE sql BEGIN ATOMIC \
               SELECT 'skipped; END;' AS note; \
               SELECT CASE WHEN n > 1 THEN CASE n WHEN 2 THEN 'two' ELSE 'many' END ELSE 'few' END AS size; \
             END; \
             CREATE PROCEDURE {}.fill(n int) LANGUAGE sql BEGIN ATOMIC \
               INSERT INTO {}.items VALUES (n, {}.classify(n)); \
               UPDATE {}.items SET \"end\" = items.end || '!' WHERE id = n; \
             END; \
             CALL {}.fill(2);",
        )
        .await;
    let definitions = async || {
        let client = fixture.handle.pool.get().await.unwrap();
        let sql = "SELECT pg_get_functiondef(p.oid) FROM pg_proc p \
                   WHERE p.pronamespace = $1::text::regnamespace ORDER BY p.proname";
        let rows = client.query(sql, &[&fixture.schema]).await.unwrap();
        rows.iter().map(|r| r.get(0)).collect::<Vec<String>>()
    };
    let original = definitions().await;
    assert_eq!(original.len(), 2);

    let file = tempfile::NamedTempFile::new().unwrap();
    let options = SqlExportOptions {
        token: &QueryCancellation::default(),
        database: &fixture.schema,
        table: None,
        include_data: true,
        max_rows: 100,
        progress: &|_, _| {},
    };
    let writer = std::io::BufWriter::new(file.reopen().unwrap());
    sql_export::postgres::export(&fixture.handle, options, writer)
        .await
        .unwrap();
    let script = std::fs::read_to_string(file.path()).unwrap();
    assert_eq!(script.matches("BEGIN ATOMIC").count(), 2, "{script}");

    for transactional in [false, true] {
        fixture.drop_schema().await;
        let (outcome, errors) = fixture.import(None, &script, transactional).await;
        assert_eq!(errors, [""; 0]);
        let expected = if transactional {
            TxRunOutcome::Committed
        } else {
            TxRunOutcome::NonTransactional
        };
        assert_eq!(outcome, expected);
        assert_eq!(definitions().await, original);
        fixture.batch("CALL {}.fill(3)").await;
        let select = r#"SELECT id, "end" FROM items ORDER BY id"#;
        let (_, rows) = fixture.run(Some(&fixture.schema), &[select]).await;
        assert_eq!(
            rows,
            [[json!(2), json!("two!")], [json!(3), json!("many!")]]
        );
    }
    fixture.drop_schema().await;
}

/// 主键对只有 SELECT 权限的角色同样可见，列序以约束为准。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_select_only_role_sees_primary_keys() {
    let fixture = Fixture::new("public").await;
    for sql in [
        "CREATE TABLE {}.items (id int, note text, tenant int, PRIMARY KEY (tenant, id) INCLUDE (note))",
        "INSERT INTO {}.items VALUES (1, 'a', 7), (1, 'b', 8)",
        "CREATE TABLE {}.keyless (id int UNIQUE)",
        "CREATE ROLE {}",
        "GRANT USAGE ON SCHEMA {} TO {}",
        "GRANT SELECT ON ALL TABLES IN SCHEMA {} TO {}",
    ] {
        fixture.batch(sql).await;
    }
    let pool = &fixture.handle.pool;
    let schema = &fixture.schema;
    let mut actual = Vec::new();
    for role in ["RESET ROLE", "SET ROLE {}"] {
        fixture.batch(role).await;
        let keys = fetch_primary_keys(pool, schema, "items").await;
        let keyless = fetch_primary_keys(pool, schema, "keyless").await;
        let key = HashMap::from([("id".into(), json!(1)), ("tenant".into(), json!(8))]);
        let rows = query_full_rows_by_primary_keys(pool, schema, "items", vec![key]).await;
        let snapshot = schema_compare::postgres::load_snapshot(pool, schema).await;
        let compared: Vec<_> = snapshot
            .unwrap()
            .into_iter()
            .flat_map(|table| table.columns)
            .filter(|(_, column)| column.primary_key)
            .map(|(name, _)| name)
            .collect();
        actual.push((keys, keyless, rows.map(|result| result.rows), compared));
    }
    for sql in ["RESET ROLE", "DROP OWNED BY {}", "DROP ROLE {}"] {
        fixture.batch(sql).await;
    }
    fixture.drop_schema().await;
    for (keys, keyless, rows, compared) in actual {
        assert_eq!(keys, Ok(vec!["tenant".to_string(), "id".to_string()]));
        assert_eq!(keyless, Ok(vec![]));
        assert_eq!(rows, Ok(vec![vec![json!(1), json!("b"), json!(8)]]));
        assert_eq!(compared, ["id", "tenant"], "结构对比");
    }
}
