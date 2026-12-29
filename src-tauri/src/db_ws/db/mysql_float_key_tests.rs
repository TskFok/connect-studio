//! 表格显示的 FLOAT 主键必须定位到原来的行，且只定位到这一行。
//! 仅对显式提供的临时数据库运行：DB_CONNECT_TEST_MYSQL_URL=... cargo test
//! --lib mysql_live_float_key -- --ignored --test-threads=1

use super::*;
use crate::db_ws::db::mysql_table_data::{query_full_rows, query_table_data};
use crate::db_ws::db::table_query::TableQueryCancellation;
use crate::db_ws::db::table_request::{FullRowsRequest, TableDataRequest};
use serde_json::json;

type Record = HashMap<String, JsonValue>;
/// 每行的编号与 `v`，用来核对哪些行被修改。
type Stored = Vec<(i64, i64)>;

struct Fixture {
    pool: Pool,
    conn: Conn,
    database: String,
    keys: Vec<String>,
}

impl Fixture {
    /// `key_columns` 是主键列的定义，`rows` 是各行主键的字面量，编号从 0 开始。
    async fn new(key_columns: &[(&str, &str)], rows: &[String]) -> Self {
        let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
        let pool = Pool::new(mysql_async::Opts::from_url(&url).unwrap());
        let mut conn = pool.get_conn().await.unwrap();
        let database = format!("float_key_{}", uuid::Uuid::new_v4().simple());
        let keys: Vec<String> = key_columns
            .iter()
            .map(|(name, _)| name.to_string())
            .collect();
        let definitions: Vec<String> = key_columns
            .iter()
            .map(|(name, definition)| format!("{name} {definition} NOT NULL"))
            .collect();
        let values: Vec<String> = rows
            .iter()
            .enumerate()
            .map(|(id, key)| format!("({key}, {id}, 0, REPEAT('{}', 5000))", id % 10))
            .collect();
        for sql in [
            format!("CREATE DATABASE {database}"),
            format!(
                "CREATE TABLE {database}.t ({}, id INT, v INT, body TEXT, PRIMARY KEY ({}))",
                definitions.join(", "),
                keys.join(", ")
            ),
            format!("INSERT INTO {database}.t VALUES {}", values.join(", ")),
        ] {
            conn.query_drop(&sql).await.unwrap();
        }
        Self {
            pool,
            conn,
            database,
            keys,
        }
    }

    async fn page(&self) -> Vec<Record> {
        let request = TableDataRequest {
            connection: self.database.clone(),
            database: self.database.clone(),
            table: "t".into(),
            page: 1,
            page_size: 1000,
            ..Default::default()
        };
        let page = query_table_data(&self.pool, &request, &TableQueryCancellation::default())
            .await
            .unwrap()
            .result;
        records(page.columns, page.rows)
    }

    fn key(&self, record: &Record) -> Record {
        self.keys
            .iter()
            .map(|key| (key.clone(), record[key].clone()))
            .collect()
    }

    async fn full_rows(&self, rows: &[Record], columns: Option<Vec<String>>) -> Vec<Record> {
        let request = FullRowsRequest {
            database: self.database.clone(),
            table: "t".into(),
            primary_key_column: self.keys[0].clone(),
            primary_key_values: vec![],
            primary_keys: Some(rows.iter().map(|row| self.key(row)).collect()),
            select_columns: columns,
        };
        let full = query_full_rows(&self.pool, request).await.unwrap();
        records(full.columns, full.rows)
    }

    async fn update(&self, row: &Record, updates: Record) -> Result<u64, String> {
        update_row(&self.pool, &self.database, "t", self.key(row), updates).await
    }

    async fn batch(&self, rows: Vec<(&Record, Record)>) -> Result<u64, String> {
        let rows = rows
            .into_iter()
            .map(|(row, updates)| RowUpdate {
                primary_keys: self.key(row),
                updates,
            })
            .collect();
        batch_update_rows(&self.pool, &self.database, "t", rows).await
    }

    async fn delete(&self, rows: &[&Record]) -> Result<u64, String> {
        let keys = rows.iter().map(|row| self.key(row)).collect();
        delete_rows(&self.pool, &self.database, "t", keys).await
    }

    async fn stored(&mut self) -> Stored {
        self.conn
            .query(format!("SELECT id, v FROM {}.t ORDER BY id", self.database))
            .await
            .unwrap()
    }

    async fn finish(mut self) {
        self.conn
            .query_drop(format!("DROP DATABASE {}", self.database))
            .await
            .unwrap();
        drop(self.conn);
        self.pool.disconnect().await.unwrap();
    }
}

/// 经过一次 JSON 文本往返，与前端收发的过程相同。
fn records(columns: Vec<String>, rows: Vec<Vec<JsonValue>>) -> Vec<Record> {
    let rows: Vec<Vec<JsonValue>> =
        serde_json::from_str(&serde_json::to_string(&rows).unwrap()).unwrap();
    rows.into_iter()
        .map(|row| columns.iter().cloned().zip(row).collect())
        .collect()
}

fn set(column: &str, value: JsonValue) -> Record {
    HashMap::from([(column.to_string(), value)])
}

fn id(record: &Record) -> i64 {
    record["id"].as_i64().unwrap()
}

/// 与前端 `keyOf` 相同：数值按大小比较，不区分 1 与 1.0；文本与数值不同。
fn comparable(key: &Record) -> Vec<(String, String)> {
    let mut parts: Vec<_> = key
        .iter()
        .map(|(name, value)| {
            let text = value
                .as_f64()
                .map_or_else(|| value.to_string(), |number| format!("{:?}", number + 0.0));
            (name.clone(), text)
        })
        .collect();
    parts.sort();
    parts
}

/// 对每一行分别编辑、批量更新、回查和删除，每次都核对整张表。
async fn check(key_columns: &[(&str, &str)], rows: &[String]) {
    let mut table = Fixture::new(key_columns, rows).await;
    let page = table.page().await;
    assert_eq!(page.len(), rows.len());
    let mut expected: Stored = (0..rows.len() as i64).map(|id| (id, 0)).collect();
    assert_eq!(table.stored().await, expected);

    for row in &page {
        let label = format!("{key_columns:?} {:?}", table.key(row));
        // 长字段只显示预览，完整值按主键回查；返回的主键与表格的写法相同。
        assert_eq!(row["body"]["__deferred_field"], json!(true), "{label}");
        for columns in [None, Some(vec!["body".to_string(), "id".to_string()])] {
            let full = table.full_rows(std::slice::from_ref(row), columns).await;
            assert_eq!(full.len(), 1, "{label}");
            assert_eq!(id(&full[0]), id(row), "{label}");
            assert_eq!(full[0]["body"].as_str().unwrap().len(), 5000);
            let keys = [&full[0], row].map(|row| comparable(&table.key(row)));
            assert_eq!(keys[0], keys[1], "{label}");
        }

        let index = id(row) as usize;
        for (batch, value) in [(false, 1), (true, 2)] {
            let updates = set("v", json!(value));
            let affected = if batch {
                table.batch(vec![(row, updates)]).await
            } else {
                table.update(row, updates).await
            };
            assert_eq!(affected, Ok(1), "{label}");
            expected[index].1 = value;
            assert_eq!(table.stored().await, expected, "{label}");
        }
    }
    assert_eq!(table.full_rows(&page, None).await.len(), page.len());

    // 所有行同时更新，并分成两组字段，相邻的值不能被当成重复的目标行。
    let updates = page
        .iter()
        .map(|row| {
            let mut updates = set("v", json!(100 + id(row)));
            if id(row) % 2 == 0 {
                updates.insert("body".into(), json!("short"));
            }
            (row, updates)
        })
        .collect();
    assert_eq!(table.batch(updates).await, Ok(page.len() as u64));
    let mut expected: Stored = expected.iter().map(|(id, _)| (*id, 100 + id)).collect();
    assert_eq!(table.stored().await, expected);

    // 逐行删除一半，其余的一次删除。
    let (single, rest): (Vec<_>, Vec<_>) = page.iter().partition(|row| id(row) % 2 == 0);
    for row in single {
        assert_eq!(table.delete(&[row]).await, Ok(1), "{:?}", table.key(row));
        expected.retain(|(other, _)| *other != id(row));
        assert_eq!(table.stored().await, expected);
    }
    assert_eq!(table.delete(&rest).await, Ok(rest.len() as u64));
    assert_eq!(table.stored().await, []);
    table.finish().await;
}

/// 单精度值的精确字面量。
fn literal(single: f32) -> String {
    format!("{:e}", f64::from(single))
}

/// 每个值连同与它相邻的两个单精度值。
fn with_neighbors(singles: &[f32]) -> Vec<String> {
    let mut found: Vec<f32> = singles
        .iter()
        .flat_map(|single| [single.next_down(), *single, single.next_up()])
        .filter(|single| single.is_finite())
        .collect();
    found.sort_by(f32::total_cmp);
    found.dedup();
    found.into_iter().map(literal).collect()
}

const POSITIVE: [f32; 12] = [
    0.1,
    0.3,
    1.5,
    123456.79,
    16777216.0,
    99999998000.0,
    36028797018963968.0,
    1e-30,
    7.038_531e-26,
    2.8e-45,
    1.1754944e-38,
    f32::MAX,
];

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_float_key_locates_only_its_own_row() {
    let positive = with_neighbors(&POSITIVE);
    let mut signed = positive.clone();
    signed.extend(with_neighbors(&POSITIVE.map(|single| -single)));
    signed.push("0".into());
    check(&[("k", "FLOAT")], &signed).await;
    // 负零与零是同一个键，显示为 0。
    check(&[("k", "FLOAT")], &["-0e0".into(), "0.1".into()]).await;

    let mut unsigned = positive;
    unsigned.push("0".into());
    check(&[("k", "FLOAT UNSIGNED")], &unsigned).await;
    check(&[("k", "FLOAT UNSIGNED ZEROFILL")], &unsigned).await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_float_key_with_fixed_decimals() {
    // 16384.0625 恰好在两个三位小数中间。
    let fixed = [
        "0",
        "0.001",
        "0.1",
        "0.101",
        "16384.0605",
        "16384.0625",
        "16384.0645",
        "123456.789",
        "123456.797",
        "9999999",
    ]
    .map(String::from);
    let negative = fixed[1..].iter().map(|value| format!("-{value}"));
    let signed: Vec<String> = fixed.iter().cloned().chain(negative).collect();
    check(&[("k", "FLOAT(10,3)")], &signed).await;
    check(&[("k", "FLOAT(10,3) UNSIGNED ZEROFILL")], &fixed).await;
    // 没有小数的值补零后是文本；超出 JS 安全整数的值也是文本。
    let whole = with_neighbors(&[16777216.0, 1e10, 1e20]);
    check(&[("k", "FLOAT(30,0)")], &whole).await;
    check(&[("k", "FLOAT(30,0) ZEROFILL")], &whole).await;
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_float_key_in_composite_keys() {
    let mut rows = Vec::new();
    for tenant in ["'a'", "'0.1'"] {
        for single in with_neighbors(&[0.1, -123456.79, 16777216.0]) {
            for (number, bytes) in [(7, "X'00FF'"), (8, "X'00FF'"), (7, "'ab'")] {
                rows.push(format!(
                    "{tenant}, {single}, {number}, {bytes}, b'101', 0.10"
                ));
            }
        }
    }
    let columns = [
        ("tenant", "VARCHAR(10)"),
        ("k", "FLOAT"),
        ("n", "INT(5) ZEROFILL"),
        ("bin", "BINARY(2)"),
        ("bits", "BIT(3)"),
        ("d", "DECIMAL(5,2)"),
    ];
    // BINARY 和 DECIMAL 主键不延迟读取长字段，其余步骤相同。
    let mut table = Fixture::new(&columns, &rows).await;
    let page = table.page().await;
    let mut expected: Stored = (0..rows.len() as i64).map(|id| (id, 0)).collect();
    for row in &page {
        let full = table.full_rows(std::slice::from_ref(row), None).await;
        assert_eq!(full.iter().map(id).collect::<Vec<_>>(), [id(row)]);
        let keys = [&full[0], row].map(|row| comparable(&table.key(row)));
        assert_eq!(keys[0], keys[1]);
        assert_eq!(table.update(row, set("v", json!(1))).await, Ok(1));
        expected[id(row) as usize].1 = 1;
        assert_eq!(table.stored().await, expected);
    }
    let updates = page
        .iter()
        .map(|row| (row, set("v", json!(id(row)))))
        .collect();
    assert_eq!(table.batch(updates).await, Ok(page.len() as u64));
    let mut expected: Stored = expected.iter().map(|(id, _)| (*id, *id)).collect();
    assert_eq!(table.stored().await, expected);
    let (gone, kept): (Vec<_>, Vec<_>) = page.iter().partition(|row| id(row) % 3 == 0);
    assert_eq!(table.delete(&gone).await, Ok(gone.len() as u64));
    expected.retain(|(id, _)| id % 3 != 0);
    assert_eq!(expected.len(), kept.len());
    assert_eq!(table.stored().await, expected);
    table.finish().await;

    // 只含可延迟读取的主键类型时，走完整的流程；不同类型的列互不影响。
    let rows: Vec<String> = with_neighbors(&[0.1, 16777216.0])
        .iter()
        .flat_map(|single| [7, 8].map(|number| format!("{number}, {single}, '{single}'")))
        .collect();
    let columns = [
        ("n", "INT(5) ZEROFILL"),
        ("k", "FLOAT"),
        ("s", "VARCHAR(30)"),
    ];
    check(&columns, &rows).await;
}

/// 修改主键本身：写入的值不变，移到已有的行上时整批拒绝。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_float_key_can_be_moved() {
    let rows = ["0.1", "0.2", "0.3"].map(String::from);
    let mut table = Fixture::new(&[("k", "FLOAT")], &rows).await;
    let keys = async |table: &mut Fixture| -> Vec<(i64, f64)> {
        let sql = format!("SELECT id, k * 1e0 FROM {}.t ORDER BY id", table.database);
        table.conn.query(sql).await.unwrap()
    };
    let stored =
        |values: [f32; 3]| -> Vec<(i64, f64)> { (0..).zip(values.map(f64::from)).collect() };
    let page = table.page().await;
    for (updates, message) in [
        (vec![(0, json!(0.2)), (1, json!(0.1))], "冲突"),
        // 写法不同、存储值相同的目标由数据库校验发现。
        (vec![(0, json!("0.20"))], "已变更"),
        (vec![(0, json!("0.20")), (1, json!(0.9))], "重复"),
    ] {
        let updates = updates
            .into_iter()
            .map(|(index, value): (usize, _)| (&page[index], set("k", value)))
            .collect();
        let error = table.batch(updates).await.unwrap_err();
        assert!(error.contains(message), "{error}");
        assert_eq!(keys(&mut table).await, stored([0.1, 0.2, 0.3]));
    }
    let updates = vec![
        (&page[0], set("k", json!("0.7"))),
        (&page[2], set("k", json!(123456.789))),
    ];
    assert_eq!(table.batch(updates).await, Ok(2));
    assert_eq!(table.update(&page[1], set("k", json!(0.1))).await, Ok(1));
    assert_eq!(keys(&mut table).await, stored([0.7, 0.1, 123456.79]));
    table.finish().await;
}

/// 定位条件不转换列，因此仍使用主键索引。
#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_float_key_uses_the_primary_index() {
    let rows: Vec<String> = (1..500_u16).map(|n| literal(f32::from(n) / 10.0)).collect();
    let mut table = Fixture::new(&[("k", "FLOAT")], &rows).await;
    let target = format!("{}.t", table.database);
    let param = json_to_mysql_value(&float_key_param(&json!(0.7)).unwrap());
    for sql in [
        format!("SELECT * FROM {target} WHERE (k = ?)"),
        format!("SELECT * FROM {target} WHERE (k = ?) OR (k = ?)"),
        format!("UPDATE {target} SET v = 1 WHERE k = ?"),
        format!("DELETE FROM {target} WHERE k IN (?, ?)"),
    ] {
        let params = vec![param.clone(); sql.matches('?').count()];
        let plan: mysql_async::Row = table
            .conn
            .exec_first(format!("EXPLAIN {sql}"), params)
            .await
            .unwrap()
            .unwrap();
        let key = plan.get::<Option<String>, _>("key").unwrap();
        let rows = plan.get::<Option<u64>, _>("rows").unwrap();
        assert_eq!((key.as_deref(), rows), (Some("PRIMARY"), Some(1)), "{sql}");
    }
    table.finish().await;
}
