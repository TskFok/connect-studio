use super::adapter::{DatabaseAdapter, DatabaseCharset};
use super::batch_update::RowUpdate;
use super::clickhouse::ClickHousePoolHandle;
use super::connection::DatabasePoolHandle;
use super::postgres::{PostgresCancelTls, PostgresPoolHandle};
use super::schema_compare::ColumnOrder;
use super::schema_sync::load_sync_schema_snapshot;
use super::sql_script::{split_sql_statements_for_dialect, SqlImportDialect};
use super::sqlite::SqlitePoolHandle;
use super::sqlserver::build_sqlserver_pool;
use super::table_query::QueryRegistry;
use super::table_request::TableDataRequest;
use crate::db_ws::models::types::{
    AddColumnRequest, AddForeignKeyRequest, AlterColumnPlacement, AlterColumnRequest,
    ConnectionConfig, CreateIndexColumn, CreateIndexRequest, CreateTableColumnDef,
    CreateTableRequest, CreateTriggerRequest, DatabaseType, SqlCompletionForeignKeyResult,
    TableSortField,
};
use serde_json::json;
use std::collections::HashMap;
use std::future::Future;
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
    // 归还的连接会重置为服务器默认字符集，与产品一样在重置后重新设置。
    let opts = mysql_async::OptsBuilder::from_opts(mysql_async::Opts::from_url(url).unwrap())
        .setup(vec!["SET NAMES utf8mb4"]);
    let pool = mysql_async::Pool::new(opts);
    (pool.clone(), DatabasePoolHandle::MySql(pool).into_adapter())
}

fn sqlite_pool() -> deadpool_sqlite::Pool {
    let mut config = deadpool_sqlite::Config::new(":memory:");
    config.pool = Some(deadpool_sqlite::PoolConfig::new(1));
    config
        .create_pool(deadpool_sqlite::Runtime::Tokio1)
        .unwrap()
}

fn sqlite_adapter() -> Box<dyn DatabaseAdapter> {
    let pool = sqlite_pool();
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
async fn close_shuts_down_pools_shared_with_other_handles() {
    let (mysql, adapter) = mysql_adapter("mysql://u@127.0.0.1:1/");
    adapter.close().await.unwrap();
    assert!(matches!(
        mysql.get_conn().await,
        Err(mysql_async::Error::Driver(
            mysql_async::DriverError::PoolDisconnected
        ))
    ));

    let postgres = postgres_pool("postgres://u@127.0.0.1:1/db", 1);
    postgres_adapter(postgres.clone()).close().await.unwrap();
    assert!(postgres.is_closed());

    let pool = sqlite_pool();
    let sqlite = DatabasePoolHandle::Sqlite(SqlitePoolHandle { pool: pool.clone() });
    sqlite.into_adapter().close().await.unwrap();
    assert!(pool.is_closed());

    // 这两种引擎没有可等待的关闭动作，断开仍须成功。
    for (database_type, adapter) in offline_adapters() {
        if matches!(
            database_type,
            DatabaseType::SqlServer | DatabaseType::ClickHouse
        ) {
            assert_eq!(adapter.close().await, Ok(()));
        }
    }
}

#[tokio::test]
async fn only_clickhouse_rejects_transactional_sql_import() {
    for (database_type, adapter) in offline_adapters() {
        assert_eq!(adapter.validate_sql_import(false), Ok(()));
        assert_eq!(
            adapter.validate_sql_import(true).is_err(),
            database_type == DatabaseType::ClickHouse
        );
    }
}

#[tokio::test]
async fn sync_dialect_matches_engine_and_column_order() {
    for (database_type, adapter) in offline_adapters() {
        let (name, column_order) = match database_type {
            DatabaseType::MySql => ("MySQL", ColumnOrder::Position),
            DatabaseType::Postgres => ("PostgreSQL", ColumnOrder::Relative),
            DatabaseType::Sqlite => ("SQLite", ColumnOrder::Relative),
            DatabaseType::SqlServer => ("SQL Server", ColumnOrder::Relative),
            DatabaseType::ClickHouse => ("ClickHouse", ColumnOrder::Position),
        };
        let dialect = adapter.sync_dialect();
        assert_eq!(dialect.name(), name);
        assert_eq!(dialect.column_rules().order, column_order);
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

const INDEX_NAME_ERROR: &str = "索引名称不能为空";
const INDEX_COLUMNS_ERROR: &str = "至少需要选择一列";
const CONSTRAINT_NAME_ERROR: &str = "约束名不能为空";
const CLICKHOUSE_READ_ERROR: &str = "ClickHouse 暂不支持该操作";
const CLICKHOUSE_WRITE_ERROR: &str = "ClickHouse 暂不支持该写操作";
const SQLITE_FOREIGN_KEY_ERROR: &str =
    "SQLite 暂不支持通过当前入口新增或删除外键，请通过重建表结构完成该操作";

/// `columns` 为列名与排序方式。
fn index_request(name: &str, index_type: &str, columns: &[(&str, &str)]) -> CreateIndexRequest {
    CreateIndexRequest {
        index_name: name.into(),
        index_type: index_type.into(),
        index_method: None,
        columns: columns
            .iter()
            .map(|(column, order)| CreateIndexColumn {
                column_name: (*column).into(),
                length: None,
                order: Some((*order).into()),
            })
            .collect(),
        comment: None,
    }
}

fn foreign_key_request(
    name: &str,
    columns: &[&str],
    referenced_table: &str,
    referenced_columns: &[&str],
) -> AddForeignKeyRequest {
    AddForeignKeyRequest {
        constraint_name: name.into(),
        columns: columns.iter().map(|c| c.to_string()).collect(),
        referenced_table: referenced_table.into(),
        referenced_columns: referenced_columns.iter().map(|c| c.to_string()).collect(),
        on_update: "NO ACTION".into(),
        on_delete: "CASCADE".into(),
    }
}

#[tokio::test]
async fn index_previews_use_each_engine_dialect() {
    let request = CreateIndexRequest {
        comment: Some("it's".into()),
        ..index_request("idx", "UNIQUE", &[("b", "DESC"), ("a", "ASC")])
    };
    let expected: [Result<&[&str], &str>; 5] = [
        Ok(&["CREATE UNIQUE INDEX `idx` ON `app`.`t` (`b` DESC, `a` ASC) COMMENT 'it''s'"]),
        Ok(&[
            r#"CREATE UNIQUE INDEX "idx" ON "app"."t" USING btree ("b" DESC, "a" ASC)"#,
            r#"COMMENT ON INDEX "app"."idx" IS 'it''s'"#,
        ]),
        Ok(&[r#"CREATE UNIQUE INDEX "app"."idx" ON "t" ("b" DESC, "a" ASC)"#]),
        Ok(&[
            "CREATE UNIQUE INDEX [idx] ON [app].[t] ([b] DESC, [a] ASC)",
            "EXEC sys.sp_addextendedproperty @name=N'MS_Description', @value=N'it''s', \
             @level0type=N'SCHEMA', @level0name=N'app', @level1type=N'TABLE', @level1name=N't', \
             @level2type=N'INDEX', @level2name=N'idx'",
        ]),
        Err(CLICKHOUSE_WRITE_ERROR),
    ];
    for ((database_type, adapter), expected) in offline_adapters().into_iter().zip(expected) {
        let expected = expected
            .map(|sqls| sqls.iter().map(|sql| sql.to_string()).collect::<Vec<_>>())
            .map_err(str::to_string);
        assert_eq!(
            adapter.index_sqls("app", "t", &request, None).await,
            expected
        );
        // 重建时要读取旧索引的元数据，由各自的生命周期测试覆盖。
        if database_type != DatabaseType::ClickHouse {
            continue;
        }
        assert_eq!(
            adapter.index_sqls("app", "t", &request, Some("old")).await,
            expected
        );
    }
}

#[tokio::test]
async fn unsupported_index_and_foreign_key_operations_keep_engine_specific_messages() {
    // 参数同时非法时，不支持的引擎仍直接返回不支持。
    let index = index_request("", "INDEX", &[]);
    let foreign_key = foreign_key_request("", &[], "", &[]);
    for (database_type, adapter) in offline_adapters() {
        let foreign_key_error = match database_type {
            DatabaseType::Sqlite => SQLITE_FOREIGN_KEY_ERROR,
            DatabaseType::ClickHouse => CLICKHOUSE_WRITE_ERROR,
            _ => continue,
        };
        assert_eq!(
            adapter.add_foreign_key("app", "t", &foreign_key).await,
            Err(foreign_key_error.to_string())
        );
        assert_eq!(
            adapter.drop_foreign_key("app", "t", "").await,
            Err(foreign_key_error.to_string())
        );
        if database_type == DatabaseType::Sqlite {
            continue;
        }
        assert_eq!(
            adapter.list_indexes("app", "t").await.unwrap_err(),
            CLICKHOUSE_READ_ERROR
        );
        assert_eq!(
            adapter.list_foreign_keys("app", "t").await.unwrap_err(),
            CLICKHOUSE_READ_ERROR
        );
        assert_eq!(
            adapter.sql_completion_foreign_keys("app").await,
            Ok(SqlCompletionForeignKeyResult::unsupported())
        );
        assert_eq!(
            adapter.create_index("app", "t", &index).await,
            Err(CLICKHOUSE_WRITE_ERROR.to_string())
        );
        assert_eq!(
            adapter.rebuild_index("app", "t", "", &index).await,
            Err(CLICKHOUSE_WRITE_ERROR.to_string())
        );
        assert_eq!(
            adapter.drop_index("app", "t", "").await,
            Err(CLICKHOUSE_WRITE_ERROR.to_string())
        );
        assert_eq!(
            adapter.drop_index_sql("app", "t", "").await,
            Err(CLICKHOUSE_WRITE_ERROR.to_string())
        );
    }
}

/// 索引和外键校验先于建立连接：这里的地址都不可达，返回的仍应是校验错误。
#[tokio::test]
async fn indexes_and_foreign_keys_are_validated_before_connecting() {
    for (database_type, adapter) in offline_adapters() {
        if database_type == DatabaseType::ClickHouse {
            continue;
        }
        for (request, expected) in [
            (
                index_request("", "INDEX", &[("a", "ASC")]),
                INDEX_NAME_ERROR,
            ),
            (index_request("idx", "INDEX", &[]), INDEX_COLUMNS_ERROR),
        ] {
            assert_eq!(
                adapter.create_index("app", "t", &request).await,
                Err(expected.to_string())
            );
            // 重建时先校验 CREATE，再读取旧索引的元数据。
            assert_eq!(
                adapter.index_sqls("app", "t", &request, Some("old")).await,
                Err(expected.to_string())
            );
            assert_eq!(
                adapter.rebuild_index("app", "t", "old", &request).await,
                Err(expected.to_string())
            );
        }
        // SQL Server 删除索引时先查询元数据，空名称由命令层拦截。
        if database_type != DatabaseType::SqlServer {
            assert_eq!(
                adapter.drop_index("app", "t", "").await,
                Err(INDEX_NAME_ERROR.to_string())
            );
        }
        if database_type == DatabaseType::Sqlite {
            continue;
        }
        let valid = || foreign_key_request("fk", &["a"], "p", &["id"]);
        let bad_action = AddForeignKeyRequest {
            on_delete: "DROP".into(),
            ..valid()
        };
        for (request, expected) in [
            (
                foreign_key_request(" ", &["a"], "p", &["id"]),
                CONSTRAINT_NAME_ERROR,
            ),
            (
                foreign_key_request("fk", &[], "p", &[]),
                "至少需要一列本地列",
            ),
            (
                foreign_key_request("fk", &["a"], "p", &["x", "y"]),
                "本地列与引用列数量必须一致",
            ),
            (
                foreign_key_request("fk", &["a"], " ", &["id"]),
                "被引用表不能为空",
            ),
            (
                foreign_key_request("fk", &["a"], "other.", &["id"]),
                "被引用表限定名格式无效",
            ),
            (bad_action, "无效的引用动作: DROP"),
        ] {
            let error = adapter
                .add_foreign_key("app", "t", &request)
                .await
                .unwrap_err();
            assert!(error.starts_with(expected), "{database_type:?}: {error}");
        }
        assert_eq!(
            adapter.drop_foreign_key("app", "t", " ").await,
            Err(CONSTRAINT_NAME_ERROR.to_string())
        );
    }
}

const TRIGGER_NAME_ERROR: &str = "触发器名称不能为空";
const EVENT_ERROR: &str = "当前数据库类型不支持 EVENT 管理";

fn trigger_request(name: &str, timing: &str, body: &str) -> CreateTriggerRequest {
    CreateTriggerRequest {
        name: name.into(),
        timing: timing.into(),
        event: "INSERT".into(),
        body: body.into(),
    }
}

#[tokio::test]
async fn trigger_previews_use_each_engine_dialect_and_drop_the_original_name_first() {
    // 依次为语句体、新建语句、重建语句；MySQL 重建须读取旧触发器，由真实库测试覆盖。
    type Case = (&'static str, &'static str, Option<[&'static str; 2]>);
    let cases: [Case; 4] = [
        (
            "SET NEW.name = 'new'",
            "CREATE TRIGGER `app`.`new_trigger` AFTER INSERT ON `app`.`users` FOR EACH ROW\nSET NEW.name = 'new'",
            None,
        ),
        (
            "EXECUTE FUNCTION app.log_change()",
            "CREATE TRIGGER \"new_trigger\" AFTER INSERT ON \"app\".\"users\"\nFOR EACH ROW\nEXECUTE FUNCTION app.log_change()",
            Some([
                "DROP TRIGGER IF EXISTS \"old`trigger\" ON \"app\".\"users\"",
                "CREATE TRIGGER \"new_trigger\" AFTER INSERT ON \"app\".\"users\"\nFOR EACH ROW\nEXECUTE FUNCTION app.log_change()",
            ]),
        ),
        (
            "BEGIN SELECT 1; END",
            "CREATE TRIGGER \"new_trigger\"\nAFTER INSERT ON \"app\".\"users\"\nBEGIN SELECT 1; END",
            Some([
                "DROP TRIGGER \"app\".\"old`trigger\"",
                "CREATE TRIGGER \"new_trigger\"\nAFTER INSERT ON \"app\".\"users\"\nBEGIN SELECT 1; END",
            ]),
        ),
        // SQL Server 只在新建时把语句体包进 BEGIN ... END。
        (
            "SELECT 1;",
            "CREATE TRIGGER [app].[new_trigger] ON [app].[users]\nAFTER INSERT\nAS\nBEGIN\n  SET NOCOUNT ON;\n  SELECT 1;\nEND",
            Some([
                "DROP TRIGGER [app].[old`trigger]",
                "CREATE TRIGGER [app].[new_trigger] ON [app].[users]\nAFTER INSERT\nAS\nSELECT 1;",
            ]),
        ),
    ];
    for ((_, adapter), (body, created, rebuilt)) in offline_adapters().into_iter().zip(cases) {
        let request = trigger_request("new_trigger", "AFTER", body);
        assert_eq!(
            adapter.trigger_sqls("app", "users", &request, None).await,
            Ok(vec![created.to_string()])
        );
        if let Some(rebuilt) = rebuilt {
            assert_eq!(
                adapter
                    .trigger_sqls("app", "users", &request, Some("old`trigger"))
                    .await,
                Ok(rebuilt.map(str::to_string).to_vec())
            );
        }
    }
}

/// 触发器和例程校验先于建立连接：这里的地址都不可达，返回的仍应是校验错误。
#[tokio::test]
async fn triggers_and_routines_are_validated_before_connecting() {
    for (database_type, adapter) in offline_adapters() {
        if database_type == DatabaseType::ClickHouse {
            continue;
        }
        let bad_name = trigger_request("", "AFTER", "x");
        let bad_timing = trigger_request("t", "DURING", "x");
        for request in [&bad_name, &bad_timing] {
            let expected = adapter.create_trigger("app", "t", request).await;
            let error = expected.clone().unwrap_err();
            assert!(error.contains("触发器"), "{database_type:?}: {error}");
            assert_eq!(
                adapter.rebuild_trigger("app", "t", "old", request).await,
                expected
            );
            for original_name in [None, Some("old")] {
                assert_eq!(
                    adapter
                        .trigger_sqls("app", "t", request, original_name)
                        .await
                        .map(|_| ()),
                    expected
                );
            }
        }
        let valid = trigger_request("t", "AFTER", "x");
        assert_eq!(
            adapter.rebuild_trigger("app", "t", "", &valid).await,
            Err(TRIGGER_NAME_ERROR.to_string())
        );
        assert_eq!(
            adapter.drop_trigger("app", None, "").await,
            Err(TRIGGER_NAME_ERROR.to_string())
        );
        if database_type == DatabaseType::MySql {
            let error = "例程类型必须为 PROCEDURE 或 FUNCTION".to_string();
            assert_eq!(
                adapter.routine_definition("app", "r", "VIEW", None).await,
                Err(error.clone())
            );
            assert_eq!(
                adapter.drop_routine("app", "r", "VIEW", None).await,
                Err(error)
            );
        }
    }
}

#[tokio::test]
async fn unsupported_trigger_routine_and_event_operations_keep_engine_specific_messages() {
    // 参数同时非法时，不支持的引擎仍直接返回不支持。
    let trigger = trigger_request("", "", "");
    for (database_type, adapter) in offline_adapters() {
        let event_error = match database_type {
            DatabaseType::MySql => continue,
            DatabaseType::SqlServer => {
                "SQL Server 暂不支持 EVENT；请使用 SQL Server Agent 或 SQL 编辑器中的作业管理方式"
            }
            _ => EVENT_ERROR,
        };
        assert_eq!(adapter.list_events("app").await.unwrap_err(), event_error);
        assert_eq!(
            adapter.event_definition("app", "e").await,
            Err(event_error.to_string())
        );
        assert_eq!(
            adapter.drop_event("app", "e").await,
            Err(event_error.to_string())
        );
        assert_eq!(
            adapter.set_event_enabled("app", "e", true).await,
            Err(event_error.to_string())
        );

        let (read_error, drop_error) = match database_type {
            DatabaseType::Sqlite => ("SQLite 暂不支持该操作", "SQLite 暂不支持该操作"),
            DatabaseType::ClickHouse => (CLICKHOUSE_READ_ERROR, CLICKHOUSE_WRITE_ERROR),
            DatabaseType::SqlServer => (
                "",
                "SQL Server 存储过程/函数当前仅支持列表和定义查看，请使用 SQL 编辑器执行删除",
            ),
            _ => continue,
        };
        assert_eq!(
            adapter.drop_routine("app", "r", "VIEW", None).await,
            Err(drop_error.to_string())
        );
        if database_type == DatabaseType::SqlServer {
            continue;
        }
        assert_eq!(
            adapter.list_routines("app", None).await.unwrap_err(),
            read_error
        );
        assert_eq!(
            adapter.routine_definition("app", "r", "VIEW", None).await,
            Err(read_error.to_string())
        );
        if database_type == DatabaseType::Sqlite {
            continue;
        }
        assert_eq!(
            adapter.list_triggers("app", None).await.unwrap_err(),
            CLICKHOUSE_READ_ERROR
        );
        assert_eq!(
            adapter.trigger_definition("app", None, "").await,
            Err(CLICKHOUSE_READ_ERROR.to_string())
        );
        let write_error = Err(CLICKHOUSE_WRITE_ERROR.to_string());
        assert_eq!(
            adapter.create_trigger("app", "t", &trigger).await,
            write_error
        );
        assert_eq!(
            adapter.rebuild_trigger("app", "t", "", &trigger).await,
            write_error
        );
        assert_eq!(adapter.drop_trigger("app", None, "").await, write_error);
        assert_eq!(
            adapter
                .trigger_sqls("app", "t", &trigger, None)
                .await
                .map(|_| ()),
            write_error
        );
    }
}

/// 每个索引一行：`名称 类型 [primary] [unique] (列 排序方向, ...) 注释`。
async fn index_summaries(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    table: &str,
) -> Vec<String> {
    let indexes = adapter.list_indexes(database, table).await.unwrap();
    let mut summaries: Vec<String> = indexes
        .into_iter()
        .map(|index| {
            let columns: Vec<String> = index
                .columns
                .iter()
                .enumerate()
                .map(|(position, column)| {
                    assert_eq!(column.seq_in_index as usize, position + 1);
                    let length = column.sub_part.map(|len| format!("({len})"));
                    format!(
                        "{}{} {}",
                        column.column_name,
                        length.unwrap_or_default(),
                        column.collation.as_deref().unwrap_or("-")
                    )
                })
                .collect();
            format!(
                "{} {}{}{} ({}) {}",
                index.name,
                index.index_type,
                if index.is_primary { " primary" } else { "" },
                if index.unique { " unique" } else { "" },
                columns.join(", "),
                index.comment
            )
            .trim_end()
            .to_string()
        })
        .collect();
    summaries.sort();
    summaries
}

/// 每个外键一行：`方向 约束名 子表(列) -> 父表(列) 更新动作/删除动作`，保持返回顺序。
async fn foreign_key_summaries(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    table: &str,
) -> Vec<String> {
    let keys = adapter.list_foreign_keys(database, table).await.unwrap();
    keys.into_iter()
        .map(|key| {
            format!(
                "{} {} {}.{}({}) -> {}.{}({}) {}/{}",
                key.direction,
                key.constraint_name,
                key.table_schema,
                key.table_name,
                key.column_names.join(","),
                key.referenced_table_schema,
                key.referenced_table_name,
                key.referenced_column_names.join(","),
                key.update_rule,
                key.delete_rule
            )
        })
        .collect()
}

/// 新建 -> 列出 -> 预览重建 -> 删除，并用重复操作确认每一步确实生效。
async fn assert_index_lifecycle(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    table: &str,
    request: &CreateIndexRequest,
    listed: &str,
    rebuild: &[&str],
) {
    let before = index_summaries(adapter, database, table).await;
    adapter
        .create_index(database, table, request)
        .await
        .unwrap();
    let error = adapter
        .create_index(database, table, request)
        .await
        .unwrap_err();
    assert!(error.contains("创建索引"), "{error}");
    let created = index_summaries(adapter, database, table).await;
    let added: Vec<&String> = created.iter().filter(|i| !before.contains(i)).collect();
    assert_eq!(added, [listed]);

    let name = request.index_name.as_str();
    assert_eq!(
        adapter
            .index_sqls(database, table, request, Some(name))
            .await
            .unwrap(),
        rebuild
    );
    // 预览不改变结构。
    assert_eq!(index_summaries(adapter, database, table).await, created);

    adapter.drop_index(database, table, name).await.unwrap();
    assert!(adapter.drop_index(database, table, name).await.is_err());
    assert_eq!(index_summaries(adapter, database, table).await, before);
}

/// 新定义无法创建时保留旧索引；改正后可以沿用原名或改名重建。
async fn assert_index_rebuild_keeps_original_on_failure(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    table: &str,
) {
    let initial = index_summaries(adapter, database, table).await;
    let index = |name, columns| index_request(name, "INDEX", columns);
    for name in ["idx_old", "idx_taken"] {
        adapter
            .create_index(database, table, &index(name, &[("parent_id", "ASC")]))
            .await
            .unwrap();
    }
    let before = index_summaries(adapter, database, table).await;
    // 新名称已被同表的另一个索引占用，因此删除旧索引之后才会失败。
    let error = adapter
        .rebuild_index(
            database,
            table,
            "idx_old",
            &index("idx_taken", &[("tenant", "ASC")]),
        )
        .await
        .unwrap_err();
    assert!(error.contains("修改索引失败"), "{error}");
    assert_eq!(index_summaries(adapter, database, table).await, before);

    for (original, name) in [("idx_old", "idx_old"), ("idx_old", "idx_new")] {
        adapter
            .rebuild_index(
                database,
                table,
                original,
                &index(name, &[("tenant", "ASC"), ("parent_id", "ASC")]),
            )
            .await
            .unwrap();
        let summaries = index_summaries(adapter, database, table).await;
        assert_eq!(summaries.len(), before.len(), "{summaries:?}");
        let rebuilt = summaries.iter().find(|i| i.starts_with(name)).unwrap();
        assert!(rebuilt.contains("(tenant A, parent_id A)"), "{rebuilt}");
    }
    for name in ["idx_new", "idx_taken"] {
        adapter.drop_index(database, table, name).await.unwrap();
    }
    assert_eq!(index_summaries(adapter, database, table).await, initial);
}

/// 编辑请求不含 `INCLUDE` 列和 `WHERE` 条件，重建后仍须保留；预览同样包含这些子句。
async fn assert_index_rebuild_keeps_clauses(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    table: &str,
    name: &str,
    clauses: &str,
) {
    let request = index_request(name, "INDEX", &[("tenant", "ASC")]);
    let suffix = format!(") {clauses}");
    // 第二次重建验证这些子句确实写入了数据库。
    for _ in 0..2 {
        let sqls = adapter
            .index_sqls(database, table, &request, Some(name))
            .await
            .unwrap();
        assert!(sqls[1].ends_with(&suffix), "{sqls:?}");
        adapter
            .rebuild_index(database, table, name, &request)
            .await
            .unwrap();
    }
    let summaries = index_summaries(adapter, database, table).await;
    assert!(
        summaries
            .iter()
            .any(|i| i.starts_with(name) && i.contains("(tenant A)")),
        "{summaries:?}"
    );
    adapter.drop_index(database, table, name).await.unwrap();
}

/// 与编辑表单相同：从索引列表回填请求，不做任何改动。
async fn unchanged_index_request(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    table: &str,
    name: &str,
) -> CreateIndexRequest {
    let indexes = adapter.list_indexes(database, table).await.unwrap();
    let index = indexes.into_iter().find(|i| i.name == name).unwrap();
    CreateIndexRequest {
        index_name: index.name,
        index_type: if index.unique { "UNIQUE" } else { "INDEX" }.into(),
        index_method: Some(index.index_type),
        columns: index
            .columns
            .into_iter()
            .map(|column| CreateIndexColumn {
                column_name: column.column_name,
                length: column.sub_part.map(|length| length as u32),
                order: column
                    .collation
                    .map(|c| if c == "D" { "DESC" } else { "ASC" }.into()),
            })
            .collect(),
        comment: Some(index.comment).filter(|comment| !comment.is_empty()),
    }
}

/// 把索引改为只以 `column` 为键列时预览的 `CREATE INDEX` 语句。
async fn index_rebuild_preview(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    table: &str,
    name: &str,
    column: &str,
) -> String {
    let request = index_request(name, "INDEX", &[(column, "ASC")]);
    let mut sqls = adapter
        .index_sqls(database, table, &request, Some(name))
        .await
        .unwrap();
    assert_eq!(sqls.len(), 2, "{sqls:?}");
    sqls.remove(1)
}

/// 注释写入失败时索引一并回滚，改用有效注释后可以用同名重试。
async fn assert_index_rolls_back_when_comment_fails(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    table: &str,
    invalid_comment: String,
) {
    let before = index_summaries(adapter, database, table).await;
    let mut request = CreateIndexRequest {
        comment: Some(invalid_comment),
        ..index_request("idx_retry", "INDEX", &[("name", "ASC")])
    };
    let error = adapter
        .create_index(database, table, &request)
        .await
        .unwrap_err();
    assert!(error.contains("创建索引失败"), "{error}");
    assert_eq!(index_summaries(adapter, database, table).await, before);

    request.comment = Some("note".into());
    adapter
        .create_index(database, table, &request)
        .await
        .unwrap();
    let created = index_summaries(adapter, database, table).await;
    assert!(created.iter().any(|i| i.ends_with(" note")), "{created:?}");
    adapter
        .drop_index(database, table, "idx_retry")
        .await
        .unwrap();
}

/// 新增 -> 从子表和父表两个方向列出 -> 删除。
///
/// `child` 引用 `parent` 的复合主键，两张表的列定义顺序均与外键列顺序相反。
async fn assert_foreign_key_lifecycle(adapter: &dyn DatabaseAdapter, database: &str) {
    let request = foreign_key_request(
        "fk_pair",
        &["tenant", "parent_id"],
        "parent",
        &["tenant", "id"],
    );
    adapter
        .add_foreign_key(database, "child", &request)
        .await
        .unwrap();
    let error = adapter
        .add_foreign_key(database, "child", &request)
        .await
        .unwrap_err();
    assert!(error.contains("添加外键失败"), "{error}");
    for (table, direction) in [("child", "outgoing"), ("parent", "incoming")] {
        assert_eq!(
            foreign_key_summaries(adapter, database, table).await,
            [format!(
                "{direction} fk_pair {database}.child(tenant,parent_id) -> \
                 {database}.parent(tenant,id) NO ACTION/CASCADE"
            )]
        );
    }
    let completion = adapter.sql_completion_foreign_keys(database).await.unwrap();
    assert_eq!(
        completion,
        SqlCompletionForeignKeyResult::ready(completion.foreign_keys.clone())
    );
    let [key] = completion.foreign_keys.as_slice() else {
        panic!("{completion:?}");
    };
    assert_eq!(key.constraint_name, "fk_pair");
    assert_eq!(key.columns, ["tenant", "parent_id"]);
    assert_eq!(key.referenced_columns, ["tenant", "id"]);

    adapter
        .drop_foreign_key(database, "child", "fk_pair")
        .await
        .unwrap();
    let error = adapter
        .drop_foreign_key(database, "child", "fk_pair")
        .await
        .unwrap_err();
    assert!(error.contains("删除外键失败"), "{error}");
    for table in ["child", "parent"] {
        assert!(foreign_key_summaries(adapter, database, table)
            .await
            .is_empty());
    }
}

#[tokio::test]
async fn sqlite_index_lifecycle_and_foreign_key_listing() {
    let pool = sqlite_pool();
    pool.get()
        .await
        .unwrap()
        .interact(|conn| {
            conn.execute_batch(
                "CREATE TABLE parent (id INTEGER, tenant INTEGER, PRIMARY KEY (tenant, id));
                 CREATE TABLE child (
                   parent_id INTEGER, tenant INTEGER,
                   FOREIGN KEY (tenant, parent_id) REFERENCES parent (tenant, id) ON DELETE CASCADE
                 );
                 CREATE INDEX idx_partial ON child (parent_id) WHERE parent_id > 0;",
            )
        })
        .await
        .unwrap()
        .unwrap();
    let adapter = DatabasePoolHandle::Sqlite(SqlitePoolHandle { pool }).into_adapter();
    assert_eq!(
        index_summaries(adapter.as_ref(), "main", "parent").await,
        ["sqlite_autoindex_parent_1 BTREE primary unique (tenant A, id A)"]
    );
    let predicate = "WHERE parent_id > 0";
    assert_index_rebuild_keeps_clauses(adapter.as_ref(), "main", "child", "idx_partial", predicate)
        .await;
    assert_index_lifecycle(
        adapter.as_ref(),
        "main",
        "child",
        &index_request(
            "i\"x",
            "UNIQUE",
            &[("tenant", "DESC"), ("parent_id", "ASC")],
        ),
        "i\"x BTREE unique (tenant D, parent_id A)",
        &[
            r#"DROP INDEX "main"."i""x""#,
            r#"CREATE UNIQUE INDEX "main"."i""x" ON "child" ("tenant" DESC, "parent_id" ASC)"#,
        ],
    )
    .await;
    assert_index_rebuild_keeps_original_on_failure(adapter.as_ref(), "main", "child").await;
    for (table, direction) in [("child", "outgoing"), ("parent", "incoming")] {
        assert_eq!(
            foreign_key_summaries(adapter.as_ref(), "main", table).await,
            [format!(
                "{direction} fk_child_0 main.child(tenant,parent_id) -> \
                 main.parent(tenant,id) NO ACTION/CASCADE"
            )]
        );
    }
    let completion = adapter.sql_completion_foreign_keys("main").await.unwrap();
    assert_eq!(completion.foreign_keys.len(), 1);
}

/// 不做改动直接保存时，表达式列、排序规则、排序方向和条件都不变。
#[tokio::test]
async fn sqlite_unchanged_index_rebuild_keeps_definition() {
    let pool = sqlite_pool();
    let execute = |sql: &'static str| {
        let pool = pool.clone();
        async move {
            let conn = pool.get().await.unwrap();
            conn.interact(move |conn| conn.execute_batch(sql))
                .await
                .unwrap()
                .unwrap();
        }
    };
    execute(
        "CREATE TABLE t (a TEXT, \"b\"\"c\" TEXT COLLATE NOCASE, desc INTEGER);
         CREATE INDEX i_collate ON t (a COLLATE NOCASE DESC, a, \"b\"\"c\", (\"b\"\"c\" COLLATE rtrim));
         CREATE INDEX i_expression ON t (lower(a) COLLATE NOCASE DESC, desc, a || ',)' -- 备注
           ) WHERE a <> 'x';
         CREATE UNIQUE INDEX i_only_expression ON t (abs(desc));
         CREATE TABLE w (id TEXT PRIMARY KEY, v TEXT) WITHOUT ROWID;
         CREATE INDEX i_without_rowid ON w (v);",
    )
    .await;
    let catalog = || async {
        let conn = pool.get().await.unwrap();
        conn.interact(|conn| {
            conn.prepare(
                "SELECT s.name, l.\"unique\", l.partial, x.cid, x.name, x.\"desc\", x.coll, x.key
                 FROM sqlite_schema s
                 JOIN pragma_index_list(s.tbl_name) l ON l.name = s.name
                 JOIN pragma_index_xinfo(s.name) x
                 WHERE s.type = 'index' ORDER BY s.name, x.seqno",
            )
            .unwrap()
            .query_map([], |row| {
                (0..8)
                    .map(|column| row.get::<_, rusqlite::types::Value>(column))
                    .collect::<Result<Vec<_>, _>>()
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
        })
        .await
        .unwrap()
    };
    let adapter =
        DatabasePoolHandle::Sqlite(SqlitePoolHandle { pool: pool.clone() }).into_adapter();
    assert_eq!(
        index_summaries(adapter.as_ref(), "main", "t").await,
        [
            r#"i_collate BTREE (a D, a A, b"c A, b"c A)"#,
            "i_expression BTREE (lower(a) COLLATE NOCASE D, desc A, a || ',)' A) partial",
            "i_only_expression BTREE unique (abs(desc) A)",
        ]
    );
    // 自动附加的主键列不是键列。
    assert!(index_summaries(adapter.as_ref(), "main", "w")
        .await
        .contains(&"i_without_rowid BTREE (v A)".to_string()));

    let before = catalog().await;
    // 第二次重建验证改写后的定义仍能完整读回。
    for _ in 0..2 {
        for (table, name, create) in [
            (
                "t",
                "i_collate",
                r#"CREATE INDEX "main"."i_collate" ON "t" ("a" COLLATE "NOCASE" DESC, "a" ASC, "b""c" ASC, "b""c" COLLATE "rtrim" ASC)"#,
            ),
            (
                "t",
                "i_expression",
                r#"CREATE INDEX "main"."i_expression" ON "t" (lower(a) COLLATE NOCASE DESC, "desc" ASC, a || ',)' ASC) WHERE a <> 'x'"#,
            ),
            (
                "t",
                "i_only_expression",
                r#"CREATE UNIQUE INDEX "main"."i_only_expression" ON "t" (abs(desc) ASC)"#,
            ),
            (
                "w",
                "i_without_rowid",
                r#"CREATE INDEX "main"."i_without_rowid" ON "w" ("v" ASC)"#,
            ),
        ] {
            let request = unchanged_index_request(adapter.as_ref(), "main", table, name).await;
            let sqls = adapter
                .index_sqls("main", table, &request, Some(name))
                .await
                .unwrap();
            assert_eq!(sqls[1..], [create]);
            adapter
                .rebuild_index("main", table, name, &request)
                .await
                .unwrap();
        }
        assert_eq!(catalog().await, before);
    }

    // 只保留仍在使用的键列的属性。
    let mut request = unchanged_index_request(adapter.as_ref(), "main", "t", "i_expression").await;
    request.columns.remove(1);
    request.columns[1].column_name = "a".into();
    let sqls = adapter
        .index_sqls("main", "t", &request, Some("i_expression"))
        .await
        .unwrap();
    assert_eq!(
        sqls[1],
        r#"CREATE INDEX "main"."i_expression" ON "t" (lower(a) COLLATE NOCASE DESC, "a" ASC) WHERE a <> 'x'"#
    );
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_routine_and_event_lifecycle() {
    use mysql_async::prelude::*;
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let (pool, adapter) = mysql_adapter(&url);
    let database = "adapter_routines";
    adapter.create_database(database, CHARSET).await.unwrap();
    let mut conn = pool.get_conn().await.unwrap();
    for sql in [
        "CREATE PROCEDURE adapter_routines.`r``1`() SELECT 1",
        "CREATE FUNCTION adapter_routines.`r``1`() RETURNS int DETERMINISTIC RETURN 2",
        "CREATE EVENT adapter_routines.`e``1` ON SCHEDULE EVERY 1 DAY DO SELECT 3",
    ] {
        conn.query_drop(sql).await.unwrap();
    }
    drop(conn);

    let routines = |routine_type: Option<&'static str>| {
        let adapter = &adapter;
        async move {
            adapter
                .list_routines(database, routine_type)
                .await
                .map(|routines| {
                    routines
                        .into_iter()
                        .map(|routine| format!("{} {}", routine.routine_type, routine.name))
                        .collect::<Vec<_>>()
                })
        }
    };
    assert_eq!(
        routines(None).await.unwrap(),
        ["FUNCTION r`1", "PROCEDURE r`1"]
    );
    for routine in adapter.list_routines(database, None).await.unwrap() {
        // 形如 2026-01-02 03:04:05。
        assert_eq!(routine.created.unwrap().len(), 19);
        assert_eq!(routine.last_altered.unwrap().len(), 19);
    }
    assert_eq!(
        routines(Some("procedure")).await.unwrap(),
        ["PROCEDURE r`1"]
    );
    assert!(routines(Some("VIEW"))
        .await
        .unwrap_err()
        .starts_with("routine_type 仅支持"));
    for (routine_type, body) in [("PROCEDURE", "SELECT 1"), ("function", "RETURN 2")] {
        let definition = adapter
            .routine_definition(database, "r`1", routine_type, None)
            .await
            .unwrap();
        assert!(definition.contains(body), "{definition}");
    }
    // 同名的存储过程和函数互不影响。
    adapter
        .drop_routine(database, "r`1", "PROCEDURE", None)
        .await
        .unwrap();
    assert_eq!(routines(None).await.unwrap(), ["FUNCTION r`1"]);

    let definition = adapter.event_definition(database, "e`1").await.unwrap();
    assert!(definition.contains("SELECT 3"), "{definition}");
    for (enabled, status) in [(false, "DISABLED"), (true, "ENABLED")] {
        adapter
            .set_event_enabled(database, "e`1", enabled)
            .await
            .unwrap();
        let events = adapter.list_events(database).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!((&*events[0].name, &*events[0].status), ("e`1", status));
    }
    adapter.drop_event(database, "e`1").await.unwrap();
    assert!(adapter.list_events(database).await.unwrap().is_empty());
    adapter.drop_database(database).await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_index_and_foreign_key_lifecycle() {
    use mysql_async::prelude::*;
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let (pool, adapter) = mysql_adapter(&url);
    let database = "adapter_objects";
    adapter.create_database(database, CHARSET).await.unwrap();
    let mut conn = pool.get_conn().await.unwrap();
    for sql in [
        "CREATE TABLE adapter_objects.parent \
         (id int, tenant int, PRIMARY KEY (tenant, id)) ENGINE = InnoDB",
        "CREATE TABLE adapter_objects.child \
         (parent_id int, tenant int, name varchar(64)) ENGINE = InnoDB",
        "CREATE TABLE adapter_objects.descending (id int, INDEX (id DESC)) ENGINE = InnoDB",
    ] {
        conn.query_drop(sql).await.unwrap();
    }
    // MySQL 5.7 接受但忽略 DESC，8.0 和 MariaDB 10.8 起才真正建成降序。
    let (_, descending): (String, String) = conn
        .query_first("SHOW CREATE TABLE adapter_objects.descending")
        .await
        .unwrap()
        .unwrap();
    let order = if descending.contains(" DESC") {
        "D"
    } else {
        "A"
    };

    let mut index = CreateIndexRequest {
        index_method: Some("BTREE".into()),
        comment: Some("it's".into()),
        ..index_request("i`x", "UNIQUE", &[("name", "DESC"), ("parent_id", "ASC")])
    };
    index.columns[0].length = Some(8);
    assert_index_lifecycle(
        adapter.as_ref(),
        database,
        "child",
        &index,
        &format!("i`x BTREE unique (name(8) {order}, parent_id A) it's"),
        &[
            "ALTER TABLE `adapter_objects`.`child` DROP INDEX `i``x`, ADD UNIQUE INDEX `i``x` \
             (`name`(8) DESC, `parent_id` ASC) USING BTREE COMMENT 'it''s'",
        ],
    )
    .await;

    assert_index_rebuild_keeps_original_on_failure(adapter.as_ref(), database, "child").await;
    assert_foreign_key_lifecycle(adapter.as_ref(), database).await;

    // 主键索引按主键删除。
    assert_eq!(
        index_summaries(adapter.as_ref(), database, "parent").await,
        ["PRIMARY BTREE primary unique (tenant A, id A)"]
    );
    assert_eq!(
        adapter.drop_index_sql(database, "parent", "PRIMARY").await,
        Ok("ALTER TABLE `adapter_objects`.`parent` DROP PRIMARY KEY".to_string())
    );
    adapter
        .drop_index(database, "parent", "PRIMARY")
        .await
        .unwrap();
    assert!(index_summaries(adapter.as_ref(), database, "parent")
        .await
        .is_empty());
    adapter.drop_database(database).await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向 MySQL 8.0 或 MariaDB 10.6 以上的隔离测试数据库"]
async fn mysql_live_index_rebuild_keeps_hidden_index() {
    use mysql_async::prelude::*;
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let (pool, adapter) = mysql_adapter(&url);
    let database = "adapter_hidden_index";
    adapter.create_database(database, CHARSET).await.unwrap();
    let mut conn = pool.get_conn().await.unwrap();
    let version: String = conn.query_first("SELECT VERSION()").await.unwrap().unwrap();
    let option = if version.contains("MariaDB") {
        "IGNORED"
    } else {
        "INVISIBLE"
    };
    conn.query_drop(format!(
        "CREATE TABLE adapter_hidden_index.t (a int, b int, INDEX `i'x` (a) {option}, INDEX shown (b))"
    ))
    .await
    .unwrap();
    // 第二次重建验证隐藏状态确实写入了数据库。
    for _ in 0..2 {
        for (name, suffix) in [("i'x", format!(" {option}")), ("shown", String::new())] {
            let request = unchanged_index_request(adapter.as_ref(), database, "t", name).await;
            let column = &request.columns[0].column_name;
            assert_eq!(
                adapter
                    .index_sqls(database, "t", &request, Some(name))
                    .await
                    .unwrap(),
                [format!(
                    "ALTER TABLE `{database}`.`t` DROP INDEX `{name}`, \
                     ADD INDEX `{name}` (`{column}` ASC) USING BTREE{suffix}"
                )]
            );
            adapter
                .rebuild_index(database, "t", name, &request)
                .await
                .unwrap();
        }
    }
    adapter.drop_database(database).await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向 MySQL 5.7 以上的隔离测试数据库；MariaDB 没有 ngram 解析器"]
async fn mysql_live_index_rebuild_keeps_fulltext_parser() {
    use mysql_async::prelude::*;
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let (pool, adapter) = mysql_adapter(&url);
    let database = "adapter_fulltext_parser";
    adapter.create_database(database, CHARSET).await.unwrap();
    let mut conn = pool.get_conn().await.unwrap();
    conn.query_drop(
        "CREATE TABLE adapter_fulltext_parser.t (id int PRIMARY KEY, a varchar(64), b varchar(64), \
         FULLTEXT INDEX `f``t` (a, b) WITH PARSER ngram COMMENT 'x, y', FULLTEXT INDEX plain (a))",
    )
    .await
    .unwrap();
    let show_create = "SHOW CREATE TABLE adapter_fulltext_parser.t";
    let mut request = unchanged_index_request(adapter.as_ref(), database, "t", "f`t").await;
    // 全文索引的种类和方法与表单一致。
    request.index_type = "FULLTEXT".into();
    request.index_method = None;
    let (_, before): (String, String) = conn.query_first(show_create).await.unwrap().unwrap();
    assert_eq!(
        adapter
            .index_sqls(database, "t", &request, Some("f`t"))
            .await
            .unwrap(),
        [
            "ALTER TABLE `adapter_fulltext_parser`.`t` DROP INDEX `f``t`, \
             ADD FULLTEXT INDEX `f``t` (`a`, `b`) COMMENT 'x, y' WITH PARSER `ngram`"
        ]
    );
    adapter
        .rebuild_index(database, "t", "f`t", &request)
        .await
        .unwrap();
    let (_, after): (String, String) = conn.query_first(show_create).await.unwrap().unwrap();
    let sorted = |sql: &str| {
        let mut lines: Vec<String> = sql
            .lines()
            .map(|line| line.trim().trim_end_matches(',').trim_end().to_string())
            .collect();
        lines.sort();
        lines
    };
    assert_eq!(sorted(&after), sorted(&before));
    // ngram 按两个字切分，内置解析器匹配不到词中间的内容。
    conn.query_drop("INSERT INTO adapter_fulltext_parser.t VALUES (1, '数据库管理', '')")
        .await
        .unwrap();
    let matched: Option<i32> = conn
        .query_first(
            "SELECT id FROM adapter_fulltext_parser.t WHERE MATCH (a, b) AGAINST ('据库' IN BOOLEAN MODE)",
        )
        .await
        .unwrap();
    assert_eq!(matched, Some(1));

    // 使用内置解析器的索引，以及改成普通索引时，都不带解析器。
    request.index_name = "plain".into();
    request.comment = None;
    request.columns.truncate(1);
    let plain = adapter
        .index_sqls(database, "t", &request, Some("plain"))
        .await
        .unwrap();
    request.index_type = "INDEX".into();
    let normal = adapter
        .index_sqls(database, "t", &request, Some("f`t"))
        .await
        .unwrap();
    for sql in [&plain[0], &normal[0]] {
        assert!(!sql.contains("PARSER"), "{sql}");
    }
    adapter.drop_database(database).await.unwrap();
}

/// 不做改动直接保存时，重建前后的索引定义完全相同。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向 PostgreSQL 15 以上的隔离测试数据库"]
async fn postgres_live_unchanged_index_rebuild_keeps_definition() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let pool = postgres_pool(&url, 2);
    let client = pool.get().await.unwrap();
    client
        .batch_execute(
            "CREATE SCHEMA adapter_index_attributes;
             SET search_path = adapter_index_attributes;
             CREATE EXTENSION pg_trgm;
             CREATE TABLE t (id int, \"Na\"\"me\" text, name varchar(64), note text);
             CREATE INDEX i_class ON t (name varchar_pattern_ops, name, note text_pattern_ops DESC NULLS LAST);
             CREATE INDEX i_collate ON t (\"Na\"\"me\" COLLATE \"C\" text_pattern_ops, id NULLS FIRST);
             CREATE INDEX i_expression ON t (lower(name) text_pattern_ops, (id + 1) DESC, id, \
               (id * 2), ((ARRAY['a],)', note])[1]) COLLATE \"C\");
             CREATE INDEX i_gin ON t USING gin (note gin_trgm_ops, lower(name) gin_trgm_ops);
             CREATE INDEX i_gist ON t USING gist (note gist_trgm_ops (siglen = 32)) INCLUDE (id);
             CREATE INDEX i_hash ON t USING hash (note text_pattern_ops) WITH (fillfactor = 60);
             CREATE UNIQUE INDEX i_unique ON t (id, lower(note)) INCLUDE (name, \"Na\"\"me\") \
               NULLS NOT DISTINCT WITH (fillfactor = 70) WHERE note <> ' WHERE ';
             COMMENT ON INDEX i_gin IS 'it''s';
             RESET search_path;",
        )
        .await
        .unwrap();
    let definitions = || async {
        client
            .query(
                "SELECT i.relname::text, pg_get_indexdef(i.oid), obj_description(i.oid, 'pg_class'), \
                        i.oid \
                 FROM pg_index ix JOIN pg_class i ON i.oid = ix.indexrelid \
                 WHERE ix.indrelid = 'adapter_index_attributes.t'::regclass ORDER BY 1",
                &[],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| {
                let definition: (String, String, Option<String>) =
                    (row.get(0), row.get(1), row.get(2));
                (definition, row.get::<_, u32>(3))
            })
            .unzip::<_, _, Vec<_>, Vec<_>>()
    };
    let adapter = postgres_adapter(pool.clone());
    let schema = "adapter_index_attributes";
    let (before, old_oids) = definitions().await;
    assert_eq!(before.len(), 7);
    for (name, _, _) in &before {
        let request = unchanged_index_request(adapter.as_ref(), schema, "t", name).await;
        adapter
            .rebuild_index(schema, "t", name, &request)
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
    let (after, new_oids) = definitions().await;
    assert_eq!(after, before);
    assert!(old_oids.iter().all(|oid| !new_oids.contains(oid)));

    // 改动其他部分时，未改动的表达式列和操作符类仍然保留。
    let mut request = unchanged_index_request(adapter.as_ref(), schema, "t", "i_expression").await;
    assert_eq!(request.columns[0].column_name, "lower((name)::text)");
    request.columns.truncate(2);
    request.columns.swap(0, 1);
    adapter
        .rebuild_index(schema, "t", "i_expression", &request)
        .await
        .unwrap();
    let (after, _) = definitions().await;
    assert!(
        after[2]
            .1
            .ends_with("USING btree (((id + 1)) DESC, lower((name)::text) text_pattern_ops)"),
        "{after:?}"
    );
    client
        .batch_execute("DROP SCHEMA adapter_index_attributes CASCADE")
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_index_and_foreign_key_lifecycle() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let pool = postgres_pool(&url, 2);
    pool.get()
        .await
        .unwrap()
        .batch_execute(
            "CREATE SCHEMA adapter_objects;
             CREATE TABLE adapter_objects.parent (
               id int, tenant int, code int CONSTRAINT uq_code UNIQUE,
               CONSTRAINT pk_parent PRIMARY KEY (tenant, id)
             );
             CREATE TABLE adapter_objects.child (parent_id int, tenant int, name text, \"a\"\"b\" int);
             CREATE INDEX idx_partial ON adapter_objects.child (parent_id)
               WHERE parent_id > 0 AND name <> 'a''b';
             CREATE INDEX idx_covering ON adapter_objects.child (tenant, parent_id DESC)
               INCLUDE (name, \"a\"\"b\") WHERE parent_id > 0;",
        )
        .await
        .unwrap();
    let adapter = postgres_adapter(pool);
    let schema = "adapter_objects";
    // INCLUDE 列不是键列，不出现在列清单中。
    assert_eq!(
        index_summaries(adapter.as_ref(), schema, "child").await,
        [
            "idx_covering BTREE (tenant A, parent_id D)",
            "idx_partial BTREE (parent_id A)",
        ]
    );
    // 已改为键列的 INCLUDE 列不再重复列出。
    assert_eq!(
        index_rebuild_preview(adapter.as_ref(), schema, "child", "idx_covering", "name").await,
        r#"CREATE INDEX "idx_covering" ON "adapter_objects"."child" USING btree ("name" ASC) INCLUDE ("a""b") WHERE (parent_id > 0)"#
    );
    assert_index_rebuild_keeps_clauses(
        adapter.as_ref(),
        schema,
        "child",
        "idx_covering",
        r#"INCLUDE ("name", "a""b") WHERE (parent_id > 0)"#,
    )
    .await;
    assert_index_rebuild_keeps_clauses(
        adapter.as_ref(),
        schema,
        "child",
        "idx_partial",
        "WHERE ((parent_id > 0) AND (name <> 'a''b'::text))",
    )
    .await;
    let index = CreateIndexRequest {
        comment: Some("it's".into()),
        ..index_request("i\"x", "UNIQUE", &[("name", "DESC"), ("parent_id", "ASC")])
    };
    assert_index_lifecycle(
        adapter.as_ref(),
        schema,
        "child",
        &index,
        "i\"x BTREE unique (name D, parent_id A) it's",
        &[
            r#"DROP INDEX "adapter_objects"."i""x""#,
            r#"CREATE UNIQUE INDEX "i""x" ON "adapter_objects"."child" USING btree ("name" DESC, "parent_id" ASC)"#,
            r#"COMMENT ON INDEX "adapter_objects"."i""x" IS 'it''s'"#,
        ],
    )
    .await;
    // NUL 在客户端编码时失败，此时 CREATE INDEX 已经执行。
    let invalid = "nul\0comment".to_string();
    assert_index_rolls_back_when_comment_fails(adapter.as_ref(), schema, "child", invalid).await;

    assert_index_rebuild_keeps_original_on_failure(adapter.as_ref(), schema, "child").await;
    assert_foreign_key_lifecycle(adapter.as_ref(), schema).await;

    // 约束对应的索引按约束删除。
    assert_eq!(
        index_summaries(adapter.as_ref(), schema, "parent").await,
        [
            "pk_parent BTREE primary unique (tenant A, id A)",
            "uq_code BTREE unique (code A)",
        ]
    );
    for name in ["pk_parent", "uq_code"] {
        assert_eq!(
            adapter.drop_index_sql(schema, "parent", name).await,
            Ok(format!(
                r#"ALTER TABLE "adapter_objects"."parent" DROP CONSTRAINT "{name}""#
            ))
        );
        adapter.drop_index(schema, "parent", name).await.unwrap();
    }
    assert!(index_summaries(adapter.as_ref(), schema, "parent")
        .await
        .is_empty());
    for table in ["child", "parent"] {
        adapter.drop_table(schema, table).await.unwrap();
    }
    adapter.drop_database(schema).await.unwrap();
}

pub(super) fn sqlserver_live_adapter() -> (super::sqlserver::SqlServerPool, Box<dyn DatabaseAdapter>)
{
    sqlserver_live_adapter_as(None)
}

/// `login` 指定的登录名须与地址中的用户使用相同的密码。
pub(super) fn sqlserver_live_adapter_as(
    login: Option<&str>,
) -> (super::sqlserver::SqlServerPool, Box<dyn DatabaseAdapter>) {
    let url = std::env::var("DB_CONNECT_TEST_SQLSERVER_URL").expect("isolated SQL Server URL");
    let url = reqwest::Url::parse(&url).unwrap();
    let (host, port) = (url.host_str().unwrap(), url.port().unwrap());
    let config: ConnectionConfig = serde_json::from_value(serde_json::json!({
        "database_type": "sqlserver",
        "name": "t",
        "host": host,
        "port": port,
        "username": login.unwrap_or(url.username()),
        "password": url.password().unwrap(),
        "database": url.path().trim_start_matches('/'),
        "ssl_mode": "required_insecure",
    }))
    .unwrap();
    let handle = build_sqlserver_pool(host, port, &config).unwrap();
    let pool = handle.pool.clone();
    (pool, DatabasePoolHandle::SqlServer(handle).into_adapter())
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_index_and_foreign_key_lifecycle() {
    let (pool, adapter) = sqlserver_live_adapter();
    let schema = "adapter_objects";
    adapter.create_database(schema, CHARSET).await.unwrap();
    pool.get()
        .await
        .unwrap()
        .simple_query(
            "CREATE TABLE adapter_objects.parent (\
               id int NOT NULL, tenant int NOT NULL, code int CONSTRAINT uq_code UNIQUE, \
               CONSTRAINT pk_parent PRIMARY KEY (tenant, id)); \
             CREATE TABLE adapter_objects.child (parent_id int, tenant int, name nvarchar(64), [a]]b] int); \
             CREATE INDEX idx_partial ON adapter_objects.child (parent_id) WHERE parent_id > 0; \
             CREATE INDEX idx_covering ON adapter_objects.child (tenant, parent_id DESC) \
               INCLUDE (name, [a]]b]) WHERE parent_id > 0; \
             CREATE TABLE adapter_objects.columnar (a int, b int); \
             CREATE NONCLUSTERED COLUMNSTORE INDEX idx_columnar ON adapter_objects.columnar (a, b);",
        )
        .await
        .unwrap()
        .into_results()
        .await
        .unwrap();
    // 已改为键列的 INCLUDE 列不能重复列出。
    assert_eq!(
        index_rebuild_preview(adapter.as_ref(), schema, "child", "idx_covering", "name").await,
        "CREATE INDEX [idx_covering] ON [adapter_objects].[child] ([name] ASC) INCLUDE ([a]]b]) WHERE ([parent_id]>(0))"
    );
    // 列存储索引的列在目录中也标为 INCLUDE，但不属于 INCLUDE 子句。
    assert_eq!(
        index_rebuild_preview(adapter.as_ref(), schema, "columnar", "idx_columnar", "a").await,
        "CREATE INDEX [idx_columnar] ON [adapter_objects].[columnar] ([a] ASC)"
    );
    adapter.drop_table(schema, "columnar").await.unwrap();
    // 聚集属性不在请求中，第二次重建验证它确实写入了数据库。
    for unique in ["", "UNIQUE "] {
        let create = format!(
            "CREATE {unique}CLUSTERED INDEX idx_clustered ON adapter_objects.child (tenant)"
        );
        pool.get()
            .await
            .unwrap()
            .simple_query(create)
            .await
            .unwrap()
            .into_results()
            .await
            .unwrap();
        for _ in 0..2 {
            let mut request =
                unchanged_index_request(adapter.as_ref(), schema, "child", "idx_clustered").await;
            // SQL Server 表单不提交索引方法。
            request.index_method = None;
            assert_eq!(
                adapter
                    .index_sqls(schema, "child", &request, Some("idx_clustered"))
                    .await
                    .unwrap()[1],
                format!(
                    "CREATE {unique}CLUSTERED INDEX [idx_clustered] \
                     ON [adapter_objects].[child] ([tenant] ASC)"
                )
            );
            adapter
                .rebuild_index(schema, "child", "idx_clustered", &request)
                .await
                .unwrap();
        }
        adapter
            .drop_index(schema, "child", "idx_clustered")
            .await
            .unwrap();
    }
    assert_index_rebuild_keeps_clauses(
        adapter.as_ref(),
        schema,
        "child",
        "idx_covering",
        "INCLUDE ([name], [a]]b]) WHERE ([parent_id]>(0))",
    )
    .await;
    assert_index_rebuild_keeps_clauses(
        adapter.as_ref(),
        schema,
        "child",
        "idx_partial",
        "WHERE ([parent_id]>(0))",
    )
    .await;
    assert_index_lifecycle(
        adapter.as_ref(),
        schema,
        "child",
        &CreateIndexRequest {
            comment: Some("it's".into()),
            ..index_request("i]x", "UNIQUE", &[("name", "DESC"), ("parent_id", "ASC")])
        },
        "i]x NONCLUSTERED unique (name D, parent_id A) it's",
        &[
            "DROP INDEX [i]]x] ON [adapter_objects].[child]",
            "CREATE UNIQUE INDEX [i]]x] ON [adapter_objects].[child] ([name] DESC, [parent_id] ASC)",
            "EXEC sys.sp_addextendedproperty @name=N'MS_Description', @value=N'it''s', \
             @level0type=N'SCHEMA', @level0name=N'adapter_objects', \
             @level1type=N'TABLE', @level1name=N'child', \
             @level2type=N'INDEX', @level2name=N'i]x'",
        ],
    )
    .await;
    // 扩展属性的值上限为 7500 字节。
    let invalid = "x".repeat(4000);
    assert_index_rolls_back_when_comment_fails(adapter.as_ref(), schema, "child", invalid).await;

    assert_index_rebuild_keeps_original_on_failure(adapter.as_ref(), schema, "child").await;
    assert_foreign_key_lifecycle(adapter.as_ref(), schema).await;

    // 约束对应的索引按约束删除。
    assert_eq!(
        index_summaries(adapter.as_ref(), schema, "parent").await,
        [
            "pk_parent CLUSTERED primary unique (tenant A, id A)",
            "uq_code NONCLUSTERED unique (code A)",
        ]
    );
    for name in ["pk_parent", "uq_code"] {
        assert_eq!(
            adapter.drop_index_sql(schema, "parent", name).await,
            Ok(format!(
                "ALTER TABLE [adapter_objects].[parent] DROP CONSTRAINT [{name}]"
            ))
        );
        adapter.drop_index(schema, "parent", name).await.unwrap();
    }
    assert!(index_summaries(adapter.as_ref(), schema, "parent")
        .await
        .is_empty());
    for table in ["child", "parent"] {
        adapter.drop_table(schema, table).await.unwrap();
    }
    adapter.drop_database(schema).await.unwrap();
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
    // MySQL 8.0 不再返回整数的显示宽度，比较时一律去掉。
    let columns = "SELECT GROUP_CONCAT(CONCAT(COLUMN_NAME, ' ', \
                   REPLACE(COLUMN_TYPE, 'bigint(20)', 'bigint'), ' ', COLUMN_KEY) \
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
    assert_eq!(state.as_deref(), Some("code bigint "));

    // 列定义本身失败时没有任何提交需要上报。
    alter.old_name = "code".into();
    alter.default_value = Some("x".into());
    let error = adapter
        .alter_column(database, "items", &alter, &on_committed)
        .await
        .unwrap_err();
    assert!(error.starts_with("修改列失败: "), "{error}");
    assert_eq!(commits.load(Ordering::SeqCst), 0);

    // 去掉重复值后主键设置成功，再取消主键。
    adapter.truncate_table(database, "items").await.unwrap();
    alter.default_value = None;
    for (is_primary, expected) in [(true, "code bigint PRI"), (false, "code bigint ")] {
        alter.is_primary = Some(is_primary);
        adapter
            .alter_column(database, "items", &alter, &on_committed)
            .await
            .unwrap();
        assert_eq!(commits.swap(0, Ordering::SeqCst), 1);
        let state: Option<String> = conn.query_first(columns).await.unwrap();
        assert_eq!(state.as_deref(), Some(expected));
    }

    // 往复合主键中增加列时，原有的列顺序不变。
    adapter
        .execute_sync_statement(
            "CREATE TABLE adapter_ddl_columns.pairs (a int, b int, c int NOT NULL, PRIMARY KEY (b, a))",
        )
        .await
        .unwrap();
    let extend = AlterColumnRequest {
        nullable: false,
        is_primary: Some(true),
        ..alter_request("c", "c", "int")
    };
    let sqls = adapter.alter_column_sqls(database, "pairs", &extend).await;
    let sqls = sqls.unwrap();
    assert!(
        sqls[1].ends_with("ADD PRIMARY KEY (`b`, `a`, `c`)"),
        "{sqls:?}"
    );
    let keys = adapter.primary_keys(database, "pairs").await;
    assert_eq!(keys.unwrap(), ["b", "a"]);
    adapter.drop_database(database).await.unwrap();
}

/// 改注释再清空、同时原地“移动”，都不应改变列的其他属性。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_alter_column_keeps_unedited_attributes() {
    use mysql_async::prelude::*;
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let (pool, adapter) = mysql_adapter(&url);
    let mut conn = pool.get_conn().await.unwrap();
    let database = "adapter_ddl_attributes";
    adapter.create_database(database, CHARSET).await.unwrap();
    conn.query_drop(format!(
        r"CREATE TABLE {database}.items (
            id INT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
            empty_default VARCHAR(20) NOT NULL DEFAULT '',
            charset_default VARCHAR(20) CHARACTER SET latin1 COLLATE latin1_bin
                NOT NULL DEFAULT 'it''s \\ x',
            choice ENUM('a','B, )') CHARACTER SET latin1 DEFAULT 'a',
            flag BIT(1) NOT NULL DEFAULT b'1',
            bits BIT(8) DEFAULT b'101',
            virtual_text VARCHAR(40) CHARACTER SET latin1
                GENERATED ALWAYS AS (CONCAT(empty_default, 'it\'s ) NOT NULL, ')) VIRTUAL,
            stored_sum INT GENERATED ALWAYS AS ((flag * 2) + 1) STORED,
            touched DATETIME(3) DEFAULT CURRENT_TIMESTAMP(3) ON UPDATE CURRENT_TIMESTAMP(3),
            stamp TIMESTAMP NULL,
            body TEXT COLLATE utf8mb4_bin,
            payload JSON,
            status ENUM('男','女','it''s; -- \\ `/*') NOT NULL DEFAULT '女'
        ) DEFAULT CHARSET = utf8mb4"
    ))
    .await
    .unwrap();
    let before = adapter.table_definition(database, "items").await.unwrap();

    let columns = adapter.table_structure(database, "items").await.unwrap();
    assert_eq!(columns.len(), 13);
    for (index, column) in columns.iter().enumerate() {
        let placement = match index.checked_sub(1) {
            None => AlterColumnPlacement::First,
            Some(previous) => AlterColumnPlacement::After {
                column: columns[previous].name.clone(),
            },
        };
        let mut request = AlterColumnRequest {
            nullable: column.nullable,
            default_value: column.default_value.clone(),
            extra: column.extra.clone(),
            column_placement: Some(placement),
            ..alter_request(&column.name, &column.name, &column.column_type)
        };
        for comment in ["改动", ""] {
            request.comment = comment.into();
            adapter
                .alter_column(database, "items", &request, &|| ())
                .await
                .unwrap_or_else(|e| panic!("{}: {e}", column.name));
        }
        let after = adapter.table_definition(database, "items").await.unwrap();
        assert_eq!(after, before, "{}", column.name);
    }

    // 改名再改回；MariaDB 的 JSON 列带有引用自身的 CHECK。
    let payload = &columns[11];
    for (old_name, new_name) in [("payload", "renamed"), ("renamed", "payload")] {
        let request = alter_request(old_name, new_name, &payload.column_type);
        adapter
            .alter_column(database, "items", &request, &|| ())
            .await
            .unwrap();
    }
    let after = adapter.table_definition(database, "items").await.unwrap();
    assert_eq!(after, before);

    // BIT 列的默认值本身也可以修改。
    let flag = AlterColumnRequest {
        nullable: false,
        default_value: Some("b'0'".into()),
        ..alter_request("flag", "flag", "bit(1)")
    };
    adapter
        .alter_column(database, "items", &flag, &|| ())
        .await
        .unwrap();
    assert_eq!(
        adapter.table_definition(database, "items").await.unwrap(),
        before.replace(
            "`flag` bit(1) NOT NULL DEFAULT b'1'",
            "`flag` bit(1) NOT NULL DEFAULT b'0'"
        )
    );
    adapter.drop_database(database).await.unwrap();
}

/// 依次预览并执行每项修改；预览中的 `COLLATE` 须与预期一致，`None` 表示不应出现。
async fn assert_alter_columns_collate(
    adapter: &dyn DatabaseAdapter,
    schema: &str,
    cases: Vec<(AlterColumnRequest, Option<&str>)>,
) {
    for (request, collation) in cases {
        let name = &request.old_name;
        let sql = adapter
            .alter_column_sqls(schema, "items", &request)
            .await
            .unwrap()
            .join(";\n");
        let actual = sql.split_once(" COLLATE ").map(|(_, rest)| rest);
        assert_eq!(actual.is_some(), collation.is_some(), "{name}: {sql}");
        if let (Some(actual), Some(expected)) = (actual, collation) {
            assert!(actual.starts_with(expected), "{name}: {sql}");
        }
        adapter
            .alter_column(schema, "items", &request, &|| ())
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}\n{sql}"));
    }
}

/// 改类型、长度或可空性时，列保留原排序规则。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_alter_column_keeps_collation() {
    let (pool, adapter) = sqlserver_live_adapter();
    let schema = "adapter_collation";
    for sql in [
        "CREATE SCHEMA adapter_collation",
        "CREATE TYPE adapter_collation.phone FROM varchar(20)",
        "CREATE TABLE adapter_collation.items (\
           longer varchar(20) COLLATE Latin1_General_BIN2 NOT NULL PRIMARY KEY, \
           nullable varchar(20) COLLATE Latin1_General_BIN2 NOT NULL, \
           number varchar(20) COLLATE Latin1_General_BIN2 NULL, \
           text_from_number int NULL, \
           rebuilt varchar(20) COLLATE Latin1_General_BIN2 NOT NULL \
             CONSTRAINT df_rebuilt DEFAULT 'a', \
           old_name varchar(20) COLLATE Latin1_General_BIN2 NULL, \
           alias adapter_collation.phone NULL, \
           renamed_only varchar(20) COLLATE Latin1_General_BIN2 NULL)",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    let database_default = "SQL_Latin1_General_CP1_CI_AS";
    let required = |request| AlterColumnRequest {
        nullable: false,
        ..request
    };
    let binary = Some("Latin1_General_BIN2");
    assert_alter_columns_collate(
        adapter.as_ref(),
        schema,
        vec![
            (
                required(alter_request("longer", "longer", "varchar(40)")),
                binary,
            ),
            (alter_request("nullable", "nullable", "varchar(20)"), binary),
            (alter_request("number", "number", "int"), None),
            (
                alter_request("text_from_number", "text_from_number", "varchar(20)"),
                None,
            ),
            (
                AlterColumnRequest {
                    default_value: Some("('a')".into()),
                    ..required(alter_request("rebuilt", "rebuilt", "nvarchar(30)"))
                },
                binary,
            ),
            (alter_request("old_name", "new_name", "nchar(30)"), binary),
            (
                alter_request("alias", "alias", "varchar(40)"),
                Some(database_default),
            ),
            (
                alter_request("renamed_only", "renamed", "varchar(20)"),
                None,
            ),
        ],
    )
    .await;

    let rows = pool
        .get()
        .await
        .unwrap()
        .simple_query(
            "SELECT CONCAT(c.name, N'|', t.name, N'|', c.max_length, N'|', c.is_nullable, N'|', \
                    c.collation_name, N'|', dc.name, dc.definition) AS item \
             FROM sys.columns c JOIN sys.types t ON t.user_type_id = c.user_type_id \
             LEFT JOIN sys.default_constraints dc ON dc.object_id = c.default_object_id \
             WHERE c.object_id = OBJECT_ID(N'adapter_collation.items') ORDER BY c.column_id",
        )
        .await
        .unwrap()
        .into_first_result()
        .await
        .unwrap();
    let columns = rows.iter().map(|row| row.get::<&str, _>("item").unwrap());
    assert_eq!(
        columns.collect::<Vec<_>>(),
        [
            "longer|varchar|40|0|Latin1_General_BIN2|",
            "nullable|varchar|20|1|Latin1_General_BIN2|",
            "number|int|4|1||",
            "text_from_number|varchar|20|1|SQL_Latin1_General_CP1_CI_AS|",
            "rebuilt|nvarchar|60|0|Latin1_General_BIN2|df_rebuilt('a')",
            "new_name|nchar|60|1|Latin1_General_BIN2|",
            "alias|varchar|40|1|SQL_Latin1_General_CP1_CI_AS|",
            "renamed|varchar|20|1|Latin1_General_BIN2|",
        ]
    );
    for sql in [
        "DROP TABLE adapter_collation.items",
        "DROP TYPE adapter_collation.phone",
        "DROP SCHEMA adapter_collation",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
}

/// 改类型或长度时，列保留原排序规则；类型文本中自带的 `COLLATE` 优先。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_alter_column_keeps_collation() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let pool = postgres_pool(&url, 4);
    let adapter = postgres_adapter(pool.clone());
    let schema = "adapter collation";
    for sql in [
        r#"DROP SCHEMA IF EXISTS "adapter collation" CASCADE"#,
        r#"CREATE SCHEMA "adapter collation""#,
        r#"CREATE COLLATION "adapter collation"."My ""C""" FROM "C""#,
        r#"CREATE DOMAIN "adapter collation".code AS text COLLATE "POSIX""#,
        r#"CREATE TABLE "adapter collation".items (
             longer varchar(20) COLLATE "C" PRIMARY KEY,
             custom varchar(20) COLLATE "adapter collation"."My ""C""" DEFAULT 'a',
             number varchar(20) COLLATE "C",
             text_from_number int,
             old_name varchar(20) COLLATE "C",
             listed varchar(20)[] COLLATE "C",
             domain "adapter collation".code,
             plain varchar(20),
             explicit varchar(20) COLLATE "C",
             nullable varchar(20) COLLATE "C" NOT NULL)"#,
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    let c = Some(r#""pg_catalog"."C""#);
    assert_alter_columns_collate(
        adapter.as_ref(),
        schema,
        vec![
            (
                AlterColumnRequest {
                    nullable: false,
                    ..alter_request("longer", "longer", "varchar(40)")
                },
                c,
            ),
            (
                AlterColumnRequest {
                    default_value: Some("'a'::character varying".into()),
                    ..alter_request("custom", "custom", "text")
                },
                Some(r#""adapter collation"."My ""C""""#),
            ),
            (
                alter_request("text_from_number", "text_from_number", "text"),
                None,
            ),
            (alter_request("old_name", "new_name", "char(30)"), c),
            (alter_request("listed", "listed", "text[]"), c),
            (
                alter_request("domain", "domain", "varchar(40)"),
                Some(r#""pg_catalog"."POSIX""#),
            ),
            (alter_request("plain", "plain", "varchar(40)"), None),
            (
                alter_request("explicit", "explicit", r#"varchar(40) COLLATE "POSIX""#),
                Some(r#""POSIX""#),
            ),
            (
                alter_request("nullable", "nullable", "character varying(20)"),
                None,
            ),
        ],
    )
    .await;
    // varchar 不能自动转换为 int，只检查预览。
    let sqls = adapter
        .alter_column_sqls(schema, "items", &alter_request("number", "number", "int"))
        .await
        .unwrap();
    assert_eq!(
        sqls,
        [r#"ALTER TABLE "adapter collation"."items" ALTER COLUMN "number" TYPE int"#]
    );

    let rows = pool
        .get()
        .await
        .unwrap()
        .query(
            "SELECT concat_ws('|', a.attname, format_type(a.atttypid, a.atttypmod), \
                    a.attnotnull, c.collname) \
             FROM pg_attribute a LEFT JOIN pg_collation c ON c.oid = a.attcollation \
             WHERE a.attrelid = '\"adapter collation\".items'::regclass AND a.attnum > 0 \
             ORDER BY a.attnum",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        rows.iter().map(|row| row.get(0)).collect::<Vec<String>>(),
        [
            "longer|character varying(40)|t|C",
            "custom|text|f|My \"C\"",
            "number|character varying(20)|f|C",
            "text_from_number|text|f|default",
            "new_name|character(30)|f|C",
            "listed|text[]|f|C",
            "domain|character varying(40)|f|POSIX",
            "plain|character varying(40)|f|default",
            "explicit|character varying(40)|f|POSIX",
            "nullable|character varying(20)|f|C",
        ]
    );
    adapter
        .execute_sync_statement(r#"DROP SCHEMA "adapter collation" CASCADE"#)
        .await
        .unwrap();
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

    // 重命名不能迁移的对象：动手之前就拒绝，对象保留且不留下新库。
    let mut conn = pool.get_conn().await.unwrap();
    let blocked_exists = format!("SHOW DATABASES LIKE '{blocked}'");
    for (create, drop, expected) in [
        ("VIEW {db}.v AS SELECT 1", "VIEW {db}.v", "1 个视图"),
        (
            "TRIGGER {db}.tr BEFORE INSERT ON {db}.items FOR EACH ROW SET NEW.id = NEW.id",
            "TRIGGER {db}.tr",
            "1 个触发器",
        ),
        (
            "PROCEDURE {db}.p() SELECT 1",
            "PROCEDURE {db}.p",
            "1 个存储过程或函数",
        ),
        (
            "FUNCTION {db}.f() RETURNS INT DETERMINISTIC RETURN 1",
            "FUNCTION {db}.f",
            "1 个存储过程或函数",
        ),
        (
            "EVENT {db}.e ON SCHEDULE EVERY 1 DAY DO SELECT 1",
            "EVENT {db}.e",
            "1 个事件",
        ),
    ] {
        conn.query_drop(format!("CREATE {}", create.replace("{db}", &target)))
            .await
            .unwrap();
        let error = adapter
            .rename_database(&target, &blocked, CHARSET, &on_committed)
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{error}");
        assert!(committed.lock().unwrap().is_empty());
        let leftover: Option<String> = conn.query_first(&blocked_exists).await.unwrap();
        assert_eq!(leftover, None);
        // DROP 不带 IF EXISTS：对象已丢失时会在这里失败。
        conn.query_drop(format!("DROP {}", drop.replace("{db}", &target)))
            .await
            .unwrap();
    }

    // 迁移被服务器拒绝：删除刚建的空库，创建和删除各上报一次。
    // `RENAME TABLE` 需要新表的 INSERT 权限，用缺少该权限的账号触发。
    let user = "'adapter_rename'@'%'";
    conn.query_drop(format!("DROP USER IF EXISTS {user}"))
        .await
        .unwrap();
    conn.query_drop(format!("CREATE USER {user} IDENTIFIED BY 'adapter_rename'"))
        .await
        .unwrap();
    let limited_opts =
        mysql_async::OptsBuilder::from_opts(mysql_async::Opts::from_url(&url).unwrap())
            .user(Some("adapter_rename"))
            .pass(Some("adapter_rename"))
            .db_name(None::<String>);
    let rename_as_limited = || async {
        let limited = mysql_async::Pool::new(limited_opts.clone());
        let adapter = DatabasePoolHandle::MySql(limited.clone()).into_adapter();
        let result = adapter
            .rename_database(&target, &blocked, CHARSET, &on_committed)
            .await;
        limited.disconnect().await.unwrap();
        result
    };
    let grant = |privileges: &str| format!("GRANT {privileges} ON *.* TO {user}");
    conn.query_drop(grant("CREATE, DROP, ALTER, EVENT, EXECUTE"))
        .await
        .unwrap();
    let error = rename_as_limited().await.unwrap_err();
    assert!(error.contains("迁移 1 张表失败"), "{error}");
    assert!(error.contains("新建的数据库已删除"), "{error}");
    assert_eq!(
        std::mem::take(&mut *committed.lock().unwrap()),
        [blocked.as_str(), blocked.as_str()]
    );
    let leftover: Option<String> = conn.query_first(&blocked_exists).await.unwrap();
    assert_eq!(leftover, None);

    // 账号看不到例程或事件时不能当作没有，否则会随旧库被静默删除。
    conn.query_drop(format!("CREATE PROCEDURE {target}.p() SELECT 1"))
        .await
        .unwrap();
    for (missing, kind) in [("EXECUTE", "存储过程或函数"), ("EVENT", "事件")] {
        conn.query_drop(format!("REVOKE ALL PRIVILEGES, GRANT OPTION FROM {user}"))
            .await
            .unwrap();
        // 库级授权：全局 SELECT 会让例程可见。
        let privileges = [
            "CREATE", "DROP", "ALTER", "INSERT", "SELECT", "EVENT", "EXECUTE",
        ]
        .into_iter()
        .filter(|privilege| *privilege != missing)
        .collect::<Vec<_>>()
        .join(", ");
        for database in [&target, &blocked] {
            conn.query_drop(format!("GRANT {privileges} ON {database}.* TO {user}"))
                .await
                .unwrap();
        }
        let error = rename_as_limited().await.unwrap_err();
        assert!(
            error.contains(&format!("无法确认数据库 '{target}' 中是否有{kind}")),
            "{error}"
        );
        assert!(committed.lock().unwrap().is_empty());
    }
    conn.query_drop(format!("DROP PROCEDURE {target}.p"))
        .await
        .unwrap();

    // 权限足够且只有表时，普通账号仍可重命名。
    conn.query_drop(format!("GRANT ALL ON {target}.* TO {user}"))
        .await
        .unwrap();
    conn.query_drop(format!("GRANT ALL ON {blocked}.* TO {user}"))
        .await
        .unwrap();
    rename_as_limited().await.unwrap();
    conn.query_drop(format!("DROP USER {user}")).await.unwrap();

    adapter.drop_database(&blocked).await.unwrap();
    assert!(adapter.drop_database(&target).await.is_err());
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
    // 先删除旧主键，改完列定义再添加新主键。
    assert!(sqls[0].contains("DROP CONSTRAINT"), "{sqls:?}");
    assert!(sqls[1].contains("RENAME COLUMN"), "{sqls:?}");
    assert!(sqls.last().unwrap().contains("ADD PRIMARY KEY"), "{sqls:?}");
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

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_structure_and_defaults() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let adapter = postgres_adapter(postgres_pool(&url, 4));
    let schema = "ddl_types";
    for sql in [
        "DROP SCHEMA IF EXISTS ddl_types CASCADE",
        "CREATE SCHEMA ddl_types",
        "CREATE TYPE ddl_types.\"Mood\" AS ENUM ('ok', 'bad')",
        "CREATE TABLE ddl_types.items (id serial, code varchar(8)[] DEFAULT '{}', ratio float8, \
         at timestamptz(3) DEFAULT (now() AT TIME ZONE 'utc'), amount numeric(10,2) DEFAULT 1.5, \
         feel ddl_types.\"Mood\" DEFAULT 'ok', seq bigint GENERATED ALWAYS AS IDENTITY, \
         note text DEFAULT 'it''s', PRIMARY KEY (id))",
        "ALTER TABLE ddl_types.items DROP COLUMN ratio, ADD COLUMN ratio float8",
        "COMMENT ON COLUMN ddl_types.items.ratio IS '比例'",
        "CREATE MATERIALIZED VIEW ddl_types.totals AS SELECT id, amount FROM ddl_types.items",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    let types = async |table: &str| {
        let columns = adapter.table_structure(schema, table).await.unwrap();
        columns
            .into_iter()
            .map(|c| format!("{} {} {}", c.name, c.column_type, c.key))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        types("items").await,
        [
            "id integer PRI",
            "code character varying(8)[] ",
            "at timestamp(3) with time zone ",
            "amount numeric(10,2) ",
            "feel ddl_types.\"Mood\" ",
            "seq bigint ",
            "note text ",
            "ratio double precision ",
        ]
    );
    let totals = ["id integer ", "amount numeric(10,2) "];
    assert_eq!(types("totals").await, totals);
    let items = adapter.table_structure(schema, "items").await.unwrap();
    assert_eq!(items[5].extra, "identity");
    assert_eq!(items[7].comment, "比例");
    assert_eq!((items[0].nullable, items[1].nullable), (false, true));

    // 表定义可以直接执行。
    let ddl = adapter.table_definition(schema, "items").await.unwrap();
    let copy = ddl.replace("\"items\"", "\"copy\"");
    adapter
        .execute_sync_statement(copy.split(";\n").next().unwrap())
        .await
        .unwrap();
    let defaults = async |table: &str| {
        let columns = adapter.table_structure(schema, table).await.unwrap();
        columns
            .into_iter()
            .map(|c| c.default_value)
            .collect::<Vec<_>>()
    };
    assert_eq!(defaults("copy").await, defaults("items").await);

    // 取消主键的同时允许 NULL，并改用函数作为默认值。
    let alter = AlterColumnRequest {
        default_value: Some("length('x''y')".into()),
        is_primary: Some(false),
        ..alter_request("id", "id", "integer")
    };
    adapter
        .alter_column(schema, "items", &alter, &|| ())
        .await
        .unwrap();
    let add = AddColumnRequest {
        default_value: Some("gen_random_uuid()".into()),
        ..add_request("token", "uuid")
    };
    adapter.add_column(schema, "items", &add).await.unwrap();
    let items = adapter.table_structure(schema, "items").await.unwrap();
    let id = &items[0];
    assert_eq!((id.nullable, id.key.as_str()), (true, ""));
    assert_eq!(id.default_value.as_deref(), Some("length('x''y'::text)"));
    let token = items.last().unwrap();
    assert_eq!(token.default_value.as_deref(), Some("gen_random_uuid()"));
    adapter
        .execute_sync_statement("DROP SCHEMA ddl_types CASCADE")
        .await
        .unwrap();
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

fn clickhouse_live_client() -> clickhouse_rs::Client {
    clickhouse_rs::Client::default()
        .with_url(std::env::var("CLICKHOUSE_URL").expect("isolated ClickHouse URL"))
        .with_user(std::env::var("CLICKHOUSE_USER").unwrap_or_else(|_| "default".into()))
        .with_password(std::env::var("CLICKHOUSE_PASSWORD").unwrap_or_default())
}

#[tokio::test]
#[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
async fn clickhouse_live_ddl() {
    let adapter = clickhouse_adapter(clickhouse_live_client());
    adapter.create_database("ddl_a", CHARSET).await.unwrap();
    adapter
        .rename_database("ddl_a", "ddl_b", CHARSET, &|_| ())
        .await
        .unwrap();
    assert_table_lifecycle(adapter.as_ref(), "ddl_b", request("items", "UInt64", "")).await;
    adapter.drop_database("ddl_b").await.unwrap();
    assert!(adapter.drop_database("ddl_b").await.is_err());
}

/// 空请求和超限请求在借出连接之前处理；探活失败返回 false 而不是报错。
#[tokio::test]
async fn metadata_reads_handle_unreachable_servers_and_request_limits() {
    let oversized = (0..257).map(|i| format!("db{i}")).collect::<Vec<_>>();
    for (database_type, adapter) in offline_adapters() {
        assert!(adapter.list_tables_batch(&[]).await.unwrap().is_empty());
        let error = adapter.list_tables_batch(&oversized).await.unwrap_err();
        assert!(error.contains("256"), "{database_type:?}: {error}");
        // SQLite 是进程内数据库，始终可用。
        assert_eq!(
            adapter.ping().await,
            database_type == DatabaseType::Sqlite,
            "{database_type:?}"
        );
    }
}

#[tokio::test]
async fn table_definition_and_database_info_keep_engine_specific_results() {
    for (database_type, adapter) in offline_adapters() {
        let definition = adapter.table_definition("app", "t").await.unwrap_err();
        let info = adapter.database_info("app").await;
        let unsupported = match database_type {
            DatabaseType::Sqlite => Some(DatabasePoolHandle::sqlite_unsupported_error()),
            DatabaseType::SqlServer => Some(DatabasePoolHandle::sqlserver_unsupported_error()),
            DatabaseType::ClickHouse => Some(DatabasePoolHandle::clickhouse_unsupported_error()),
            DatabaseType::MySql | DatabaseType::Postgres => None,
        };
        if let Some(message) = unsupported {
            assert_eq!(definition, message);
        }
        match database_type {
            DatabaseType::Postgres | DatabaseType::ClickHouse => {
                let info = info.unwrap();
                assert_eq!(info.name, "app");
                assert_eq!((info.character_set, info.collation), Default::default());
            }
            DatabaseType::Sqlite | DatabaseType::SqlServer => {
                assert_eq!(info.unwrap_err(), definition);
            }
            DatabaseType::MySql => assert!(info.is_err()),
        }
    }
}

/// 库中须有表 items(id 主键, name) 和视图 items_view(id)；各测试用 `execute_sync_statement` 建表，
/// 同时验证它能执行该引擎的 DDL。
async fn assert_metadata_reads(adapter: &dyn DatabaseAdapter, database: &str) {
    assert!(adapter.ping().await);
    let databases = adapter.list_databases().await.unwrap();
    assert!(databases.iter().any(|name| name == database));

    let tables = adapter.list_tables(database).await.unwrap();
    let summary = tables
        .iter()
        .map(|table| (table.name.as_str(), table.table_type.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(summary, [("items", "TABLE"), ("items_view", "VIEW")]);
    let groups = adapter
        .list_tables_batch(&[database.to_string()])
        .await
        .unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].database, database);
    assert_eq!(
        serde_json::to_value(&groups[0].tables).unwrap(),
        serde_json::to_value(&tables).unwrap()
    );

    let columns = adapter.table_structure(database, "items").await.unwrap();
    let names = columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>();
    assert_eq!(names, ["id", "name"]);
    assert_eq!(
        adapter.primary_keys(database, "items").await.unwrap(),
        ["id"]
    );

    // 结构对比与同步只处理表，不含视图。
    let snapshot = load_sync_schema_snapshot(adapter, database).await.unwrap();
    assert_eq!(snapshot.tables.len(), 1);
    assert_eq!(snapshot.tables[0].name, "items");
    let columns = snapshot.tables[0].columns.iter();
    assert_eq!(
        columns
            .map(|(name, column)| (name.as_str(), column.primary_key))
            .collect::<Vec<_>>(),
        [("id", true), ("name", false)]
    );
    assert_eq!(snapshot.metadata.keys().collect::<Vec<_>>(), ["items"]);
    let error = adapter.execute_sync_statement("BROKEN").await.unwrap_err();
    assert!(error.contains("同步 DDL"), "{error}");

    let completion = adapter.sql_completion_metadata(None).await.unwrap();
    assert_eq!(completion.databases, databases);
    assert!(completion.tables.is_empty() && completion.columns.is_empty());
    let completion = adapter
        .sql_completion_metadata(Some(database))
        .await
        .unwrap();
    assert_eq!(completion.databases, databases);
    let names = completion.tables.iter().map(|t| t.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["items", "items_view"]);
    let columns = completion
        .columns
        .iter()
        .map(|c| format!("{}.{}", c.table, c.name))
        .collect::<Vec<_>>();
    assert_eq!(columns, ["items.id", "items.name", "items_view.id"]);
    assert!(completion.columns.iter().all(|c| c.data_type.is_some()));
}

#[tokio::test]
async fn sqlite_metadata_reads() {
    let adapter = sqlite_adapter();
    for sql in [
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)",
        "CREATE VIEW items_view AS SELECT id FROM items",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    assert_metadata_reads(adapter.as_ref(), "main").await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_metadata_reads() {
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let (pool, adapter) = mysql_adapter(&url);
    let database = "adapter_meta`1";
    adapter.create_database(database, CHARSET).await.unwrap();
    for sql in [
        "CREATE TABLE `adapter_meta``1`.items (id int PRIMARY KEY, name varchar(20))",
        "CREATE VIEW `adapter_meta``1`.items_view AS SELECT id FROM `adapter_meta``1`.items",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }

    assert_metadata_reads(adapter.as_ref(), database).await;
    let info = adapter.database_info(database).await.unwrap();
    assert_eq!(info.name, database);
    assert_eq!(info.character_set, CHARSET.character_set);
    assert_eq!(info.collation, CHARSET.collation);
    for (table, prefix) in [("items", "CREATE TABLE"), ("items_view", "CREATE ")] {
        let definition = adapter.table_definition(database, table).await.unwrap();
        assert!(definition.starts_with(prefix), "{definition}");
    }
    assert!(adapter.database_info("adapter_missing").await.is_err());
    assert!(adapter.list_tables("adapter_missing").await.is_err());

    adapter.drop_database(database).await.unwrap();
    pool.disconnect().await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_metadata_reads() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    // 取表定义时会同时占用两条连接。
    let pool = postgres_pool(&url, 2);
    let adapter = postgres_adapter(pool);
    for sql in [
        "CREATE SCHEMA adapter_meta",
        "CREATE TABLE adapter_meta.items (id int PRIMARY KEY, name text)",
        "CREATE VIEW adapter_meta.items_view AS SELECT id FROM adapter_meta.items",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    assert_metadata_reads(adapter.as_ref(), "adapter_meta").await;
    let definition = adapter.table_definition("adapter_meta", "items").await;
    assert!(definition.unwrap().contains("CREATE TABLE"));
    assert!(adapter.list_tables("missing").await.unwrap().is_empty());
    adapter
        .execute_sync_statement("DROP SCHEMA adapter_meta CASCADE")
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_metadata_reads() {
    let (_, adapter) = sqlserver_live_adapter();
    for sql in [
        "CREATE SCHEMA adapter_meta",
        "CREATE TABLE adapter_meta.items (id int NOT NULL PRIMARY KEY, name nvarchar(20))",
        "CREATE VIEW adapter_meta.items_view AS SELECT id FROM adapter_meta.items",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    assert_metadata_reads(adapter.as_ref(), "adapter_meta").await;
    assert!(adapter.list_tables("missing").await.unwrap().is_empty());
    for sql in [
        "DROP VIEW adapter_meta.items_view",
        "DROP TABLE adapter_meta.items",
        "DROP SCHEMA adapter_meta",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
}

#[tokio::test]
#[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
async fn clickhouse_live_metadata_reads() {
    let adapter = clickhouse_adapter(clickhouse_live_client());
    adapter
        .create_database("adapter_meta", CHARSET)
        .await
        .unwrap();
    for sql in [
        "CREATE TABLE adapter_meta.items (id UInt64, name String) ENGINE = MergeTree ORDER BY id",
        "CREATE VIEW adapter_meta.items_view AS SELECT id FROM adapter_meta.items",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    assert_metadata_reads(adapter.as_ref(), "adapter_meta").await;
    assert!(adapter.list_tables("missing").await.unwrap().is_empty());
    adapter.drop_database("adapter_meta").await.unwrap();
}

fn row(value: serde_json::Value) -> HashMap<String, serde_json::Value> {
    serde_json::from_value(value).unwrap()
}

fn change(primary_keys: serde_json::Value, updates: serde_json::Value) -> RowUpdate {
    RowUpdate {
        primary_keys: row(primary_keys),
        updates: row(updates),
    }
}

const CLICKHOUSE_ROW_MUTATION_ERROR: &str = "ClickHouse 暂不支持表格行级更新/删除，请使用 SQL 编辑器执行明确的 ALTER TABLE ... UPDATE/DELETE mutation";

/// 更新和删除的空参数在建立连接之前被拒绝；ClickHouse 一律返回不支持。
#[tokio::test]
async fn row_edits_are_validated_before_connecting() {
    for (database_type, adapter) in offline_adapters() {
        let expected = |message: &str| match database_type {
            DatabaseType::ClickHouse => Err(CLICKHOUSE_ROW_MUTATION_ERROR.to_string()),
            _ => Err(message.to_string()),
        };
        let key = || row(json!({"id": 1}));
        assert_eq!(
            adapter.update_row("app", "t", key(), row(json!({}))).await,
            expected("没有提供要更新的数据"),
            "{database_type:?}"
        );
        assert_eq!(
            adapter.update_row("app", "t", row(json!({})), key()).await,
            expected("没有提供主键信息"),
            "{database_type:?}"
        );
        assert_eq!(
            adapter.batch_update_rows("app", "t", vec![]).await,
            expected("没有提供要更新的数据"),
            "{database_type:?}"
        );
        // SQLite 先读取主键，再检查每一行。
        if database_type != DatabaseType::Sqlite {
            for (change, message) in [
                (change(json!({"id": 1}), json!({})), "存在没有更新内容的行"),
                (change(json!({}), json!({"id": 1})), "存在缺少主键信息的行"),
            ] {
                assert_eq!(
                    adapter.batch_update_rows("app", "t", vec![change]).await,
                    expected(message),
                    "{database_type:?}"
                );
            }
        }
        // SQL Server 先连接并读取定位列，再检查要删除的行。
        if database_type != DatabaseType::SqlServer {
            assert_eq!(
                adapter.delete_rows("app", "t", vec![]).await,
                expected("没有提供要删除的行"),
                "{database_type:?}"
            );
        }
    }
}

/// 库中须有空表 items(tenant, id, name)，主键为 (tenant, id)。
/// `read` 不经过适配器，按主键顺序把各行读成 `tenant/id:name`，以 ` | ` 连接。
async fn assert_row_lifecycle<F: Future<Output = String>>(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    read: impl Fn() -> F,
) {
    let key = |id: i32| json!({"tenant": 1, "id": id});
    let values = |id: i32, name: &str| row(json!({"tenant": 1, "id": id, "name": name}));
    for (id, name) in [(1, "it's 甲"), (2, "b"), (3, "c")] {
        let inserted = adapter.insert_row(database, "items", values(id, name));
        assert_eq!(inserted.await, Ok(1));
    }
    let duplicate = adapter.insert_row(database, "items", values(1, "x"));
    assert!(duplicate.await.is_err());
    assert_eq!(read().await, "1/1:it's 甲 | 1/2:b | 1/3:c");

    let updated = adapter.update_row(database, "items", row(key(1)), row(json!({"name": "乙"})));
    assert_eq!(updated.await, Ok(1));
    let changes = vec![
        change(key(2), json!({"name": "b2"})),
        change(key(3), json!({"name": "c2"})),
    ];
    let updated = adapter.batch_update_rows(database, "items", changes).await;
    assert_eq!(updated, Ok(2));
    // 目标行不存在时跳过该行，返回实际更新的行数。
    let changes = vec![
        change(key(2), json!({"name": "b3"})),
        change(key(99), json!({"name": "x"})),
    ];
    let updated = adapter.batch_update_rows(database, "items", changes).await;
    assert_eq!(updated, Ok(1));
    // 新旧值相同的行已命中，不能算作被跳过。
    let changes = vec![
        change(key(2), json!({"name": "b3"})),
        change(key(3), json!({"name": "c2"})),
    ];
    let updated = adapter.batch_update_rows(database, "items", changes).await;
    assert_eq!(updated, Ok(2));
    let expected = "1/1:乙 | 1/2:b3 | 1/3:c2";
    assert_eq!(read().await, expected);

    // 修改主键时要求每一行都存在，否则整批回滚。
    let changes = vec![
        change(key(2), json!({"name": "lost"})),
        change(key(99), json!({"id": 98})),
    ];
    let failed = adapter.batch_update_rows(database, "items", changes).await;
    let error = failed.unwrap_err();
    assert!(error.contains("已回滚"), "{error}");
    assert_eq!(read().await, expected);

    // 联合主键缺列时整次拒绝，不能退化成按部分列匹配多行。
    let partial = || row(json!({"tenant": 1}));
    let updated = adapter.update_row(database, "items", partial(), row(json!({"name": "x"})));
    assert_eq!(
        (updated.await, read().await),
        (
            Err("存在缺少主键信息的行".to_string()),
            expected.to_string()
        )
    );
    for keys in [vec![partial()], vec![row(key(1)), partial()]] {
        let deleted = adapter.delete_rows(database, "items", keys).await;
        assert_eq!(
            (deleted, read().await),
            (
                Err("存在主键信息不完整的行".to_string()),
                expected.to_string()
            )
        );
    }

    let keys = vec![row(key(1)), row(key(3)), row(key(99))];
    let deleted = adapter.delete_rows(database, "items", keys).await;
    assert_eq!(deleted, Ok(2));
    assert_eq!(read().await, "1/2:b3");
    let empty = adapter.delete_rows(database, "items", vec![]).await;
    assert_eq!(empty, Err("没有提供要删除的行".to_string()));
}

/// 库中须有以下空表，`note` 均为文本列：
/// - `single`：主键 `id`；
/// - `reordered`：列顺序为 (a, b)，主键为 (b, a)；
/// - `quoted`：主键为 (`order`, `we"ir`d`)；
/// - `bare`：没有主键，列为 (id, note)。
///
/// `read` 不经过适配器，按 note 排序读出指定表的全部 note，以 `,` 连接。
async fn assert_row_locators<F: Future<Output = String>>(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    read: impl Fn(&'static str) -> F,
) {
    let with_note = |mut key: serde_json::Value, note: &str| {
        key["note"] = json!(note);
        row(key)
    };
    let weird = "we\"ir`d";
    for (table, first, second) in [
        ("single", json!({"id": 1}), json!({"id": 2})),
        (
            "reordered",
            json!({"a": 1, "b": 2}),
            json!({"a": 2, "b": 1}),
        ),
        (
            "quoted",
            json!({"order": 1, weird: 1}),
            json!({"order": 1, weird: 2}),
        ),
    ] {
        for (key, note) in [(&first, "a"), (&second, "b")] {
            let inserted = adapter.insert_row(database, table, with_note(key.clone(), note));
            assert_eq!(inserted.await, Ok(1), "{table}");
        }
        let note = |note: &str| row(json!({ "note": note }));
        let updated = adapter.update_row(database, table, row(first.clone()), note("a2"));
        assert_eq!(updated.await, Ok(1), "{table}");
        assert_eq!(read(table).await, "a2,b", "{table}");
        // 主键之外的列不参与定位，与 SQLite、SQL Server 和批量更新一致。
        let extra = with_note(first.clone(), "不匹配");
        let updated = adapter.update_row(database, table, extra, note("a3"));
        assert_eq!(updated.await, Ok(1), "{table}");
        assert_eq!(read(table).await, "a3,b", "{table}");
        let keys = vec![with_note(second.clone(), "不匹配")];
        assert_eq!(adapter.delete_rows(database, table, keys).await, Ok(1));
        assert_eq!(read(table).await, "a3", "{table}");
        let keys = vec![row(first)];
        assert_eq!(adapter.delete_rows(database, table, keys).await, Ok(1));
    }

    for id in [1, 1] {
        let values = row(json!({"id": id, "note": "same"}));
        assert_eq!(adapter.insert_row(database, "bare", values).await, Ok(1));
    }
    let key = || row(json!({"id": 1}));
    for result in [
        adapter
            .update_row(database, "bare", key(), row(json!({"note": "x"})))
            .await,
        adapter.delete_rows(database, "bare", vec![key()]).await,
    ] {
        let error = result.unwrap_err();
        assert!(
            error.contains("表没有主键，无法安全定位要修改的行"),
            "{error}"
        );
    }
    assert_eq!(read("bare").await, "same,same");
}

#[tokio::test]
async fn sqlite_row_lifecycle() {
    let pool = sqlite_pool();
    let adapter =
        DatabasePoolHandle::Sqlite(SqlitePoolHandle { pool: pool.clone() }).into_adapter();
    adapter
        .execute_sync_statement(
            "CREATE TABLE items (tenant INTEGER, id INTEGER, name TEXT, PRIMARY KEY (tenant, id))",
        )
        .await
        .unwrap();
    let read = || async {
        let conn = pool.get().await.unwrap();
        conn.interact(|conn| {
            conn.query_row(
                "SELECT group_concat(item, ' | ') FROM \
                 (SELECT tenant || '/' || id || ':' || name AS item FROM items ORDER BY tenant, id)",
                [],
                |row| row.get::<_, String>(0),
            )
        })
        .await
        .unwrap()
        .unwrap()
    };
    assert_row_lifecycle(adapter.as_ref(), "main", read).await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_row_lifecycle() {
    use mysql_async::prelude::*;
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let (pool, adapter) = mysql_adapter(&url);
    let database = "adapter_rows";
    adapter.create_database(database, CHARSET).await.unwrap();
    adapter
        .execute_sync_statement(
            "CREATE TABLE adapter_rows.items \
             (tenant int, id int, name varchar(20), PRIMARY KEY (tenant, id)) ENGINE = InnoDB",
        )
        .await
        .unwrap();
    let read = || async {
        let mut conn = pool.get_conn().await.unwrap();
        conn.query_first::<String, _>(
            "SELECT GROUP_CONCAT(tenant, '/', id, ':', name ORDER BY tenant, id SEPARATOR ' | ') \
             FROM adapter_rows.items",
        )
        .await
        .unwrap()
        .unwrap()
    };
    assert_row_lifecycle(adapter.as_ref(), database, read).await;
    adapter.drop_database(database).await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_row_lifecycle() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let pool = postgres_pool(&url, 1);
    let adapter = postgres_adapter(pool.clone());
    for sql in [
        "CREATE SCHEMA adapter_rows",
        "CREATE TABLE adapter_rows.items (tenant int, id int, name text, PRIMARY KEY (tenant, id))",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    let read = || async {
        let client = pool.get().await.unwrap();
        let sql = "SELECT string_agg(tenant || '/' || id || ':' || name, ' | ' \
                   ORDER BY tenant, id) FROM adapter_rows.items";
        client
            .query_one(sql, &[])
            .await
            .unwrap()
            .get::<_, String>(0)
    };
    assert_row_lifecycle(adapter.as_ref(), "adapter_rows", read).await;
    adapter
        .execute_sync_statement("DROP SCHEMA adapter_rows CASCADE")
        .await
        .unwrap();
}

/// 连接池只有一条连接：读取主键与写入若各借一条会一直等待。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_row_locators() {
    use mysql_async::prelude::*;
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let one = mysql_async::PoolConstraints::new(1, 1).unwrap();
    let opts = mysql_async::OptsBuilder::from_opts(mysql_async::Opts::from_url(&url).unwrap())
        .pool_opts(mysql_async::PoolOpts::default().with_constraints(one));
    let pool = mysql_async::Pool::new(opts);
    let adapter = DatabasePoolHandle::MySql(pool.clone()).into_adapter();
    let database = "adapter_locators";
    adapter.create_database(database, CHARSET).await.unwrap();
    for columns in [
        "single (id int PRIMARY KEY, note varchar(20))",
        "reordered (a int, b int, note varchar(20), PRIMARY KEY (b, a))",
        "quoted (`order` int, `we\"ir``d` int, note varchar(20), PRIMARY KEY (`order`, `we\"ir``d`))",
        "bare (id int, note varchar(20))",
        "uniq (a int NOT NULL, b int NOT NULL, note varchar(20), UNIQUE KEY (a, b))",
    ] {
        let sql = format!("CREATE TABLE adapter_locators.{columns} ENGINE = InnoDB");
        adapter.execute_sync_statement(&sql).await.unwrap();
    }
    let read = |table: &'static str| {
        let pool = pool.clone();
        async move {
            let mut conn = pool.get_conn().await.unwrap();
            conn.query_first::<String, _>(format!(
                "SELECT GROUP_CONCAT(note ORDER BY note) FROM adapter_locators.{table}"
            ))
            .await
            .unwrap()
            .unwrap()
        }
    };
    assert_row_locators(adapter.as_ref(), database, read).await;

    // 二进制主键以 0x 形式定位，单行、批量更新和删除都要命中，新主键值同样按十六进制写入。
    adapter
        .execute_sync_statement(
            "CREATE TABLE adapter_locators.bin (id binary(4) PRIMARY KEY, note varchar(20)) ENGINE = InnoDB",
        )
        .await
        .unwrap();
    let key = |id: &str| row(json!({ "id": id }));
    for id in ["0xFF00FF01", "0xFF00FF02", "abcd"] {
        let values = row(json!({"id": id, "note": id}));
        assert_eq!(adapter.insert_row(database, "bin", values).await, Ok(1));
    }
    let updated = adapter.update_row(
        database,
        "bin",
        key("0xFF00FF01"),
        row(json!({"note": "u"})),
    );
    assert_eq!(updated.await, Ok(1));
    let changes = vec![
        change(json!({"id": "0xFF00FF02"}), json!({"id": "0x00FF0003"})),
        change(json!({"id": "abcd"}), json!({"note": "0xAB"})),
    ];
    let updated = adapter.batch_update_rows(database, "bin", changes).await;
    assert_eq!(updated, Ok(2));
    let deleted = adapter.delete_rows(database, "bin", vec![key("0xFF00FF01")]);
    assert_eq!(deleted.await, Ok(1));
    let mut conn = pool.get_conn().await.unwrap();
    let left: Vec<String> = conn
        .query("SELECT CONCAT(HEX(id), ':', note) FROM adapter_locators.bin ORDER BY id")
        .await
        .unwrap();
    drop(conn);
    assert_eq!(left, ["00FF0003:0xFF00FF02", "61626364:0xAB"]);

    // 没有主键时，MySQL 把首个非空唯一索引的列标为 PRI，界面据此允许编辑，后端也须接受。
    let columns = adapter.table_structure(database, "uniq").await.unwrap();
    let keys: Vec<_> = columns.iter().map(|c| c.key.as_str()).collect();
    assert_eq!(keys, ["PRI", "PRI", ""]);
    let key = |b: i32| json!({"a": 1, "b": b});
    for b in [1, 2] {
        let values = row(json!({"a": 1, "b": b, "note": "n"}));
        assert_eq!(adapter.insert_row(database, "uniq", values).await, Ok(1));
    }
    let note = || row(json!({"note": "u"}));
    let updated = adapter.update_row(database, "uniq", row(key(1)), note());
    assert_eq!(updated.await, Ok(1));
    let partial = || row(json!({"a": 1}));
    let updated = adapter.update_row(database, "uniq", partial(), note());
    assert!(updated.await.is_err());
    let deleted = adapter.delete_rows(database, "uniq", vec![partial()]);
    assert!(deleted.await.is_err());
    assert_eq!(read("uniq").await, "n,u");
    let deleted = adapter.delete_rows(database, "uniq", vec![row(key(2))]);
    assert_eq!(deleted.await, Ok(1));
    assert_eq!(read("uniq").await, "u");

    adapter.drop_database(database).await.unwrap();
}

/// 连接池只有一条连接：读取主键与写入若各借一条会一直等待。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_row_locators() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let pool = postgres_pool(&url, 1);
    let adapter = postgres_adapter(pool.clone());
    for sql in [
        "CREATE SCHEMA adapter_locators",
        "CREATE TABLE adapter_locators.single (id int PRIMARY KEY, note text)",
        "CREATE TABLE adapter_locators.reordered (a int, b int, note text, PRIMARY KEY (b, a))",
        "CREATE TABLE adapter_locators.quoted (\"order\" int, \"we\"\"ir`d\" int, note text, \
         PRIMARY KEY (\"order\", \"we\"\"ir`d\"))",
        "CREATE TABLE adapter_locators.bare (id int, note text)",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    let read = |table: &'static str| {
        let pool = pool.clone();
        async move {
            let client = pool.get().await.unwrap();
            let sql =
                format!("SELECT string_agg(note, ',' ORDER BY note) FROM adapter_locators.{table}");
            client
                .query_one(&sql, &[])
                .await
                .unwrap()
                .get::<_, String>(0)
        }
    };
    assert_row_locators(adapter.as_ref(), "adapter_locators", read).await;
    adapter
        .execute_sync_statement("DROP SCHEMA adapter_locators CASCADE")
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_row_lifecycle() {
    let (pool, adapter) = sqlserver_live_adapter();
    for sql in [
        "CREATE SCHEMA adapter_rows",
        "CREATE TABLE adapter_rows.items \
         (tenant int, id int, name nvarchar(20), PRIMARY KEY (tenant, id))",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    let read = || {
        super::sqlserver_edit_tests::text(
            &pool,
            "SELECT STRING_AGG(CONCAT(tenant, '/', id, ':', name), N' | ') \
             WITHIN GROUP (ORDER BY tenant, id) FROM adapter_rows.items",
        )
    };
    assert_row_lifecycle(adapter.as_ref(), "adapter_rows", read).await;
    for sql in ["DROP TABLE adapter_rows.items", "DROP SCHEMA adapter_rows"] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
}

/// ClickHouse 只支持新增；更新和删除被拒绝后数据不变。
#[tokio::test]
#[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
async fn clickhouse_live_row_lifecycle() {
    let client = clickhouse_live_client();
    let adapter = clickhouse_adapter(client.clone());
    let database = "adapter_rows";
    adapter.create_database(database, CHARSET).await.unwrap();
    adapter
        .execute_sync_statement(
            "CREATE TABLE adapter_rows.items (id UInt64, name String) \
             ENGINE = MergeTree ORDER BY id",
        )
        .await
        .unwrap();
    for (id, name) in [(1, "it's 甲"), (2, "b")] {
        let values = row(json!({"id": id, "name": name}));
        assert_eq!(adapter.insert_row(database, "items", values).await, Ok(1));
    }
    let key = || row(json!({"id": 1}));
    let name = || json!({"name": "x"});
    let batch = vec![change(json!({"id": 1}), name())];
    for result in [
        adapter
            .update_row(database, "items", key(), row(name()))
            .await,
        adapter.batch_update_rows(database, "items", batch).await,
        adapter.delete_rows(database, "items", vec![key()]).await,
    ] {
        assert_eq!(result, Err(CLICKHOUSE_ROW_MUTATION_ERROR.to_string()));
    }
    let items = client
        .query(
            "SELECT arrayStringConcat(arraySort(groupArray(concat(toString(id), ':', name))), \
             ' | ') FROM adapter_rows.items",
        )
        .fetch_one::<String>()
        .await
        .unwrap();
    assert_eq!(items, "1:it's 甲 | 2:b");
    adapter.drop_database(database).await.unwrap();
}

/// 建表后插入一行空数据，各列应取默认值；末尾的注释不能算作一条语句。
/// `columns` 须定义 id、name（默认 `d'x`）和可空的 note，`id` 为 `expected_id`。
async fn assert_default_row(
    adapter: &dyn DatabaseAdapter,
    database: &str,
    create: &str,
    expected_id: i64,
) {
    adapter.execute_sync_statement(create).await.unwrap();
    let inserted = adapter.insert_row(database, "defaults", row(json!({})));
    assert_eq!(inserted.await, Ok(1));

    let script = format!("SELECT id, name, note FROM {database}.defaults; -- 说明; a\n/* b */");
    let dialect = SqlImportDialect::from(adapter.database_type());
    let mut rows = Vec::new();
    for sql in split_sql_statements_for_dialect(dialect, &script) {
        let result = adapter.execute_sql(None, &sql, false, None).await.unwrap();
        rows.push(result.rows.unwrap());
    }
    let id = match &rows[0][0][0] {
        serde_json::Value::String(id) => id.parse().unwrap(),
        id => id.as_i64().unwrap(),
    };
    assert_eq!(id, expected_id);
    assert_eq!(rows, [[[rows[0][0][0].clone(), json!("d'x"), json!(null)]]]);
}

#[tokio::test]
async fn sqlite_default_row() {
    let pool = sqlite_pool();
    let adapter = DatabasePoolHandle::Sqlite(SqlitePoolHandle { pool }).into_adapter();
    let create =
        "CREATE TABLE defaults (id INTEGER PRIMARY KEY, name TEXT DEFAULT 'd''x', note TEXT)";
    assert_default_row(adapter.as_ref(), "main", create, 1).await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_default_row() {
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let (_, adapter) = mysql_adapter(&url);
    let database = "adapter_defaults";
    adapter.create_database(database, CHARSET).await.unwrap();
    let create = "CREATE TABLE adapter_defaults.defaults \
         (id int AUTO_INCREMENT PRIMARY KEY, name varchar(20) DEFAULT 'd''x', note text)";
    assert_default_row(adapter.as_ref(), database, create, 1).await;
    adapter.drop_database(database).await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_default_row() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let adapter = postgres_adapter(postgres_pool(&url, 1));
    let ddl = |sql| adapter.execute_sync_statement(sql);
    ddl("CREATE SCHEMA adapter_defaults").await.unwrap();
    let create = "CREATE TABLE adapter_defaults.defaults \
         (id serial PRIMARY KEY, name text DEFAULT 'd''x', note text)";
    assert_default_row(adapter.as_ref(), "adapter_defaults", create, 1).await;
    ddl("DROP SCHEMA adapter_defaults CASCADE").await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_default_row() {
    let (_, adapter) = sqlserver_live_adapter();
    let ddl = |sql| adapter.execute_sync_statement(sql);
    ddl("CREATE SCHEMA adapter_defaults").await.unwrap();
    let create = "CREATE TABLE adapter_defaults.defaults \
         (id int IDENTITY PRIMARY KEY, name nvarchar(20) DEFAULT 'd''x', note nvarchar(20))";
    assert_default_row(adapter.as_ref(), "adapter_defaults", create, 1).await;
    ddl("DROP TABLE adapter_defaults.defaults").await.unwrap();
    ddl("DROP SCHEMA adapter_defaults").await.unwrap();
}

#[tokio::test]
#[ignore = "需要 CLICKHOUSE_URL / CLICKHOUSE_USER / CLICKHOUSE_PASSWORD 指向隔离测试实例"]
async fn clickhouse_live_default_row() {
    let adapter = clickhouse_adapter(clickhouse_live_client());
    let database = "adapter_defaults";
    adapter.create_database(database, CHARSET).await.unwrap();
    let create = "CREATE TABLE adapter_defaults.defaults \
         (id UInt64, name String DEFAULT 'd\\'x', note Nullable(String)) ENGINE = MergeTree ORDER BY id";
    assert_default_row(adapter.as_ref(), database, create, 0).await;
    adapter.drop_database(database).await.unwrap();
}

/// 供翻页测试写入 `items` 的 300 行：`id` 递增，`tenant` 和 `status` 由它取余得到。
fn sorted_pages_insert(table: &str) -> String {
    let values: Vec<String> = (0..300)
        .map(|n| format!("({}, {n}, {})", n % 2, n % 3))
        .collect();
    format!("INSERT INTO {table} VALUES {}", values.join(","))
}

/// 排序列只有三种取值时逐页读取 `items` 全部行：每行恰好出现一次，相同取值按主键排列。
async fn assert_sorted_pages_follow_primary_key(adapter: &dyn DatabaseAdapter, database: &str) {
    let query = QueryRegistry::default().register(database, None).unwrap();
    for order in ["ASC", "DESC"] {
        let mut seen = Vec::new();
        for page in 1..=6 {
            let request = TableDataRequest {
                connection: format!("sorted-pages-{database}"),
                database: database.into(),
                table: "items".into(),
                page,
                page_size: 50,
                sort_fields: vec![TableSortField {
                    column: "status".into(),
                    order: order.into(),
                }],
                ..TableDataRequest::default()
            };
            let result = adapter
                .query_table_data(&request, &query)
                .await
                .unwrap()
                .result;
            let keys = ["status", "tenant", "id"]
                .map(|name| result.columns.iter().position(|c| c == name).unwrap());
            seen.extend(
                result
                    .rows
                    .iter()
                    .map(|row| keys.map(|index| row[index].as_i64().unwrap())),
            );
        }
        let unique: std::collections::HashSet<_> = seen.iter().collect();
        assert_eq!((seen.len(), unique.len()), (300, 300), "{order} 重复或漏行");
        let mut expected: Vec<_> = (0..300).map(|n| [n % 3, n % 2, n]).collect();
        expected.sort_unstable();
        if order == "DESC" {
            expected.reverse();
        }
        assert!(seen == expected, "{order} 相同取值未按主键排列");
    }
}

#[tokio::test]
async fn sqlite_sorted_pages_follow_primary_key() {
    let adapter = sqlite_adapter();
    for sql in [
        "CREATE TABLE items (tenant INTEGER, id INTEGER, status INTEGER, PRIMARY KEY (tenant, id))",
        &sorted_pages_insert("items"),
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    assert_sorted_pages_follow_primary_key(adapter.as_ref(), "main").await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_sorted_pages_follow_primary_key() {
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let (_pool, adapter) = mysql_adapter(&url);
    let database = "adapter_sorted_pages";
    adapter.create_database(database, CHARSET).await.unwrap();
    for sql in [
        "CREATE TABLE adapter_sorted_pages.items \
         (tenant int, id int, status int, PRIMARY KEY (tenant, id)) ENGINE = InnoDB",
        &sorted_pages_insert("adapter_sorted_pages.items"),
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    assert_sorted_pages_follow_primary_key(adapter.as_ref(), database).await;
    adapter.drop_database(database).await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_POSTGRES_URL 指向隔离测试数据库"]
async fn postgres_live_sorted_pages_follow_primary_key() {
    let url = std::env::var("DB_CONNECT_TEST_POSTGRES_URL").expect("isolated PostgreSQL URL");
    let adapter = postgres_adapter(postgres_pool(&url, 1));
    for sql in [
        "CREATE SCHEMA adapter_sorted_pages",
        "CREATE TABLE adapter_sorted_pages.items \
         (tenant int, id int, status int, PRIMARY KEY (tenant, id))",
        &sorted_pages_insert("adapter_sorted_pages.items"),
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    assert_sorted_pages_follow_primary_key(adapter.as_ref(), "adapter_sorted_pages").await;
    adapter
        .execute_sync_statement("DROP SCHEMA adapter_sorted_pages CASCADE")
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_sorted_pages_follow_primary_key() {
    let (_pool, adapter) = sqlserver_live_adapter();
    for sql in [
        "CREATE SCHEMA adapter_sorted_pages",
        "CREATE TABLE adapter_sorted_pages.items \
         (tenant int, id int, status int, PRIMARY KEY (tenant, id))",
        &sorted_pages_insert("adapter_sorted_pages.items"),
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
    assert_sorted_pages_follow_primary_key(adapter.as_ref(), "adapter_sorted_pages").await;
    for sql in [
        "DROP TABLE adapter_sorted_pages.items",
        "DROP SCHEMA adapter_sorted_pages",
    ] {
        adapter.execute_sync_statement(sql).await.unwrap();
    }
}
