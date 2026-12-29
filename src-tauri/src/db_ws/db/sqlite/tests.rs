use super::*;
use crate::db_ws::db::sql_execution::test_support;
use crate::db_ws::db::sql_utils::sqlite_str;
use crate::db_ws::db::table_request::TableDataRequest;
use crate::db_ws::models::types::{
    AddColumnRequest, CreateIndexColumn, CreateIndexRequest, CreateTableColumnDef,
    CreateTableRequest, CreateTriggerRequest, TableSortField,
};
use rusqlite::types::Value as SqliteValue;
use serde_json::{json, Value as JsonValue};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;
use uuid::Uuid;

/// 执行单条语句的脚本。
async fn run_sql(
    pool: &Pool,
    sql: &str,
    read_only: bool,
    cancellation: &TableQueryCancellation,
) -> Result<crate::db_ws::models::types::SqlExecuteResult, String> {
    let (script, results) = test_support::script(None, &[sql], read_only);
    let outcome = sql::run_script(pool, script, cancellation).await?;
    test_support::single(outcome, &results)
}

async fn run_sql_on_pool(
    pool: &Pool,
    sql: &str,
    read_only: bool,
) -> Result<crate::db_ws::models::types::SqlExecuteResult, String> {
    run_sql(pool, sql, read_only, &TableQueryCancellation::default()).await
}

#[tokio::test]
async fn metadata_batch_contract_empty_and_oversized_do_not_acquire_sqlite() {
    let pool = SqliteConfig::new(":memory:")
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    pool.close();
    assert!(list_tables_batch(&pool, &[]).await.unwrap().is_empty());
    let oversized = (0..257).map(|i| format!("db{i}")).collect::<Vec<_>>();
    assert!(list_tables_batch(&pool, &oversized)
        .await
        .unwrap_err()
        .contains("256"));
}

#[tokio::test]
async fn metadata_batch_attached_connection_scope() {
    let pool = SqliteConfig::new(":memory:")
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    let conn = pool.get().await.unwrap();
    conn.interact(|conn| {
        conn.execute_batch(
            "ATTACH DATABASE ':memory:' AS \"other\";
             ATTACH DATABASE ':memory:' AS \"quote'`[\"\"schema\";
             ATTACH DATABASE ':memory:' AS empty;
             CREATE TABLE main.same(id INTEGER PRIMARY KEY AUTOINCREMENT);
             CREATE VIEW main.same_view AS SELECT id FROM same;
             CREATE TEMP TABLE same(id);
             CREATE TABLE other.same(id);
             CREATE TABLE \"quote'`[\"\"schema\".same(id);",
        )
    })
    .await
    .unwrap()
    .unwrap();
    drop(conn);
    let databases = vec![
        "other".into(),
        "empty".into(),
        "main".into(),
        "temp".into(),
        "quote'`[\"schema".into(),
        "main".into(),
    ];
    let result = list_tables_batch(&pool, &databases).await.unwrap();
    assert_eq!(
        result
            .iter()
            .map(|v| v.database.as_str())
            .collect::<Vec<_>>(),
        ["other", "empty", "main", "temp", "quote'`[\"schema"]
    );
    assert!(result[1].tables.is_empty());
    assert_eq!(
        result[2]
            .tables
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        ["same", "same_view"]
    );
    assert_eq!(result[2].tables[0].engine.as_deref(), Some("SQLite"));
    assert_eq!(result[2].tables[1].engine, None);
    assert_eq!(result[2].tables[1].table_type, "VIEW");
    assert_eq!(result[2].tables[0].rows, None);
    assert_eq!(result[3].tables[0].name, "same");
    assert_eq!(result[4].tables[0].name, "same");
    assert_eq!(
        serde_json::to_value(&list_tables_batch(&pool, &["main".into()]).await.unwrap()[0].tables)
            .unwrap(),
        serde_json::to_value(&result[2].tables).unwrap()
    );
    let other_connection = SqliteConfig::new(":memory:")
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    assert!(
        list_tables_batch(&other_connection, &["main".into(), "other".into()])
            .await
            .unwrap_err()
            .contains("other.sqlite_schema")
    );
}

#[tokio::test]
async fn metadata_batch_authorizer_and_missing_schema_fail_whole_request() {
    use rusqlite::hooks::{AuthContext, Authorization};
    let pool = SqliteConfig::new(":memory:")
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    let conn = pool.get().await.unwrap();
    conn.interact(|conn| {
            conn.execute_batch("CREATE TABLE visible(id); ATTACH DATABASE ':memory:' AS secret; CREATE TABLE secret.hidden(id);").unwrap();
            conn.authorizer(Some(|ctx: AuthContext<'_>| {
                if ctx.database_name == Some("secret") { Authorization::Deny } else { Authorization::Allow }
            })).unwrap();
        }).await.unwrap();
    drop(conn);
    assert!(list_tables_batch(&pool, &["main".into(), "secret".into()])
        .await
        .is_err());
    assert!(list_tables_batch(&pool, &["main".into(), "missing".into()])
        .await
        .is_err());
    let visible = list_tables_batch(&pool, &["main".into()]).await.unwrap();
    assert_eq!(visible[0].tables[0].name, "visible");
}

#[test]
fn full_rows_result_budget_stops_before_later_sqlite_row_error() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    let result = select_json_rows(
        &conn,
        "WITH RECURSIVE seq(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM seq WHERE x<100002)
             SELECT CASE WHEN x=100002 THEN json('invalid') ELSE 'ok' END AS v FROM seq",
        &[],
    );
    assert!(result.unwrap_err().contains("最大行数"));
    let next = select_json_rows(&conn, "SELECT 42 AS n", &[]).unwrap();
    assert_eq!(next.1, vec![vec![serde_json::json!(42)]]);
}

#[tokio::test]
async fn table_and_full_rows_result_budget_reject_oversized_payload_and_pool_recovers() {
    let pool = SqliteConfig::new(":memory:")
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    let conn = pool.get().await.unwrap();
    conn.interact(|conn| {
        conn.execute_batch(
            "CREATE TABLE payloads (id INTEGER PRIMARY KEY, body TEXT);
                INSERT INTO payloads VALUES (1, CAST(zeroblob(8388608) AS TEXT));
                CREATE TABLE empty_no_key (name TEXT);",
        )
        .unwrap();
    })
    .await
    .unwrap();
    drop(conn);
    let page = query_table_data(
        &pool,
        &TableDataRequest {
            database: "main".into(),
            table: "payloads".into(),
            page: 1,
            page_size: 10,
            skip_count: Some(true),
            ..TableDataRequest::default()
        },
        &TableQueryCancellation::default(),
    )
    .await;
    assert!(page.is_err(), "超限表页不得作为成功结果返回");
    assert!(page.unwrap_err().contains("最大字节数"));
    let full = query_full_rows(&pool, "main", "payloads", "id", vec![serde_json::json!(1)]).await;
    assert!(full.is_err(), "超限完整行不得作为成功结果返回");
    assert!(full.unwrap_err().contains("最大字节数"));
    let empty = query_table_data(
        &pool,
        &TableDataRequest {
            database: "main".into(),
            table: "empty_no_key".into(),
            page: 1,
            page_size: 10,
            skip_count: Some(true),
            ..TableDataRequest::default()
        },
        &TableQueryCancellation::default(),
    )
    .await
    .unwrap();
    assert_eq!(empty.columns, vec!["name"]);
    assert!(empty.rows.is_empty());
    let next = run_sql_on_pool(&pool, "SELECT 42", true).await.unwrap();
    assert_eq!(next.rows.unwrap(), vec![vec![serde_json::json!(42)]]);
}

#[tokio::test]
async fn sql_completion_foreign_keys_from_memory_schema_keep_pairs_and_namespace() {
    let pool = SqliteConfig::new(":memory:")
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    let conn = pool.get().await.unwrap();
    conn.interact(|conn| {
        conn.execute_batch(
            "CREATE TABLE users (tenant_id INTEGER, id INTEGER, PRIMARY KEY (tenant_id, id));
                 CREATE TABLE orders (tenant_id INTEGER, buyer_id INTEGER,
                   FOREIGN KEY (tenant_id, buyer_id) REFERENCES users (tenant_id, id));
                 CREATE TABLE employees (id INTEGER PRIMARY KEY, manager_id INTEGER,
                   FOREIGN KEY (manager_id) REFERENCES employees (id));
                 CREATE TABLE implicit_ref (user_id INTEGER REFERENCES employees);
                 ATTACH DATABASE ':memory:' AS archive;
                 CREATE TABLE archive.users (id INTEGER PRIMARY KEY);
                 CREATE TABLE archive.orders (user_id INTEGER REFERENCES users(id));",
        )
    })
    .await
    .unwrap()
    .unwrap();
    drop(conn);

    let main = list_sql_completion_foreign_keys(&pool, "main")
        .await
        .unwrap();
    assert_eq!(main.len(), 2); // implicit_ref has no explicit parent column.
    let orders = main.iter().find(|fk| fk.table_name == "orders").unwrap();
    assert_eq!(orders.table_namespace, "main");
    assert_eq!(orders.referenced_namespace, "main");
    assert_eq!(orders.referenced_table, "users");
    assert_eq!(orders.columns, vec!["tenant_id", "buyer_id"]);
    assert_eq!(orders.referenced_columns, vec!["tenant_id", "id"]);
    assert_eq!(orders.id, "main.orders.fk_0");
    let self_ref = main.iter().find(|fk| fk.table_name == "employees").unwrap();
    assert_eq!(self_ref.columns, vec!["manager_id"]);
    assert_eq!(self_ref.referenced_columns, vec!["id"]);

    let archive = list_sql_completion_foreign_keys(&pool, "archive")
        .await
        .unwrap();
    assert_eq!(archive.len(), 1);
    assert_eq!(archive[0].id, "archive.orders.fk_0");
    assert_eq!(archive[0].referenced_namespace, "archive");
    assert_eq!(archive[0].columns, vec!["user_id"]);
    assert_eq!(archive[0].referenced_columns, vec!["id"]);
}

#[tokio::test]
async fn sql_completion_foreign_keys_empty_memory_database_is_empty() {
    let pool = SqliteConfig::new(":memory:")
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    assert!(list_sql_completion_foreign_keys(&pool, "main")
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn sql_completion_foreign_keys_ids_distinguish_dotted_namespace_and_table() {
    let pool = SqliteConfig::new(":memory:")
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    let conn = pool.get().await.unwrap();
    conn.interact(|conn| {
        conn.execute_batch(
            "CREATE TABLE users (id INTEGER PRIMARY KEY);
                 CREATE TABLE \"a.b\" (user_id INTEGER REFERENCES users(id));
                 ATTACH DATABASE ':memory:' AS \"main.a\";
                 CREATE TABLE \"main.a\".users (id INTEGER PRIMARY KEY);
                 CREATE TABLE \"main.a\".b (user_id INTEGER REFERENCES users(id));",
        )
    })
    .await
    .unwrap()
    .unwrap();
    drop(conn);

    let main = list_sql_completion_foreign_keys(&pool, "main")
        .await
        .unwrap();
    let attached = list_sql_completion_foreign_keys(&pool, "main.a")
        .await
        .unwrap();
    assert_eq!(main.len(), 1);
    assert_eq!(attached.len(), 1);
    assert_ne!(main[0].id, attached[0].id);
}

#[tokio::test]
async fn tables_named_like_the_reserved_prefix_are_listed() {
    let pool = SqliteConfig::new(":memory:")
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    let conn = pool.get().await.unwrap();
    conn.interact(|conn| {
        conn.execute_batch(
            "CREATE TABLE sqliteman (id INTEGER PRIMARY KEY AUTOINCREMENT);
             CREATE TABLE SQLite3Notes (man_id INTEGER REFERENCES sqliteman(id));
             CREATE VIEW \"sqlite-view\" AS SELECT id FROM sqliteman;
             CREATE TABLE reserved (id INTEGER REFERENCES sqliteman(id));
             ANALYZE;
             PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET name = 'SQLITE_Reserved' WHERE name = 'reserved';",
        )
    })
    .await
    .unwrap()
    .unwrap();
    drop(conn);

    let expected = ["SQLite3Notes", "sqlite-view", "sqliteman"];
    let listed = list_tables_batch(&pool, &["main".to_string()])
        .await
        .unwrap();
    let names: Vec<_> = listed[0].tables.iter().map(|table| &table.name).collect();
    assert_eq!(names, expected);

    let metadata = get_sql_completion_metadata(&pool, Some("main".to_string()))
        .await
        .unwrap();
    let names: Vec<_> = metadata.tables.iter().map(|table| &table.name).collect();
    assert_eq!(names, expected);
    let columns: Vec<_> = metadata
        .columns
        .iter()
        .map(|column| (column.table.as_str(), column.name.as_str()))
        .collect();
    assert_eq!(
        columns,
        [
            ("SQLite3Notes", "man_id"),
            ("sqlite-view", "id"),
            ("sqliteman", "id")
        ]
    );

    let foreign_keys = list_sql_completion_foreign_keys(&pool, "main")
        .await
        .unwrap();
    let tables: Vec<_> = foreign_keys.iter().map(|key| &key.table_name).collect();
    assert_eq!(tables, ["SQLite3Notes"]);
}

async fn test_pool_with_schema() -> (Pool, PathBuf) {
    let path = std::env::temp_dir().join(format!("db-connect-{}.sqlite", Uuid::new_v4()));
    fs::File::create(&path).expect("create sqlite test file");
    let cfg = SqliteConfig::new(path.to_str().expect("utf8 sqlite path"));
    let pool = cfg
        .create_pool(Runtime::Tokio1)
        .expect("create sqlite pool");
    let conn = pool.get().await.expect("get sqlite connection");
    conn.interact(|conn| {
        conn.execute_batch(
            "CREATE TABLE users (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL DEFAULT 'anon',
                    age INTEGER,
                    big INTEGER,
                    active INTEGER,
                    profile TEXT,
                    payload BLOB,
                    upper_name TEXT GENERATED ALWAYS AS (upper(name)) VIRTUAL
                );
                CREATE TABLE order_items (
                    order_id INTEGER NOT NULL,
                    item_id INTEGER NOT NULL,
                    qty INTEGER NOT NULL,
                    PRIMARY KEY (order_id, item_id)
                );
                CREATE TABLE posts (
                    id INTEGER PRIMARY KEY,
                    user_id INTEGER,
                    title TEXT,
                    FOREIGN KEY (user_id)
                        REFERENCES users(id)
                        ON UPDATE CASCADE
                        ON DELETE SET NULL
                );
                CREATE TABLE no_pk (
                    name TEXT
                );
                CREATE UNIQUE INDEX idx_users_name ON users (name DESC);
                CREATE INDEX idx_users_age_partial ON users (age) WHERE age IS NOT NULL;
                INSERT INTO users (id, name, age, big, payload)
                VALUES
                    (1, 'Alice', 30, 9007199254740992, X'000102'),
                    (2, 'Bob', 20, 42, X'FF');
                CREATE TRIGGER trg_users_ai
                AFTER INSERT ON users
                BEGIN
                    UPDATE users SET active = 1 WHERE id = NEW.id;
                END;
                CREATE VIEW adult_users AS
                    SELECT id, name FROM users WHERE age >= 18;",
        )
        .map_err(|e| e.to_string())
    })
    .await
    .expect("sqlite interact")
    .expect("seed sqlite schema");
    drop(conn);
    (pool, path)
}

#[tokio::test]
async fn sqlite_indexes_list_create_and_drop_with_sqlite_ddl() {
    let (pool, path) = test_pool_with_schema().await;

    let indexes = list_indexes(&pool, "main", "users")
        .await
        .expect("list sqlite indexes");
    let name_idx = indexes
        .iter()
        .find(|idx| idx.name == "idx_users_name")
        .expect("unique name index");
    assert!(name_idx.unique);
    assert_eq!(name_idx.index_type, "BTREE");
    assert!(!name_idx.is_primary);
    assert_eq!(name_idx.columns[0].column_name, "name");
    assert_eq!(name_idx.columns[0].seq_in_index, 1);
    assert_eq!(name_idx.columns[0].collation.as_deref(), Some("D"));

    let partial_idx = indexes
        .iter()
        .find(|idx| idx.name == "idx_users_age_partial")
        .expect("partial index");
    assert_eq!(partial_idx.comment, "partial");

    let pk_indexes = list_indexes(&pool, "main", "order_items")
        .await
        .expect("list primary key index");
    assert!(pk_indexes
        .iter()
        .any(|idx| idx.name.starts_with("sqlite_autoindex_") && idx.is_primary));

    let request = CreateIndexRequest {
        index_name: "idx_users_email".to_string(),
        index_type: "UNIQUE".to_string(),
        index_method: Some("BTREE".to_string()),
        columns: vec![CreateIndexColumn {
            column_name: "profile".to_string(),
            length: None,
            order: Some("ASC".to_string()),
        }],
        comment: Some("ignored by sqlite".to_string()),
    };
    let sql = build_sqlite_create_index_sql("main", "users", &request)
        .expect("build sqlite create index sql");
    assert_eq!(
        sql,
        "CREATE UNIQUE INDEX \"main\".\"idx_users_email\" ON \"users\" (\"profile\" ASC)"
    );

    create_index(&pool, "main", "users", &request)
        .await
        .expect("create sqlite unique index");
    let indexes = list_indexes(&pool, "main", "users")
        .await
        .expect("list indexes after create");
    assert!(indexes.iter().any(|idx| idx.name == "idx_users_email"));

    delete_index(&pool, "main", "idx_users_email")
        .await
        .expect("drop sqlite index");
    let indexes = list_indexes(&pool, "main", "users")
        .await
        .expect("list indexes after drop");
    assert!(!indexes.iter().any(|idx| idx.name == "idx_users_email"));

    let mut unsupported = request;
    unsupported.index_type = "FULLTEXT".to_string();
    let err = build_sqlite_create_index_sql("main", "users", &unsupported)
        .expect_err("fulltext unsupported");
    assert_eq!(
        err,
        "SQLite 暂不支持通过当前入口创建 FULLTEXT 或 SPATIAL 索引"
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_foreign_keys_are_loaded_in_one_schema_query_and_grouped() {
    let (pool, path) = test_pool_with_schema().await;

    let outgoing = list_foreign_keys(&pool, "main", "posts")
        .await
        .expect("list outgoing foreign keys");
    assert_eq!(outgoing.len(), 1);
    assert_eq!(outgoing[0].constraint_name, "fk_posts_0");
    assert_eq!(outgoing[0].direction, "outgoing");
    assert_eq!(outgoing[0].table_schema, "main");
    assert_eq!(outgoing[0].table_name, "posts");
    assert_eq!(outgoing[0].column_names, vec!["user_id"]);
    assert_eq!(outgoing[0].referenced_table_schema, "main");
    assert_eq!(outgoing[0].referenced_table_name, "users");
    assert_eq!(outgoing[0].referenced_column_names, vec!["id"]);
    assert_eq!(outgoing[0].update_rule, "CASCADE");
    assert_eq!(outgoing[0].delete_rule, "SET NULL");

    let incoming = list_foreign_keys(&pool, "main", "users")
        .await
        .expect("list incoming foreign keys");
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0].constraint_name, "fk_posts_0");
    assert_eq!(incoming[0].direction, "incoming");

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_triggers_list_definition_create_and_drop() {
    let (pool, path) = test_pool_with_schema().await;

    let triggers = list_triggers(&pool, "main", Some("users"))
        .await
        .expect("list sqlite triggers");
    let trigger = triggers
        .iter()
        .find(|item| item.name == "trg_users_ai")
        .expect("seed trigger");
    assert_eq!(trigger.timing, "AFTER");
    assert_eq!(trigger.event, "INSERT");
    assert_eq!(trigger.table_name, "users");
    assert!(trigger.statement.starts_with("BEGIN"));
    assert_eq!(trigger.created, None);
    assert_eq!(trigger.sql_mode, "");
    assert_eq!(trigger.definer, "");

    let definition = get_trigger_definition(&pool, "main", "trg_users_ai", Some("users"))
        .await
        .expect("get sqlite trigger definition");
    assert!(definition.contains("AFTER INSERT ON users"));

    let request = CreateTriggerRequest {
        name: "trg_users_bu".to_string(),
        timing: "BEFORE".to_string(),
        event: "UPDATE".to_string(),
        body: "BEGIN\n  SELECT RAISE(IGNORE);\nEND".to_string(),
    };
    let sql = build_sqlite_create_trigger_sql("main", "users", &request)
        .expect("build sqlite trigger sql");
    assert_eq!(
            sql,
            "CREATE TRIGGER \"trg_users_bu\"\nBEFORE UPDATE ON \"main\".\"users\"\nBEGIN\n  SELECT RAISE(IGNORE);\nEND"
        );

    create_trigger(&pool, "main", "users", &request)
        .await
        .expect("create sqlite trigger");
    assert!(list_triggers(&pool, "main", Some("users"))
        .await
        .expect("list triggers after create")
        .iter()
        .any(|item| item.name == "trg_users_bu"));

    drop_trigger(&pool, "main", "trg_users_bu")
        .await
        .expect("drop sqlite trigger");
    assert!(!list_triggers(&pool, "main", Some("users"))
        .await
        .expect("list triggers after drop")
        .iter()
        .any(|item| item.name == "trg_users_bu"));

    assert_eq!(
        triggers::parse_trigger_definition("CREATE TRIGGER weird BEGIN SELECT 1; END"),
        None
    );

    let _ = fs::remove_file(path);
}

/// 外键的（方向, 子表, 父表）。
fn foreign_key_tables(conn: &rusqlite::Connection, table: &str) -> Vec<(String, String, String)> {
    foreign_keys::list_foreign_keys_on_conn(conn, "main", table)
        .unwrap()
        .into_iter()
        .map(|fk| (fk.direction, fk.table_name, fk.referenced_table_name))
        .collect()
}

#[test]
fn sqlite_foreign_keys_match_table_names_ignoring_ascii_case() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE Users (id INTEGER PRIMARY KEY);
         CREATE TABLE orders (id INTEGER PRIMARY KEY, uid INT REFERENCES users (id));
         CREATE TABLE Staff (id INTEGER PRIMARY KEY, manager INT REFERENCES sTAFF (id));
         CREATE TABLE orphans (id INTEGER PRIMARY KEY, gone INT REFERENCES Missing (id));
         CREATE TABLE É (id INTEGER PRIMARY KEY);
         CREATE TABLE é (id INTEGER PRIMARY KEY, up INT REFERENCES É (id));",
    )
    .unwrap();
    let key = |direction: &str, child: &str, parent: &str| {
        vec![(direction.to_string(), child.to_string(), parent.to_string())]
    };

    // 父表返回实际名称，而不是 `REFERENCES` 中的写法。
    for table in ["Users", "users"] {
        assert_eq!(
            foreign_key_tables(&conn, table),
            key("incoming", "orders", "Users")
        );
    }
    for table in ["orders", "ORDERS"] {
        assert_eq!(
            foreign_key_tables(&conn, table),
            key("outgoing", "orders", "Users")
        );
    }
    // 自引用只算一条，方向为 outgoing。
    for table in ["Staff", "staff"] {
        assert_eq!(
            foreign_key_tables(&conn, table),
            key("outgoing", "Staff", "Staff")
        );
    }
    // 父表不存在时保留原文。
    assert_eq!(
        foreign_key_tables(&conn, "orphans"),
        key("outgoing", "orphans", "Missing")
    );
    // SQLite 只忽略 ASCII 大小写，`É` 和 `é` 是两张表。
    assert_eq!(foreign_key_tables(&conn, "É"), key("incoming", "é", "É"));
    assert_eq!(foreign_key_tables(&conn, "é"), key("outgoing", "é", "É"));

    let completion = foreign_keys::list_sql_completion_foreign_keys_on_conn(&conn, "main").unwrap();
    let parents: Vec<_> = completion
        .iter()
        .map(|fk| (fk.table_name.as_str(), fk.referenced_table.as_str()))
        .collect();
    assert_eq!(
        parents,
        [
            ("Staff", "Staff"),
            ("orders", "Users"),
            ("orphans", "Missing"),
            ("é", "É"),
        ]
    );
}

#[tokio::test]
async fn sqlite_triggers_match_table_names_ignoring_ascii_case() {
    let (pool, path) = test_pool_with_schema().await;
    let conn = pool.get().await.unwrap();
    conn.interact(|conn| {
        conn.execute_batch(
            "CREATE TABLE Items (id INTEGER PRIMARY KEY);
             CREATE TRIGGER items_ai AFTER INSERT ON items BEGIN SELECT 1; END;
             CREATE TABLE É (id INTEGER PRIMARY KEY);
             CREATE TABLE é (id INTEGER PRIMARY KEY);
             CREATE TRIGGER accent_ai AFTER INSERT ON é BEGIN SELECT 1; END;",
        )
    })
    .await
    .unwrap()
    .unwrap();
    drop(conn);

    for (table, expected) in [
        ("Items", vec!["items_ai"]),
        ("items", vec!["items_ai"]),
        ("é", vec!["accent_ai"]),
        ("É", vec![]),
    ] {
        let triggers = list_triggers(&pool, "main", Some(table)).await.unwrap();
        let names: Vec<_> = triggers.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, expected, "{table}");
    }

    let definition = |name: &'static str, table: &'static str| {
        let pool = &pool;
        async move { get_trigger_definition(pool, "main", name, Some(table)).await }
    };
    assert!(definition("items_ai", "Items")
        .await
        .unwrap()
        .contains("AFTER INSERT ON items"));
    assert!(definition("accent_ai", "é").await.is_ok());
    assert!(definition("accent_ai", "É").await.is_err());
    assert!(definition("items_ai", "users").await.is_err());

    drop(pool);
    let _ = fs::remove_file(path);
}

#[test]
fn sqlite_export_skips_shadow_table_triggers_ignoring_ascii_case() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE VIRTUAL TABLE Docs USING fts5(title);
         CREATE TRIGGER same_case AFTER INSERT ON Docs_content BEGIN SELECT 1; END;
         CREATE TRIGGER other_case AFTER INSERT ON docs_CONTENT BEGIN SELECT 1; END;",
    )
    .unwrap();
    let metadata = script::load_export_metadata_on_conn(
        &conn,
        "main",
        None,
        &TableQueryCancellation::default(),
    )
    .unwrap();
    let names: Vec<_> = metadata.objects.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["Docs"]);
}

#[tokio::test]
async fn sqlite_import_statement_runner_executes_sql_and_reports_failures() {
    let (pool, path) = test_pool_with_schema().await;
    let cancellation = TableQueryCancellation::default();
    let err = interact_cancellable(&pool, &cancellation, |conn| {
        run_one_statement_on_conn(
            conn,
            "CREATE TABLE imported (id INTEGER PRIMARY KEY, name TEXT);",
        )?;
        run_one_statement_on_conn(conn, "INSERT INTO imported (id, name) VALUES (1, 'Ada');")?;
        run_one_statement_on_conn(conn, "SELECT * FROM imported;")?;
        run_one_statement_on_conn(conn, "INSERT INTO missing_table VALUES (1);")
    })
    .await
    .expect_err("bad import statement reports error");
    assert!(err.contains("no such table"));

    let count = query_table_count(
        &pool,
        "main",
        "imported",
        None,
        &TableQueryCancellation::default(),
    )
    .await
    .expect("imported count");
    assert_eq!(count, 1);

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_cancelled_import_rolls_back_open_transaction_before_pool_reuse() {
    use std::time::Duration;

    let (pool, path) = single_connection_test_pool_with_schema().await;
    let token = TableQueryCancellation::default();
    let worker_token = token.clone();
    let query_pool = pool.clone();
    let (started, ready) = tokio::sync::oneshot::channel();
    let mut query = tokio::spawn(async move {
        interact_cancellable(&query_pool, &worker_token, move |conn| {
            run_one_statement_on_conn(conn, "BEGIN; INSERT INTO users(name) VALUES ('Ada')")?;
            let _ = started.send(conn.get_interrupt_handle());
            run_one_statement_on_conn(
                conn,
                "WITH RECURSIVE nums(x) AS (
                        SELECT 1 UNION ALL SELECT x+1 FROM nums WHERE x<100000000
                     ) SELECT SUM(x) FROM nums",
            )
        })
        .await
    });
    let interrupt = ready.await.unwrap();
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), &mut query).await;
    if result.is_err() {
        interrupt.interrupt();
        let _ = query.await;
    }
    assert_eq!(result.unwrap().unwrap(), token.check());

    let conn = tokio::time::timeout(Duration::from_secs(1), pool.get())
        .await
        .unwrap()
        .unwrap();
    let (autocommit, count) = conn
        .interact(|conn| {
            let count = conn
                .query_row("SELECT COUNT(*) FROM users", [], |row| row.get::<_, i64>(0))
                .unwrap();
            (conn.is_autocommit(), count)
        })
        .await
        .unwrap();
    assert!(autocommit, "取消导入后不得复用仍有活动事务的连接");
    assert_eq!(count, 2);
    drop(conn);
    drop(pool);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_cancelled_import_discards_connection_if_rollback_fails() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};

    let (pool, path) = single_connection_test_pool_with_schema().await;
    let original_id = SqliteObject::id(&pool.get().await.unwrap());
    let token = TableQueryCancellation::default();
    let worker_token = token.clone();
    let result = interact_cancellable(&pool, &token, move |conn| {
        run_one_statement_on_conn(conn, "BEGIN; INSERT INTO users(name) VALUES ('Ada')")?;
        conn.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
            AuthAction::Transaction {
                operation: TransactionOperation::Rollback,
            } => Authorization::Deny,
            _ => Authorization::Allow,
        }))
        .unwrap();
        worker_token.cancel();
        Ok(())
    })
    .await;
    assert_eq!(result, token.check());
    assert_ne!(SqliteObject::id(&pool.get().await.unwrap()), original_id);
    drop(pool);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_cancelled_export_skips_pool_wait_and_script_generation() {
    use std::time::Duration;

    let (pool, path) = single_connection_test_pool_with_schema().await;
    let token = TableQueryCancellation::default();
    let metadata = load_export_metadata(&pool, "main", None, &token)
        .await
        .unwrap();
    let held = pool.get().await.unwrap();
    token.cancel();
    let cancelled = token.check().unwrap_err();
    tokio::time::timeout(Duration::from_secs(1), async {
        assert_eq!(
            load_export_metadata(&pool, "main", None, &token)
                .await
                .unwrap_err(),
            cancelled,
        );
        assert_eq!(
            load_export_insert_batches(&pool, "main", &metadata.tables, 100, &token)
                .await
                .unwrap_err(),
            cancelled,
        );
    })
    .await
    .expect("已取消的导出不应等待连接");
    assert_eq!(
        build_export_script(&metadata, &[], &token).unwrap_err(),
        cancelled
    );
    drop(held);
    drop(pool);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_export_script_includes_schema_data_and_sqlite_literals() {
    let (pool, path) = test_pool_with_schema().await;

    let cancellation = TableQueryCancellation::default();
    let metadata = load_export_metadata(&pool, "main", None, &cancellation)
        .await
        .expect("load sqlite export metadata");
    assert!(metadata
        .objects
        .iter()
        .any(|object| { object.object_type == "table" && object.name == "users" }));
    assert!(metadata
        .objects
        .iter()
        .any(|object| { object.object_type == "index" && object.name == "idx_users_age_partial" }));
    assert!(!metadata
        .objects
        .iter()
        .any(|object| object.name.starts_with("sqlite_autoindex_")));

    let (inserts, rows) =
        load_export_insert_batches(&pool, "main", &metadata.tables, 100, &cancellation)
            .await
            .expect("load sqlite export rows");
    assert_eq!(rows, 2);

    let script = build_export_script(&metadata, &inserts, &cancellation)
        .expect("build sqlite export script");
    assert!(script.starts_with("-- DB Connect SQLite export\n"));
    assert!(script.contains("PRAGMA foreign_keys=OFF;\nBEGIN TRANSACTION;"));
    assert!(script.contains("CREATE TABLE users"));
    assert!(script.contains("CREATE INDEX idx_users_age_partial"));
    assert!(script.contains("CREATE TRIGGER trg_users_ai"));
    assert!(script.contains(
            "INSERT INTO \"users\" (\"id\", \"name\", \"age\", \"big\", \"active\", \"profile\", \"payload\") VALUES (1, 'Alice', 30, 9007199254740992, NULL, NULL, X'000102');"
        ));
    assert!(script.contains("COMMIT;\nPRAGMA foreign_keys=ON;"));

    let _ = fs::remove_file(path);
}

#[test]
fn sqlite_semicolon_is_written_outside_trailing_line_comments() {
    for (sql, expected) in [
        ("SELECT a FROM t", "SELECT a FROM t;"),
        ("SELECT a FROM t;\n", "SELECT a FROM t;"),
        ("SELECT a FROM t -- note", "SELECT a FROM t -- note\n;"),
        ("SELECT a FROM t -- note;", "SELECT a FROM t -- note;\n;"),
        ("SELECT a -- note\nFROM t", "SELECT a -- note\nFROM t;"),
        ("SELECT '-- note'", "SELECT '-- note';"),
        ("SELECT a AS \"x -- y\"", "SELECT a AS \"x -- y\";"),
        ("SELECT a AS [x -- y]", "SELECT a AS [x -- y];"),
        ("SELECT a /* -- note; */", "SELECT a /* -- note; */;"),
    ] {
        assert_eq!(script::ensure_sqlite_semicolon(sql), expected);
    }
}

#[tokio::test]
async fn sqlite_export_with_trailing_comments_round_trips_through_import() {
    use crate::db_ws::db::sql_export::{self, SqlExportOptions};
    use crate::db_ws::db::sql_import::{self, CommitGate, OpenedImportStream, SqlImportRequest};
    use crate::db_ws::db::sql_script::{SqlImportDialect, SqlStatementStream};
    use crate::db_ws::db::table_query::QueryRegistry;
    use std::sync::Arc;

    // SQLite 不保留普通表右括号后的注释，表选项之后的会保留。
    // 视图和索引的定义以分号结尾时，SQLite 会去掉一个，注释里的也不例外，因此写两个。
    const DEFINITIONS: [&str; 10] = [
        "CREATE TABLE plain(a, b) -- note",
        "CREATE TABLE table_note(a PRIMARY KEY, b) WITHOUT ROWID -- note",
        "CREATE TABLE table_semicolon(a PRIMARY KEY, b) WITHOUT ROWID -- note;",
        "CREATE VIEW view_block AS SELECT a FROM plain /* note; */",
        "CREATE VIEW view_note AS SELECT a FROM plain -- note",
        "CREATE VIEW view_semicolon AS SELECT a FROM plain -- note;;",
        "CREATE VIEW view_text AS SELECT a FROM plain WHERE b <> '-- note'",
        "CREATE INDEX index_note ON plain(a) WHERE b > 1 -- note",
        "CREATE INDEX index_semicolon ON plain(a) WHERE b > 1 -- note;;",
        "CREATE TRIGGER trigger_note AFTER INSERT ON plain BEGIN SELECT 1; END -- note",
    ];
    let definitions = |path: &std::path::Path| {
        rusqlite::Connection::open(path)
            .unwrap()
            .prepare("SELECT name, sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<(String, String)>, _>>()
            .unwrap()
    };
    let open_pool = |path: &std::path::Path| {
        SqliteConfig::new(path)
            .create_pool(Runtime::Tokio1)
            .unwrap()
    };

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.sqlite");
    let conn = rusqlite::Connection::open(&source).unwrap();
    for sql in DEFINITIONS {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch(
        "INSERT INTO plain VALUES (1, 2);
         INSERT INTO table_note VALUES (3, 4);
         INSERT INTO table_semicolon VALUES (5, 6);",
    )
    .unwrap();
    drop(conn);
    let original = definitions(&source);
    assert_eq!(original.len(), DEFINITIONS.len());
    for name in ["index_semicolon", "table_semicolon", "view_semicolon"] {
        let (_, sql) = original.iter().find(|(n, _)| n == name).unwrap();
        assert!(sql.ends_with("-- note;"), "{sql}");
    }

    let file = dir.path().join("export.sql");
    let cancellation = TableQueryCancellation::default();
    let options = SqlExportOptions {
        token: &cancellation,
        database: "main",
        table: None,
        include_data: true,
        max_rows: 100,
        progress: &|_, _| {},
    };
    let writer = std::io::BufWriter::new(fs::File::create(&file).unwrap());
    sql_export::sqlite::export(&open_pool(&source), options, writer)
        .await
        .unwrap();
    let script = fs::read_to_string(&file).unwrap();

    let dialect = SqlImportDialect::Sqlite;
    let mut stream = SqlStatementStream::new(fs::File::open(&file).unwrap(), dialect);
    let first = stream.next_statement().unwrap().unwrap();
    let errors = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let recorded = errors.clone();
    let guard = QueryRegistry::default().register("import", None).unwrap();
    let request = SqlImportRequest {
        database: None,
        script: OpenedImportStream {
            dialect,
            first,
            stream,
            bytes_total: script.len() as u64,
        },
        transactional: false,
        gate: Arc::new(CommitGate::new(guard)),
        record: Box::new(move |statement, result| {
            if let Err(error) = result {
                recorded.lock().push(format!("{}: {error}", statement.sql));
            }
        }),
        on_eof: Box::new(|| {}),
    };
    let target = dir.path().join("target.sqlite");
    fs::File::create(&target).unwrap();
    sql_import::sqlite::import(&open_pool(&target), request)
        .await
        .unwrap();
    assert_eq!(*errors.lock(), [""; 0], "{script}");

    // 导入时 SQLite 同样会去掉视图和索引注释末尾的分号。
    let imported = definitions(&target);
    let expected: Vec<_> = original
        .into_iter()
        .map(|(name, sql)| match name.as_str() {
            "index_semicolon" | "view_semicolon" => {
                (name, sql.strip_suffix(';').unwrap().to_string())
            }
            _ => (name, sql),
        })
        .collect();
    assert_eq!(imported, expected);
    let conn = rusqlite::Connection::open(&target).unwrap();
    for (table, row) in [
        ("plain", (1, 2)),
        ("table_note", (3, 4)),
        ("table_semicolon", (5, 6)),
    ] {
        let select = format!("SELECT a, b FROM {table}");
        let actual: (i64, i64) = conn
            .query_row(&select, [], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        assert_eq!(actual, row, "{table}");
    }

    // sqlite3 命令行一类的工具由 SQLite 自己断句。
    let other = rusqlite::Connection::open_in_memory().unwrap();
    other.execute_batch(&script).unwrap();
}

#[tokio::test]
async fn sqlite_single_table_export_restores_only_selected_table_and_index() {
    let (pool, path) = test_pool_with_schema().await;
    let conn = pool.get().await.unwrap();
    conn.interact(|conn| {
            conn.execute_batch(
                "CREATE TABLE 'order'' details'(id INTEGER PRIMARY KEY, label TEXT, upper_label TEXT GENERATED ALWAYS AS (upper(label)));
                 CREATE INDEX details_label ON 'order'' details'(label);
                 CREATE VIEW details_view AS SELECT * FROM 'order'' details';
                 INSERT INTO 'order'' details'(id, label) VALUES (1, '小明''s'), (2, '第二行');",
            )
        })
        .await
        .unwrap()
        .unwrap();
    drop(conn);

    let cancellation = TableQueryCancellation::default();
    let metadata = load_export_metadata(&pool, "main", Some("order' details"), &cancellation)
        .await
        .unwrap();
    let (inserts, count) =
        load_export_insert_batches(&pool, "main", &metadata.tables, 1, &cancellation)
            .await
            .unwrap();
    assert_eq!(count, 1);
    let script = build_export_script(&metadata, &inserts, &cancellation).unwrap();
    let target = rusqlite::Connection::open_in_memory().unwrap();
    target.execute_batch(&script).unwrap();
    let objects = target
        .prepare("SELECT name FROM sqlite_schema ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(objects, ["details_label", "order' details"]);
    let row = target
        .query_row(
            "SELECT id, label, upper_label FROM 'order'' details'",
            [],
            |row| {
                Ok((
                    row.get::<_, i32>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(row, (1, "小明's".to_string(), "小明'S".to_string()));
    let _ = fs::remove_file(path);
}

/// 只有 rowid 别名在插入时可以省略，其余主键写法都不能标记为自动生成。
/// 一条复合查询最多 500 个分支，表达式深度上限为 1000。
#[tokio::test]
async fn sqlite_export_reads_more_tables_and_columns_than_one_statement_allows() {
    let (pool, path) = test_pool_with_schema().await;
    let columns: Vec<_> = (0..2000).map(|index| format!("c{index}")).collect();
    let mut setup: String = (0..501)
        .map(|index| {
            format!(
                "CREATE TABLE many_{index:03} (v); INSERT INTO many_{index:03} VALUES ({index});"
            )
        })
        .collect();
    setup.push_str(&format!(
        "CREATE TABLE wide ({}); INSERT INTO wide (c0, c1999) VALUES ('it''s', 9e999), (x'ff', -9e999);",
        columns.join(", ")
    ));
    sqlite_batch_test_seed(&pool, &setup).await;

    let cancellation = TableQueryCancellation::default();
    let mut tables: Vec<_> = (0..501)
        .map(|index| SqliteExportTable {
            name: format!("many_{index:03}"),
            columns: vec!["v".to_string()],
            shadow_of: None,
        })
        .collect();
    let (batches, total) = load_export_insert_batches(&pool, "main", &tables, 10, &cancellation)
        .await
        .unwrap();
    assert_eq!(total, 501);
    for (index, (batch, table)) in batches.iter().zip(&tables).enumerate() {
        assert_eq!(
            (&batch.table, &batch.rows),
            (&table.name, &vec![index.to_string()])
        );
    }

    tables.truncate(1);
    tables[0].name = "wide".to_string();
    tables[0].columns = columns;
    let (batches, _) = load_export_insert_batches(&pool, "main", &tables, 10, &cancellation)
        .await
        .unwrap();
    let nulls = "NULL, ".repeat(1998);
    assert_eq!(
        batches[0].rows,
        [
            format!("'it''s', {nulls}9.0e+999"),
            format!("X'FF', {nulls}-9.0e+999"),
        ]
    );

    drop(pool);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_export_reads_all_tables_from_one_snapshot() {
    let (pool, path) = pool_with_concurrent_writer(
        "CREATE TABLE first (id INTEGER PRIMARY KEY, t AS (touch(id)));
         INSERT INTO first (id) VALUES (1);
         CREATE TABLE second (id INTEGER);",
        "INSERT INTO second VALUES (1)",
    )
    .await;
    let tables = [("first", "t"), ("second", "id")].map(|(name, column)| SqliteExportTable {
        name: name.to_string(),
        columns: vec![column.to_string()],
        shadow_of: None,
    });
    let cancellation = TableQueryCancellation::default();
    // 第一次导出期间提交的行只出现在第二次导出中。
    for expected in [vec!["first"], vec!["first", "second"]] {
        let (batches, _) = load_export_insert_batches(&pool, "main", &tables, 10, &cancellation)
            .await
            .unwrap();
        let exported: Vec<_> = batches.iter().map(|batch| &batch.table).collect();
        assert_eq!(exported, expected);
    }

    drop(pool);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn only_rowid_alias_primary_keys_are_marked_and_can_be_omitted() {
    let path = std::env::temp_dir().join(format!("db-connect-rowid-{}.sqlite", Uuid::new_v4()));
    let attached = path.with_extension("attached.sqlite");
    let pool = SqliteConfig::new(path.to_str().unwrap())
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    let aliases = [
        ("plain", "id INTEGER PRIMARY KEY, name TEXT"),
        ("lower_case", "id integer primary key, name TEXT"),
        ("ascending", "id INTEGER PRIMARY KEY ASC, name TEXT"),
        (
            "with_autoincrement",
            "id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT",
        ),
        (
            "table_constraint",
            "id INTEGER, name TEXT UNIQUE, PRIMARY KEY (id)",
        ),
        // 只有写成列约束的 DESC 才不是别名。
        (
            "table_constraint_desc",
            "id INTEGER, name TEXT, PRIMARY KEY (id DESC)",
        ),
    ];
    let others = [
        ("column_desc", "id INTEGER PRIMARY KEY DESC, name TEXT", ""),
        ("int_key", "id INT PRIMARY KEY, name TEXT", ""),
        ("sized_key", "id INTEGER(10) PRIMARY KEY, name TEXT", ""),
        ("text_key", "id TEXT PRIMARY KEY, name TEXT", ""),
        (
            "composite",
            "id INTEGER, name TEXT, PRIMARY KEY (id, name)",
            "",
        ),
        (
            "without_rowid",
            "id INTEGER PRIMARY KEY, name TEXT",
            " WITHOUT ROWID",
        ),
        ("no_key", "id INTEGER, name TEXT", ""),
    ];
    let mut schema = format!(
        "ATTACH {} AS other;\
         CREATE TABLE other.plain (id INT PRIMARY KEY, name TEXT);",
        sqlite_str(attached.to_str().unwrap())
    );
    for (table, columns) in aliases {
        schema.push_str(&format!("CREATE TABLE {table} ({columns});"));
    }
    for (table, columns, options) in others {
        schema.push_str(&format!("CREATE TABLE {table} ({columns}){options};"));
    }
    let conn = pool.get().await.unwrap();
    conn.interact(move |conn| conn.execute_batch(&schema))
        .await
        .unwrap()
        .unwrap();
    drop(conn);

    for (table, _) in aliases {
        let columns = get_table_structure(&pool, "main", table).await.unwrap();
        assert_eq!(columns[0].extra, "rowid", "{table}");
        assert_eq!(columns[0].key, "PRI", "{table}");
        assert!(!columns[0].nullable, "{table}");
        assert_eq!(columns[1].extra, "", "{table}");

        let row = |entries: &[(&str, JsonValue)]| {
            entries
                .iter()
                .map(|(name, value)| (name.to_string(), value.clone()))
                .collect::<HashMap<_, _>>()
        };
        // 表单提交的值都是文本。
        let explicit = row(&[("id", json!("41")), ("name", json!("explicit"))]);
        insert_row(&pool, "main", table, explicit).await.unwrap();
        let omitted = row(&[("name", json!("omitted"))]);
        insert_row(&pool, "main", table, omitted).await.unwrap();
        let conn = pool.get().await.unwrap();
        let ids = conn
            .interact(move |conn| {
                conn.prepare(&format!("SELECT id FROM {table} ORDER BY id"))?
                    .query_map([], |row| row.get(0))?
                    .collect::<rusqlite::Result<Vec<i64>>>()
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ids, [41, 42], "{table}");
    }
    for (table, _, _) in others {
        let columns = get_table_structure(&pool, "main", table).await.unwrap();
        assert!(columns.iter().all(|c| c.extra.is_empty()), "{table}");
    }
    // 同名表按所在的库判断。
    let columns = get_table_structure(&pool, "other", "plain").await.unwrap();
    assert_eq!(columns[0].extra, "");

    drop(pool);
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(attached);
}

#[tokio::test]
async fn sqlite_metadata_lists_databases_tables_and_columns() {
    let (pool, path) = test_pool_with_schema().await;

    let databases = list_databases(&pool).await.expect("list databases");
    assert_eq!(databases, vec!["main"]);

    let groups = list_tables_batch(&pool, &["main".into()])
        .await
        .expect("list tables");
    let tables = &groups[0].tables;
    let users = tables
        .iter()
        .find(|t| t.name == "users")
        .expect("users table");
    assert_eq!(users.table_type, "TABLE");
    assert_eq!(users.engine.as_deref(), Some("SQLite"));
    assert_eq!(users.rows, None);
    assert_eq!(users.data_length, None);
    assert_eq!(users.index_length, None);
    assert_eq!(users.comment, "");

    let view = tables
        .iter()
        .find(|t| t.name == "adult_users")
        .expect("adult_users view");
    assert_eq!(view.table_type, "VIEW");
    assert_eq!(view.engine, None);

    let columns = get_table_structure(&pool, "main", "users")
        .await
        .expect("get table structure");
    let id = columns.iter().find(|c| c.name == "id").expect("id column");
    assert_eq!(id.column_type, "INTEGER");
    assert!(!id.nullable);
    assert_eq!(id.key, "PRI");

    let name = columns
        .iter()
        .find(|c| c.name == "name")
        .expect("name column");
    assert_eq!(name.column_type, "TEXT");
    assert!(!name.nullable);
    assert_eq!(name.default_value.as_deref(), Some("'anon'"));

    let generated = columns
        .iter()
        .find(|c| c.name == "upper_name")
        .expect("generated column");
    assert_eq!(generated.extra, "generated");

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_data_queries_count_page_sort_and_convert_values() {
    let (pool, path) = test_pool_with_schema().await;

    let count = query_table_count(
        &pool,
        "main",
        "users",
        Some("\"age\" >= 20".to_string()),
        &TableQueryCancellation::default(),
    )
    .await
    .expect("query count");
    assert_eq!(count, 2);

    let sort = [("age", "DESC"), ("name", "invalid")];
    let order_sql = build_order_by_sql(&sort);
    assert_eq!(order_sql, " ORDER BY \"age\" DESC, \"name\" ASC");
    let sort_fields = sort.map(|(column, order)| TableSortField {
        column: column.into(),
        order: order.into(),
    });

    let result = query_table_data(
        &pool,
        &TableDataRequest {
            database: "main".into(),
            table: "users".into(),
            page: 1,
            page_size: 1,
            sort_fields: sort_fields.into(),
            where_clause: Some("\"age\" >= 20".to_string()),
            select_columns: Some(vec![
                "name".to_string(),
                "big".to_string(),
                "payload".to_string(),
            ]),
            skip_count: Some(false),
            ..TableDataRequest::default()
        },
        &TableQueryCancellation::default(),
    )
    .await
    .expect("query data");

    assert_eq!(result.columns, vec!["name", "big", "payload"]);
    assert_eq!(result.total, 2);
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0][0], JsonValue::String("Alice".to_string()));
    assert_eq!(
        result.rows[0][1],
        JsonValue::String("9007199254740992".to_string())
    );
    assert_eq!(
        result.rows[0][2],
        JsonValue::String("[binary 3 bytes]".to_string())
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_table_count_cancellation_interrupts_worker_and_reuses_connection() {
    assert_query_cancellation(SlowQuery::Count).await;
}

#[tokio::test]
async fn sqlite_table_data_cancellation_interrupts_worker_and_reuses_connection() {
    assert_query_cancellation(SlowQuery::Data).await;
}

#[tokio::test]
async fn sqlite_export_cancellation_interrupts_worker_and_reuses_connection() {
    assert_query_cancellation(SlowQuery::Export).await;
}

enum SlowQuery {
    Count,
    Data,
    Export,
}

async fn assert_query_cancellation(kind: SlowQuery) {
    use crate::db_ws::db::table_query::TableQueryRegistry;
    use std::time::Duration;

    let (pool, path) = single_connection_test_pool_with_schema().await;
    let conn = pool.get().await.expect("get connection");
    let interrupt = conn
        .interact(|conn| {
            conn.execute_batch(
                "CREATE VIEW slow_query AS
                     WITH RECURSIVE nums(value) AS (
                         SELECT 1 UNION ALL SELECT value + 1 FROM nums WHERE value < 100000000
                     ) SELECT SUM(value) AS total FROM nums;",
            )
            .expect("create slow query view");
            conn.get_interrupt_handle()
        })
        .await
        .expect("prepare slow query");
    drop(conn);

    let registry = TableQueryRegistry::default();
    let guard = registry.register("sqlite", Some("slow")).unwrap();
    let cancellation = guard.cancellation.clone();
    let query_pool = pool.clone();
    let mut query = tokio::spawn(async move {
        match kind {
            SlowQuery::Data => query_table_data(
                &query_pool,
                &TableDataRequest {
                    database: "main".into(),
                    table: "slow_query".into(),
                    page: 1,
                    page_size: 1,
                    skip_count: Some(true),
                    ..TableDataRequest::default()
                },
                &cancellation,
            )
            .await
            .map(|_| ()),
            SlowQuery::Count => {
                query_table_count(&query_pool, "main", "slow_query", None, &cancellation)
                    .await
                    .map(|_| ())
            }
            SlowQuery::Export => load_export_insert_batches(
                &query_pool,
                "main",
                &[SqliteExportTable {
                    name: "slow_query".into(),
                    columns: vec!["total".into()],
                    shadow_of: None,
                }],
                1,
                &cancellation,
            )
            .await
            .map(|_| ()),
        }
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    registry.cancel("sqlite", "slow");
    let result = tokio::time::timeout(Duration::from_secs(1), &mut query).await;
    // 即使取消实现回归，也中断测试工作线程，避免慢查询拖住整个测试进程。
    if result.is_err() {
        interrupt.interrupt();
        let _ = query.await;
    }
    assert_eq!(
        result.expect("取消应及时结束真实 SQLite 查询").unwrap(),
        guard.cancellation.check(),
    );

    let conn = tokio::time::timeout(Duration::from_secs(1), pool.get())
        .await
        .expect("cancelled worker must release pool connection")
        .expect("reuse cancelled connection");
    let sum = conn
        .interact(|conn| {
            conn.query_row(
                "WITH RECURSIVE nums(value) AS (
                    SELECT 1 UNION ALL SELECT value + 1 FROM nums WHERE value < 10000
                 ) SELECT SUM(value) FROM nums",
                [],
                |row| row.get::<_, i64>(0),
            )
        })
        .await
        .expect("reused worker should run")
        .expect("no cancelled progress hook may remain");
    assert_eq!(sum, 50_005_000);
    drop(conn);
    let count = query_table_count(
        &pool,
        "main",
        "users",
        None,
        &TableQueryCancellation::default(),
    )
    .await
    .expect("subsequent table query must succeed");
    assert_eq!(count, 2);
    drop(pool);
    let _ = fs::remove_file(path);
}

async fn single_connection_test_pool_with_schema() -> (Pool, PathBuf) {
    let (_, path) = test_pool_with_schema().await;
    let pool = SqliteConfig::new(&path)
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    (pool, path)
}

#[tokio::test]
async fn sqlite_table_query_cancellation_between_statements_stops_next_statement() {
    use std::time::Duration;

    let (pool, path) = single_connection_test_pool_with_schema().await;
    let conn = pool.get().await.unwrap();
    let interrupt = conn
        .interact(|conn| conn.get_interrupt_handle())
        .await
        .unwrap();
    drop(conn);
    let token = TableQueryCancellation::default();
    let worker_token = token.clone();
    let query_pool = pool.clone();
    let mut query = tokio::spawn(async move {
        interact_cancellable(&query_pool, &token, move |conn| {
            conn.query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            worker_token.cancel();
            // 让异步端在两条 SQL 之间调用 interrupt；后续 SQL 仍须被 progress hook 中断。
            std::thread::sleep(Duration::from_millis(50));
            conn.query_row(
                "WITH RECURSIVE nums(value) AS (
                        SELECT 1 UNION ALL SELECT value + 1 FROM nums WHERE value < 100000000
                     ) SELECT SUM(value) FROM nums",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|e| e.to_string())
        })
        .await
    });
    let result = tokio::time::timeout(Duration::from_secs(1), &mut query).await;
    if result.is_err() {
        interrupt.interrupt();
        let _ = query.await;
    }
    assert!(
        matches!(result, Ok(Ok(Err(_)))),
        "阶段间取消也应停止后续 SQL: {result:?}"
    );
    drop(pool);
    let _ = fs::remove_file(path);
}

/// 取消请求到达时写语句已无法中断并成功提交，此时不能报告为已取消。
#[tokio::test]
async fn sqlite_sql_that_commits_despite_cancellation_reports_success() {
    use std::time::Duration;

    let (pool, path) = single_connection_test_pool_with_schema().await;
    let token = TableQueryCancellation::default();
    let hook_token = token.clone();
    let conn = pool.get().await.unwrap();
    conn.interact(move |conn| {
        conn.commit_hook(Some(move || {
            hook_token.cancel();
            // 让异步端在提交过程中调用 interrupt。
            std::thread::sleep(Duration::from_millis(50));
            false
        }))
    })
    .await
    .unwrap()
    .unwrap();
    drop(conn);

    let result = run_sql(
        &pool,
        "INSERT INTO users(name) VALUES ('Ada')",
        false,
        &token,
    )
    .await
    .unwrap();
    assert!(token.is_cancelled());
    assert_eq!(result.affected_rows, Some(1));
    // 遗留的取消不影响同一连接上的后续查询。
    let count = run_sql_on_pool(&pool, "SELECT COUNT(*) FROM users WHERE name = 'Ada'", true)
        .await
        .unwrap();
    assert_eq!(count.rows.unwrap(), vec![vec![serde_json::json!(1)]]);
    drop(pool);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_table_count_cancellation_does_not_wait_for_pool_connection() {
    use crate::db_ws::db::table_query::TableQueryRegistry;
    use std::time::Duration;

    let (pool, path) = single_connection_test_pool_with_schema().await;
    let held = pool.get().await.expect("hold only pool connection");
    let registry = TableQueryRegistry::default();
    let guard = registry.register("sqlite", Some("waiting")).unwrap();
    let query = query_table_count(&pool, "main", "users", None, &guard.cancellation);
    let cancel = async {
        tokio::task::yield_now().await;
        registry.cancel("sqlite", "waiting");
    };
    let result = tokio::time::timeout(Duration::from_millis(500), async {
        tokio::join!(query, cancel).0
    })
    .await;
    assert!(
        matches!(result, Ok(Err(_))),
        "取消不应等待连接归还: {result:?}"
    );
    drop(held);
    drop(pool);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_get_primary_keys_preserves_pk_order_and_blocks_no_pk_writes() {
    let (pool, path) = test_pool_with_schema().await;

    assert_eq!(
        get_primary_keys(&pool, "main", "users")
            .await
            .expect("users primary key"),
        vec!["id".to_string()]
    );
    assert_eq!(
        get_primary_keys(&pool, "main", "order_items")
            .await
            .expect("composite primary key"),
        vec!["order_id".to_string(), "item_id".to_string()]
    );
    assert!(get_primary_keys(&pool, "main", "no_pk")
        .await
        .expect("no pk table")
        .is_empty());

    let mut values = HashMap::new();
    values.insert("name".to_string(), JsonValue::String("orphan".to_string()));
    let err = insert_row(&pool, "main", "no_pk", values)
        .await
        .expect_err("no primary key tables cannot be edited");
    assert_eq!(err, "SQLite 表没有主键，无法安全定位要修改的行");

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_query_full_rows_supports_composite_primary_keys() {
    let (pool, path) = test_pool_with_schema().await;

    insert_row(
        &pool,
        "main",
        "order_items",
        HashMap::from([
            ("order_id".to_string(), serde_json::json!(10)),
            ("item_id".to_string(), serde_json::json!(1)),
            ("qty".to_string(), serde_json::json!(2)),
        ]),
    )
    .await
    .expect("insert first order item");
    insert_row(
        &pool,
        "main",
        "order_items",
        HashMap::from([
            ("order_id".to_string(), serde_json::json!(10)),
            ("item_id".to_string(), serde_json::json!(2)),
            ("qty".to_string(), serde_json::json!(5)),
        ]),
    )
    .await
    .expect("insert second order item");

    let result = query_full_rows_by_primary_keys(
        &pool,
        "main",
        "order_items",
        vec![
            HashMap::from([
                ("order_id".to_string(), serde_json::json!(10)),
                ("item_id".to_string(), serde_json::json!(1)),
            ]),
            HashMap::from([
                ("order_id".to_string(), serde_json::json!(10)),
                ("item_id".to_string(), serde_json::json!(2)),
            ]),
        ],
    )
    .await
    .expect("query composite primary key rows");

    assert_eq!(result.total, 2);
    let order_id_idx = result
        .columns
        .iter()
        .position(|column| column == "order_id")
        .expect("order_id column");
    let item_id_idx = result
        .columns
        .iter()
        .position(|column| column == "item_id")
        .expect("item_id column");
    let qty_idx = result
        .columns
        .iter()
        .position(|column| column == "qty")
        .expect("qty column");
    assert!(result.rows.iter().any(|row| {
        row[order_id_idx] == serde_json::json!(10)
            && row[item_id_idx] == serde_json::json!(1)
            && row[qty_idx] == serde_json::json!(2)
    }));
    assert!(result.rows.iter().any(|row| {
        row[order_id_idx] == serde_json::json!(10)
            && row[item_id_idx] == serde_json::json!(2)
            && row[qty_idx] == serde_json::json!(5)
    }));

    let _ = fs::remove_file(path);
}

/// 读到第一张表的行时，由另一个连接执行 `write`，用来检查后续读取是否仍来自同一份快照。
/// `setup` 中的表用生成列 `AS (touch(id))` 触发写入。
async fn pool_with_concurrent_writer(setup: &str, write: &'static str) -> (Pool, PathBuf) {
    use rusqlite::functions::FunctionFlags;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    let (pool, path) = single_connection_test_pool_with_schema().await;
    // WAL 模式下，读事务进行时其他连接仍可提交。
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer
        .create_scalar_function("touch", 1, flags, |context| context.get::<i64>(0))
        .unwrap();
    writer
        .execute_batch(&format!("PRAGMA journal_mode = WAL; {setup}"))
        .unwrap();
    let conn = pool.get().await.unwrap();
    conn.interact(move |conn| {
        conn.create_scalar_function("touch", 1, flags, move |context| {
            writer.execute_batch(write)?;
            context.get::<i64>(0)
        })
    })
    .await
    .unwrap()
    .unwrap();
    drop(conn);
    (pool, path)
}

/// 单条语句的表达式深度上限为 1000，绑定参数上限为 32766。
#[tokio::test]
async fn sqlite_query_full_rows_reads_a_whole_page_with_composite_keys() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE wide_keys (a INTEGER, b TEXT, c INTEGER, d INTEGER, v INTEGER,
             PRIMARY KEY (a, b, c, d));
         WITH RECURSIVE ids(id) AS (VALUES (1) UNION ALL SELECT id + 1 FROM ids WHERE id < 10000)
             INSERT INTO wide_keys SELECT id, 'k' || id, 0, 1, id * 2 FROM ids;
         WITH RECURSIVE ids(id) AS (VALUES (3) UNION ALL SELECT id + 1 FROM ids WHERE id < 10000)
             INSERT INTO users (id, name) SELECT id, 'user' || id FROM ids;",
    )
    .await;

    for count in [999, 1000, 10_000] {
        let ids = (1..=count).map(|id| json!(id)).collect();
        let single = query_full_rows(&pool, "main", "users", "id", ids).await;
        assert_eq!(single.map(|rows| rows.total), Ok(count));
    }
    let keys = (1..=10_000)
        .map(|id| {
            HashMap::from([
                ("a".to_string(), json!(id)),
                ("b".to_string(), json!(format!("k{id}"))),
                ("c".to_string(), json!(0)),
                ("d".to_string(), json!(1)),
            ])
        })
        .collect();
    let composite = query_full_rows_by_primary_keys(&pool, "main", "wide_keys", keys)
        .await
        .unwrap();
    let expected: Vec<_> = (1..=10_000)
        .map(|id| {
            vec![
                json!(id),
                json!(format!("k{id}")),
                json!(0),
                json!(1),
                json!(id * 2),
            ]
        })
        .collect();
    assert_eq!(composite.rows, expected);

    drop(pool);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_query_full_rows_returns_each_row_once_within_one_budget() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE tags (name TEXT COLLATE NOCASE PRIMARY KEY);
         INSERT INTO tags VALUES ('Alpha'), ('beta');
         CREATE TABLE loose (k PRIMARY KEY);
         INSERT INTO loose VALUES (1), ('1');
         CREATE TABLE large (id INTEGER PRIMARY KEY, body TEXT);
         INSERT INTO large VALUES (1, printf('%.*c', 20000000, 'x')), (2, printf('%.*c', 20000000, 'x'));",
    )
    .await;
    // 超过一千个互不相邻的重复值。
    let mut ids: Vec<_> = (0..1200).map(|_| json!(1)).collect();
    ids.extend([json!("1"), json!(2), json!(1)]);
    let users = query_full_rows(&pool, "main", "users", "id", ids)
        .await
        .unwrap();
    assert_eq!((users.total, users.rows.len()), (2, 2));

    // 是否为同一行由列类型和排序规则决定，不能只比较输入。
    for (table, key, values, expected) in [
        (
            "tags",
            "name",
            vec![json!("ALPHA"), json!("beta"), json!("alpha")],
            vec![json!("Alpha"), json!("beta")],
        ),
        (
            "loose",
            "k",
            vec![json!(1), json!("1"), json!(1.0)],
            vec![json!(1), json!("1")],
        ),
    ] {
        let rows = query_full_rows(&pool, "main", table, key, values)
            .await
            .unwrap()
            .rows;
        assert_eq!(rows.concat(), expected, "{table}");
    }

    let one = query_full_rows(&pool, "main", "large", "id", vec![json!(1)]).await;
    assert_eq!(one.unwrap().total, 1);
    let both = query_full_rows(&pool, "main", "large", "id", vec![json!(1), json!(2)]).await;
    assert!(both.unwrap_err().contains("最大字节数"));

    drop(pool);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_query_full_rows_reads_all_rows_from_one_snapshot() {
    let (pool, path) = pool_with_concurrent_writer(
        "CREATE TABLE versions (id INTEGER PRIMARY KEY, v TEXT, t AS (touch(id)));
         INSERT INTO versions (id, v) VALUES (1, 'old'), (2, 'old');",
        "UPDATE versions SET v = 'new'",
    )
    .await;
    let read = || query_full_rows(&pool, "main", "versions", "id", vec![json!(1), json!(2)]);
    for version in ["old", "new"] {
        assert_eq!(
            read().await.unwrap().rows,
            [
                [json!(1), json!(version), json!(1)],
                [json!(2), json!(version), json!(2)]
            ]
        );
    }

    drop(pool);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_crud_binds_params_and_uses_table_primary_keys() {
    let (pool, path) = test_pool_with_schema().await;

    let mut values = HashMap::new();
    values.insert("id".to_string(), serde_json::json!(3));
    values.insert("name".to_string(), JsonValue::String("Cara".to_string()));
    values.insert("age".to_string(), serde_json::json!(25));
    values.insert("active".to_string(), JsonValue::Bool(true));
    values.insert("profile".to_string(), serde_json::json!({"role": "admin"}));
    assert_eq!(
        insert_row(&pool, "main", "users", values)
            .await
            .expect("insert row"),
        1
    );

    let mut pk = HashMap::new();
    pk.insert("id".to_string(), serde_json::json!(3));
    let mut updates = HashMap::new();
    updates.insert("name".to_string(), JsonValue::String("Cora".to_string()));
    updates.insert("age".to_string(), JsonValue::Null);
    assert_eq!(
        update_row(&pool, "main", "users", pk, updates)
            .await
            .expect("update row"),
        1
    );

    let batch_rows = vec![
        SqliteRowUpdate {
            primary_keys: HashMap::from([("id".to_string(), serde_json::json!(1))]),
            updates: HashMap::from([("name".to_string(), JsonValue::String("Alicia".to_string()))]),
        },
        SqliteRowUpdate {
            primary_keys: HashMap::from([("id".to_string(), serde_json::json!(2))]),
            updates: HashMap::from([("name".to_string(), JsonValue::String("Bobby".to_string()))]),
        },
    ];
    assert_eq!(
        batch_update_rows(&pool, "main", "users", batch_rows)
            .await
            .expect("batch update rows"),
        2
    );

    let result = query_full_rows(
        &pool,
        "main",
        "users",
        "id",
        vec![serde_json::json!(1), serde_json::json!(3)],
    )
    .await
    .expect("query full rows");
    assert!(result.columns.iter().any(|column| column == "profile"));
    assert_eq!(result.total, 2);
    let id_idx = result
        .columns
        .iter()
        .position(|column| column == "id")
        .expect("id column");
    let name_idx = result
        .columns
        .iter()
        .position(|column| column == "name")
        .expect("name column");
    let profile_idx = result
        .columns
        .iter()
        .position(|column| column == "profile")
        .expect("profile column");
    assert!(result.rows.iter().any(|row| {
        row[id_idx] == serde_json::json!(1)
            && row[name_idx] == JsonValue::String("Alicia".to_string())
    }));
    assert!(result.rows.iter().any(|row| {
        row[id_idx] == serde_json::json!(3)
            && row[name_idx] == JsonValue::String("Cora".to_string())
            && row[profile_idx] == JsonValue::String("{\"role\":\"admin\"}".to_string())
    }));

    assert_eq!(
        delete_rows(
            &pool,
            "main",
            "users",
            vec![HashMap::from([("id".to_string(), serde_json::json!(2))])],
        )
        .await
        .expect("delete rows"),
        1
    );
    let remaining = query_table_count(
        &pool,
        "main",
        "users",
        None,
        &TableQueryCancellation::default(),
    )
    .await
    .expect("remaining count");
    assert_eq!(remaining, 2);

    let _ = fs::remove_file(path);
}

fn sqlite_batch_test_update(
    primary_keys: &[(&str, JsonValue)],
    updates: &[(&str, JsonValue)],
) -> SqliteRowUpdate {
    SqliteRowUpdate {
        primary_keys: primary_keys
            .iter()
            .map(|(column, value)| ((*column).to_string(), value.clone()))
            .collect(),
        updates: updates
            .iter()
            .map(|(column, value)| ((*column).to_string(), value.clone()))
            .collect(),
    }
}

async fn sqlite_batch_test_seed(pool: &Pool, sql: &str) {
    let sql = sql.to_string();
    pool.get()
        .await
        .expect("get sqlite connection")
        .interact(move |conn| conn.execute_batch(&sql))
        .await
        .expect("sqlite interact")
        .expect("seed batch update fixture");
}

async fn sqlite_batch_test_rows(pool: &Pool, sql: &str) -> Vec<Vec<JsonValue>> {
    run_sql_on_pool(pool, sql, true)
        .await
        .expect("query batch update result")
        .rows
        .expect("select rows")
}

#[tokio::test]
async fn sqlite_batch_update_rejects_duplicate_locators_without_writes() {
    let (pool, path) = test_pool_with_schema().await;
    let rows = vec![
        sqlite_batch_test_update(
            &[("id", serde_json::json!(1))],
            &[("name", serde_json::json!("changed"))],
        ),
        sqlite_batch_test_update(
            &[("id", serde_json::json!(1))],
            &[("age", serde_json::json!(99))],
        ),
    ];

    let result = batch_update_rows(&pool, "main", "users", rows).await;
    assert!(result.is_err(), "duplicate locators must be rejected");
    assert_eq!(
        sqlite_batch_test_rows(&pool, "SELECT name, age FROM users WHERE id = 1").await,
        vec![vec![serde_json::json!("Alice"), serde_json::json!(30)]]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_distinguishes_integer_and_text_keys_without_affinity() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE flexible_keys (id BLOB PRIMARY KEY, value TEXT);
             INSERT INTO flexible_keys VALUES (1, 'integer'), ('1', 'text');",
    )
    .await;
    let rows = vec![
        sqlite_batch_test_update(
            &[("id", serde_json::json!(1))],
            &[("value", serde_json::json!("updated integer"))],
        ),
        sqlite_batch_test_update(
            &[("id", serde_json::json!("1"))],
            &[("value", serde_json::json!("updated text"))],
        ),
    ];

    assert_eq!(
        batch_update_rows(&pool, "main", "flexible_keys", rows)
            .await
            .expect("different stored key types identify different rows"),
        2
    );
    assert_eq!(
        sqlite_batch_test_rows(
            &pool,
            "SELECT typeof(id), value FROM flexible_keys ORDER BY typeof(id)",
        )
        .await,
        vec![
            vec![
                serde_json::json!("integer"),
                serde_json::json!("updated integer")
            ],
            vec![serde_json::json!("text"), serde_json::json!("updated text")],
        ]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_distinguishes_text_keys_after_embedded_nul() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
            &pool,
            "CREATE TABLE nul_keys (id TEXT PRIMARY KEY, value INTEGER);
             INSERT INTO nul_keys VALUES (CAST(X'610078' AS TEXT), 0), (CAST(X'610079' AS TEXT), 0);",
        )
        .await;
    let rows = vec![
        sqlite_batch_test_update(
            &[("id", serde_json::json!("a\u{0000}x"))],
            &[("value", serde_json::json!(1))],
        ),
        sqlite_batch_test_update(
            &[("id", serde_json::json!("a\u{0000}y"))],
            &[("value", serde_json::json!(2))],
        ),
    ];

    assert_eq!(
        batch_update_rows(&pool, "main", "nul_keys", rows)
            .await
            .expect("text key identities retain bytes after NUL"),
        2
    );
    assert_eq!(
        sqlite_batch_test_rows(&pool, "SELECT hex(id), value FROM nul_keys ORDER BY id").await,
        vec![
            vec![serde_json::json!("610078"), serde_json::json!(1)],
            vec![serde_json::json!("610079"), serde_json::json!(2)],
        ]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_rejects_affinity_equivalent_locators() {
    let (pool, path) = test_pool_with_schema().await;
    let rows = vec![
        sqlite_batch_test_update(
            &[("id", serde_json::json!(1))],
            &[("age", serde_json::json!(90))],
        ),
        sqlite_batch_test_update(
            &[("id", serde_json::json!("01"))],
            &[("age", serde_json::json!(99))],
        ),
    ];

    assert!(batch_update_rows(&pool, "main", "users", rows)
        .await
        .is_err());
    assert_eq!(
        sqlite_batch_test_rows(&pool, "SELECT age FROM users ORDER BY id").await,
        vec![vec![serde_json::json!(30)], vec![serde_json::json!(20)]]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_rejects_collation_equivalent_locators() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE case_keys (code TEXT PRIMARY KEY COLLATE NOCASE, value INTEGER);
             INSERT INTO case_keys VALUES ('Alpha', 0);",
    )
    .await;
    let rows = vec![
        sqlite_batch_test_update(
            &[("code", serde_json::json!("alpha"))],
            &[("value", serde_json::json!(1))],
        ),
        sqlite_batch_test_update(
            &[("code", serde_json::json!("ALPHA"))],
            &[("value", serde_json::json!(2))],
        ),
    ];

    assert!(batch_update_rows(&pool, "main", "case_keys", rows)
        .await
        .is_err());
    assert_eq!(
        sqlite_batch_test_rows(&pool, "SELECT code, value FROM case_keys").await,
        vec![vec![serde_json::json!("Alpha"), serde_json::json!(0)]]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_rejects_equivalent_locators_across_column_groups() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE case_keys (code TEXT PRIMARY KEY COLLATE NOCASE, value INTEGER, note TEXT);
             INSERT INTO case_keys VALUES ('Alpha', 0, 'original');",
    )
    .await;
    let rows = vec![
        sqlite_batch_test_update(
            &[("code", serde_json::json!("alpha"))],
            &[("value", serde_json::json!(1))],
        ),
        sqlite_batch_test_update(
            &[("code", serde_json::json!("ALPHA"))],
            &[("note", serde_json::json!("changed"))],
        ),
    ];

    assert!(batch_update_rows(&pool, "main", "case_keys", rows)
        .await
        .is_err());
    assert_eq!(
        sqlite_batch_test_rows(&pool, "SELECT value, note FROM case_keys").await,
        vec![vec![serde_json::json!(0), serde_json::json!("original")]]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_rejects_equivalent_locators_across_chunks() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE case_keys (code TEXT PRIMARY KEY COLLATE NOCASE, value INTEGER);
             WITH RECURSIVE ids(id) AS (VALUES (1) UNION ALL SELECT id + 1 FROM ids WHERE id < 130)
             INSERT INTO case_keys SELECT printf('key-%04d', id), 0 FROM ids;",
    )
    .await;
    let mut rows = (1..=130)
        .map(|id| {
            sqlite_batch_test_update(
                &[("code", serde_json::json!(format!("key-{id:04}")))],
                &[("value", serde_json::json!(id))],
            )
        })
        .collect::<Vec<_>>();
    rows.push(sqlite_batch_test_update(
        &[("code", serde_json::json!("KEY-0001"))],
        &[("value", serde_json::json!(999))],
    ));

    assert!(batch_update_rows(&pool, "main", "case_keys", rows)
        .await
        .is_err());
    assert_eq!(
        sqlite_batch_test_rows(&pool, "SELECT COUNT(*), SUM(value) FROM case_keys").await,
        vec![vec![serde_json::json!(130), serde_json::json!(0)]]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_rejects_missing_original_target_when_primary_keys_change() {
    let (pool, path) = test_pool_with_schema().await;
    let rows = vec![
        sqlite_batch_test_update(
            &[("id", serde_json::json!(1))],
            &[("id", serde_json::json!("09"))],
        ),
        sqlite_batch_test_update(
            &[("id", serde_json::json!(9))],
            &[("name", serde_json::json!("wrong target"))],
        ),
    ];

    assert!(batch_update_rows(&pool, "main", "users", rows)
        .await
        .is_err());
    assert_eq!(
        sqlite_batch_test_rows(&pool, "SELECT id, name FROM users ORDER BY id").await,
        vec![
            vec![serde_json::json!(1), serde_json::json!("Alice")],
            vec![serde_json::json!(2), serde_json::json!("Bob")],
        ]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_allows_unmatched_locators_without_primary_key_edits() {
    let (pool, path) = test_pool_with_schema().await;
    let rows = vec![sqlite_batch_test_update(
        &[("id", serde_json::json!(99))],
        &[("age", serde_json::json!(80))],
    )];

    assert_eq!(
        batch_update_rows(&pool, "main", "users", rows)
            .await
            .expect("missing rows are allowed without primary key edits"),
        0
    );
    assert_eq!(
        sqlite_batch_test_rows(&pool, "SELECT age FROM users ORDER BY id").await,
        vec![vec![serde_json::json!(30)], vec![serde_json::json!(20)]]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_matches_nullable_composite_primary_keys() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE nullable_keys (tenant INTEGER, code TEXT, value TEXT,
                PRIMARY KEY (tenant, code));
             INSERT INTO nullable_keys VALUES
                (NULL, 'a', 'first'), (NULL, 'b', 'second'), (7, 'a', 'untouched');",
    )
    .await;
    let rows = vec![
        sqlite_batch_test_update(
            &[
                ("tenant", JsonValue::Null),
                ("code", serde_json::json!("a")),
            ],
            &[("value", JsonValue::Null)],
        ),
        sqlite_batch_test_update(
            &[
                ("tenant", JsonValue::Null),
                ("code", serde_json::json!("b")),
            ],
            &[("value", serde_json::json!("updated"))],
        ),
    ];

    assert_eq!(
        batch_update_rows(&pool, "main", "nullable_keys", rows)
            .await
            .expect("update nullable composite keys"),
        2
    );
    assert_eq!(
        sqlite_batch_test_rows(
            &pool,
            "SELECT tenant, code, value FROM nullable_keys ORDER BY tenant, code",
        )
        .await,
        vec![
            vec![JsonValue::Null, serde_json::json!("a"), JsonValue::Null],
            vec![
                JsonValue::Null,
                serde_json::json!("b"),
                serde_json::json!("updated")
            ],
            vec![
                serde_json::json!(7),
                serde_json::json!("a"),
                serde_json::json!("untouched")
            ],
        ]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_rejects_equivalent_nullable_key_migration_without_writes() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE nullable_moves (tenant INTEGER, id INTEGER, value TEXT,
                PRIMARY KEY (tenant, id));
             INSERT INTO nullable_moves VALUES (NULL, 1, 'first'), (NULL, 2, 'second');",
    )
    .await;
    let rows = vec![
        sqlite_batch_test_update(
            &[("tenant", JsonValue::Null), ("id", serde_json::json!(1))],
            &[("id", serde_json::json!("02"))],
        ),
        sqlite_batch_test_update(
            &[("tenant", JsonValue::Null), ("id", serde_json::json!(2))],
            &[("value", serde_json::json!("changed second"))],
        ),
    ];

    assert!(batch_update_rows(&pool, "main", "nullable_moves", rows)
        .await
        .is_err());
    assert_eq!(
        sqlite_batch_test_rows(
            &pool,
            "SELECT tenant, id, value FROM nullable_moves ORDER BY id"
        )
        .await,
        vec![
            vec![
                JsonValue::Null,
                serde_json::json!(1),
                serde_json::json!("first")
            ],
            vec![
                JsonValue::Null,
                serde_json::json!(2),
                serde_json::json!("second")
            ],
        ]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_allows_independent_nullable_key_migrations() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE nullable_moves (tenant INTEGER, id INTEGER, value TEXT,
                PRIMARY KEY (tenant, id));
             INSERT INTO nullable_moves VALUES (NULL, 1, 'first'), (NULL, 2, 'second');",
    )
    .await;
    let rows = vec![
        sqlite_batch_test_update(
            &[("tenant", JsonValue::Null), ("id", serde_json::json!(1))],
            &[
                ("id", serde_json::json!("03")),
                ("value", serde_json::json!("changed first")),
            ],
        ),
        sqlite_batch_test_update(
            &[("tenant", JsonValue::Null), ("id", serde_json::json!(2))],
            &[
                ("id", serde_json::json!("04")),
                ("value", serde_json::json!("changed second")),
            ],
        ),
    ];

    assert_eq!(
        batch_update_rows(&pool, "main", "nullable_moves", rows)
            .await
            .expect("unoccupied destinations allow independent nullable key changes"),
        2
    );
    assert_eq!(
        sqlite_batch_test_rows(
            &pool,
            "SELECT tenant, id, value FROM nullable_moves ORDER BY id"
        )
        .await,
        vec![
            vec![
                JsonValue::Null,
                serde_json::json!(3),
                serde_json::json!("changed first")
            ],
            vec![
                JsonValue::Null,
                serde_json::json!(4),
                serde_json::json!("changed second")
            ],
        ]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_preserves_heterogeneous_columns_and_null_values() {
    let (pool, path) = test_pool_with_schema().await;
    let rows = vec![
        sqlite_batch_test_update(
            &[("id", serde_json::json!(1))],
            &[
                ("name", serde_json::json!("O'Reilly")),
                ("age", JsonValue::Null),
            ],
        ),
        sqlite_batch_test_update(
            &[("id", serde_json::json!(2))],
            &[("age", serde_json::json!(21))],
        ),
    ];

    assert_eq!(
        batch_update_rows(&pool, "main", "users", rows)
            .await
            .expect("update heterogeneous columns"),
        2
    );
    assert_eq!(
        sqlite_batch_test_rows(&pool, "SELECT id, name, age FROM users ORDER BY id").await,
        vec![
            vec![
                serde_json::json!(1),
                serde_json::json!("O'Reilly"),
                JsonValue::Null
            ],
            vec![
                serde_json::json!(2),
                serde_json::json!("Bob"),
                serde_json::json!(21)
            ],
        ]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_matches_complete_composite_primary_keys() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "INSERT INTO order_items VALUES (10, 1, 2), (10, 2, 5), (11, 1, 8);",
    )
    .await;
    let rows = vec![
        sqlite_batch_test_update(
            &[
                ("order_id", serde_json::json!(10)),
                ("item_id", serde_json::json!(1)),
            ],
            &[("qty", serde_json::json!(20))],
        ),
        sqlite_batch_test_update(
            &[
                ("order_id", serde_json::json!(10)),
                ("item_id", serde_json::json!(2)),
            ],
            &[("qty", serde_json::json!(50))],
        ),
    ];

    assert_eq!(
        batch_update_rows(&pool, "main", "order_items", rows)
            .await
            .expect("update composite primary keys"),
        2
    );
    assert_eq!(
        sqlite_batch_test_rows(
            &pool,
            "SELECT qty FROM order_items ORDER BY order_id, item_id"
        )
        .await,
        vec![
            vec![serde_json::json!(20)],
            vec![serde_json::json!(50)],
            vec![serde_json::json!(8)]
        ]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_handles_more_than_one_thousand_rows() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE batch_items (id INTEGER PRIMARY KEY, value INTEGER NOT NULL);
             WITH RECURSIVE ids(id) AS (VALUES (1) UNION ALL SELECT id + 1 FROM ids WHERE id < 1100)
             INSERT INTO batch_items SELECT id, 0 FROM ids;",
    )
    .await;
    let rows = (1..=1100)
        .map(|id| {
            sqlite_batch_test_update(
                &[("id", serde_json::json!(id))],
                &[("value", serde_json::json!(id * 2))],
            )
        })
        .collect();

    assert_eq!(
        batch_update_rows(&pool, "main", "batch_items", rows)
            .await
            .expect("update across statement parameter and row limits"),
        1100
    );
    assert_eq!(
        sqlite_batch_test_rows(
            &pool,
            "SELECT COUNT(*), SUM(value), SUM(value != id * 2) FROM batch_items"
        )
        .await,
        vec![vec![
            serde_json::json!(1100),
            serde_json::json!(1211100),
            serde_json::json!(0)
        ]]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_rolls_back_prior_chunks_when_later_chunk_fails() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE batch_items (id INTEGER PRIMARY KEY, value INTEGER CHECK (value >= 0));
             WITH RECURSIVE ids(id) AS (VALUES (1) UNION ALL SELECT id + 1 FROM ids WHERE id < 300)
             INSERT INTO batch_items SELECT id, 0 FROM ids;",
    )
    .await;
    let rows = (1..=300)
        .map(|id| {
            sqlite_batch_test_update(
                &[("id", serde_json::json!(id))],
                &[("value", serde_json::json!(if id == 300 { -1 } else { id }))],
            )
        })
        .collect();

    let error = batch_update_rows(&pool, "main", "batch_items", rows)
        .await
        .expect_err("last chunk must fail its check constraint");
    assert!(error.contains("CHECK constraint failed"), "{error}");
    assert_eq!(
        sqlite_batch_test_rows(&pool, "SELECT COUNT(*), SUM(value != 0) FROM batch_items").await,
        vec![vec![serde_json::json!(300), serde_json::json!(0)]]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_batch_update_changes_both_primary_key_columns_using_original_locator() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "INSERT INTO order_items VALUES (10, 1, 2), (20, 2, 5), (30, 3, 8);",
    )
    .await;
    let rows = vec![
        sqlite_batch_test_update(
            &[
                ("order_id", serde_json::json!(10)),
                ("item_id", serde_json::json!(1)),
            ],
            &[
                ("order_id", serde_json::json!(11)),
                ("item_id", serde_json::json!(4)),
                ("qty", serde_json::json!(20)),
            ],
        ),
        sqlite_batch_test_update(
            &[
                ("order_id", serde_json::json!(20)),
                ("item_id", serde_json::json!(2)),
            ],
            &[
                ("order_id", serde_json::json!(21)),
                ("item_id", serde_json::json!(5)),
                ("qty", serde_json::json!(50)),
            ],
        ),
    ];

    assert_eq!(
        batch_update_rows(&pool, "main", "order_items", rows)
            .await
            .expect("update both primary key columns"),
        2
    );
    assert_eq!(
        sqlite_batch_test_rows(
            &pool,
            "SELECT order_id, item_id, qty FROM order_items ORDER BY order_id"
        )
        .await,
        vec![
            vec![
                serde_json::json!(11),
                serde_json::json!(4),
                serde_json::json!(20)
            ],
            vec![
                serde_json::json!(21),
                serde_json::json!(5),
                serde_json::json!(50)
            ],
            vec![
                serde_json::json!(30),
                serde_json::json!(3),
                serde_json::json!(8)
            ],
        ]
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_table_and_column_ddl_supports_safe_subset() {
    let (pool, path) = test_pool_with_schema().await;

    let request = CreateTableRequest {
        table_name: "ddl_users".to_string(),
        columns: vec![
            CreateTableColumnDef {
                name: "id".to_string(),
                column_type: "INTEGER".to_string(),
                nullable: false,
                default_value: None,
                extra: "auto_increment".to_string(),
                comment: "ignored".to_string(),
            },
            CreateTableColumnDef {
                name: "name".to_string(),
                column_type: "TEXT".to_string(),
                nullable: false,
                default_value: Some("anon".to_string()),
                extra: "".to_string(),
                comment: "".to_string(),
            },
            CreateTableColumnDef {
                name: "age".to_string(),
                column_type: "INTEGER".to_string(),
                nullable: true,
                default_value: None,
                extra: "".to_string(),
                comment: "".to_string(),
            },
        ],
        primary_keys: vec!["id".to_string()],
        engine: "InnoDB".to_string(),
        order_by: None,
        comment: "ignored".to_string(),
    };
    create_table(&pool, "main", &request)
        .await
        .expect("create table");
    assert_eq!(
        get_primary_keys(&pool, "main", "ddl_users")
            .await
            .expect("created table pk"),
        vec!["id".to_string()]
    );

    add_column(
        &pool,
        "main",
        "ddl_users",
        &AddColumnRequest {
            name: "email".to_string(),
            column_type: "TEXT".to_string(),
            nullable: true,
            default_value: None,
            extra: "ON UPDATE CURRENT_TIMESTAMP".to_string(),
            comment: "ignored".to_string(),
            after_column: Some("name".to_string()),
        },
    )
    .await
    .expect("add column");
    let cols = get_table_structure(&pool, "main", "ddl_users")
        .await
        .expect("columns after add");
    assert!(cols.iter().any(|column| column.name == "email"));

    drop_column(&pool, "main", "ddl_users", "age")
        .await
        .expect("drop column");
    let cols = get_table_structure(&pool, "main", "ddl_users")
        .await
        .expect("columns after drop");
    assert!(!cols.iter().any(|column| column.name == "age"));

    rename_table(&pool, "main", "ddl_users", "ddl_people")
        .await
        .expect("rename table");
    truncate_table(&pool, "main", "ddl_people")
        .await
        .expect("truncate table");
    drop_table(&pool, "main", "ddl_people")
        .await
        .expect("drop table");

    let mut bad_request = request.clone();
    bad_request.table_name = "bad_defaults".to_string();
    bad_request.columns[1].default_value = Some("1; DROP TABLE users".to_string());
    let err = create_table(&pool, "main", &bad_request)
        .await
        .expect_err("unsafe default rejected");
    assert_eq!(err, "SQLite 默认值包含非法字符");

    let err = drop_table(&pool, "main", "adult_users")
        .await
        .expect_err("table operation on view rejected");
    assert_eq!(err, "SQLite 视图不支持该表操作");

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_run_sql_returns_select_rows_and_columns() {
    let (pool, path) = test_pool_with_schema().await;

    let result = run_sql_on_pool(&pool, "SELECT id, name FROM users ORDER BY id", false)
        .await
        .expect("run select");

    assert_eq!(result.result_type, "select");
    assert_eq!(
        result.columns.as_deref(),
        Some(&["id".to_string(), "name".to_string()][..])
    );
    assert_eq!(result.rows.as_ref().expect("rows").len(), 2);
    assert_eq!(result.affected_rows, None);

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_run_sql_returns_affected_rows_for_modify_statement() {
    let (pool, path) = test_pool_with_schema().await;

    let result = run_sql_on_pool(
        &pool,
        "INSERT INTO users (id, name) VALUES (3, 'Cara')",
        false,
    )
    .await
    .expect("run insert");

    assert_eq!(result.result_type, "modify");
    assert_eq!(result.columns, None);
    assert_eq!(result.rows, None);
    assert_eq!(result.affected_rows, Some(1));

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_run_sql_counts_rows_only_for_statements_that_modify_rows() {
    let (pool, path) = test_pool_with_schema().await;
    let expected = [
        ("CREATE TABLE parents (id INTEGER PRIMARY KEY)", 0),
        (
            "CREATE TABLE children (id INTEGER REFERENCES parents (id) ON DELETE CASCADE)",
            0,
        ),
        ("CREATE TABLE log (id INTEGER)", 0),
        ("CREATE VIEW parent_view AS SELECT id FROM parents", 0),
        ("INSERT INTO parents VALUES (1), (2), (3)", 3),
        ("CREATE TABLE scratch (id INTEGER)", 0),
        ("DROP TABLE scratch", 0),
        ("CREATE TABLE copied AS SELECT * FROM parents", 0),
        ("ALTER TABLE copied ADD COLUMN note TEXT", 0),
        ("PRAGMA foreign_keys = ON", 0),
        ("BEGIN", 0),
        ("INSERT INTO children VALUES (1), (1), (2)", 3),
        ("COMMIT", 0),
        (
            "CREATE TRIGGER parents_ad AFTER DELETE ON parents
             BEGIN INSERT INTO log VALUES (OLD.id), (OLD.id); END",
            0,
        ),
        // 触发器和外键级联的改动不计入。
        ("-- 注释\n/* DROP */ DELETE FROM parents WHERE id = 1", 1),
        ("DELETE FROM parents WHERE id = 100", 0),
        (
            "WITH ids (id) AS (VALUES (2), (3)) UPDATE copied SET note = 'x' WHERE id IN ids",
            2,
        ),
        ("REPLACE INTO parents VALUES (3)", 1),
        (
            "CREATE TRIGGER parent_view_ii INSTEAD OF INSERT ON parent_view
             BEGIN INSERT INTO parents VALUES (NEW.id); END",
            0,
        ),
        ("INSERT INTO parent_view VALUES (9)", 0),
        // 启用外键时，删除父表会先隐式删除其中的行。
        ("DELETE FROM children", 1),
        ("DROP TABLE parents", 0),
    ];
    let statements = expected.map(|(sql, _)| sql);
    let (script, results) = test_support::script(None, &statements, false);
    let outcome = sql::run_script(&pool, script, &TableQueryCancellation::default())
        .await
        .unwrap();
    assert_eq!(outcome.error, None);
    let results = results.lock();
    assert_eq!(results.len(), expected.len());
    for (result, (sql, affected)) in results.iter().zip(expected) {
        assert_eq!(result.affected_rows, Some(affected), "{sql}");
        let message = format!("影响 {affected} 行");
        assert!(
            result.message.contains(&message),
            "{sql}: {}",
            result.message
        );
    }

    drop(pool);
    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_run_sql_enforces_read_only_sql_allowlist() {
    let (pool, path) = test_pool_with_schema().await;

    let pragma = run_sql_on_pool(&pool, "PRAGMA table_info(users)", true)
        .await
        .expect("readonly pragma");
    assert_eq!(pragma.result_type, "select");

    let err = run_sql_on_pool(
        &pool,
        "INSERT INTO users (id, name) VALUES (4, 'Dora')",
        true,
    )
    .await
    .expect_err("readonly insert rejected");
    assert!(err.contains("只读模式"));

    let count = "/* 说明 */ -- 总数\nSELECT COUNT(*) FROM users";
    let before = run_sql_on_pool(&pool, count, true)
        .await
        .expect("readonly query after comments");
    for sql in [
        "-- SELECT\nDELETE FROM users",
        // 注释里的括号和 SELECT 不能冒充主语句，去掉注释后这是一条 DELETE。
        "WITH x AS (SELECT 1 /* ) SELECT */) DELETE FROM users",
    ] {
        let err = run_sql_on_pool(&pool, sql, true)
            .await
            .expect_err("readonly delete rejected");
        assert!(err.contains("只读模式"), "{sql}: {err}");
    }
    let after = run_sql_on_pool(&pool, count, true).await.unwrap();
    assert_eq!(after.rows, before.rows);

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_run_sql_rejects_select_results_over_row_limit() {
    let (pool, path) = test_pool_with_schema().await;

    let err = run_sql_on_pool(
        &pool,
        "WITH RECURSIVE cnt(x) AS (
                SELECT 1
                UNION ALL
                SELECT x + 1 FROM cnt WHERE x < 100001
            )
            SELECT x FROM cnt",
        false,
    )
    .await
    .expect_err("row limit exceeded");

    assert_eq!(
        err,
        "查询结果超过最大行数 100000，请限制返回行数或缩小范围后重试"
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_run_sql_rejects_select_results_over_byte_limit() {
    let (pool, path) = test_pool_with_schema().await;

    let err = run_sql_on_pool(&pool, "SELECT hex(zeroblob(16777217)) AS payload", false)
        .await
        .expect_err("byte limit exceeded");

    assert_eq!(
        err,
        crate::db_ws::db::result_budget::result_bytes_exceeded()
    );

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_completion_metadata_lists_databases_only_without_selection() {
    let (pool, path) = test_pool_with_schema().await;

    let metadata = get_sql_completion_metadata(&pool, None)
        .await
        .expect("completion metadata");

    assert_eq!(metadata.databases, vec!["main"]);
    assert!(metadata.tables.is_empty());
    assert!(metadata.columns.is_empty());

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_completion_metadata_uses_batch_schema_query_for_tables_and_columns() {
    let (pool, path) = test_pool_with_schema().await;

    let metadata = get_sql_completion_metadata(&pool, Some("main".to_string()))
        .await
        .expect("completion metadata");

    assert_eq!(metadata.databases, vec!["main"]);
    assert!(metadata.tables.iter().any(|table| table.name == "users"));
    assert!(metadata
        .tables
        .iter()
        .any(|table| table.name == "adult_users"));
    assert!(metadata.columns.iter().any(|column| {
        column.table == "users"
            && column.name == "name"
            && column.data_type.as_deref() == Some("TEXT")
    }));

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_session_info_maps_local_connection_fields() {
    let (pool, path) = test_pool_with_schema().await;

    let info = get_session_info(&pool, None, None, true)
        .await
        .expect("session info");

    assert!(!info.version.is_empty());
    assert_eq!(info.hostname, "local");
    assert!(info.server_read_only);
    assert_eq!(info.max_execution_time_ms, 0);
    assert_eq!(info.time_zone, "local");
    assert_eq!(info.database.as_deref(), Some("main"));
    assert_eq!(info.connection_id, 0);
    assert!(!info.grant_write_capable);

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn sqlite_explain_uses_query_plan_and_rejects_analyze() {
    let (pool, path) = test_pool_with_schema().await;

    let result = explain_sql_on_pool(
        &pool,
        "SELECT * FROM users WHERE id = 1",
        false,
        Instant::now(),
    )
    .await
    .expect("explain query plan");

    assert_eq!(result.result_type, "select");
    assert_eq!(
        result.columns.as_deref(),
        Some(
            &[
                "id".to_string(),
                "parent".to_string(),
                "notused".to_string(),
                "detail".to_string(),
            ][..]
        )
    );
    assert!(result.rows.as_ref().is_some_and(|rows| !rows.is_empty()));

    let err = explain_sql_on_pool(
        &pool,
        "SELECT * FROM users WHERE id = 1",
        true,
        Instant::now(),
    )
    .await
    .expect_err("analyze rejected");
    assert_eq!(err, "SQLite 暂不支持 EXPLAIN ANALYZE");

    let _ = fs::remove_file(path);
}

#[tokio::test]
async fn infinity_differs_from_null_and_survives_editing_and_locating() {
    let (pool, path) = test_pool_with_schema().await;
    sqlite_batch_test_seed(
        &pool,
        "CREATE TABLE floats (id REAL PRIMARY KEY, n NUMERIC, i INTEGER, x TEXT);
         INSERT INTO floats VALUES (9e999, -9e999, 9e999, '9e999'), (-9e999, NULL, 1, '-9e999'), (1, 2.5, 2, 'Inf');
         CREATE TABLE strict_floats (id REAL PRIMARY KEY) STRICT;",
    )
    .await;
    let types = "SELECT id, typeof(id), typeof(n), typeof(i), typeof(x), x FROM floats ORDER BY id";
    let shown = json!([
        ["-9e999", null, 1, "-9e999"],
        [1.0, 2.5, 2, "Inf"],
        ["9e999", "-9e999", "9e999", "9e999"],
    ]);
    let editor = run_sql_on_pool(&pool, "SELECT * FROM floats ORDER BY id", true).await;
    assert_eq!(json!(editor.unwrap().rows), shown);
    let row = |values: &[(&str, &str)]| -> HashMap<String, JsonValue> {
        values
            .iter()
            .map(|(name, value)| (name.to_string(), json!(value)))
            .collect()
    };

    // 作为定位键，并把显示内容原样写回：数值列得到无穷大，文本列仍是文本。
    let full = query_full_rows(
        &pool,
        "main",
        "floats",
        "id",
        vec![json!("9e999"), json!("-9e999")],
    );
    assert_eq!(json!(full.await.unwrap().rows), json!([shown[2], shown[0]]));
    let updated = update_row(
        &pool,
        "main",
        "floats",
        row(&[("id", "-9e999")]),
        row(&[("n", "9e999"), ("x", "9e999")]),
    );
    assert_eq!(updated.await, Ok(1));
    let batch = [("9e999", "-9e999"), ("-9e999", "-9e999")]
        .map(|(id, value)| SqliteRowUpdate {
            primary_keys: row(&[("id", id)]),
            updates: row(&[("n", value), ("x", value)]),
        })
        .to_vec();
    assert_eq!(
        batch_update_rows(&pool, "main", "floats", batch).await,
        Ok(2)
    );
    assert_eq!(
        json!(sqlite_batch_test_rows(&pool, types).await),
        json!([
            ["-9e999", "real", "real", "integer", "text", "-9e999"],
            [1.0, "real", "real", "integer", "text", "Inf"],
            ["9e999", "real", "real", "real", "text", "-9e999"],
        ])
    );

    let deleted = delete_rows(&pool, "main", "floats", vec![row(&[("id", "9e999")])]);
    assert_eq!(deleted.await, Ok(1));
    let inserted = insert_row(
        &pool,
        "main",
        "floats",
        row(&[("id", "9e999"), ("x", "9e999")]),
    );
    assert_eq!(inserted.await, Ok(1));
    // 前端生成的 INSERT 与 UPDATE 把显示内容写成文本字面量。
    for sql in [
        r#"INSERT INTO "strict_floats" ("id") VALUES ('9e999'), ('-9e999')"#,
        r#"UPDATE "main"."floats" SET "n" = '-9e999', "x" = '-9e999' WHERE "id" = '9e999'"#,
    ] {
        let result = run_sql_on_pool(&pool, sql, false).await.unwrap();
        assert!(result.affected_rows >= Some(1), "{sql}");
    }
    let counts = "SELECT (SELECT count(*) FROM strict_floats WHERE id IN (9e999, -9e999)),
        (SELECT count(*) FROM floats WHERE id = 9e999 AND n = -9e999 AND x = '-9e999')";
    assert_eq!(
        sqlite_batch_test_rows(&pool, counts).await,
        [[json!(2), json!(1)]]
    );

    drop(pool);
    let _ = fs::remove_file(path);
}

#[test]
fn sqlite_value_to_json_preserves_large_integers_and_binary_display() {
    assert_eq!(
        sqlite_value_to_json((&SqliteValue::Integer(9_007_199_254_740_992)).into()),
        JsonValue::String("9007199254740992".to_string())
    );
    assert_eq!(
        sqlite_value_to_json((&SqliteValue::Blob(vec![1, 2, 3, 4])).into()),
        JsonValue::String("[binary 4 bytes]".to_string())
    );
}

#[test]
fn index_keys_are_split_outside_quotes_comments_and_parentheses() {
    let sql =
        "CREATE INDEX \"i(\" ON [t,(] (a, max(b, ')') DESC, [c,d] COLLATE nocase /* , ) */ ASC,\n\
               lower(e) -- 备注 ,\n) WHERE a IN (1, 2)";
    let keys = metadata::index_key_definitions(sql);
    let stripped: Vec<&str> = keys
        .iter()
        .zip([false, true, false, false])
        .map(|(key, descending)| metadata::strip_key_order(key, descending))
        .collect();
    assert_eq!(
        stripped,
        ["a", "max(b, ')')", "[c,d] COLLATE nocase", "lower(e)"]
    );
    // `desc` 是列名而不是排序方向。
    for (key, descending, expected) in [
        ("desc", false, "desc"),
        ("desc DESC", true, "desc"),
        ("a || desc", false, "a || desc"),
    ] {
        assert_eq!(metadata::strip_key_order(key, descending), expected);
    }
}

#[test]
fn index_predicate_ignores_quotes_comments_and_parentheses() {
    for (sql, expected) in [
        ("CREATE INDEX i ON t (a)", None),
        ("CREATE INDEX i ON t (a) WHERE a > 0", Some("a > 0")),
        ("create index i on t(a)where(a) ", Some("(a)")),
        (
            "CREATE INDEX \"x \"\" where\" ON [t where] (`where`, '(') WHERE a = 'where'",
            Some("a = 'where'"),
        ),
        (
            "CREATE INDEX i ON t (a /* ) where */) -- where\n WHERE 列 IS NULL -- 备注",
            Some("列 IS NULL -- 备注"),
        ),
        (
            "CREATE INDEX nowhere ON where_t (CASE WHEN a THEN b END)",
            None,
        ),
    ] {
        assert_eq!(metadata::parse_index_predicate(sql), expected, "{sql}");
    }
}

#[test]
fn default_expressions_are_not_quoted_as_text() {
    for expression in [
        "(strftime('%s','now'))",
        "(1+1)",
        "((1) + (2))",
        "(')' || \"a)\" || [b)] || 'it''s')",
        "x'01'",
        "X'aBcD'",
        "x''",
        "'guest'",
        "'it''s'",
        "''",
        "NULL",
        "true",
        "CURRENT_TIMESTAMP",
        "-1.5",
    ] {
        assert_eq!(sqlite_default_sql(expression).unwrap(), expression);
    }
    for call in ["datetime('now')", "json_array(1, ')')", "random()"] {
        assert_eq!(sqlite_default_sql(call).unwrap(), format!("({call})"));
    }
    for text in [
        "guest",
        "it's",
        "x'0'",
        "x'0g'",
        "x01",
        "'x",
        "'a' b",
        "(1) CHECK (0)",
        "(1), evil (2)",
        "(1",
        "(1))",
        "(')",
        "foo (bar)",
        "f(x) y",
        "f(",
        "1(a)",
        "你好",
    ] {
        assert_eq!(
            sqlite_default_sql(text).unwrap(),
            format!("'{}'", text.replace('\'', "''"))
        );
    }
    for rejected in [
        "(1); DROP TABLE t",
        "(1) -- x",
        "(/* x */ 1)",
        "x'01';",
        "f(1--1)",
    ] {
        assert_eq!(
            sqlite_default_sql(rejected).unwrap_err(),
            "SQLite 默认值包含非法字符"
        );
    }
}

#[test]
fn infinity_and_nan_defaults_are_text_while_numbers_stay_numeric() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    for (default, stored) in [
        ("inf", "'inf'"),
        ("nan", "'nan'"),
        ("infinity", "'infinity'"),
        ("-inf", "'-inf'"),
        ("+Infinity", "'+Infinity'"),
        ("NaN", "'NaN'"),
        ("1.5", "1.5"),
        ("-3", "-3"),
        ("+5", "5"),
        ("1e5", "100000.0"),
        (".5", "0.5"),
    ] {
        // BLOB 列不转换类型，能区分写入的是文本还是数字。
        let request = CreateTableRequest {
            table_name: "defaults".to_string(),
            columns: vec![CreateTableColumnDef {
                name: "value".to_string(),
                column_type: "BLOB".to_string(),
                nullable: true,
                default_value: Some(default.to_string()),
                extra: String::new(),
                comment: String::new(),
            }],
            primary_keys: Vec::new(),
            engine: String::new(),
            order_by: None,
            comment: String::new(),
        };
        conn.execute_batch("DROP TABLE IF EXISTS defaults").unwrap();
        conn.execute_batch(&build_create_table_sql("main", &request).unwrap())
            .unwrap_or_else(|error| panic!("{default}: {error}"));
        conn.execute("INSERT INTO defaults DEFAULT VALUES", [])
            .unwrap();
        let actual: String = conn
            .query_row("SELECT quote(value) FROM defaults", [], |row| row.get(0))
            .unwrap();
        assert_eq!(actual, stored, "{default}");
    }
}

#[tokio::test]
async fn expression_defaults_take_effect_in_new_tables_and_columns() {
    let (pool, path) = test_pool_with_schema().await;
    let observer = rusqlite::Connection::open(&path).unwrap();
    let column = |name: &str, column_type: &str, default: &str| CreateTableColumnDef {
        name: name.to_string(),
        column_type: column_type.to_string(),
        nullable: true,
        default_value: Some(default.to_string()),
        extra: String::new(),
        comment: String::new(),
    };
    let request = CreateTableRequest {
        table_name: "defaults".to_string(),
        columns: vec![
            column("created", "INTEGER", "(strftime('%s','now'))"),
            column("day", "TEXT", "date('now')"),
            column("two", "INTEGER", "(1+1)"),
            column("raw", "BLOB", "x'01'"),
            column("name", "TEXT", "f(x) y"),
        ],
        primary_keys: Vec::new(),
        engine: String::new(),
        order_by: None,
        comment: String::new(),
    };
    create_table(&pool, "main", &request).await.unwrap();
    observer
        .execute("INSERT INTO defaults DEFAULT VALUES", [])
        .unwrap();
    let matched: bool = observer
        .query_row(
            "SELECT abs(created - strftime('%s','now')) < 60 AND day LIKE '____-__-__'
                AND two = 2 AND typeof(raw) = 'blob' AND raw = x'01' AND name = 'f(x) y'
             FROM defaults",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(matched);

    let add = |name: &str, default: &str| AddColumnRequest {
        name: name.to_string(),
        column_type: "BLOB".to_string(),
        nullable: true,
        default_value: Some(default.to_string()),
        extra: String::new(),
        comment: String::new(),
        after_column: None,
    };
    add_column(&pool, "main", "defaults", &add("tag", "x'0aff'"))
        .await
        .unwrap();
    let tag: Vec<u8> = observer
        .query_row("SELECT tag FROM defaults", [], |row| row.get(0))
        .unwrap();
    assert_eq!(tag, [0x0a, 0xff]);

    // 表中已有数据时 SQLite 不接受非常量默认值，应报出原始错误且不新增列。
    for default in ["(strftime('%s','now'))", "datetime('now')"] {
        let error = add_column(&pool, "main", "defaults", &add("later", default))
            .await
            .unwrap_err();
        assert!(
            error.contains("Cannot add a column with non-constant default"),
            "{error}"
        );
    }
    let columns = get_table_structure(&pool, "main", "defaults")
        .await
        .unwrap();
    assert!(columns.iter().all(|column| column.name != "later"));
    drop(pool);
    let _ = fs::remove_file(path);
}

/// 前端 `useInsertStatementOutput` 用这个条件区分 BLOB 的占位内容和同样内容的文本。
#[tokio::test]
async fn blobs_in_text_columns_can_be_told_from_the_same_text() {
    let pool = SqliteConfig::new(":memory:")
        .builder(Runtime::Tokio1)
        .unwrap()
        .max_size(1)
        .build()
        .unwrap();
    let conn = pool.get().await.unwrap();
    conn.interact(|conn| {
        conn.execute_batch(
            "CREATE TABLE notes (a TEXT, b TEXT);
             INSERT INTO notes VALUES (x'00FF01', '[binary 3 bytes]');",
        )
    })
    .await
    .unwrap()
    .unwrap();
    drop(conn);

    let cancellation = TableQueryCancellation::default();
    let request = TableDataRequest {
        database: "main".to_string(),
        table: "notes".to_string(),
        page: 1,
        page_size: 10,
        ..TableDataRequest::default()
    };
    let shown = query_table_data(&pool, &request, &cancellation)
        .await
        .unwrap();
    assert_eq!(shown.rows, [vec![json!("[binary 3 bytes]"); 2]]);
    for (condition, blobs) in [
        (r#"typeof("a") = 'blob' AND length("a") IN (2, 3)"#, 1),
        (r#"typeof("a") = 'blob' AND length("a") IN (2)"#, 0),
        (r#"typeof("b") = 'blob' AND length("b") IN (3)"#, 0),
    ] {
        let count = query_table_count(
            &pool,
            "main",
            "notes",
            Some(condition.to_string()),
            &cancellation,
        );
        assert_eq!(count.await, Ok(blobs), "{condition}");
    }
}

#[tokio::test]
async fn invalid_utf8_text_shows_a_placeholder_that_cannot_be_written_back() {
    let (pool, path) = test_pool_with_schema().await;
    let observer = rusqlite::Connection::open(&path).unwrap();
    observer
        .execute_batch(
            "CREATE TABLE texts (id TEXT PRIMARY KEY, note TEXT);
             INSERT INTO texts VALUES
                ('a', CAST(x'ff' AS TEXT)), ('b', '正常'), (CAST(x'c3' AS TEXT), 'c');",
        )
        .unwrap();
    let bytes = || {
        observer
            .query_row(
                "SELECT group_concat(hex(id) || ':' || hex(note), ' ') FROM
                 (SELECT * FROM texts ORDER BY rowid)",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
    };
    let original = bytes();
    assert_eq!(original, "61:FF 62:E6ADA3E5B8B8 C3:63");

    let placeholder = "[非 UTF-8 文本 1 字节]";
    let expected = [
        [json!("a"), json!(placeholder)],
        [json!("b"), json!("正常")],
        [json!(placeholder), json!("c")],
    ];
    let request = TableDataRequest {
        database: "main".into(),
        table: "texts".into(),
        page: 1,
        page_size: 50,
        ..Default::default()
    };
    let page = query_table_data(&pool, &request, &TableQueryCancellation::default()).await;
    assert_eq!(page.unwrap().rows, expected);
    let editor = run_sql_on_pool(&pool, "SELECT * FROM texts", false).await;
    assert_eq!(editor.unwrap().rows.unwrap(), expected);
    let key = |id: &str| HashMap::from([("id".to_string(), json!(id))]);
    let full = query_full_rows_by_primary_keys(&pool, "main", "texts", vec![key("a")]).await;
    assert_eq!(full.unwrap().rows, expected[..1]);

    let note = |value: &str| HashMap::from([("note".to_string(), json!(value))]);
    let edited = format!("{placeholder}!");
    let update = |primary_keys, updates| SqliteRowUpdate {
        primary_keys,
        updates,
    };
    for error in [
        insert_row(&pool, "main", "texts", {
            let mut row = key("d");
            row.extend(note(placeholder));
            row
        })
        .await,
        update_row(&pool, "main", "texts", key("b"), note(&edited)).await,
        update_row(&pool, "main", "texts", key(placeholder), note("x")).await,
        batch_update_rows(
            &pool,
            "main",
            "texts",
            vec![
                update(key("a"), note("x")),
                update(key("b"), note(placeholder)),
            ],
        )
        .await,
        delete_rows(&pool, "main", "texts", vec![key("a"), key(placeholder)]).await,
        query_full_rows_by_primary_keys(&pool, "main", "texts", vec![key(placeholder)])
            .await
            .map(|rows| rows.total),
    ] {
        let error = error.unwrap_err();
        assert!(error.contains("占位符"), "{error}");
    }
    assert_eq!(bytes(), original);

    // 明确改成新内容，以及写入只是相似的文本，都不受影响。
    let similar = "[非 UTF-8 文本 若干 字节]";
    for value in ["新内容", similar] {
        assert_eq!(
            update_row(&pool, "main", "texts", key("a"), note(value)).await,
            Ok(1)
        );
    }
    let saved: String = observer
        .query_row("SELECT note FROM texts WHERE id = 'a'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(saved, similar);
    drop(pool);
    let _ = fs::remove_file(path);
}
