use super::adapter::{DatabaseAdapter, DatabaseCharset};
use super::clickhouse::ClickHousePoolHandle;
use super::connection::DatabasePoolHandle;
use super::postgres::{PostgresCancelTls, PostgresPoolHandle};
use super::sqlite::SqlitePoolHandle;
use super::sqlserver::build_sqlserver_pool;
use crate::db_ws::models::types::{
    ConnectionConfig, CreateTableColumnDef, CreateTableRequest, DatabaseType,
};
use std::sync::{Arc, Mutex};

const CHARSET: DatabaseCharset<'static> = DatabaseCharset {
    character_set: "utf8mb4",
    collation: "utf8mb4_unicode_ci",
};

fn postgres_adapter(url: &str) -> Box<dyn DatabaseAdapter> {
    let mut config = deadpool_postgres::Config::new();
    config.url = Some(url.to_string());
    let pool = config
        .create_pool(
            Some(deadpool_postgres::Runtime::Tokio1),
            tokio_postgres::NoTls,
        )
        .unwrap();
    DatabasePoolHandle::Postgres(PostgresPoolHandle {
        pool,
        cancel_tls: PostgresCancelTls::NoTls,
    })
    .into_adapter()
}

fn mysql_adapter(url: &str) -> (mysql_async::Pool, Box<dyn DatabaseAdapter>) {
    let pool = mysql_async::Pool::new(mysql_async::Opts::from_url(url).unwrap());
    (pool.clone(), DatabasePoolHandle::MySql(pool).into_adapter())
}

fn sqlite_adapter() -> Box<dyn DatabaseAdapter> {
    let mut config = deadpool_sqlite::Config::new(":memory:");
    config.pool = Some(deadpool_sqlite::PoolConfig::new(1));
    let pool = config
        .create_pool(deadpool_sqlite::Runtime::Tokio1)
        .unwrap();
    DatabasePoolHandle::Sqlite(SqlitePoolHandle { pool }).into_adapter()
}

fn clickhouse_adapter(client: clickhouse_rs::Client) -> Box<dyn DatabaseAdapter> {
    DatabasePoolHandle::ClickHouse(ClickHousePoolHandle {
        client: Arc::new(client),
    })
    .into_adapter()
}

/// 五种引擎的适配器；连接池均为惰性创建，不发起网络连接。
fn offline_adapters() -> Vec<(DatabaseType, Box<dyn DatabaseAdapter>)> {
    let config: ConnectionConfig = serde_json::from_value(serde_json::json!({
        "database_type": "sqlserver",
        "name": "t",
        "host": "127.0.0.1",
        "port": 1433,
        "username": "u",
    }))
    .unwrap();
    let sqlserver = build_sqlserver_pool("127.0.0.1", 1433, &config).unwrap();
    vec![
        (
            DatabaseType::MySql,
            mysql_adapter("mysql://u@127.0.0.1:1/").1,
        ),
        (
            DatabaseType::Postgres,
            postgres_adapter("postgres://u@127.0.0.1:1/db"),
        ),
        (DatabaseType::Sqlite, sqlite_adapter()),
        (
            DatabaseType::SqlServer,
            DatabasePoolHandle::SqlServer(sqlserver).into_adapter(),
        ),
        (
            DatabaseType::ClickHouse,
            clickhouse_adapter(clickhouse_rs::Client::default()),
        ),
    ]
}

fn request(table: &str, column_type: &str, engine: &str) -> CreateTableRequest {
    CreateTableRequest {
        table_name: table.into(),
        columns: vec![CreateTableColumnDef {
            name: "id".into(),
            column_type: column_type.into(),
            nullable: false,
            default_value: None,
            extra: String::new(),
            comment: String::new(),
        }],
        primary_keys: vec!["id".into()],
        engine: engine.into(),
        order_by: None,
        comment: String::new(),
    }
}

#[tokio::test]
async fn into_adapter_keeps_engine_and_builds_its_rename_dialect() {
    let expected = [
        "ALTER TABLE `app`.`old` RENAME TO `app`.`new`",
        r#"ALTER TABLE "app"."old" RENAME TO "new""#,
        r#"ALTER TABLE "app"."old" RENAME TO "new""#,
        "EXEC sp_rename N'[app].[old]', N'new'",
        "RENAME TABLE `app`.`old` TO `app`.`new`",
    ];
    for ((database_type, adapter), expected) in offline_adapters().into_iter().zip(expected) {
        assert_eq!(adapter.database_type(), database_type);
        assert_eq!(
            adapter.table_properties_sqls("app", "old", "new", None),
            Ok(vec![expected.to_string()])
        );
        assert_eq!(
            adapter.table_properties_sqls("app", "same", "same", None),
            Ok(vec![])
        );
        assert_eq!(
            adapter.table_properties_sqls("app", "old", " ", None),
            Err("表名不能为空".to_string())
        );
    }
}

#[tokio::test]
async fn table_properties_apply_engine_change_after_rename_only_on_mysql() {
    let (_, mysql) = mysql_adapter("mysql://u@127.0.0.1:1/");
    assert_eq!(
        mysql.table_properties_sqls("app", "old", "new", Some("MyISAM")),
        Ok(vec![
            "ALTER TABLE `app`.`old` RENAME TO `app`.`new`".to_string(),
            "ALTER TABLE `app`.`new` ENGINE = MyISAM".to_string(),
        ])
    );
}

/// 不支持的操作必须在访问数据库之前返回该引擎原有的提示。
#[tokio::test]
async fn unsupported_operations_are_rejected_with_engine_specific_messages() {
    let engine_errors = [
        None,
        Some("PostgreSQL 不支持修改存储引擎"),
        Some("SQLite 暂不支持该写操作"),
        Some("SQL Server 暂不支持该写操作"),
        Some(
            "ClickHouse 暂不支持通过表结构面板修改表引擎，请使用 SQL 编辑器执行明确的 ALTER TABLE",
        ),
    ];
    let charset_errors = [
        None,
        Some("PostgreSQL schema 不支持修改字符集/排序规则，请通过数据库（cluster）级别配置"),
        Some("SQLite 暂不支持该写操作"),
        Some("SQL Server 暂不支持修改数据库字符集/排序规则"),
        Some("ClickHouse 不支持修改数据库字符集/排序规则"),
    ];
    for (((database_type, adapter), engine_error), charset_error) in offline_adapters()
        .into_iter()
        .zip(engine_errors)
        .zip(charset_errors)
    {
        if let Some(message) = engine_error {
            assert_eq!(
                adapter.alter_table_engine("app", "t", "InnoDB").await,
                Err(message.to_string())
            );
            assert_eq!(
                adapter.table_properties_sqls("app", "t", "t", Some("InnoDB")),
                Err(message.to_string())
            );
        }
        if let Some(message) = charset_error {
            assert_eq!(
                adapter.alter_database_charset("app", CHARSET).await,
                Err(message.to_string())
            );
        }
        if database_type == DatabaseType::Sqlite {
            let unsupported = Err("SQLite 暂不支持该写操作".to_string());
            assert_eq!(adapter.create_database("x", CHARSET).await, unsupported);
            assert_eq!(adapter.drop_database("x").await, unsupported);
            assert_eq!(
                adapter.rename_database("x", "y", CHARSET, &|_| ()).await,
                unsupported
            );
        }
    }
}

/// 名称校验先于建立连接：这里的地址都不可达，返回的仍应是校验错误。
#[tokio::test]
async fn system_databases_are_protected_before_connecting() {
    let system = [
        "mysql",
        "information_schema",
        "",
        "INFORMATION_SCHEMA",
        "system",
    ];
    for ((database_type, adapter), database) in offline_adapters().into_iter().zip(system) {
        if database_type == DatabaseType::Sqlite {
            continue;
        }
        let error = adapter.drop_database(database).await.unwrap_err();
        assert!(
            error.contains(database) && error.contains("系统"),
            "{error}"
        );
    }
}

/// 建表 -> 重命名 -> 清空 -> 删除，并用重复操作确认每一步确实生效。
async fn assert_table_lifecycle(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    request: CreateTableRequest,
) {
    let table = request.table_name.as_str();
    adapter.create_table(database, &request).await.unwrap();
    assert!(adapter.create_table(database, &request).await.is_err());
    adapter
        .rename_table(database, table, "renamed`\"x")
        .await
        .unwrap();
    assert!(adapter.truncate_table(database, table).await.is_err());
    adapter
        .truncate_table(database, "renamed`\"x")
        .await
        .unwrap();
    adapter.drop_table(database, "renamed`\"x").await.unwrap();
    assert!(adapter.drop_table(database, "renamed`\"x").await.is_err());
}

#[tokio::test]
async fn sqlite_table_lifecycle() {
    let adapter = sqlite_adapter();
    assert_table_lifecycle(adapter.as_ref(), "main", request("items", "INTEGER", "")).await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_ddl_reports_each_committed_rename_step() {
    use mysql_async::prelude::*;
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let (pool, adapter) = mysql_adapter(&url);
    let [source, target, blocked] =
        ["source", "target", "blocked"].map(|name| format!("adapter_ddl_{name}"));
    let committed = Mutex::new(Vec::new());
    let on_committed = |database: &str| committed.lock().unwrap().push(database.to_string());

    adapter.create_database(&source, CHARSET).await.unwrap();
    adapter
        .alter_database_charset(&source, CHARSET)
        .await
        .unwrap();
    assert_table_lifecycle(
        adapter.as_ref(),
        &source,
        request("items", "bigint", "InnoDB"),
    )
    .await;
    adapter
        .create_table(&source, &request("items", "bigint", "InnoDB"))
        .await
        .unwrap();
    adapter
        .alter_table_engine(&source, "items", "MyISAM")
        .await
        .unwrap();

    adapter
        .rename_database(&source, &target, CHARSET, &on_committed)
        .await
        .unwrap();
    assert_eq!(
        std::mem::take(&mut *committed.lock().unwrap()),
        [target.as_str(), source.as_str(), target.as_str()]
    );

    // 目标库已存在：第一步就失败，没有任何变更需要上报。
    assert!(adapter
        .rename_database(&target, &target, CHARSET, &on_committed)
        .await
        .is_err());
    assert!(committed.lock().unwrap().is_empty());

    // 视图不能跨库迁移：新库已创建但迁移失败，只上报新库。
    let mut conn = pool.get_conn().await.unwrap();
    conn.query_drop(format!("CREATE VIEW {target}.v AS SELECT 1"))
        .await
        .unwrap();
    let error = adapter
        .rename_database(&target, &blocked, CHARSET, &on_committed)
        .await
        .unwrap_err();
    assert!(error.contains("迁移 2 张表失败"), "{error}");
    assert_eq!(*committed.lock().unwrap(), [blocked.as_str()]);

    adapter.drop_database(&target).await.unwrap();
    adapter.drop_database(&blocked).await.unwrap();
    assert!(adapter.drop_database(&source).await.is_err());
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_ddl() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let adapter = postgres_adapter(&url);
    adapter.create_database("ddl_a", CHARSET).await.unwrap();
    adapter
        .rename_database("ddl_a", "ddl_b", CHARSET, &|_| ())
        .await
        .unwrap();
    assert_table_lifecycle(adapter.as_ref(), "ddl_b", request("items", "bigint", "")).await;
    adapter.drop_database("ddl_b").await.unwrap();
    assert!(adapter.drop_database("ddl_b").await.is_err());
}

#[tokio::test]
#[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
async fn clickhouse_live_ddl() {
    let client = clickhouse_rs::Client::default()
        .with_url(std::env::var("CLICKHOUSE_URL").expect("isolated ClickHouse URL"))
        .with_user(std::env::var("CLICKHOUSE_USER").unwrap_or_else(|_| "default".into()))
        .with_password(std::env::var("CLICKHOUSE_PASSWORD").unwrap_or_default());
    let adapter = clickhouse_adapter(client);
    adapter.create_database("ddl_a", CHARSET).await.unwrap();
    adapter
        .rename_database("ddl_a", "ddl_b", CHARSET, &|_| ())
        .await
        .unwrap();
    assert_table_lifecycle(adapter.as_ref(), "ddl_b", request("items", "UInt64", "")).await;
    adapter.drop_database("ddl_b").await.unwrap();
    assert!(adapter.drop_database("ddl_b").await.is_err());
}
