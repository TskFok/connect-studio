use super::adapter::{DatabaseAdapter, DatabaseCharset};
use super::clickhouse::ClickHousePoolHandle;
use super::connection::DatabasePoolHandle;
use super::postgres::{PostgresCancelTls, PostgresPoolHandle};
use super::sqlite::SqlitePoolHandle;
use super::sqlserver::build_sqlserver_pool;
use crate::db_ws::models::types::{
    AddColumnRequest, AlterColumnPlacement, AlterColumnRequest, ConnectionConfig,
    CreateTableColumnDef, CreateTableRequest, DatabaseType,
};
use std::sync::{Arc, Mutex};

const CHARSET: DatabaseCharset<'static> = DatabaseCharset {
    character_set: "utf8mb4",
    collation: "utf8mb4_unicode_ci",
};

fn postgres_pool(url: &str, max_size: usize) -> deadpool_postgres::Pool {
    let mut config = deadpool_postgres::Config::new();
    config.url = Some(url.to_string());
    config.pool = Some(deadpool_postgres::PoolConfig::new(max_size));
    config
        .create_pool(
            Some(deadpool_postgres::Runtime::Tokio1),
            tokio_postgres::NoTls,
        )
        .unwrap()
}

fn postgres_adapter(pool: deadpool_postgres::Pool) -> Box<dyn DatabaseAdapter> {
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
            postgres_adapter(postgres_pool("postgres://u@127.0.0.1:1/db", 1)),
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

fn add_request(name: &str, column_type: &str) -> AddColumnRequest {
    AddColumnRequest {
        name: name.into(),
        column_type: column_type.into(),
        nullable: true,
        default_value: None,
        extra: String::new(),
        comment: String::new(),
        after_column: None,
    }
}

fn alter_request(old_name: &str, new_name: &str, column_type: &str) -> AlterColumnRequest {
    AlterColumnRequest {
        old_name: old_name.into(),
        new_name: new_name.into(),
        column_type: column_type.into(),
        nullable: true,
        default_value: None,
        extra: String::new(),
        comment: String::new(),
        is_primary: None,
        column_placement: None,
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

const CLICKHOUSE_ADD_COLUMN_ERROR: &str =
    "ClickHouse 暂不支持通过表结构面板新增列，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const CLICKHOUSE_ALTER_COLUMN_ERROR: &str =
    "ClickHouse 暂不支持通过表结构面板修改列定义或列顺序，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const CLICKHOUSE_DROP_COLUMN_ERROR: &str =
    "ClickHouse 暂不支持通过表结构面板删除列，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const SQLITE_ALTER_COLUMN_ERROR: &str = "SQLite 暂不支持修改列定义，请通过新建表迁移数据完成该操作";
const COLUMN_TYPE_ERROR: &str = "列类型包含非法字符";
const COLUMN_EXTRA_ERROR: &str = "列 extra 包含非法字符";

#[tokio::test]
async fn add_column_previews_use_each_engine_dialect() {
    let request = AddColumnRequest {
        nullable: false,
        default_value: Some("0".into()),
        ..add_request("age", "int")
    };
    let expected = [
        Ok("ALTER TABLE `app`.`t` ADD COLUMN `age` int NOT NULL DEFAULT '0'"),
        Ok(r#"ALTER TABLE "app"."t" ADD COLUMN "age" int NOT NULL DEFAULT 0"#),
        Ok(r#"ALTER TABLE "app"."t" ADD COLUMN "age" int NOT NULL DEFAULT 0"#),
        Ok("ALTER TABLE [app].[t] ADD [age] int NOT NULL DEFAULT 0"),
        Err(CLICKHOUSE_ADD_COLUMN_ERROR.to_string()),
    ];
    for ((_, adapter), expected) in offline_adapters().into_iter().zip(expected) {
        assert_eq!(
            adapter.add_column_sqls("app", "t", &request),
            expected.map(|sql| vec![sql.to_string()])
        );
    }
}

/// `after_column` 只有 MySQL 生效：PostgreSQL 与 SQLite 忽略，SQL Server 拒绝。
#[tokio::test]
async fn add_column_position_is_handled_per_engine() {
    let request = AddColumnRequest {
        after_column: Some("id".into()),
        ..add_request("age", "int")
    };
    let expected = [
        Ok("ALTER TABLE `app`.`t` ADD COLUMN `age` int NULL AFTER `id`"),
        Ok(r#"ALTER TABLE "app"."t" ADD COLUMN "age" int"#),
        Ok(r#"ALTER TABLE "app"."t" ADD COLUMN "age" int"#),
        Err("SQL Server 不支持指定新增列位置".to_string()),
        Err(CLICKHOUSE_ADD_COLUMN_ERROR.to_string()),
    ];
    for ((_, adapter), expected) in offline_adapters().into_iter().zip(expected) {
        assert_eq!(
            adapter.add_column_sqls("app", "t", &request),
            expected.map(|sql| vec![sql.to_string()])
        );
    }
}

/// 不调整主键时 MySQL 预览无需读取元数据，因此不可达的地址也能得到语句。
#[tokio::test]
async fn mysql_alter_column_preview_skips_primary_key_lookup_when_unchanged() {
    let (_, mysql) = mysql_adapter("mysql://u@127.0.0.1:1/");
    let request = AlterColumnRequest {
        column_placement: Some(AlterColumnPlacement::First),
        ..alter_request("a", "b", "int")
    };
    assert_eq!(
        mysql.alter_column_sqls("app", "t", &request).await,
        Ok(vec![
            "ALTER TABLE `app`.`t` CHANGE COLUMN `a` `b` int NULL FIRST".to_string()
        ])
    );
}

#[tokio::test]
async fn unsupported_column_operations_keep_engine_specific_messages() {
    let add = add_request("age", "int");
    let alter = AlterColumnRequest {
        column_placement: Some(AlterColumnPlacement::First),
        ..alter_request("a", "b", "int")
    };
    for (database_type, adapter) in offline_adapters() {
        let alter_error = match database_type {
            DatabaseType::Postgres => {
                "PostgreSQL 不支持调整列顺序，请通过新增列后逐列迁移数据来实现"
            }
            DatabaseType::Sqlite => SQLITE_ALTER_COLUMN_ERROR,
            DatabaseType::ClickHouse => CLICKHOUSE_ALTER_COLUMN_ERROR,
            // MySQL 支持调整列顺序；SQL Server 要先读取当前列定义才会拒绝。
            _ => continue,
        };
        assert_eq!(
            adapter
                .alter_column("app", "t", &alter, &|| panic!("没有提交任何变更"))
                .await,
            Err(alter_error.to_string())
        );
        assert_eq!(
            adapter.alter_column_sqls("app", "t", &alter).await,
            Err(alter_error.to_string())
        );
        if database_type == DatabaseType::ClickHouse {
            assert_eq!(
                adapter.add_column("app", "t", &add).await,
                Err(CLICKHOUSE_ADD_COLUMN_ERROR.to_string())
            );
            assert_eq!(
                adapter.drop_column("app", "t", "age").await,
                Err(CLICKHOUSE_DROP_COLUMN_ERROR.to_string())
            );
        }
    }
}

/// 列校验先于建立连接：这里的地址都不可达，返回的仍应是校验错误。
#[tokio::test]
async fn columns_are_validated_before_connecting() {
    // 类型和 extra 同时非法时先报类型错误。
    let mut add = AddColumnRequest {
        extra: "x;".into(),
        ..add_request("age", "int; DROP TABLE t")
    };
    let mut alter = AlterColumnRequest {
        extra: "x;".into(),
        ..alter_request("a", "b", "int; DROP TABLE t")
    };
    for (database_type, adapter) in offline_adapters() {
        // ClickHouse 新增列时，预览先报类型错误，执行直接提示不支持。
        assert_eq!(
            adapter.add_column_sqls("app", "t", &add),
            Err(COLUMN_TYPE_ERROR.to_string())
        );
        let (add_error, alter_error) = match database_type {
            DatabaseType::ClickHouse => {
                (CLICKHOUSE_ADD_COLUMN_ERROR, CLICKHOUSE_ALTER_COLUMN_ERROR)
            }
            DatabaseType::Sqlite => (COLUMN_TYPE_ERROR, SQLITE_ALTER_COLUMN_ERROR),
            _ => (COLUMN_TYPE_ERROR, COLUMN_TYPE_ERROR),
        };
        assert_eq!(
            adapter.add_column("app", "t", &add).await,
            Err(add_error.to_string())
        );
        assert_eq!(
            adapter.alter_column("app", "t", &alter, &|| ()).await,
            Err(alter_error.to_string())
        );
        assert_eq!(
            adapter.alter_column_sqls("app", "t", &alter).await,
            Err(alter_error.to_string())
        );
    }

    add.column_type = "int".into();
    alter.column_type = "int".into();
    for (database_type, adapter) in offline_adapters() {
        match database_type {
            DatabaseType::MySql | DatabaseType::Postgres => {
                let error = Err(COLUMN_EXTRA_ERROR.to_string());
                assert_eq!(adapter.add_column("app", "t", &add).await, error);
                assert_eq!(
                    adapter.alter_column("app", "t", &alter, &|| ()).await,
                    error
                );
                let error = Err(COLUMN_EXTRA_ERROR.to_string());
                assert_eq!(adapter.add_column_sqls("app", "t", &add), error);
                assert_eq!(adapter.alter_column_sqls("app", "t", &alter).await, error);
            }
            // SQLite 没有列 extra，忽略该字段。
            DatabaseType::Sqlite => {
                assert!(adapter.add_column_sqls("app", "t", &add).is_ok())
            }
            _ => {}
        }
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

/// 新增 -> 删除，并用重复操作确认每一步确实生效。
async fn assert_add_and_drop_column(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    table: &str,
    request: &AddColumnRequest,
) {
    adapter.add_column(database, table, request).await.unwrap();
    assert!(adapter.add_column(database, table, request).await.is_err());
    let column = request.name.as_str();
    adapter.drop_column(database, table, column).await.unwrap();
    assert!(adapter.drop_column(database, table, column).await.is_err());
}

#[tokio::test]
async fn sqlite_adds_and_drops_columns() {
    let adapter = sqlite_adapter();
    adapter
        .create_table("main", &request("items", "INTEGER", ""))
        .await
        .unwrap();
    assert_add_and_drop_column(
        adapter.as_ref(),
        "main",
        "items",
        &add_request("a`\"b", "TEXT"),
    )
    .await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_column_ddl_reports_commit_before_primary_key_change() {
    use mysql_async::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let (pool, adapter) = mysql_adapter(&url);
    let mut conn = pool.get_conn().await.unwrap();
    let database = "adapter_ddl_columns";
    let commits = AtomicUsize::new(0);
    let on_committed = || {
        commits.fetch_add(1, Ordering::SeqCst);
    };
    let columns = "SELECT GROUP_CONCAT(CONCAT(COLUMN_NAME, ' ', COLUMN_TYPE, ' ', COLUMN_KEY) \
                   ORDER BY ORDINAL_POSITION SEPARATOR ',') FROM INFORMATION_SCHEMA.COLUMNS \
                   WHERE TABLE_SCHEMA = 'adapter_ddl_columns'";

    adapter.create_database(database, CHARSET).await.unwrap();
    let mut table = request("items", "int", "InnoDB");
    table.primary_keys.clear();
    adapter.create_table(database, &table).await.unwrap();
    assert_add_and_drop_column(
        adapter.as_ref(),
        database,
        "items",
        &AddColumnRequest {
            comment: "it's".into(),
            after_column: Some("id".into()),
            ..add_request("a`\"b", "varchar(8)")
        },
    )
    .await;

    // 重命名、改类型并设为主键：执行的正是预览给出的两条语句。
    let mut alter = AlterColumnRequest {
        nullable: false,
        is_primary: Some(true),
        ..alter_request("id", "code", "bigint")
    };
    assert_eq!(
        adapter
            .alter_column_sqls(database, "items", &alter)
            .await
            .unwrap(),
        [
            "ALTER TABLE `adapter_ddl_columns`.`items` CHANGE COLUMN `id` `code` bigint NOT NULL",
            "ALTER TABLE `adapter_ddl_columns`.`items` ADD PRIMARY KEY (`code`)",
        ]
    );

    // 重复值使主键语句失败，但列定义已提交并上报。
    conn.query_drop(format!("INSERT INTO {database}.items VALUES (1), (1)"))
        .await
        .unwrap();
    let error = adapter
        .alter_column(database, "items", &alter, &on_committed)
        .await
        .unwrap_err();
    assert!(error.starts_with("修改主键失败: "), "{error}");
    assert_eq!(commits.swap(0, Ordering::SeqCst), 1);
    let state: Option<String> = conn.query_first(columns).await.unwrap();
    assert_eq!(state.as_deref(), Some("code bigint(20) "));

    // 列定义本身失败时没有任何提交需要上报。
    let error = adapter
        .alter_column(database, "items", &alter, &on_committed)
        .await
        .unwrap_err();
    assert!(error.starts_with("修改列失败: "), "{error}");
    assert_eq!(commits.load(Ordering::SeqCst), 0);

    // 去掉重复值后主键设置成功，再取消主键。
    adapter.truncate_table(database, "items").await.unwrap();
    alter.old_name = "code".into();
    for (is_primary, expected) in [(true, "code bigint(20) PRI"), (false, "code bigint(20) ")] {
        alter.is_primary = Some(is_primary);
        adapter
            .alter_column(database, "items", &alter, &on_committed)
            .await
            .unwrap();
        assert_eq!(commits.swap(0, Ordering::SeqCst), 1);
        let state: Option<String> = conn.query_first(columns).await.unwrap();
        assert_eq!(state.as_deref(), Some(expected));
    }
    adapter.drop_database(database).await.unwrap();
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
    let adapter = postgres_adapter(postgres_pool(&url, 4));
    adapter.create_database("ddl_a", CHARSET).await.unwrap();
    adapter
        .rename_database("ddl_a", "ddl_b", CHARSET, &|_| ())
        .await
        .unwrap();
    assert_table_lifecycle(adapter.as_ref(), "ddl_b", request("items", "bigint", "")).await;

    adapter
        .create_table("ddl_b", &request("items", "bigint", ""))
        .await
        .unwrap();
    let add = AddColumnRequest {
        comment: "it's".into(),
        ..add_request("a`\"b", "text")
    };
    assert_add_and_drop_column(adapter.as_ref(), "ddl_b", "items", &add).await;
    adapter.add_column("ddl_b", "items", &add).await.unwrap();
    let mut alter = AlterColumnRequest {
        nullable: false,
        comment: "编号".into(),
        is_primary: Some(true),
        ..alter_request("a`\"b", "code", "bigint")
    };
    // text 不能自动转换为 bigint：整个事务回滚，列保持原样。
    assert!(adapter
        .alter_column("ddl_b", "items", &alter, &|| ())
        .await
        .is_err());
    alter.column_type = "character varying(16)".into();
    let sqls = adapter
        .alter_column_sqls("ddl_b", "items", &alter)
        .await
        .unwrap();
    assert!(sqls[0].contains("RENAME COLUMN"), "{sqls:?}");
    assert!(
        sqls.iter().any(|sql| sql.contains("PRIMARY KEY")),
        "{sqls:?}"
    );
    adapter
        .alter_column("ddl_b", "items", &alter, &|| ())
        .await
        .unwrap();
    // 列已达到目标状态，再次预览没有剩余语句。
    alter.old_name = "code".into();
    assert_eq!(
        adapter.alter_column_sqls("ddl_b", "items", &alter).await,
        Ok(vec![])
    );
    adapter.drop_table("ddl_b", "items").await.unwrap();
    adapter.drop_database("ddl_b").await.unwrap();
    assert!(adapter.drop_database("ddl_b").await.is_err());
}

/// 建表和新增列的后续语句失败或执行被取消时，前面的语句必须一并回滚。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库（需超级用户）"]
async fn postgres_live_ddl_rolls_back_when_later_statement_fails() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    // 适配器只有一个连接：未结束的事务若被还回连接池，后续操作必然受影响。
    let adapter = postgres_adapter(postgres_pool(&url, 1));
    // 从独立连接观察，只能看到已提交的结果。
    let mut observer = postgres_pool(&url, 1).get().await.unwrap();
    observer
        .batch_execute(
            "CREATE SCHEMA ddl_tx;
             CREATE SCHEMA ddl_tx_hook;
             CREATE FUNCTION ddl_tx_hook.reject() RETURNS event_trigger LANGUAGE plpgsql AS $$
             BEGIN
               IF current_query() LIKE '%reject-comment%' THEN
                 RAISE EXCEPTION 'comment rejected';
               END IF;
             END $$;
             CREATE EVENT TRIGGER ddl_tx_reject ON ddl_command_start
               WHEN TAG IN ('COMMENT') EXECUTE FUNCTION ddl_tx_hook.reject();",
        )
        .await
        .unwrap();
    let columns_sql =
        "SELECT coalesce(string_agg(column_name, ',' ORDER BY ordinal_position), '') \
                       FROM information_schema.columns WHERE table_schema = 'ddl_tx'";

    // 前者由服务端拒绝，后者含 NUL，在客户端编码时失败。
    let failures = [
        ("reject-comment", "失败 [P0001]: comment rejected"),
        ("nul\0comment", "失败: "),
    ];
    let mut create = request("items", "bigint", "");
    for (comment, detail) in failures {
        create.comment = comment.into();
        let error = adapter.create_table("ddl_tx", &create).await.unwrap_err();
        assert!(error.starts_with(&format!("新建表{detail}")), "{error}");
        let columns: String = observer.query_one(columns_sql, &[]).await.unwrap().get(0);
        assert_eq!(columns, "", "建表失败后残留了表");
    }
    create.comment = "ok".into();
    adapter.create_table("ddl_tx", &create).await.unwrap();

    let mut add = add_request("code", "text");
    for (comment, detail) in failures {
        add.comment = comment.into();
        let error = adapter
            .add_column("ddl_tx", "items", &add)
            .await
            .unwrap_err();
        assert!(error.starts_with(&format!("新增列{detail}")), "{error}");
        let columns: String = observer.query_one(columns_sql, &[]).await.unwrap().get(0);
        assert_eq!(columns, "id", "新增列失败后残留了列");
    }

    // 第一条语句等待表锁时取消执行；锁释放后服务端会继续处理它，但不能提交。
    add.comment = "ok".into();
    let lock = observer.transaction().await.unwrap();
    lock.batch_execute("LOCK TABLE ddl_tx.items").await.unwrap();
    let cancelled = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        adapter.add_column("ddl_tx", "items", &add),
    )
    .await;
    assert!(cancelled.is_err());
    lock.commit().await.unwrap();

    // 连接池唯一的连接仍可用，且同名列可以直接重试并真正提交。
    adapter.add_column("ddl_tx", "items", &add).await.unwrap();
    let columns: String = observer.query_one(columns_sql, &[]).await.unwrap().get(0);
    assert_eq!(columns, "id,code");
    observer
        .batch_execute("DROP SCHEMA ddl_tx_hook CASCADE; DROP SCHEMA ddl_tx CASCADE")
        .await
        .unwrap();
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
