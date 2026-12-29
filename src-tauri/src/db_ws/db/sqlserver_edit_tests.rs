//! 在真实 SQL Server 上验证表数据编辑与清空表；结果用独立的 SQL 读取，不经过被测的读取函数。
use super::adapter_tests::{sqlserver_live_adapter, sqlserver_live_adapter_as};
use super::sqlserver::{
    batch_update_rows, delete_rows, fetch_edit_locator, insert_row,
    query_full_rows_by_primary_keys, query_table_data, update_row, SqlServerPool,
    SqlServerRowUpdate,
};
use super::table_query::TableQueryCancellation;
use super::table_request::TableDataRequest;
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

pub(super) async fn run(pool: &SqlServerPool, sql: &str) {
    let mut client = pool.get().await.unwrap();
    let result = client.simple_query(sql).await.unwrap();
    result.into_results().await.unwrap();
}

/// 连接关闭后服务器才允许删除登录，失败时短暂重试。
pub(super) async fn run_after_disconnect(pool: &SqlServerPool, drop_login: &str) {
    for attempt in 0.. {
        let mut client = pool.get().await.unwrap();
        let dropped = client.simple_query(drop_login).await.unwrap();
        match dropped.into_results().await {
            Ok(_) => break,
            Err(error) if attempt == 50 => panic!("{error}"),
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
        }
    }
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

/// British 登录按日月年解释 `2024-03-04`，写回界面显示的值或用它定位行都不能对调月日。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库（需 sysadmin），须加 --test-threads=1"]
async fn sqlserver_live_edits_keep_dates_for_day_first_logins() {
    let (admin, _) = sqlserver_live_adapter();
    let url = std::env::var("DB_CONNECT_TEST_SQLSERVER_URL").unwrap();
    let password = reqwest::Url::parse(&url).unwrap();
    let password = password.password().unwrap().replace('\'', "''");
    let drop_login = "DROP USER IF EXISTS adapter_british; \
                      IF SUSER_ID(N'adapter_british') IS NOT NULL DROP LOGIN adapter_british";
    run(&admin, drop_login).await;
    for sql in [
        &format!(
            "CREATE LOGIN adapter_british WITH PASSWORD = N'{password}', DEFAULT_LANGUAGE = British"
        ),
        "CREATE USER adapter_british FOR LOGIN adapter_british",
        "ALTER ROLE db_owner ADD MEMBER adapter_british",
        "CREATE SCHEMA adapter_dates",
        "CREATE TYPE adapter_dates.stamp FROM datetime",
        "CREATE TYPE adapter_dates.small_stamp FROM smalldatetime",
        "CREATE TABLE adapter_dates.items (id int PRIMARY KEY, dt datetime, sdt smalldatetime, \
           alias adapter_dates.stamp, small_alias adapter_dates.small_stamp, \
           d date, dt2 datetime2(3), dto datetimeoffset(3), note nvarchar(40))",
        "CREATE TABLE adapter_dates.keyed (at datetime, minute adapter_dates.small_stamp, \
           name nvarchar(10), PRIMARY KEY (at, minute))",
        "CREATE TABLE adapter_dates.single (at datetime PRIMARY KEY, name nvarchar(10))",
        // 每一行的月日对调后就是另一行。
        "INSERT INTO adapter_dates.keyed VALUES \
           ('2024-03-04T05:06:07.123', '2024-03-04T05:06:00', N'march'), \
           ('2024-04-03T05:06:07.123', '2024-04-03T05:06:00', N'april')",
        "INSERT INTO adapter_dates.single VALUES \
           ('2024-03-04T05:06:07', N'march'), ('2024-04-03T05:06:07', N'april')",
    ] {
        run(&admin, sql).await;
    }
    let schema = "adapter_dates";
    let (pool, _) = sqlserver_live_adapter_as(Some("adapter_british"));
    let session = "SELECT CONCAT(@@LANGUAGE, ' ', \
                   CONVERT(varchar(10), CAST('2024-03-04' AS datetime), 126))";
    assert_eq!(text(&pool, session).await, "British 2024-04-03");

    let stored = async || {
        text(
            &pool,
            "SELECT STRING_AGG(CONCAT_WS(' ', id, CONVERT(varchar(30), dt, 126), \
                    CONVERT(varchar(30), sdt, 126), CONVERT(varchar(30), alias, 126), \
                    CONVERT(varchar(30), small_alias, 126), CONVERT(varchar(30), d, 126), \
                    CONVERT(varchar(30), dt2, 126), CONVERT(varchar(40), dto, 126), note), N' | ') \
             FROM adapter_dates.items",
        )
        .await
    };
    let shown = json!({
        "dt": "2024-03-04 05:06:07.123", "sdt": "2024-03-04 05:06:00",
        "alias": "2024-03-04 05:06:07", "small_alias": "2024-03-04 05:06:00",
        "d": "2024-03-04", "dt2": "2024-03-04 05:06:07.123",
        "dto": "2024-03-04 05:06:07.123 +08:00", "note": "2024-03-04 05:06:07",
    });
    let expected = "1 2024-03-04T05:06:07.123 2024-03-04T05:06:00 2024-03-04T05:06:07 \
                    2024-03-04T05:06:00 2024-03-04 2024-03-04T05:06:07.123 \
                    2024-03-04T05:06:07.123+08:00 2024-03-04 05:06:07";
    let mut values = row(shown.clone());
    values.insert("id".into(), json!(1));
    let inserted = insert_row(&pool, schema, "items", values).await;
    assert_eq!(inserted.unwrap(), 1);
    assert_eq!(stored().await, expected);

    // 把界面显示的内容原样写回。
    let displayed = page(&pool, schema, "items", 1).await.remove(0);
    let columns = [
        "id",
        "dt",
        "sdt",
        "alias",
        "small_alias",
        "d",
        "dt2",
        "dto",
        "note",
    ];
    let mut displayed: HashMap<_, _> = columns
        .map(String::from)
        .into_iter()
        .zip(displayed)
        .collect();
    displayed.remove("id");
    assert_eq!(displayed, row(shown));
    let key = || row(json!({"id": 1}));
    let updated = update_row(&pool, schema, "items", key(), displayed.clone()).await;
    assert_eq!(updated.unwrap(), 1);
    assert_eq!(stored().await, expected);
    let change_all = SqlServerRowUpdate {
        primary_keys: key(),
        updates: displayed,
    };
    let updated = batch_update_rows(&pool, schema, "items", vec![change_all]).await;
    assert_eq!(updated.unwrap(), 1);
    assert_eq!(stored().await, expected);

    // 手工输入的常见写法；日大于 12 时对调会报错。
    for (input, saved) in [
        ("2024-03-24", "2024-03-24T00:00:00"),
        ("2024/3/4 5:06", "2024-03-04T05:06:00"),
        ("2024-03-04T05:06:07", "2024-03-04T05:06:07"),
        ("20240304 05:06", "2024-03-04T05:06:00"),
    ] {
        let updated = update_row(&pool, schema, "items", key(), row(json!({"dt": input}))).await;
        assert_eq!(updated.unwrap(), 1, "{input}");
        let dt = "SELECT CONVERT(varchar(30), dt, 126) FROM adapter_dates.items";
        assert_eq!(text(&pool, dt).await, saved, "{input}");
    }

    let names = async |table: &str| {
        text(
            &pool,
            &format!(
                "SELECT STRING_AGG(CONCAT(CONVERT(varchar(30), at, 126), '=', name), ' ') \
                   WITHIN GROUP (ORDER BY at) FROM adapter_dates.{table}"
            ),
        )
        .await
    };
    let march = || json!({"at": "2024-03-04 05:06:07.123", "minute": "2024-03-04 05:06:00"});
    let updated = update_row(
        &pool,
        schema,
        "keyed",
        row(march()),
        row(json!({"name": "a"})),
    )
    .await;
    assert_eq!(updated.unwrap(), 1);
    assert_eq!(
        names("keyed").await,
        "2024-03-04T05:06:07.123=a 2024-04-03T05:06:07.123=april"
    );
    let updated = batch_update_rows(
        &pool,
        schema,
        "keyed",
        vec![change(march(), json!({"name": "b"}))],
    )
    .await;
    assert_eq!(updated.unwrap(), 1);
    assert_eq!(
        names("keyed").await,
        "2024-03-04T05:06:07.123=b 2024-04-03T05:06:07.123=april"
    );
    let full = query_full_rows_by_primary_keys(&pool, schema, "keyed", vec![row(march())]).await;
    assert_eq!(
        full.unwrap().rows,
        [[
            json!("2024-03-04 05:06:07.123"),
            json!("2024-03-04 05:06:00"),
            json!("b")
        ]]
    );
    // 批量修改定位键本身。
    let moved = batch_update_rows(
        &pool,
        schema,
        "keyed",
        vec![change(march(), json!({"at": "2024-05-06 00:00:00"}))],
    )
    .await;
    assert_eq!(moved.unwrap(), 1);
    assert_eq!(
        names("keyed").await,
        "2024-04-03T05:06:07.123=april 2024-05-06T00:00:00=b"
    );
    let moved = json!({"at": "2024-05-06 00:00:00", "minute": "2024-03-04 05:06:00"});
    let deleted = delete_rows(&pool, schema, "keyed", vec![row(moved)]).await;
    assert_eq!(deleted.unwrap(), 1);
    assert_eq!(names("keyed").await, "2024-04-03T05:06:07.123=april");
    let single = vec![row(json!({"at": "2024-03-04 05:06:07"}))];
    let deleted = delete_rows(&pool, schema, "single", single).await;
    assert_eq!(deleted.unwrap(), 1);
    assert_eq!(names("single").await, "2024-04-03T05:06:07=april");

    // 会话的语言设置不变，SQL 编辑器中的语句含义不受影响。
    assert_eq!(text(&pool, session).await, "British 2024-04-03");

    drop(pool);
    run_after_disconnect(&admin, drop_login).await;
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

async fn page(pool: &SqlServerPool, schema: &str, table: &str, page: u32) -> Vec<Vec<Value>> {
    let request = TableDataRequest {
        database: schema.to_string(),
        table: table.to_string(),
        page,
        page_size: 2,
        ..TableDataRequest::default()
    };
    query_table_data(pool, &request, &TableQueryCancellation::default())
        .await
        .unwrap_or_else(|error| panic!("{table}: {error}"))
        .rows
}

/// 显示结果与服务器自身的转换一致；写回显示的值不改变数据。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_temporal_and_real_display() {
    let (pool, _) = sqlserver_live_adapter();
    for sql in [
        "CREATE SCHEMA adapter_display",
        "CREATE TABLE adapter_display.items (id int PRIMARY KEY, o7 datetimeoffset, \
           o0 datetimeoffset(0), d datetime, r real)",
        "INSERT INTO adapter_display.items VALUES \
           (1, '2024-01-01 12:00:00 +08:00', '2024-01-01 02:00:00 -05:00', \
            '2024-01-01 00:00:00.007', 1.1), \
           (2, '2024-01-01 01:30:00.1234567 +05:30', '2023-12-31 21:30:00 -03:30', \
            '2024-01-01 23:59:59.997', -0.3), \
           (3, '0001-01-01 00:00:00 -14:00', '9999-12-31 23:59:59 +14:00', \
            '1753-01-01 00:00:00.003', 16777216), \
           (4, NULL, NULL, NULL, NULL)",
    ] {
        run(&pool, sql).await;
    }
    let schema = "adapter_display";
    let mut shown = page(&pool, schema, "items", 1).await;
    shown.extend(page(&pool, schema, "items", 2).await);
    let mut expected = Vec::new();
    for id in 1..=4 {
        let mut values = vec![json!(id)];
        for column in ["o7", "o0", "d"] {
            let sql = format!(
                "SELECT CONVERT(nvarchar(40), {column}, 121) FROM adapter_display.items WHERE id = {id}"
            );
            let value = text(&pool, &sql).await;
            values.push(if value.is_empty() {
                Value::Null
            } else {
                json!(value)
            });
        }
        values.push([json!(1.1), json!(-0.3), json!(16777216.0), Value::Null][id - 1].clone());
        expected.push(values);
    }

    let checksum = "SELECT CONVERT(nvarchar(max), (SELECT id, \
        CONVERT(varbinary(20), o7) AS o7, CONVERT(varbinary(20), o0) AS o0, \
        CONVERT(varbinary(20), d) AS d, CONVERT(varbinary(20), r) AS r \
        FROM adapter_display.items ORDER BY id FOR XML RAW, BINARY BASE64))";
    let before = text(&pool, checksum).await;
    let mut written = Vec::new();
    for values in &shown {
        let updates = json!({"o7": values[1], "o0": values[2], "d": values[3], "r": values[4]});
        let key = row(json!({"id": values[0]}));
        written.push(update_row(&pool, schema, "items", key, row(updates)).await);
    }
    let after = text(&pool, checksum).await;
    for sql in [
        "DROP TABLE adapter_display.items",
        "DROP SCHEMA adapter_display",
    ] {
        run(&pool, sql).await;
    }
    assert_eq!(shown, expected);
    assert_eq!(written, vec![Ok(1); 4]);
    assert!(before.contains("o7="), "{before}");
    assert_eq!(after, before);
}

/// money 显示全部 4 位小数；写回、定位、筛选和生成的 INSERT 都使用显示的值，数据不变。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_money_is_exact() {
    let (pool, adapter) = sqlserver_live_adapter();
    let schema = "adapter_money";
    for sql in [
        "CREATE SCHEMA adapter_money",
        "CREATE TABLE adapter_money.items (amount money PRIMARY KEY, copy money, small smallmoney, \
           variant sql_variant)",
        "CREATE TABLE adapter_money.copied (amount money PRIMARY KEY, copy money, small smallmoney)",
        "INSERT INTO adapter_money.items (amount, copy, small) VALUES \
           (-922337203685477.5808, -922337203685477.5808, -214748.3648), \
           (-922337203685477.5807, -0.0001, -0.5), \
           (0, NULL, NULL), \
           (922337203685477.5806, 1.5, 0.0001), \
           (922337203685477.5807, 922337203685477.5807, 214748.3647)",
        "UPDATE adapter_money.items SET variant = CAST(copy AS sql_variant)",
    ] {
        run(&pool, sql).await;
    }
    let mut shown = Vec::new();
    for number in 1..=3 {
        shown.extend(page(&pool, schema, "items", number).await);
    }
    let script = adapter
        .execute_sql(
            None,
            "SELECT * FROM adapter_money.items ORDER BY amount",
            true,
            None,
        )
        .await;

    // 直接比较存储的字节，不经过任何十进制转换。
    let digest = |table: &str| {
        let hex = ["amount", "copy", "small"]
            .map(|name| format!("CONVERT(varchar(20), CONVERT(varbinary(8), {name}), 2)"))
            .join(", '/', ");
        format!(
            "SELECT STRING_AGG(CONCAT({hex}), ' ') WITHIN GROUP (ORDER BY amount) \
             FROM adapter_money.{table}"
        )
    };
    let before = text(&pool, &digest("items")).await;
    let mut results = Vec::new();
    for values in &shown {
        let key = json!({"amount": values[0]});
        let updates = json!({"copy": values[1], "small": values[2]});
        let changes = vec![change(key.clone(), updates.clone())];
        results.push(batch_update_rows(&pool, schema, "items", changes).await);
        results.push(update_row(&pool, schema, "items", row(key.clone()), row(updates)).await);
        let copied = json!({"amount": values[0], "copy": values[1], "small": values[2]});
        results.push(insert_row(&pool, schema, "copied", row(copied)).await);
        let full = query_full_rows_by_primary_keys(&pool, schema, "items", vec![row(key)]).await;
        assert_eq!(full.unwrap().rows, vec![values.clone()]);
        // 筛选的值可能带引号，也可能不带。
        let amount = values[0].as_str().unwrap_or_default().to_string();
        for literal in [amount.clone(), format!("'{amount}'")] {
            let request = TableDataRequest {
                database: schema.to_string(),
                table: "items".to_string(),
                page: 1,
                page_size: 10,
                where_clause: Some(format!("[amount] = {literal}")),
                ..TableDataRequest::default()
            };
            let found = query_table_data(&pool, &request, &TableQueryCancellation::default()).await;
            assert_eq!(found.unwrap().rows, vec![values.clone()], "{literal}");
        }
    }
    let after = text(&pool, &digest("items")).await;
    let copied = text(&pool, &digest("copied")).await;

    // 界面生成的 INSERT 把字符串写成带引号的字面量。
    run(&pool, "DELETE FROM adapter_money.copied").await;
    for values in &shown {
        let literals: Vec<_> = values[..3]
            .iter()
            .map(|value| value.as_str().map_or("NULL".into(), |v| format!("'{v}'")))
            .collect();
        let sql = format!(
            "INSERT INTO [adapter_money].[copied] ([amount], [copy], [small]) VALUES ({})",
            literals.join(", ")
        );
        run(&pool, &sql).await;
    }
    let generated = text(&pool, &digest("copied")).await;
    // 用显示的值删除时只删除这一行。
    let key = row(json!({"amount": shown[4][0]}));
    let deleted = delete_rows(&pool, schema, "items", vec![key]).await;
    let left = text(
        &pool,
        "SELECT CONVERT(varchar(30), MAX(amount), 2) FROM adapter_money.items",
    )
    .await;
    for sql in [
        "DROP TABLE adapter_money.items, adapter_money.copied",
        "DROP SCHEMA adapter_money",
    ] {
        run(&pool, sql).await;
    }

    let expected = [
        [
            "-922337203685477.5808",
            "-922337203685477.5808",
            "-214748.3648",
        ]
        .map(|v| json!(v)),
        ["-922337203685477.5807", "-0.0001", "-0.5000"].map(|v| json!(v)),
        [json!("0.0000"), Value::Null, Value::Null],
        ["922337203685477.5806", "1.5000", "0.0001"].map(|v| json!(v)),
        [
            "922337203685477.5807",
            "922337203685477.5807",
            "214748.3647",
        ]
        .map(|v| json!(v)),
    ]
    .map(|[amount, copy, small]| vec![amount, copy.clone(), small, copy]);
    assert_eq!(shown, expected);
    assert_eq!(script.unwrap().rows.unwrap(), expected);
    assert_eq!(results, vec![Ok(1); 15]);
    assert!(before.contains("7FFFFFFFFFFFFFFF"), "{before}");
    assert_eq!([&after, &copied, &generated], [&before; 3]);
    assert_eq!((deleted, left.as_str()), (Ok(1), "922337203685477.5806"));
}

/// 没有定位键的表和视图跳过不可排序的列；一列都不能排序时仍可分页。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_pages_tables_with_unsortable_columns() {
    let (pool, _) = sqlserver_live_adapter();
    let schema = "adapter_unsorted";
    let unsortable = [
        ("xml", "N'<a/>'"),
        ("text", "'a'"),
        ("ntext", "N'a'"),
        ("image", "0x01"),
        ("geography", "geography::Point(1, 2, 4326)"),
        ("geometry", "geometry::Point(1, 2, 0)"),
        ("adapter_unsorted.long_note", "'a'"),
    ];
    run(&pool, "CREATE SCHEMA adapter_unsorted").await;
    run(&pool, "CREATE TYPE adapter_unsorted.long_note FROM text").await;
    let mut shown = Vec::new();
    for (index, (kind, value)) in unsortable.iter().enumerate() {
        for sql in [
            format!(
                "CREATE TABLE adapter_unsorted.t{index} (body {kind}, n int, h hierarchyid, v sql_variant)"
            ),
            format!(
                "INSERT INTO adapter_unsorted.t{index} (body, n, h, v) VALUES \
                 ({value}, 3, '/1/', CAST(1 AS sql_variant)), ({value}, 1, '/2/', N'x'), (NULL, 2, NULL, NULL)"
            ),
            format!("CREATE VIEW adapter_unsorted.v{index} AS SELECT * FROM adapter_unsorted.t{index}"),
            format!("CREATE TABLE adapter_unsorted.only{index} (body {kind})"),
            format!("INSERT INTO adapter_unsorted.only{index} VALUES ({value}), ({value}), (NULL)"),
        ] {
            run(&pool, &sql).await;
        }
    }
    let request = |table: String, page: u32| TableDataRequest {
        database: schema.to_string(),
        table,
        page,
        page_size: 2,
        // 只取 n 列，用来比较行的顺序。
        select_columns: Some(vec!["n".to_string()]),
        ..TableDataRequest::default()
    };
    for (index, (kind, _)) in unsortable.iter().enumerate() {
        for prefix in ["t", "v"] {
            let mut values = Vec::new();
            for page in [1, 2] {
                let request = request(format!("{prefix}{index}"), page);
                let cancellation = TableQueryCancellation::default();
                values.push(
                    query_table_data(&pool, &request, &cancellation)
                        .await
                        .map(|result| (result.total, result.rows)),
                );
            }
            shown.push((*kind, prefix, values));
        }
    }
    let mut only = Vec::new();
    for index in 0..unsortable.len() {
        let first = page(&pool, schema, &format!("only{index}"), 1).await;
        let second = page(&pool, schema, &format!("only{index}"), 2).await;
        only.push((first.len(), second.len()));
    }
    for index in 0..unsortable.len() {
        run(&pool, &format!("DROP VIEW adapter_unsorted.v{index}")).await;
        run(
            &pool,
            &format!("DROP TABLE adapter_unsorted.t{index}, adapter_unsorted.only{index}"),
        )
        .await;
    }
    run(&pool, "DROP TYPE adapter_unsorted.long_note").await;
    run(&pool, "DROP SCHEMA adapter_unsorted").await;
    for (kind, prefix, values) in shown {
        assert_eq!(
            values,
            [
                Ok((3, vec![vec![json!(1)], vec![json!(2)]])),
                Ok((3, vec![vec![json!(3)]])),
            ],
            "{prefix} {kind}"
        );
    }
    assert_eq!(only, [(2, 1); 7]);
}

/// 行数超过单条语句的参数上限时分批处理：读取合并结果，删除保持整体成功或整体回滚。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_large_row_sets() {
    const ROWS: usize = 10_000;
    let (pool, _) = sqlserver_live_adapter();
    let schema = "adapter_large";
    let numbers = "SELECT TOP (10000) ROW_NUMBER() OVER (ORDER BY (SELECT 0)) AS n \
                   FROM sys.all_columns a CROSS JOIN sys.all_columns b";
    for sql in [
        "CREATE SCHEMA adapter_large".to_string(),
        "CREATE TABLE adapter_large.single (id int PRIMARY KEY, name nvarchar(10))".to_string(),
        "CREATE TABLE adapter_large.pair (tenant int, id int, code nvarchar(10), \
           PRIMARY KEY (tenant, id, code))"
            .to_string(),
        "CREATE TABLE adapter_large.child (id int REFERENCES adapter_large.single (id))"
            .to_string(),
        format!("INSERT INTO adapter_large.single SELECT n, CONCAT('n', n) FROM ({numbers}) x"),
        format!(
            "INSERT INTO adapter_large.pair SELECT n % 7, n, CONCAT('c', n) FROM ({numbers}) x"
        ),
        "INSERT INTO adapter_large.child VALUES (9999)".to_string(),
        "CREATE TABLE adapter_large.fat (id int PRIMARY KEY, body char(8000))".to_string(),
        format!("INSERT INTO adapter_large.fat SELECT n, 'x' FROM ({numbers}) x WHERE n <= 5000"),
    ] {
        run(&pool, &sql).await;
    }
    let single: Vec<_> = (1..=ROWS).map(|n| row(json!({"id": n}))).collect();
    let pair: Vec<_> = (1..=ROWS)
        .map(|n| row(json!({"tenant": n % 7, "id": n, "code": format!("c{n}")})))
        .collect();
    let count = || {
        text(
            &pool,
            "SELECT CONCAT((SELECT COUNT(*) FROM adapter_large.single), '/', \
                    (SELECT COUNT(*) FROM adapter_large.pair))",
        )
    };

    let mut read = Vec::new();
    for (table, keys, id) in [("single", &single, 0), ("pair", &pair, 1)] {
        // 重复的主键与单条语句一样只返回一行，即使落在不同批次。
        let mut keys = keys.clone();
        keys.push(keys[0].clone());
        read.push(
            query_full_rows_by_primary_keys(&pool, schema, table, keys)
                .await
                .map(|result| {
                    let mut ids: Vec<_> = result
                        .rows
                        .iter()
                        .map(|row| row[id].as_u64().unwrap() as usize)
                        .collect();
                    ids.sort_unstable();
                    (result.total, ids)
                }),
        );
    }
    // 单独一批约 16 MB，合计约 38 MB，各批共用 32 MB 的预算才会报错。
    let fat = (1..=5000).map(|n| row(json!({"id": n}))).collect();
    let oversized = query_full_rows_by_primary_keys(&pool, schema, "fat", fat).await;
    // 最后一批违反外键，前面各批的删除也要撤销。
    let failed = delete_rows(&pool, schema, "single", single.clone()).await;
    let after_failure = count().await;
    run(&pool, "DELETE FROM adapter_large.child").await;
    let deleted = (
        delete_rows(&pool, schema, "single", single).await,
        delete_rows(&pool, schema, "pair", pair).await,
    );
    let after_delete = count().await;
    let open = text(&pool, "SELECT CONCAT(@@TRANCOUNT, '')").await;
    for sql in [
        "DROP TABLE adapter_large.child, adapter_large.single, adapter_large.pair, adapter_large.fat",
        "DROP SCHEMA adapter_large",
    ] {
        run(&pool, sql).await;
    }
    let all: Vec<_> = (1..=ROWS).collect();
    for result in read {
        assert_eq!(result, Ok((ROWS as u64, all.clone())));
    }
    assert!(oversized.unwrap_err().contains("最大字节数"));
    let error = failed.unwrap_err();
    assert!(error.contains("已回滚") && error.contains("547"), "{error}");
    assert_eq!(after_failure, "10000/10000");
    assert_eq!(deleted, (Ok(ROWS as u64), Ok(ROWS as u64)));
    assert_eq!(after_delete, "0/0");
    assert_eq!(open, "0");
}

/// CLR 类型的列按二进制显示，不影响同一行其他列的读取和编辑。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_reads_clr_columns() {
    let (pool, adapter) = sqlserver_live_adapter();
    let schema = "adapter_clr";
    for sql in [
        "CREATE SCHEMA adapter_clr",
        "CREATE TABLE adapter_clr.items (id int PRIMARY KEY, h hierarchyid, g geography, \
           m geometry, name nvarchar(10))",
        // 第 2 行的值超过 8000 字节，会分成多段传输；空层级 / 的长度为 0。
        "INSERT INTO adapter_clr.items VALUES \
           (1, '/1/2/', geography::Point(1, 2, 4326), geometry::Point(1, 2, 0), N'a'), \
           (2, '/', NULL, geometry::STGeomFromText(CONCAT('LINESTRING(', (SELECT \
              STRING_AGG(CAST(CONCAT(n, ' ', n % 7) AS varchar(max)), ',') FROM \
              (SELECT TOP (3000) ROW_NUMBER() OVER (ORDER BY (SELECT 0)) AS n \
               FROM sys.all_columns) x), ')'), 0), N'b'), \
           (3, NULL, NULL, NULL, N'c')",
        "CREATE TABLE adapter_clr.tree (node hierarchyid PRIMARY KEY, name nvarchar(10))",
        "INSERT INTO adapter_clr.tree VALUES ('/1/', N'a'), ('/2/', N'b')",
    ] {
        run(&pool, sql).await;
    }
    run(
        &pool,
        "CREATE VIEW adapter_clr.items_view AS SELECT * FROM adapter_clr.items",
    )
    .await;
    let mut expected = Vec::new();
    for (id, name) in [(1, "a"), (2, "b"), (3, "c")] {
        let mut values = vec![json!(id)];
        for column in ["h", "g", "m"] {
            let sql = format!(
                "SELECT CONCAT('[binary ', DATALENGTH({column}), ' bytes]') \
                 FROM adapter_clr.items WHERE id = {id} AND {column} IS NOT NULL"
            );
            let value = text(&pool, &sql).await;
            values.push(if value.is_empty() {
                Value::Null
            } else {
                json!(value)
            });
        }
        values.push(json!(name));
        expected.push(values);
    }

    let mut table = page(&pool, schema, "items", 1).await;
    table.extend(page(&pool, schema, "items", 2).await);
    let mut view = page(&pool, schema, "items_view", 1).await;
    view.extend(page(&pool, schema, "items_view", 2).await);
    let sql = "SELECT * FROM adapter_clr.items ORDER BY id";
    let script = adapter.execute_sql(None, sql, true, None).await;
    let keys = (1..=3).map(|id| row(json!({"id": id}))).collect();
    let full = query_full_rows_by_primary_keys(&pool, schema, "items", keys).await;
    let updated = update_row(
        &pool,
        schema,
        "items",
        row(json!({"id": 1})),
        row(json!({"name": "z"})),
    )
    .await;
    let kept = text(
        &pool,
        "SELECT CONCAT(h.ToString(), ' ', g.STAsText(), ' ', name) FROM adapter_clr.items WHERE id = 1",
    )
    .await;
    // 显示的占位文本不能定位行：应当报错，不能改到其他行。
    let tree = page(&pool, schema, "tree", 1).await;
    let key = row(json!({"node": tree[0][0]}));
    let by_node = delete_rows(&pool, schema, "tree", vec![key]).await;
    let nodes = text(&pool, "SELECT CONCAT(COUNT(*), '') FROM adapter_clr.tree").await;
    for sql in [
        "DROP VIEW adapter_clr.items_view",
        "DROP TABLE adapter_clr.items, adapter_clr.tree",
        "DROP SCHEMA adapter_clr",
    ] {
        run(&pool, sql).await;
    }

    assert_eq!(expected[1][1], json!("[binary 0 bytes]"));
    assert_eq!(expected[2][1..4], [Value::Null, Value::Null, Value::Null]);
    assert!(expected[1][3].as_str().unwrap().len() > "[binary 8000 bytes]".len());
    assert_eq!(table, expected);
    // 视图没有定位键，按可排序的列排列，这里首先是 id。
    assert_eq!(view, expected);
    assert_eq!(script.unwrap().rows.unwrap(), expected);
    assert_eq!(full.unwrap().rows, expected);
    assert_eq!((updated, kept.as_str()), (Ok(1), "/1/2/ POINT (2 1) z"));
    assert_eq!(tree.len(), 2);
    assert!(by_node.is_err());
    assert_eq!(nodes, "2");
}

/// sql_variant 的值各自带有类型，显示结果应与该类型的普通列一致。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_SQLSERVER_URL 指向隔离测试数据库，须加 --test-threads=1"]
async fn sqlserver_live_reads_sql_variant_columns() {
    let (pool, adapter) = sqlserver_live_adapter();
    let values = [
        "CAST(1 AS bit)",
        "CAST(255 AS tinyint)",
        "CAST(-2 AS smallint)",
        "CAST(-3 AS int)",
        "CAST(9223372036854775807 AS bigint)",
        "CAST(1.1 AS real)",
        "CAST(-2.5 AS float)",
        "CAST(-12.34 AS decimal(5, 2))",
        "CAST(12345678901234.5678 AS decimal(19, 4))",
        "CAST(-1234567890123456789012.5 AS decimal(28, 1))",
        "CAST(12345678901234567890123456789.123456789 AS decimal(38, 9))",
        "CAST(-1.2345 AS money)",
        "CAST(1.5 AS smallmoney)",
        "CAST('ab' AS char(4))",
        "CAST(N'甲' COLLATE Chinese_PRC_CI_AS AS varchar(10))",
        "CAST('' AS varchar(10))",
        "CAST(N'乙' AS nchar(3))",
        "CAST(REPLICATE(N'丙', 4000) AS nvarchar(4000))",
        "CAST(0x0102 AS binary(4))",
        "CAST(0x AS varbinary(8))",
        "CAST('6F9619FF-8B86-D011-B42D-00C04FC964FF' AS uniqueidentifier)",
        "CAST('2024-02-29' AS date)",
        "CAST('01:02:03' AS time(0))",
        "CAST('01:02:03.456' AS time(3))",
        "CAST('01:02:03.4567891' AS time(7))",
        "CAST('2024-01-01 00:00:00.007' AS datetime)",
        "CAST('2024-01-01 12:34' AS smalldatetime)",
        "CAST('2024-01-01 01:02:03' AS datetime2(0))",
        "CAST('9999-12-31 23:59:59.9999999' AS datetime2(7))",
        "CAST('2024-01-01 02:00 -05:00' AS datetimeoffset(3))",
        "CAST(NULL AS int)",
    ];
    // 每个值占一行：原类型的列和 sql_variant 列。
    let mut shown = Vec::new();
    for value in values {
        let sql = format!("SELECT {value} AS plain, CAST({value} AS sql_variant) AS variant");
        let result = adapter.execute_sql(None, &sql, true, None).await;
        shown.push(result.map(|result| result.rows.unwrap().remove(0)));
    }
    let property = adapter
        .execute_sql(
            None,
            "SELECT SERVERPROPERTY('EngineEdition') AS e",
            true,
            None,
        )
        .await;

    let schema = "adapter_variant";
    for sql in [
        "CREATE SCHEMA adapter_variant",
        "CREATE TABLE adapter_variant.items (v sql_variant, id int)",
        "INSERT INTO adapter_variant.items VALUES (CAST(N'b' AS sql_variant), 3), (CAST(1.50 AS decimal(5, 2)), 2), (NULL, 1)",
    ] {
        run(&pool, sql).await;
    }
    let mut table = page(&pool, schema, "items", 1).await;
    table.extend(page(&pool, schema, "items", 2).await);
    for sql in [
        "DROP TABLE adapter_variant.items",
        "DROP SCHEMA adapter_variant",
    ] {
        run(&pool, sql).await;
    }

    for (value, row) in values.iter().zip(shown) {
        let row = row.unwrap_or_else(|error| panic!("{value}: {error}"));
        assert_eq!(row[1], row[0], "{value}");
        assert_eq!(row[0].is_null(), value.contains("NULL"), "{value}");
    }
    assert!(property.unwrap().rows.unwrap()[0][0].is_i64());
    // 服务器按类型分组排序，字符串排在数值之前。
    assert_eq!(
        table,
        [
            vec![Value::Null, json!(1)],
            vec![json!("b"), json!(3)],
            vec![json!("1.50"), json!(2)],
        ]
    );
}
