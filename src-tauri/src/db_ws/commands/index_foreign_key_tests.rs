//! 索引与外键命令：通过真实的 `State` 和 SQLite 连接验证校验顺序、只读限制和缓存失效。

use super::foreign_key::*;
use super::index_cmd::*;
use crate::db_ws::db::adapter::SqliteDatabaseAdapter;
use crate::db_ws::db::connection::{
    ActiveConnection, ActiveDatabaseConnection, SqliteActiveConnection,
};
use crate::db_ws::db::table_pagination::{
    cached_table_metadata, remember_metadata, Engine, PageContext, TableMetadata,
};
use crate::db_ws::models::types::{
    AddForeignKeyRequest, CreateIndexColumn, CreateIndexRequest, SqlCompletionForeignKeyResult,
};
use crate::db_ws::DbAppState;
use tauri::test::MockRuntime;
use tauri::{App, Manager, State};

const READ_ONLY: &str = "当前连接为只读模式，不允许执行写操作";
const MISSING: &str = "连接不存在";

/// 注册一个内存 SQLite 连接，返回应用与连接 ID。
async fn app_with_sqlite(read_only: bool) -> (App<MockRuntime>, String) {
    let mut pool = deadpool_sqlite::Config::new(":memory:");
    pool.pool = Some(deadpool_sqlite::PoolConfig::new(1));
    let pool = pool.create_pool(deadpool_sqlite::Runtime::Tokio1).unwrap();
    pool.get()
        .await
        .unwrap()
        .interact(|conn| {
            conn.execute_batch(
                "CREATE TABLE items (id INTEGER PRIMARY KEY, value TEXT);
                 CREATE TABLE children (item_id INTEGER REFERENCES items (id));",
            )
        })
        .await
        .unwrap()
        .unwrap();
    let state = DbAppState::new();
    let conn_id = uuid::Uuid::new_v4().to_string();
    let config = serde_json::from_value(serde_json::json!({
        "database_type": "sqlite",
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
            database: ActiveDatabaseConnection::Sqlite(SqliteActiveConnection {
                adapter: SqliteDatabaseAdapter::new(pool),
            }),
            config,
            last_activity: std::time::Instant::now(),
        },
    );
    let app = tauri::test::mock_builder()
        .manage(state)
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    (app, conn_id)
}

fn index_request(name: &str, columns: &[&str]) -> CreateIndexRequest {
    CreateIndexRequest {
        index_name: name.into(),
        index_type: "INDEX".into(),
        index_method: None,
        columns: columns
            .iter()
            .map(|column| CreateIndexColumn {
                column_name: (*column).into(),
                length: None,
                order: None,
            })
            .collect(),
        comment: None,
    }
}

fn foreign_key_request(name: &str) -> AddForeignKeyRequest {
    AddForeignKeyRequest {
        constraint_name: name.into(),
        columns: vec!["item_id".into()],
        referenced_table: "items".into(),
        referenced_columns: vec!["id".into()],
        on_update: "NO ACTION".into(),
        on_delete: "NO ACTION".into(),
    }
}

#[tokio::test]
async fn metadata_cache_index_ddl_invalidates_on_success_and_preserves_on_failure() {
    let (app, conn_id) = app_with_sqlite(false).await;
    let state = || app.state::<DbAppState>();
    let ctx = PageContext {
        engine: Engine::MySql,
        connection: conn_id.clone(),
        database: "main".into(),
        table: "items".into(),
        filter: String::new(),
        sort: vec![],
        page_size: 2,
    };
    let create = || {
        remember_metadata(&ctx, TableMetadata::new(vec![], false));
        let request = index_request("idx_value", &["value"]);
        create_index(
            state(),
            conn_id.clone(),
            "main".into(),
            "items".into(),
            request,
        )
    };
    let delete = || {
        remember_metadata(&ctx, TableMetadata::new(vec![], false));
        delete_index(
            state(),
            conn_id.clone(),
            "main".into(),
            "items".into(),
            "idx_value".into(),
        )
    };
    let rebuild = |original: &str| {
        remember_metadata(&ctx, TableMetadata::new(vec![], false));
        rebuild_index(
            state(),
            conn_id.clone(),
            "main".into(),
            "items".into(),
            original.into(),
            index_request("idx_value", &["id", "value"]),
        )
    };
    create().await.unwrap();
    assert!(
        cached_table_metadata(&ctx).is_none(),
        "成功创建索引后必须废弃旧主键证据"
    );
    assert!(create().await.is_err());
    assert!(cached_table_metadata(&ctx).is_some());
    rebuild("idx_value").await.unwrap();
    assert!(cached_table_metadata(&ctx).is_none());
    assert!(rebuild("missing").await.is_err());
    assert!(cached_table_metadata(&ctx).is_some());
    delete().await.unwrap();
    assert!(cached_table_metadata(&ctx).is_none());
    assert!(delete().await.is_err());
    assert!(cached_table_metadata(&ctx).is_some());
}

/// 参数为空先报参数错误，其后才是连接不存在或只读。
#[tokio::test]
async fn empty_parameters_are_reported_before_connection_errors() {
    let (app, read_only) = app_with_sqlite(true).await;
    let state = || -> State<DbAppState> { app.state() };
    let (main, items) = (|| "main".to_string(), || "items".to_string());
    for (conn_id, connection_error) in [(read_only.as_str(), READ_ONLY), ("missing", MISSING)] {
        let id = || conn_id.to_string();
        for (request, expected) in [
            (index_request("", &["value"]), "索引名称不能为空"),
            (index_request("idx", &[]), "至少需要选择一列"),
            (index_request("idx", &["value"]), connection_error),
        ] {
            assert_eq!(
                create_index(state(), id(), main(), items(), request.clone()).await,
                Err(expected.to_string())
            );
            assert_eq!(
                rebuild_index(state(), id(), main(), items(), "old".into(), request).await,
                Err(expected.to_string())
            );
        }
        let request = index_request("idx", &["value"]);
        assert_eq!(
            rebuild_index(state(), id(), main(), items(), String::new(), request).await,
            Err("索引名称不能为空".to_string())
        );
        for (name, expected) in [("", "索引名称不能为空"), ("idx", connection_error)] {
            assert_eq!(
                delete_index(state(), id(), main(), items(), name.into()).await,
                Err(expected.to_string())
            );
        }
        for (name, expected) in [(" ", "约束名不能为空"), ("fk", connection_error)] {
            assert_eq!(
                drop_foreign_key(state(), id(), main(), items(), name.into()).await,
                Err(expected.to_string())
            );
        }
        for (database, table) in [("", "items"), ("main", "")] {
            assert_eq!(
                list_foreign_keys(state(), id(), database.into(), table.into())
                    .await
                    .unwrap_err(),
                "数据库名与表名不能为空"
            );
        }
        // 新增外键和索引预览的参数由引擎校验，连接错误在先。
        assert_eq!(
            add_foreign_key(state(), id(), main(), items(), foreign_key_request("")).await,
            Err(connection_error.to_string())
        );
        for database in [None, Some(String::new()), Some(" ".to_string())] {
            assert_eq!(
                get_sql_completion_foreign_keys(state(), id(), database).await,
                Ok(SqlCompletionForeignKeyResult::ready(vec![]))
            );
        }
    }
    let request = index_request("", &["value"]);
    assert_eq!(
        preview_index(state(), "missing".into(), main(), items(), request, None).await,
        Err(MISSING.to_string())
    );
    assert_eq!(
        get_sql_completion_foreign_keys(state(), "missing".into(), Some(main())).await,
        Err(MISSING.to_string())
    );
}

/// 只读连接可以查询和预览。
#[tokio::test]
async fn read_only_connections_can_list_and_preview() {
    let (app, conn_id) = app_with_sqlite(true).await;
    let state = || -> State<DbAppState> { app.state() };
    let (id, main, items) = (
        || conn_id.clone(),
        || "main".to_string(),
        || "items".to_string(),
    );
    let indexes = list_indexes(state(), id(), main(), items()).await.unwrap();
    assert!(indexes.is_empty());
    let keys = list_foreign_keys(state(), id(), main(), items())
        .await
        .unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].direction, "incoming");
    let completion = get_sql_completion_foreign_keys(state(), id(), Some(main()))
        .await
        .unwrap();
    assert_eq!(completion.foreign_keys.len(), 1);
    let request = index_request("new", &["value"]);
    let sqls = preview_index(state(), id(), main(), items(), request, Some("old".into())).await;
    assert_eq!(
        sqls,
        Ok(vec![
            r#"DROP INDEX "main"."old""#.to_string(),
            r#"CREATE INDEX "main"."new" ON "items" ("value" ASC)"#.to_string(),
        ])
    );
}
