//! 会话状态、事务内报错、schema 列表与函数导出导入，只连接显式配置的 PostgreSQL 测试库。
//! 运行：DB_CONNECT_TEST_POSTGRES_URL=... cargo test --lib postgres_live_ -- --ignored --test-threads=1
use super::*;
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
