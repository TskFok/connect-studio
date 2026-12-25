//! 在真实 SQL Server 上验证表数据编辑与清空表；结果用独立的 SQL 读取，不经过被测的读取函数。
use super::adapter_tests::sqlserver_live_adapter;
use super::sqlserver::{
    batch_update_rows, delete_rows, fetch_edit_locator, insert_row,
    query_full_rows_by_primary_keys, update_row, SqlServerPool, SqlServerRowUpdate,
};
use serde_json::{json, Value};
use std::collections::HashMap;

const SCHEMA: &str = "adapter_edit";

fn row(value: Value) -> HashMap<String, Value> {
    serde_json::from_value(value).unwrap()
}

fn change(primary_keys: Value, updates: Value) -> SqlServerRowUpdate {
    SqlServerRowUpdate {
        primary_keys: row(primary_keys),
        updates: row(updates),
    }
}

async fn run(pool: &SqlServerPool, sql: &str) {
    let mut client = pool.get().await.unwrap();
    let result = client.simple_query(sql).await.unwrap();
    result.into_results().await.unwrap();
}

/// 首行首列的文本；没有行或值为 NULL 时返回空字符串。
pub(super) async fn text(pool: &SqlServerPool, sql: &str) -> String {
    let mut client = pool.get().await.unwrap();
    let result = client.simple_query(sql).await.unwrap();
    let row = result.into_row().await.unwrap();
    row.and_then(|row| row.get::<&str, _>(0).map(str::to_string))
        .unwrap_or_default()
}

async fn items(pool: &SqlServerPool) -> String {
    text(
        pool,
        "SELECT STRING_AGG(CONCAT(tenant, '/', id, ':', name, ':', price, ':', active, ':', \
                COALESCE(note, N'NULL')), N' | ') WITHIN GROUP (ORDER BY tenant, id) \
         FROM adapter_edit.items",
    )
    .await
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_row_edits() {
    let (pool, _) = sqlserver_live_adapter();
    for sql in [
        "CREATE SCHEMA adapter_edit",
        "CREATE TABLE adapter_edit.items (id int NOT NULL, tenant int NOT NULL, \
           name nvarchar(20) NOT NULL, price decimal(8, 2), active bit, note nvarchar(20), \
           CONSTRAINT pk_items PRIMARY KEY (tenant, id))",
        "CREATE TABLE adapter_edit.uniq (code nvarchar(10) NOT NULL UNIQUE, name nvarchar(10))",
        "CREATE TABLE adapter_edit.bare (id int)",
        "INSERT INTO adapter_edit.bare VALUES (1)",
    ] {
        run(&pool, sql).await;
    }
    run(
        &pool,
        "CREATE VIEW adapter_edit.items_view AS SELECT * FROM adapter_edit.items",
    )
    .await;

    // 联合主键按索引列顺序返回，不是建表列顺序。
    assert_eq!(
        fetch_edit_locator(&pool, SCHEMA, "items").await.unwrap(),
        ["tenant", "id"]
    );
    for (id, name) in [(1, "it's 甲"), (2, "b"), (3, "c")] {
        let values = json!({
            "id": id, "tenant": 7, "name": name, "price": 1.5, "active": true, "note": null,
        });
        let inserted = insert_row(&pool, SCHEMA, "items", row(values)).await;
        assert_eq!(inserted.unwrap(), 1);
    }
    assert_eq!(
        items(&pool).await,
        "7/1:it's 甲:1.50:1:NULL | 7/2:b:1.50:1:NULL | 7/3:c:1.50:1:NULL"
    );

    let updated = update_row(
        &pool,
        SCHEMA,
        "items",
        row(json!({"tenant": 7, "id": 1})),
        row(json!({"name": "乙", "price": "2.25", "active": false, "note": "n"})),
    )
    .await;
    assert_eq!(updated.unwrap(), 1);
    let updated = batch_update_rows(
        &pool,
        SCHEMA,
        "items",
        vec![
            change(json!({"tenant": 7, "id": 2}), json!({"name": "b2"})),
            change(json!({"tenant": 7, "id": 3}), json!({"note": "c3"})),
        ],
    )
    .await;
    assert_eq!(updated.unwrap(), 2);
    let expected = "7/1:乙:2.25:0:n | 7/2:b2:1.50:1:NULL | 7/3:c:1.50:1:c3";
    assert_eq!(items(&pool).await, expected);

    // 目标行已不存在时跳过该行，返回实际更新的行数。
    let skipped = batch_update_rows(
        &pool,
        SCHEMA,
        "items",
        vec![
            change(json!({"tenant": 7, "id": 2}), json!({"name": "b2"})),
            change(json!({"tenant": 7, "id": 99}), json!({"name": "x"})),
        ],
    )
    .await;
    assert_eq!(skipped.unwrap(), 1);
    assert_eq!(items(&pool).await, expected);

    // 任何一行失败都不留下部分修改：分别是修改主键但目标行不存在、违反非空约束。
    for failing in [
        change(json!({"tenant": 7, "id": 99}), json!({"id": 98})),
        change(json!({"tenant": 7, "id": 3}), json!({"name": null})),
    ] {
        let first = change(json!({"tenant": 7, "id": 2}), json!({"name": "lost"}));
        let result = batch_update_rows(&pool, SCHEMA, "items", vec![first, failing]).await;
        assert!(result.unwrap_err().contains("已回滚"));
        assert_eq!(items(&pool).await, expected);
    }

    let full = query_full_rows_by_primary_keys(
        &pool,
        SCHEMA,
        "items",
        vec![row(json!({"tenant": 7, "id": 1}))],
    )
    .await
    .unwrap();
    assert_eq!(full.total, 1);
    let name = full.columns.iter().position(|column| column == "name");
    assert_eq!(full.rows[0][name.unwrap()], json!("乙"));

    let keys = vec![
        row(json!({"tenant": 7, "id": 1})),
        row(json!({"tenant": 7, "id": 3})),
    ];
    let deleted = delete_rows(&pool, SCHEMA, "items", keys).await;
    assert_eq!(deleted.unwrap(), 2);
    assert_eq!(items(&pool).await, "7/2:b2:1.50:1:NULL");
    // 主键不完整时不能退化成按部分列删除。
    let partial = delete_rows(&pool, SCHEMA, "items", vec![row(json!({"tenant": 7}))]).await;
    assert!(partial.is_err());
    assert_eq!(items(&pool).await, "7/2:b2:1.50:1:NULL");

    // 没有主键时用唯一索引定位。
    let inserted = insert_row(
        &pool,
        SCHEMA,
        "uniq",
        row(json!({"code": "k", "name": "a"})),
    )
    .await;
    assert_eq!(inserted.unwrap(), 1);
    let key = || row(json!({"code": "k"}));
    let updated = update_row(&pool, SCHEMA, "uniq", key(), row(json!({"name": "b"}))).await;
    assert_eq!(updated.unwrap(), 1);
    assert_eq!(text(&pool, "SELECT name FROM adapter_edit.uniq").await, "b");
    let deleted = delete_rows(&pool, SCHEMA, "uniq", vec![key()]).await;
    assert_eq!(deleted.unwrap(), 1);

    for (table, message) in [
        ("items_view", "视图暂不支持"),
        ("bare", "没有主键或非过滤唯一索引"),
        ("missing", "不存在"),
    ] {
        let error = delete_rows(&pool, SCHEMA, table, vec![row(json!({"id": 1}))])
            .await
            .unwrap_err();
        assert!(error.contains(message), "{table}: {error}");
    }
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_truncate_table() {
    let (pool, adapter) = sqlserver_live_adapter();
    let schema = "adapter_truncate";
    for sql in [
        "CREATE SCHEMA adapter_truncate",
        "CREATE TABLE adapter_truncate.plain (id int IDENTITY(1, 1), name nvarchar(10))",
        "CREATE TABLE adapter_truncate.parent (id int NOT NULL PRIMARY KEY)",
        "CREATE TABLE adapter_truncate.child (parent_id int REFERENCES adapter_truncate.parent (id))",
        "INSERT INTO adapter_truncate.plain (name) VALUES (N'a'), (N'b')",
        "INSERT INTO adapter_truncate.parent VALUES (1), (2)",
        "INSERT INTO adapter_truncate.child VALUES (1)",
    ] {
        run(&pool, sql).await;
    }
    run(
        &pool,
        "CREATE VIEW adapter_truncate.plain_view AS SELECT id FROM adapter_truncate.plain",
    )
    .await;
    let counts = || {
        text(
            &pool,
            "SELECT CONCAT((SELECT COUNT(*) FROM adapter_truncate.plain), '/', \
                    (SELECT COUNT(*) FROM adapter_truncate.parent), '/', \
                    (SELECT COUNT(*) FROM adapter_truncate.child))",
        )
    };

    let error = adapter.truncate_table(schema, "plain_view").await;
    assert!(error.unwrap_err().contains("视图不支持清空表"));
    let error = adapter.truncate_table(schema, "missing").await;
    assert!(error.unwrap_err().contains("不存在"));
    assert_eq!(counts().await, "2/2/1");

    adapter.truncate_table(schema, "plain").await.unwrap();
    assert_eq!(counts().await, "0/2/1");
    // TRUNCATE 会重置自增值，用它确认走的不是 DELETE。
    run(
        &pool,
        "INSERT INTO adapter_truncate.plain (name) VALUES (N'c')",
    )
    .await;
    assert_eq!(
        text(&pool, "SELECT CONCAT(id, '') FROM adapter_truncate.plain").await,
        "1"
    );

    // 被外键引用的表不能 TRUNCATE，改用 DELETE；仍有子行引用时应报错且不丢数据。
    assert!(adapter.truncate_table(schema, "parent").await.is_err());
    assert_eq!(counts().await, "1/2/1");
    adapter.truncate_table(schema, "child").await.unwrap();
    adapter.truncate_table(schema, "parent").await.unwrap();
    assert_eq!(counts().await, "1/0/0");
}

/// 触发器内语句的影响行数不得掩盖被跳过的目标行。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_row_counts_ignore_triggers() {
    let (pool, _) = sqlserver_live_adapter();
    for sql in [
        "CREATE SCHEMA adapter_counts",
        "CREATE TABLE adapter_counts.items (id int PRIMARY KEY, name nvarchar(10))",
        "CREATE TABLE adapter_counts.audit (note nvarchar(10))",
        "INSERT INTO adapter_counts.items VALUES (1, N'a'), (2, N'b')",
        "CREATE TRIGGER adapter_counts.items_audit ON adapter_counts.items \
         AFTER UPDATE, DELETE AS INSERT INTO adapter_counts.audit VALUES (N'x'), (N'y')",
    ] {
        run(&pool, sql).await;
    }
    let schema = "adapter_counts";
    let changes = [1, 99].map(|id| change(json!({"id": id}), json!({"name": "c"})));
    let updated = batch_update_rows(&pool, schema, "items", changes.into()).await;
    let keys = [1, 99].map(|id| row(json!({"id": id})));
    let deleted = delete_rows(&pool, schema, "items", keys.into()).await;
    for sql in [
        "DROP TABLE adapter_counts.items",
        "DROP TABLE adapter_counts.audit",
        "DROP SCHEMA adapter_counts",
    ] {
        run(&pool, sql).await;
    }
    assert_eq!((updated, deleted), (Ok(1), Ok(1)));
}
