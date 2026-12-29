//! SQL 编辑器以二进制协议读取 `FLOAT` 列时，其余行为须与文本协议一致。
//! 仅对显式提供的临时数据库运行：DB_CONNECT_TEST_MYSQL_URL=... cargo test

use super::*;
use crate::db_ws::db::mysql_query::MysqlQueryRegistry;
use crate::db_ws::db::sql_execution::test_support;
use mysql_async::{Conn, Opts, OptsBuilder};
use serde_json::{json, Value as JsonValue};
use std::time::Duration;

const DATABASE: &str = "sql_editor_float";

/// 去掉耗时后的结果，便于比较。
type Summary = (
    Option<Vec<String>>,
    Option<Vec<Vec<JsonValue>>>,
    Option<u64>,
    bool,
);

fn summaries(results: &test_support::Results) -> Vec<Summary> {
    results
        .lock()
        .drain(..)
        .map(|r| (r.columns, r.rows, r.affected_rows, r.has_more))
        .collect()
}

fn opts() -> Opts {
    let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
    OptsBuilder::from_opts(Opts::from_url(&url).unwrap())
        .setup(vec!["SET NAMES utf8mb4"])
        .into()
}

/// 所有语句都以文本协议执行，即修复前的行为。遇到错误即停止。
async fn run_as_text(statements: &[&str]) -> (Vec<Summary>, Option<String>) {
    let mut conn = Conn::new(opts()).await.unwrap();
    conn.query_drop(format!("USE {DATABASE}")).await.unwrap();
    let (script, results) = test_support::script(None, statements, false);
    let mut error = None;
    for sql in &script.statements {
        let mut pending = StatementResults::new(&script.on_result);
        let result = match conn.query_iter(sql).await {
            Ok(result) => push_results(result, &mut pending).await,
            Err(error) => Err(execution_failed(error)),
        };
        pending.send_pending(result.is_err());
        if let Err(failed) = result {
            error = Some(failed);
            break;
        }
    }
    conn.disconnect().await.unwrap();
    (summaries(&results), error)
}

async fn run(pool: &Pool, statements: &[&str]) -> (Vec<Summary>, ScriptOutcome) {
    let (script, results) = test_support::script(Some(DATABASE.into()), statements, false);
    let outcome = execute_script(pool, &script, None).await.unwrap();
    (summaries(&results), outcome)
}

/// 列名、行数、影响行数须相同；返回值不同的列，以及修复前后的值。
fn differences(before: &[Summary], after: &[Summary]) -> Vec<(String, JsonValue, JsonValue)> {
    assert_eq!(before.len(), after.len());
    let mut found = Vec::new();
    for (old, new) in before.iter().zip(after) {
        assert_eq!((&old.0, old.2, old.3), (&new.0, new.2, new.3));
        let (Some(columns), Some(old), Some(new)) = (&old.0, &old.1, &new.1) else {
            continue;
        };
        assert_eq!(old.len(), new.len());
        for (old, new) in old.iter().zip(new) {
            for ((name, old), new) in columns.iter().zip(old).zip(new) {
                // 3 与 3.0 是同一个数，前端的显示相同。
                let same_number =
                    old.is_number() && new.is_number() && old.as_f64() == new.as_f64();
                if old != new && !same_number {
                    found.push((name.clone(), old.clone(), new.clone()));
                }
            }
        }
    }
    found
}

async fn prepare_database(pool: &Pool) {
    let mut conn = pool.get_conn().await.unwrap();
    for sql in [
        "DROP DATABASE IF EXISTS sql_editor_float",
        "CREATE DATABASE sql_editor_float",
        "USE sql_editor_float",
        "SET sql_mode = 'NO_ENGINE_SUBSTITUTION'",
        "CREATE TABLE f (id INT PRIMARY KEY, f FLOAT)",
        "INSERT INTO f VALUES (1, 16777216), (2, 123456.789), (3, 1.5), (4, NULL)",
        "CREATE TABLE calls (id INT AUTO_INCREMENT PRIMARY KEY)",
        "CREATE FUNCTION counted() RETURNS INT DETERMINISTIC MODIFIES SQL DATA \
         BEGIN INSERT INTO calls VALUES (NULL); RETURN 1; END",
        "CREATE PROCEDURE two_results() BEGIN SELECT id FROM f; SELECT f FROM f; END",
        "CREATE PROCEDURE fails() BEGIN SELECT id FROM f; SELECT * FROM missing; END",
        "CREATE TABLE types (id INT PRIMARY KEY, f FLOAT, fz FLOAT ZEROFILL, fd FLOAT(10,3), \
         fdz FLOAT(10,0) ZEROFILL, t TINYINT, tz TINYINT(3) ZEROFILL, s SMALLINT, m MEDIUMINT, \
         i INT, iz INT(8) ZEROFILL, b BIGINT, bu BIGINT UNSIGNED, bz BIGINT ZEROFILL, d DOUBLE, \
         dz DOUBLE ZEROFILL, dd DOUBLE(20,4), ddz DOUBLE(12,2) ZEROFILL, n DECIMAL(30,10), \
         nz DECIMAL(10,2) ZEROFILL, b1 BIT(1), b64 BIT(64), y YEAR, dt DATE, dm DATETIME, \
         dm3 DATETIME(3), ts TIMESTAMP(6) NULL, tm TIME, tm6 TIME(6), e ENUM('1','a'), \
         st SET('x','y'), j JSON, bl BLOB, vb VARBINARY(20), vc VARCHAR(50), tx TEXT, g GEOMETRY)",
        "INSERT INTO types VALUES (1, 16777216, 16777216, 1234.5678, 7, -128, 7, -32768, -8388608, \
         -2147483648, 42, -9223372036854775808, 18446744073709551615, 5, 0.1, 1.5, 1.5, 1.5, \
         1234567890.12345, 1.5, 1, 18446744073709551615, 2024, '2024-01-05', '2024-01-05 00:00:00', \
         '2024-01-05 08:00:00.120', '2024-01-05 08:00:00.000001', '-838:59:59', '-01:02:03.000004', \
         '1', 'x,y', '{\"a\": 1.0}', x'ff00', '007', '0123', '42', ST_GeomFromText('POINT(1 2)'))",
        "INSERT INTO types (id) VALUES (2)",
        "INSERT INTO types VALUES (3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9007199254740992, \
         9007199254740991, 18446744073709551615, 0, 0, 0, 0, 0, 0, 0, 0, 0, '0000-00-00', \
         '0000-00-00 00:00:00', '0000-00-00 00:00:00', '0000-00-00 00:00:00', '00:00:00', '0', 1, \
         '', '[]', '', '', '', '', NULL)",
        "INSERT INTO types (id, f, d, dz, fd, y, dt, dm, iz, tz, bz) VALUES \
         (4, -0.0, -0.0, 1e15, -0.0, 1901, '2024-00-00', '2024-01-00 01:02:03', 123456789, 255, \
         12345678901), (5, 0.1, 1e15, 12345678, 0.0005, 2155, NULL, NULL, 1, 1, 1), \
         (6, 1e-30, 9007199254740992, 1e-5, 9999.9995, 2000, NULL, NULL, 1, 1, 1), \
         (7, 3e38, 1e300, 1e100, 1, 2000, NULL, NULL, 1, 1, 1), \
         (8, 1.1, 5e-324, 0, 1, 2000, NULL, NULL, 1, 1, 1), \
         (9, 9, 999999999999999, 0, 1, 2000, NULL, NULL, 1, 1, 1), \
         (10, 10, 123456789012345678901, 0, 1, 2000, NULL, NULL, 1, 1, 1)",
    ] {
        conn.query_drop(sql)
            .await
            .unwrap_or_else(|error| panic!("{sql}: {error}"));
    }
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_editor_shows_exact_floats() {
    let pool = Pool::new(opts());
    prepare_database(&pool).await;

    // 逐类型比较：只有会被舍入的 FLOAT 变化。
    let statements = ["SELECT * FROM types ORDER BY id"];
    let (before, error) = run_as_text(&statements).await;
    assert_eq!(error, None);
    let (after, outcome) = run(&pool, &statements).await;
    assert_eq!(outcome.error, None);
    assert_eq!(
        differences(&before, &after),
        [
            ("f".into(), json!(16777200), json!(16777216.0)),
            ("fz".into(), json!("000016777200"), json!("000016777216")),
        ]
    );

    // 表达式的类型、小数位数和补零由服务器决定。
    let statements = [
        "SELECT f, NULL, TRUE, y, y + 0, MAX(y), iz + 0, IFNULL(iz, 1), MAX(iz), COUNT(*), SUM(i), \
         AVG(dd), AVG(fd), SUM(fd), MAX(fd), ROUND(d, 0), ROUND(d, 1), ROUND(d / 8, 2), d * 1e0, \
         FLOOR(d), COALESCE(dt, dm), MAX(tm6), TIME('10:00:00.5'), CAST('2024-01-01' AS DATETIME(2)), \
         JSON_EXTRACT(j, '$.a'), HEX(bl), -0e0, 1 / 3, 1e0 / 3, PI(), fd * 2, b1 + 0, IF(1, b1, 0), \
         INTERVAL(1, 2), CAST(1 AS UNSIGNED), ST_X(g), n * 2, SUM(b) \
         FROM types GROUP BY id ORDER BY id",
        "SELECT f, @n := 1, @n, '10:20', '?', \"a\" FROM f WHERE id = 1",
    ];
    let (before, error) = run_as_text(&statements).await;
    assert_eq!(error, None);
    let (after, _) = run(&pool, &statements).await;
    let found = differences(&before, &after);
    assert_eq!(
        found,
        vec![("f".into(), json!(16777200), json!(16777216.0)); 2]
    );

    // 各种查询写法。
    let (after, outcome) = run(
        &pool,
        &[
            "SELECT f FROM f WHERE id < 5 ORDER BY id",
            "/* 注释 */ (SELECT f FROM f WHERE id = 1)",
            "SELECT MAX(f) FROM f WHERE id = 1",
            "SELECT f FROM f WHERE id = 1 FOR UPDATE",
            "SELECT f FROM f WHERE id = 1 UNION ALL SELECT f FROM f WHERE id = 1",
            "CREATE TEMPORARY TABLE copied AS SELECT f FROM f WHERE id = 1",
            "SELECT * FROM copied",
            "ALTER TABLE copied ADD x INT",
            "SELECT * FROM copied",
        ],
    )
    .await;
    assert_eq!(outcome.error, None);
    let rows = |index: usize| after[index].1.clone().unwrap();
    assert_eq!(
        rows(0),
        [
            [json!(16777216.0)],
            [json!(123456.79)],
            [json!(1.5)],
            [JsonValue::Null]
        ]
    );
    for index in [1, 2, 3, 4, 6, 8] {
        assert_eq!(rows(index)[0][0], json!(16777216.0), "第 {index} 条");
    }
    pool.disconnect().await.unwrap();
}

#[tokio::test]
#[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
async fn mysql_live_editor_float_queries_keep_session_behavior() {
    let pool = Pool::new(opts());
    prepare_database(&pool).await;

    // 每组在各自的会话中执行；最后一条可以出错，错误信息须相同。
    let scripts: &[&[&str]] = &[
        // 警告、影响行数、总行数与自增值。
        &[
            "SELECT CAST('abc' AS SIGNED), f FROM f WHERE id = 1",
            "SHOW WARNINGS",
            "SELECT CAST('abc' AS SIGNED), f FROM f WHERE id = 1",
            "SELECT @@warning_count",
            "SELECT CAST('abc' AS SIGNED), id FROM f WHERE id = 1",
            "SELECT @@warning_count, @@error_count",
            "UPDATE f SET f = 2.5 WHERE id = 3",
            "SELECT ROW_COUNT()",
            "UPDATE f SET f = 1.5 WHERE id = 3",
            "SELECT ROW_COUNT(), f FROM f WHERE id = 3",
            "SELECT SQL_CALC_FOUND_ROWS f FROM f LIMIT 1",
            "SELECT FOUND_ROWS()",
            "INSERT INTO calls VALUES (NULL)",
            "SELECT LAST_INSERT_ID() > 0, f FROM f WHERE id = 1",
            "DELETE FROM calls",
        ],
        // 预处理不执行语句：函数和变量的副作用只发生一次。
        &[
            "DELETE FROM calls",
            "SELECT counted(), f FROM f WHERE id = 1",
            "SELECT COUNT(*) FROM calls",
            "SET @n = 0",
            "SELECT @n := @n + 1, f FROM f ORDER BY id",
            "SELECT @n",
            "DELETE FROM calls",
        ],
        // 不支持预处理或不返回 FLOAT 的语句。
        &[
            "USE sql_editor_float",
            "SHOW TABLES",
            "DESCRIBE f",
            "EXPLAIN SELECT id FROM f",
            "CHECK TABLE f",
            "SELECT f INTO @f FROM f WHERE id = 1",
            "SELECT @f",
            "SELECT id FROM f WHERE id = 1; SELECT id FROM f WHERE id = 2",
            "CALL two_results()",
            "CALL fails()",
        ],
        &[
            "SET sql_mode = 'NO_BACKSLASH_ESCAPES'",
            "SELECT id, '\\', ':a', 'b:c' FROM f",
        ],
        &[
            "LOCK TABLES f READ",
            "SELECT f FROM f WHERE id = 1",
            "SELECT * FROM types",
        ],
        &["SELECT f FROM missing"],
        &["SELECT missing FROM f"],
        &["SELECT f FROM f WHERE"],
        &["SELECT f FROM f WHERE id = ?"],
        &["SELECT f FROM f WHERE id = :id"],
        &["SELECT f, (SELECT id FROM f) FROM f"],
    ];
    for statements in scripts {
        let (before, error) = run_as_text(statements).await;
        let (after, outcome) = run(&pool, statements).await;
        assert_eq!(outcome.error, error, "{statements:?}");
        for difference in differences(&before, &after) {
            assert!(
                [
                    ("f".into(), json!(16777200), json!(16777216.0)),
                    ("f".into(), json!(123457), json!(123456.79)),
                ]
                .contains(&difference),
                "{statements:?} {difference:?}"
            );
        }
    }

    // 事务状态取自最后一条语句的响应。
    let (after, outcome) = run(
        &pool,
        &[
            "BEGIN",
            "UPDATE f SET f = 1 WHERE id = 1",
            "SELECT f FROM f WHERE id = 1",
        ],
    )
    .await;
    assert_eq!(after[2].1, Some(vec![vec![json!(1.0)]]));
    assert_eq!(outcome.transaction, TransactionEnd::RolledBack);
    let (after, outcome) = run(&pool, &["SELECT f FROM f WHERE id = 1"]).await;
    assert_eq!(after[0].1, Some(vec![vec![json!(16777216.0)]]));
    assert_eq!(outcome.transaction, TransactionEnd::Closed);

    // 只读连接仍拒绝写入。
    let (script, results) = test_support::script(
        Some(DATABASE.into()),
        &["SELECT f FROM f WHERE id = 1", "DELETE FROM f"],
        true,
    );
    let outcome = execute_script(&pool, &script, None).await.unwrap();
    assert_eq!(outcome.error.as_deref(), Some(MYSQL_READ_ONLY_ERROR));
    assert_eq!(summaries(&results).len(), 1);

    // 结果的行数上限。
    let (_, outcome) = run(
        &pool,
        &["SELECT a.f FROM f a, f b, f c, f d, f e, f g, f h, f i, f j"],
    )
    .await;
    assert!(outcome.error.unwrap().contains("最大行数"));

    // 服务器的执行时限。
    let mut conn = pool.get_conn().await.unwrap();
    let mariadb: String = conn.query_first("SELECT VERSION()").await.unwrap().unwrap();
    drop(conn);
    let limit = if mariadb.contains("MariaDB") {
        "SET max_statement_time = 0.2"
    } else {
        "SET max_execution_time = 200"
    };
    let slow = "SELECT f, (SELECT SUM(SLEEP(0.5)) FROM f a, f b) FROM f";
    let (_, outcome) = run(&pool, &[limit, slow]).await;
    assert!(outcome.error.unwrap().contains("interrupted"));

    // 取消执行中的查询，之后连接池仍可使用。
    let registry = MysqlQueryRegistry::default();
    let guard = registry.register("a", "slow").unwrap();
    let (script, _) = test_support::script(Some(DATABASE.into()), &[slow], false);
    let execution = tokio::spawn(execute_mysql_script(pool.clone(), Some(guard), script));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let started = std::time::Instant::now();
    assert_eq!(registry.cancel("a", "slow").await, Ok(true));
    assert!(execution.await.unwrap().unwrap().error.is_some());
    assert!(started.elapsed() < Duration::from_secs(2));
    let (after, _) = run(&pool, &["SELECT f FROM f WHERE id = 1"]).await;
    assert_eq!(after[0].1, Some(vec![vec![json!(16777216.0)]]));

    // 预处理语句用完即关闭。
    let mut conn = Conn::new(opts()).await.unwrap();
    let (_, open): (String, u64) = conn
        .query_first("SHOW GLOBAL STATUS LIKE 'Prepared_stmt_count'")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(open, 0);
    conn.query_drop(format!("DROP DATABASE {DATABASE}"))
        .await
        .unwrap();
    conn.disconnect().await.unwrap();
    pool.disconnect().await.unwrap();
}
