//! 仅对显式提供的临时数据库运行：DB_CONNECT_TEST_MYSQL_URL=... cargo test
//! --lib mysql_batch_live -- --ignored --nocapture
use super::*;
use serde_json::json;

fn row(keys: &[(&str, JsonValue)], values: &[(&str, JsonValue)]) -> RowUpdate {
    RowUpdate {
        primary_keys: keys
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
        updates: values
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    }
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_batch_live_set_updates_and_atomic_rollback() {
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let pool = mysql_async::Pool::new(mysql_async::Opts::from_url(&url).unwrap());
    let mut conn = pool.get_conn().await.unwrap();
    let database = format!("batch_test_{}", uuid::Uuid::new_v4().simple());
    conn.query_drop(format!("CREATE DATABASE {}", esc_id(&database)))
        .await
        .unwrap();
    let table = format!("{}.items", esc_id(&database));
    conn.query_drop(format!("CREATE TABLE {table} (tenant INT NOT NULL, id INT NOT NULL, name VARCHAR(100), value INT NOT NULL, PRIMARY KEY(tenant,id)) ENGINE=InnoDB")).await.unwrap();
    let values = (1..=1100)
        .map(|id| format!("(1,{id},'before',0)"))
        .collect::<Vec<_>>()
        .join(",");
    conn.query_drop(format!("INSERT INTO {table} VALUES {values}"))
        .await
        .unwrap();
    let (_, before): (String, u64) = conn
        .query_first("SHOW GLOBAL STATUS LIKE 'Com_update_multi'")
        .await
        .unwrap()
        .unwrap();
    let rows = (1..=1100)
        .map(|id| {
            row(
                &[("tenant", json!(1)), ("id", json!(id))],
                &[("value", json!(id))],
            )
        })
        .collect();
    assert_eq!(
        batch_update_rows(&pool, &database, "items", rows)
            .await
            .unwrap(),
        1100
    );
    let (_, after): (String, u64) = conn
        .query_first("SHOW GLOBAL STATUS LIKE 'Com_update_multi'")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        after - before,
        9,
        "1100 rows must execute only nine set-based UPDATEs"
    );
    let wrong: u64 = conn
        .query_first(format!("SELECT COUNT(*) FROM {table} WHERE value <> id"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(wrong, 0);

    let rows = vec![
        row(
            &[("tenant", json!(1)), ("id", json!(1))],
            &[("name", JsonValue::Null)],
        ),
        row(
            &[("tenant", json!(1)), ("id", json!(2))],
            &[("value", json!(22))],
        ),
    ];
    assert_eq!(
        batch_update_rows(&pool, &database, "items", rows)
            .await
            .unwrap(),
        2
    );
    let first: (Option<String>, i32) = conn
        .query_first(format!(
            "SELECT name, value FROM {table} WHERE tenant=1 AND id=1"
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first, (None, 1));

    let duplicate = vec![
        row(
            &[("tenant", json!(1)), ("id", json!(1))],
            &[("name", json!("wrong"))],
        ),
        row(
            &[("tenant", json!("01")), ("id", json!("01"))],
            &[("value", json!(99))],
        ),
    ];
    assert!(batch_update_rows(&pool, &database, "items", duplicate)
        .await
        .unwrap_err()
        .contains("重复"));
    let unchanged: Option<String> = conn
        .query_first(format!("SELECT name FROM {table} WHERE tenant=1 AND id=1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unchanged, None);

    // 第二块 NOT NULL 失败，第一块已经执行也必须回滚。
    let rows = (1..=130)
        .map(|id| {
            row(
                &[("tenant", json!(1)), ("id", json!(id))],
                &[(
                    "value",
                    if id == 130 {
                        JsonValue::Null
                    } else {
                        json!(999)
                    },
                )],
            )
        })
        .collect();
    assert!(batch_update_rows(&pool, &database, "items", rows)
        .await
        .unwrap_err()
        .contains("回滚"));
    let still_before: i32 = conn
        .query_first(format!("SELECT value FROM {table} WHERE tenant=1 AND id=1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(still_before, 1);

    // 同时改两个主键列和普通列，所有值必须按原定位键计算。
    let rows = vec![
        row(
            &[("tenant", json!(1)), ("id", json!(1))],
            &[
                ("tenant", json!(2)),
                ("id", json!(2001)),
                ("value", json!(71)),
            ],
        ),
        row(
            &[("tenant", json!(1)), ("id", json!(2))],
            &[
                ("tenant", json!(2)),
                ("id", json!(2002)),
                ("value", json!(72)),
            ],
        ),
    ];
    assert_eq!(
        batch_update_rows(&pool, &database, "items", rows)
            .await
            .unwrap(),
        2
    );
    let moved: Vec<(i32, i32, i32)> = conn
        .query(format!(
            "SELECT tenant,id,value FROM {table} WHERE tenant=2 ORDER BY id"
        ))
        .await
        .unwrap();
    assert_eq!(moved, vec![(2, 2001, 71), (2, 2002, 72)]);
    conn.query_drop(format!("DROP DATABASE {}", esc_id(&database)))
        .await
        .unwrap();
    drop(conn);
    pool.disconnect().await.unwrap();
}

/// BIT 列在表格和 SQL 编辑器中显示为数值，新增、编辑和按主键定位时按同一数值写入。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_bit_columns_round_trip_as_numbers() {
    use crate::db_ws::db::mysql_table_data::{query_full_rows, query_table_data};
    use crate::db_ws::db::mysql_value::mysql_row_to_json;
    use crate::db_ws::db::table_query::TableQueryCancellation;
    use crate::db_ws::db::table_request::{FullRowsRequest, TableDataRequest};

    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    let pool = mysql_async::Pool::new(mysql_async::Opts::from_url(&url).unwrap());
    let mut conn = pool.get_conn().await.unwrap();
    let database = format!("bit_test_{}", uuid::Uuid::new_v4().simple());
    let max = u64::MAX.to_string();
    conn.query_drop(format!("CREATE DATABASE {database}"))
        .await
        .unwrap();
    conn.query_drop(format!(
        "CREATE TABLE {database}.items \
         (k BIT(64) PRIMARY KEY, one BIT(1), ten BIT(10), wide BIT(64), note TEXT)"
    ))
    .await
    .unwrap();

    let page_request = TableDataRequest {
        connection: database.clone(),
        database: database.clone(),
        table: "items".into(),
        page: 1,
        page_size: 10,
        ..Default::default()
    };
    conn.query_drop(format!(
        "INSERT INTO {database}.items VALUES (49, b'0', 1023, NULL, NULL), ({max}, b'1', 5, {max}, '5')"
    ))
    .await
    .unwrap();
    let small = vec![
        json!(49),
        json!(0),
        json!(1023),
        JsonValue::Null,
        JsonValue::Null,
    ];
    let large = vec![json!(max), json!(1), json!(5), json!(max), json!("5")];
    let page = query_table_data(&pool, &page_request, &TableQueryCancellation::default())
        .await
        .unwrap();
    assert_eq!(page.result.rows, [small, large.clone()]);
    // SQL 编辑器使用文本协议，与表格共用转换。
    let last: Option<mysql_async::Row> = conn
        .query_first(format!("SELECT * FROM {database}.items ORDER BY k DESC"))
        .await
        .unwrap();
    assert_eq!(mysql_row_to_json(&last.unwrap(), 5), large);

    let full = |select_columns| FullRowsRequest {
        database: database.clone(),
        table: "items".into(),
        primary_key_column: "k".into(),
        primary_key_values: vec![json!(max)],
        primary_keys: None,
        select_columns,
    };
    let found = query_full_rows(&pool, full(None)).await.unwrap();
    assert_eq!(found.rows, [large]);
    let found = query_full_rows(&pool, full(Some(vec!["note".into()])))
        .await
        .unwrap();
    assert_eq!(found.rows, [[json!("5"), json!(max)]]);
    conn.query_drop(format!("TRUNCATE TABLE {database}.items"))
        .await
        .unwrap();

    // 新增行表单提交的都是文本。
    let insert = |values: &[(&str, JsonValue)]| {
        insert_row(&pool, &database, "items", row(values, &[]).primary_keys)
    };
    insert(&[
        ("k", json!(max)),
        ("one", json!("1")),
        ("ten", json!("5")),
        ("wide", json!(max)),
        ("note", json!("5")),
    ])
    .await
    .unwrap();
    insert(&[
        ("k", json!("49")),
        ("one", json!("b'0'")),
        ("ten", json!(1023)),
    ])
    .await
    .unwrap();
    for invalid in [
        json!("abc"),
        json!("-1"),
        json!("1.5"),
        json!(1.5),
        json!(""),
    ] {
        let result = insert(&[("k", json!("7")), ("ten", invalid)]).await;
        assert!(result.unwrap_err().contains("`ten`"));
    }
    let numbers = async |conn: &mut Conn| -> Vec<(u64, Option<u64>, Option<u64>, Option<u64>)> {
        conn.query(format!(
            "SELECT k + 0, one + 0, ten + 0, wide + 0 FROM {database}.items ORDER BY k"
        ))
        .await
        .unwrap()
    };
    assert_eq!(
        numbers(&mut conn).await,
        [
            (49, Some(0), Some(1023), None),
            (u64::MAX, Some(1), Some(5), Some(u64::MAX)),
        ]
    );

    let edit = row(
        &[("k", json!(max))],
        &[("one", json!("0")), ("ten", json!("6"))],
    );
    update_row(&pool, &database, "items", edit.primary_keys, edit.updates)
        .await
        .unwrap();
    assert_eq!(
        numbers(&mut conn).await[1],
        (u64::MAX, Some(0), Some(6), Some(u64::MAX))
    );

    // 两行共用一条 CASE 语句；随后修改其中一行的主键。
    for rows in [
        vec![
            row(
                &[("k", json!(max))],
                &[("wide", json!("18446744073709551614"))],
            ),
            row(&[("k", json!(49))], &[("wide", json!(300))]),
        ],
        vec![
            row(
                &[("k", json!(max))],
                &[("k", json!("18446744073709551613")), ("one", json!(1))],
            ),
            row(&[("k", json!("49"))], &[("ten", JsonValue::Null)]),
        ],
    ] {
        let matched = batch_update_rows(&pool, &database, "items", rows).await;
        assert_eq!(matched.unwrap(), 2);
    }
    assert_eq!(
        numbers(&mut conn).await,
        [
            (49, Some(0), None, Some(300)),
            (u64::MAX - 2, Some(1), Some(6), Some(u64::MAX - 1)),
        ]
    );

    let keys = row(&[("k", json!("18446744073709551613"))], &[]).primary_keys;
    let deleted = delete_rows(&pool, &database, "items", vec![keys]).await;
    assert_eq!(deleted.unwrap(), 1);
    assert_eq!(numbers(&mut conn).await.len(), 1);
    conn.query_drop(format!("DROP DATABASE {database}"))
        .await
        .unwrap();
}
