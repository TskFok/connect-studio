//! MySQL 表数据的新增、更新、批量更新与删除。

use crate::db_ws::db::batch_update::{build_batch_update_statements, BatchDialect, RowUpdate};
use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::mysql_metadata::fetch_key_and_bit_columns_on_conn;
use crate::db_ws::db::mysql_value::{binary_key_bytes, float_key_param};
use crate::db_ws::db::row_locator::{primary_key_entries, primary_key_rows};
use crate::db_ws::db::sql_utils::esc_id;
use mysql_async::prelude::*;
use mysql_async::Value as MyValue;
use mysql_async::{Conn, Pool};
use serde_json::Value as JsonValue;
use std::collections::{HashMap, HashSet};

#[cfg(test)]
#[path = "mysql_rows_batch_tests.rs"]
mod batch_tests;
#[cfg(test)]
#[path = "mysql_float_key_tests.rs"]
mod float_key_tests;

/// 将 serde_json::Value 转换为 mysql_async::Value (用于参数化查询)
/// 支持前端传来的大整数字符串 (如 "3258946454736595494")
pub fn json_to_mysql_value(v: &JsonValue) -> MyValue {
    match v {
        JsonValue::Null => MyValue::NULL,
        JsonValue::Bool(b) => MyValue::Int(if *b { 1 } else { 0 }),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                MyValue::Int(i)
            } else if let Some(u) = n.as_u64() {
                MyValue::UInt(u)
            } else if let Some(f) = n.as_f64() {
                MyValue::Double(f)
            } else {
                MyValue::NULL
            }
        }
        JsonValue::String(s) => {
            // 始终以字符串字节绑定参数：整段走 VAR_STRING，避免大整数字符串被解析为 UInt 后在驱动/服务器侧与 DOUBLE 互转时丢掉尾位，也避免与 JSON number 精度问题叠加
            MyValue::Bytes(s.as_bytes().to_vec())
        }
        JsonValue::Object(object) => object
            .get(BINARY_PARAM)
            .and_then(JsonValue::as_str)
            .and_then(binary_key_bytes)
            .map_or(MyValue::NULL, MyValue::Bytes),
        JsonValue::Array(_) => MyValue::NULL,
    }
}

/// 标记以十六进制表示的二进制参数，使它能和其他参数一起以 JSON 传递到绑定处。
const BINARY_PARAM: &str = "__mysql_binary";

/// 十六进制形式的二进制主键值对应的参数；可读文本无需转换，返回 `None`。
pub(crate) fn binary_key_param(value: &JsonValue) -> Option<JsonValue> {
    let text = value.as_str()?;
    binary_key_bytes(text).map(|_| serde_json::json!({ BINARY_PARAM: text }))
}

/// BIT 列的值对应的数值参数，接受非负整数和 `b'101'` 形式；都不是时返回 `None`。
/// 以文本绑定时 MySQL 会写入字符的编码，如 `"5"` 变成 53。
pub(crate) fn bit_param(value: &JsonValue) -> Option<JsonValue> {
    match value {
        JsonValue::String(text) => {
            let text = text.trim();
            let bits = text
                .strip_prefix(['b', 'B'])
                .and_then(|bits| bits.strip_prefix('\'')?.strip_suffix('\''));
            let number = match bits {
                Some(bits) => u64::from_str_radix(bits, 2),
                None => text.parse(),
            };
            number.ok().map(JsonValue::from)
        }
        JsonValue::Number(number) if !number.is_u64() => None,
        _ => Some(value.clone()),
    }
}

/// 主键列，以及值需要转换后才能绑定的列。
struct KeyColumns {
    names: Vec<String>,
    /// 需要还原十六进制的二进制主键列。
    binary: Vec<String>,
    /// 表中全部 BIT 列，不限于主键。
    bit: Vec<String>,
    /// 定位时需要换成实际存储值的 FLOAT 主键列。
    float: Vec<String>,
}

impl KeyColumns {
    async fn load(conn: &mut Conn, database: &str, table: &str) -> Result<Self, String> {
        let mut result = Self {
            names: vec![],
            binary: vec![],
            bit: vec![],
            float: vec![],
        };
        for (name, data_type, is_key) in
            fetch_key_and_bit_columns_on_conn(conn, database, table).await?
        {
            let data_type = data_type.to_ascii_lowercase();
            if data_type == "bit" {
                result.bit.push(name.clone());
            }
            if is_key {
                if data_type.ends_with("binary") || data_type.ends_with("blob") {
                    result.binary.push(name.clone());
                }
                if data_type == "float" {
                    result.float.push(name.clone());
                }
                result.names.push(name);
            }
        }
        Ok(result)
    }

    /// 把界面上的二进制主键和 BIT 值转换为可以绑定的参数。
    fn restore(&self, values: &mut HashMap<String, JsonValue>) -> Result<(), String> {
        for name in &self.bit {
            if let Some(value) = values.get_mut(name) {
                *value = bit_param(value).ok_or_else(|| {
                    format!("BIT 列 `{name}` 的值必须是非负整数或 b'101' 形式的位值：{value}")
                })?;
            }
        }
        for name in &self.binary {
            if let Some(value) = values.get_mut(name) {
                if let Some(param) = binary_key_param(value) {
                    *value = param;
                }
            }
        }
        Ok(())
    }

    /// 把界面上的主键值转换为定位用的参数。FLOAT 只在定位时转换，写入的值保持原样。
    fn restore_locator(&self, primary_keys: &mut HashMap<String, JsonValue>) -> Result<(), String> {
        self.restore(primary_keys)?;
        for name in &self.float {
            if let Some(value) = primary_keys.get_mut(name) {
                if let Some(param) = float_key_param(value) {
                    *value = param;
                }
            }
        }
        Ok(())
    }
}

/// 构建按主键定位的单行 UPDATE 语句与位置参数。
/// 调用方需自行保证 `updates` 与 `primary_keys` 均非空。
fn build_update_statement(
    database: &str,
    table: &str,
    primary_keys: &[(String, MyValue)],
    updates: &HashMap<String, JsonValue>,
) -> (String, Vec<MyValue>) {
    // SET 子句（HashMap 的 keys()/values() 迭代顺序一致，故下标对应）
    let set_parts: Vec<String> = updates
        .keys()
        .map(|k| format!("{} = ?", esc_id(k)))
        .collect();
    let mut params: Vec<MyValue> = updates.values().map(json_to_mysql_value).collect();

    // WHERE 子句
    let where_parts: Vec<String> = primary_keys
        .iter()
        .map(|(column, _)| format!("{} = ?", esc_id(column)))
        .collect();
    params.extend(primary_keys.iter().map(|(_, value)| value.clone()));

    let sql = format!(
        "UPDATE {}.{} SET {} WHERE {}",
        esc_id(database),
        esc_id(table),
        set_parts.join(", "),
        where_parts.join(" AND ")
    );
    (sql, params)
}

fn build_delete_statement(
    database: &str,
    table: &str,
    rows: &[Vec<(String, MyValue)>],
) -> (String, Vec<MyValue>) {
    let first_row = rows.first().expect("primary key rows must not be empty");
    let mut params: Vec<MyValue> = Vec::new();

    let where_sql = if first_row.len() == 1 {
        let primary_key_column = &first_row[0].0;
        let placeholders = vec!["?"; rows.len()].join(", ");
        params.extend(rows.iter().map(|row| row[0].1.clone()));
        format!("{} IN ({})", esc_id(primary_key_column), placeholders)
    } else {
        rows.iter()
            .map(|row| {
                let parts = row
                    .iter()
                    .map(|(column, value)| {
                        params.push(value.clone());
                        format!("{} = ?", esc_id(column))
                    })
                    .collect::<Vec<_>>()
                    .join(" AND ");
                format!("({})", parts)
            })
            .collect::<Vec<_>>()
            .join(" OR ")
    };

    (
        format!(
            "DELETE FROM {}.{} WHERE {}",
            esc_id(database),
            esc_id(table),
            where_sql
        ),
        params,
    )
}

pub async fn insert_row(
    pool: &Pool,
    database: &str,
    table: &str,
    mut values: HashMap<String, JsonValue>,
) -> Result<u64, String> {
    let mut conn = get_conn_with_retry(pool).await?;
    KeyColumns::load(&mut conn, database, table)
        .await?
        .restore(&mut values)?;

    let col_names: Vec<String> = values.keys().cloned().collect();
    let placeholders: Vec<&str> = vec!["?"; col_names.len()];
    let params: Vec<MyValue> = col_names
        .iter()
        .map(|k| json_to_mysql_value(&values[k]))
        .collect();

    // 没有列时得到 `() VALUES ()`，即全部取默认值。
    let sql = format!(
        "INSERT INTO {}.{} ({}) VALUES ({})",
        esc_id(database),
        esc_id(table),
        col_names
            .iter()
            .map(|c| esc_id(c))
            .collect::<Vec<_>>()
            .join(", "),
        placeholders.join(", ")
    );

    conn.exec_drop(&sql, mysql_async::Params::Positional(params))
        .await
        .map_err(|e| format!("插入数据失败: {}", e))?;

    Ok(conn.affected_rows())
}

pub async fn update_row(
    pool: &Pool,
    database: &str,
    table: &str,
    mut primary_keys: HashMap<String, JsonValue>,
    mut updates: HashMap<String, JsonValue>,
) -> Result<u64, String> {
    if updates.is_empty() {
        return Err("没有提供要更新的数据".to_string());
    }
    if primary_keys.is_empty() {
        return Err("没有提供主键信息".to_string());
    }

    let mut conn = get_conn_with_retry(pool).await?;
    let keys = KeyColumns::load(&mut conn, database, table).await?;
    keys.restore_locator(&mut primary_keys)?;
    keys.restore(&mut updates)?;
    let key = primary_key_entries(
        &keys.names,
        &primary_keys,
        "存在缺少主键信息的行",
        json_to_mysql_value,
    )?;
    let (sql, params) = build_update_statement(database, table, &key, &updates);

    conn.exec_drop(&sql, mysql_async::Params::Positional(params))
        .await
        .map_err(|e| format!("更新数据失败: {}", e))?;

    Ok(conn.affected_rows())
}

/// 在单个事务中批量更新多行：任一行失败立即回滚整批，全部成功才提交。
/// 返回校验时锁定的目标行数：MySQL 的影响行数不含新旧值相同的行，不能用来判断目标行是否存在。
pub async fn batch_update_rows(
    pool: &Pool,
    database: &str,
    table: &str,
    mut rows: Vec<RowUpdate>,
) -> Result<u64, String> {
    if rows.is_empty() {
        return Err("没有提供要更新的数据".to_string());
    }
    for r in &rows {
        if r.updates.is_empty() {
            return Err("存在没有更新内容的行".to_string());
        }
        if r.primary_keys.is_empty() {
            return Err("存在缺少主键信息的行".to_string());
        }
    }

    let mut conn = get_conn_with_retry(pool).await?;
    let keys = KeyColumns::load(&mut conn, database, table).await?;
    for row in &mut rows {
        keys.restore(&mut row.primary_keys)?;
        keys.restore(&mut row.updates)?;
    }
    // FLOAT 主键由构建器转换：它先按显示值检查重复和冲突，再生成定位条件。
    let dialect = BatchDialect::MySql {
        float_keys: &keys.float,
    };
    let statements = build_batch_update_statements(dialect, database, table, &keys.names, &rows)?;
    // 固定 RR，使 FOR UPDATE 也保护尚不存在定位键的间隙；不能依赖会话默认隔离级别。
    let mut tx_options = mysql_async::TxOpts::default();
    tx_options.with_isolation_level(mysql_async::IsolationLevel::RepeatableRead);
    let mut tx = conn
        .start_transaction(tx_options)
        .await
        .map_err(|e| format!("开启事务失败: {}", e))?;

    let result: Result<u64, String> = async {
        let mut seen = HashSet::new();
        let mut matched = 0;
        // 所有块先校验，避免跨字段组/跨块的数据库等价主键被更新多次。
        for statement in &statements {
            let params: Vec<_> = statement
                .validation_params
                .iter()
                .map(json_to_mysql_value)
                .collect();
            let targets: Vec<(String, i64)> = tx
                .exec(
                    &statement.validation_sql,
                    mysql_async::Params::Positional(params),
                )
                .await
                .map_err(|e| format!("校验批量更新目标失败: {}", e))?;
            if statement
                .expected_matches
                .is_some_and(|expected| targets.len() != expected)
            {
                return Err("待更新行已变更，请刷新数据后重试".into());
            }
            matched += targets.len() as u64;
            for (identity, matches) in targets {
                if matches > 1 || !seen.insert(identity) {
                    return Err("批量更新存在重复目标行".into());
                }
            }
        }
        for statement in &statements {
            let params: Vec<_> = statement.params.iter().map(json_to_mysql_value).collect();
            tx.exec_drop(&statement.sql, mysql_async::Params::Positional(params))
                .await
                .map_err(|e| format!("执行集合更新失败: {}", e))?;
        }
        Ok(matched)
    }
    .await;
    let matched = match result {
        Ok(matched) => matched,
        Err(error) => {
            let _ = tx.rollback().await;
            return Err(format!("批量更新失败，已回滚（未提交任何修改）: {}", error));
        }
    };

    tx.commit()
        .await
        .map_err(|e| format!("提交事务失败: {}", e))?;

    Ok(matched)
}

pub async fn delete_rows(
    pool: &Pool,
    database: &str,
    table: &str,
    mut primary_keys: Vec<HashMap<String, JsonValue>>,
) -> Result<u64, String> {
    if primary_keys.is_empty() {
        return Err("没有提供要删除的行".to_string());
    }

    let mut conn = get_conn_with_retry(pool).await?;
    let keys = KeyColumns::load(&mut conn, database, table).await?;
    for row in &mut primary_keys {
        keys.restore_locator(row)?;
    }
    let rows = primary_key_rows(&keys.names, &primary_keys, json_to_mysql_value)?;
    let (sql, params) = build_delete_statement(database, table, &rows);

    conn.exec_drop(&sql, mysql_async::Params::Positional(params))
        .await
        .map_err(|e| format!("删除数据失败: {}", e))?;

    Ok(conn.affected_rows())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_params_are_numbers() {
        for (value, expected) in [
            (serde_json::json!("5"), Some(serde_json::json!(5))),
            (serde_json::json!(" b'101' "), Some(serde_json::json!(5))),
            (
                serde_json::json!("18446744073709551615"),
                Some(serde_json::json!(u64::MAX)),
            ),
            (serde_json::json!(5), Some(serde_json::json!(5))),
            (serde_json::json!(true), Some(serde_json::json!(true))),
            (JsonValue::Null, Some(JsonValue::Null)),
            (serde_json::json!(""), None),
            (serde_json::json!("abc"), None),
            (serde_json::json!("b'2'"), None),
            (serde_json::json!("18446744073709551616"), None),
            (serde_json::json!(-1), None),
            (serde_json::json!(1.5), None),
        ] {
            assert_eq!(bit_param(&value), expected, "{value}");
        }
        let max = bit_param(&serde_json::json!("18446744073709551615")).unwrap();
        assert_eq!(json_to_mysql_value(&max), MyValue::UInt(u64::MAX));
    }

    #[test]
    fn test_json_to_mysql_value_null() {
        let result = json_to_mysql_value(&JsonValue::Null);
        assert_eq!(result, MyValue::NULL);
    }

    #[test]
    fn test_json_to_mysql_value_bool() {
        assert_eq!(
            json_to_mysql_value(&serde_json::json!(true)),
            MyValue::Int(1)
        );
        assert_eq!(
            json_to_mysql_value(&serde_json::json!(false)),
            MyValue::Int(0)
        );
    }

    #[test]
    fn test_json_to_mysql_value_int() {
        let result = json_to_mysql_value(&serde_json::json!(42));
        assert_eq!(result, MyValue::Int(42));
    }

    #[test]
    fn test_json_to_mysql_value_float() {
        let result = json_to_mysql_value(&serde_json::json!(1.25));
        assert_eq!(result, MyValue::Double(1.25));
    }

    #[test]
    fn test_json_to_mysql_value_string() {
        let result = json_to_mysql_value(&serde_json::json!("hello"));
        assert_eq!(result, MyValue::Bytes(b"hello".to_vec()));
    }

    #[test]
    fn test_json_to_mysql_value_big_int_string() {
        let result = json_to_mysql_value(&serde_json::json!("3258946454736595494"));
        assert_eq!(result, MyValue::Bytes(b"3258946454736595494".to_vec()));
    }

    #[test]
    fn test_json_to_mysql_value_varchar_digit_string_as_bytes() {
        let s = "98860078801500001234";
        assert_eq!(
            json_to_mysql_value(&serde_json::json!(s)),
            MyValue::Bytes(s.as_bytes().to_vec())
        );
    }

    #[test]
    fn test_json_to_mysql_value_array_returns_null() {
        let result = json_to_mysql_value(&serde_json::json!([1, 2, 3]));
        assert_eq!(result, MyValue::NULL);
    }

    #[test]
    fn test_build_update_statement_single_pk_single_update() {
        let pk = [("id".to_string(), MyValue::Int(7))];
        let mut updates = HashMap::new();
        updates.insert("name".to_string(), serde_json::json!("alice"));

        let (sql, params) = build_update_statement("db", "users", &pk, &updates);
        assert_eq!(sql, "UPDATE `db`.`users` SET `name` = ? WHERE `id` = ?");
        // 参数顺序：先 SET 值，后 WHERE 主键值
        assert_eq!(params.len(), 2);
        assert_eq!(params[0], MyValue::Bytes(b"alice".to_vec()));
        assert_eq!(params[1], MyValue::Int(7));
    }

    #[test]
    fn test_build_update_statement_escapes_identifiers() {
        let pk = [("we`ird".to_string(), MyValue::Int(1))];
        let mut updates = HashMap::new();
        updates.insert("col`x".to_string(), serde_json::json!("v"));

        let (sql, _params) = build_update_statement("d`b", "t`bl", &pk, &updates);
        assert!(sql.starts_with("UPDATE `d``b`.`t``bl` SET `col``x` = ? WHERE `we``ird` = ?"));
    }

    #[test]
    fn test_build_update_statement_multi_update_placeholder_count() {
        let pk = [("id".to_string(), MyValue::Int(1))];
        let mut updates = HashMap::new();
        updates.insert("a".to_string(), serde_json::json!(1));
        updates.insert("b".to_string(), serde_json::json!(2));

        let (sql, params) = build_update_statement("db", "t", &pk, &updates);
        // 2 个 SET 值 + 1 个主键值
        assert_eq!(params.len(), 3);
        assert_eq!(sql.matches('?').count(), 3);
        assert!(sql.contains(" WHERE `id` = ?"));
    }

    #[test]
    fn test_build_delete_statement_single_primary_key_keeps_in_clause() {
        let rows = vec![
            vec![("id".to_string(), MyValue::Int(1))],
            vec![("id".to_string(), MyValue::Int(2))],
        ];

        let (sql, params) = build_delete_statement("db", "users", &rows);
        assert_eq!(sql, "DELETE FROM `db`.`users` WHERE `id` IN (?, ?)");
        assert_eq!(params, vec![MyValue::Int(1), MyValue::Int(2)]);
    }

    #[test]
    fn test_build_delete_statement_composite_primary_key_uses_all_columns() {
        let rows = vec![
            vec![
                ("order_id".to_string(), MyValue::Int(1)),
                ("product_id".to_string(), MyValue::Int(10)),
            ],
            vec![
                ("order_id".to_string(), MyValue::Int(1)),
                ("product_id".to_string(), MyValue::Int(11)),
            ],
        ];

        let (sql, params) = build_delete_statement("db", "order_items", &rows);
        assert_eq!(
            sql,
            "DELETE FROM `db`.`order_items` WHERE (`order_id` = ? AND `product_id` = ?) OR (`order_id` = ? AND `product_id` = ?)"
        );
        assert_eq!(
            params,
            vec![
                MyValue::Int(1),
                MyValue::Int(10),
                MyValue::Int(1),
                MyValue::Int(11),
            ]
        );
    }
}
