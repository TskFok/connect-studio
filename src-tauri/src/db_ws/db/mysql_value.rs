//! MySQL 值到 JSON 的转换，表数据查询、SQL 编辑器与完整行读取共用。

use crate::db_ws::db::exact_decimal::exact_decimal_to_json;
use mysql_async::consts::ColumnType;
use mysql_async::{Row, Value as MyValue};
use serde_json::Value as JsonValue;

/// JavaScript Number.MAX_SAFE_INTEGER (2^53 - 1)，超出此范围的整数在 JSON 中以字符串形式保留，避免前端精度丢失
const JS_MAX_SAFE_INTEGER: i64 = 9007199254740991;
const JS_MIN_SAFE_INTEGER: i64 = -9007199254740991;

/// 将 mysql_async::Value 转换为 serde_json::Value
/// 对超出 JS 安全整数范围的数值以字符串形式输出，防止 3258946454736595494 显示为 3258946454736595500 等精度问题
pub fn mysql_value_to_json(v: &MyValue) -> JsonValue {
    match v {
        MyValue::NULL => JsonValue::Null,
        MyValue::Bytes(b) => {
            // 借用方式判断 UTF-8，避免对每个字节串都 clone 一份（热路径：N 行 × M 列）；
            // 仅在确实需要以字符串形式返回时才用 to_string() 分配一次。
            match std::str::from_utf8(b) {
                Ok(s) => {
                    // 前导 0 规则：如 "0200..."、"-01" 这类非规范数字文本必须保留字符串，
                    // 否则会在转数字后丢失原始字符信息，影响脏数据排查与主键精确对比。
                    let has_non_canonical_leading_zero = {
                        let unsigned_non_canonical = s.len() > 1
                            && s.starts_with('0')
                            && s.chars().all(|c| c.is_ascii_digit());
                        let signed_non_canonical = s.len() > 2
                            && s.starts_with("-0")
                            && s[2..].chars().all(|c| c.is_ascii_digit());
                        unsigned_non_canonical || signed_non_canonical
                    };
                    if has_non_canonical_leading_zero {
                        return JsonValue::String(s.to_string());
                    }

                    // 尝试解析为数字 (MySQL 有时以字节返回数字)
                    if let Ok(n) = s.parse::<i64>() {
                        if (JS_MIN_SAFE_INTEGER..=JS_MAX_SAFE_INTEGER).contains(&n) {
                            serde_json::json!(n)
                        } else {
                            // 超出 JS 安全范围，保留字符串避免精度丢失
                            JsonValue::String(s.to_string())
                        }
                    } else if let Ok(n) = s.parse::<u64>() {
                        if n <= JS_MAX_SAFE_INTEGER as u64 {
                            serde_json::json!(n)
                        } else {
                            JsonValue::String(s.to_string())
                        }
                    } else if let Ok(n) = s.parse::<f64>() {
                        // 只有看起来像浮点数才转
                        if s.contains('.') || s.contains('e') || s.contains('E') {
                            serde_json::json!(n)
                        } else {
                            JsonValue::String(s.to_string())
                        }
                    } else {
                        JsonValue::String(s.to_string())
                    }
                }
                Err(_) => JsonValue::String(format!("[binary {} bytes]", b.len())),
            }
        }
        MyValue::Int(i) => {
            if *i >= JS_MIN_SAFE_INTEGER && *i <= JS_MAX_SAFE_INTEGER {
                serde_json::json!(*i)
            } else {
                JsonValue::String(i.to_string())
            }
        }
        MyValue::UInt(u) => {
            if *u <= JS_MAX_SAFE_INTEGER as u64 {
                serde_json::json!(*u)
            } else {
                JsonValue::String(u.to_string())
            }
        }
        // 直接转为 f64 会带出 1.1 -> 1.100000023841858 这样的误差，按最短的十进制文本转换。
        MyValue::Float(f) => {
            serde_json::json!(f.to_string().parse::<f64>().unwrap_or(f64::from(*f)))
        }
        MyValue::Double(d) => serde_json::json!(*d),
        MyValue::Date(y, m, d, h, mi, s, _us) => {
            if *h == 0 && *mi == 0 && *s == 0 {
                JsonValue::String(format!("{:04}-{:02}-{:02}", y, m, d))
            } else {
                JsonValue::String(format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                    y, m, d, h, mi, s
                ))
            }
        }
        MyValue::Time(neg, days, h, mi, s, _us) => {
            let sign = if *neg { "-" } else { "" };
            let total_hours = *days * 24 + (*h as u32);
            JsonValue::String(format!("{}{}:{:02}:{:02}", sign, total_hours, mi, s))
        }
    }
}

/// 在已知列类型时转换单个值：
/// 对文本/二进制等「非数值」列，即使其字节内容全为数字也保留为字符串，
/// 避免 VARCHAR 电话号码、邮编等被错误地转成数字（丢失前导 0 / 改变主键比较语义）。
/// 列类型未知（`None`）或为数值列时，退回到 `mysql_value_to_json` 的启发式判断。
pub fn mysql_value_to_json_typed(v: &MyValue, col_type: Option<ColumnType>) -> JsonValue {
    if let MyValue::Bytes(b) = v {
        if let Some(ct) = col_type {
            // BIT 以大端字节返回，最多 64 位，按数值显示。
            if ct == ColumnType::MYSQL_TYPE_BIT {
                let bits = b.iter().fold(0, |bits, &byte| bits << 8 | u64::from(byte));
                return mysql_value_to_json(&MyValue::UInt(bits));
            }
            // 小数超出 f64 能还原的位数时保留文本。
            if matches!(
                ct,
                ColumnType::MYSQL_TYPE_DECIMAL | ColumnType::MYSQL_TYPE_NEWDECIMAL
            ) {
                if let Ok(s) = std::str::from_utf8(b) {
                    return exact_decimal_to_json(s)
                        .unwrap_or_else(|| JsonValue::String(s.to_string()));
                }
            }
            if !ct.is_numeric_type() {
                return match std::str::from_utf8(b) {
                    Ok(s) => JsonValue::String(s.to_string()),
                    Err(_) => JsonValue::String(format!("[binary {} bytes]", b.len())),
                };
            }
        }
    }
    mysql_value_to_json(v)
}

/// 二进制协议返回的日期时间按列类型写成与文本协议相同的形式：午夜的时间部分不能省略，
/// 小数秒的位数与列定义一致。文本协议返回的是文本，不经过这里。
fn temporal_text(value: &MyValue, col_type: ColumnType, decimals: u8) -> Option<String> {
    let fraction = |micros: u32| match usize::from(decimals.min(6)) {
        0 => String::new(),
        digits => format!(".{}", &format!("{micros:06}")[..digits]),
    };
    match (value, col_type) {
        (
            MyValue::Date(y, m, d, ..),
            ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE,
        ) => Some(format!("{y:04}-{m:02}-{d:02}")),
        (MyValue::Date(y, m, d, h, mi, s, us), _) => Some(format!(
            "{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}{}",
            fraction(*us)
        )),
        (MyValue::Time(neg, days, h, mi, s, us), _) => Some(format!(
            "{}{:02}:{mi:02}:{s:02}{}",
            if *neg { "-" } else { "" },
            days * 24 + u32::from(*h),
            fraction(*us)
        )),
        _ => None,
    }
}

/// 二进制主键要能原样用于定位行：可读文本保持不变，其余写成 `0x` 开头的十六进制。
/// 内容本身形如 `0x…` 的文本也写成十六进制，因此 [`binary_key_bytes`] 能无歧义地还原。
pub fn mysql_binary_key_to_json(value: &MyValue) -> JsonValue {
    let MyValue::Bytes(bytes) = value else {
        return mysql_value_to_json(value);
    };
    match std::str::from_utf8(bytes) {
        Ok(text) if !text.chars().any(char::is_control) && binary_key_bytes(text).is_none() => {
            JsonValue::String(text.to_string())
        }
        _ => {
            let hex: String = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
            JsonValue::String(format!("0x{hex}"))
        }
    }
}

/// 还原 [`mysql_binary_key_to_json`] 写出的十六进制；其他文本返回 `None`。
pub fn binary_key_bytes(text: &str) -> Option<Vec<u8>> {
    let hex = text.strip_prefix("0x")?;
    if hex.is_empty() || hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

/// 将结果行转换为 JSON 行矩阵；`col_count` 为列数，缺失值以 `null` 填充。
/// 优先按列元数据（`ColumnType`）判断数值/文本，文本列保留字符串。
/// 表格查询与 SQL 编辑器共用 `mysql_row_to_json`，避免逻辑漂移。
#[cfg(test)]
fn rows_to_json_with_columns(rows: &[Row], col_count: usize) -> Vec<Vec<JsonValue>> {
    rows.iter()
        .map(|row| mysql_row_to_json(row, col_count))
        .collect()
}

pub(crate) fn mysql_row_to_json(row: &Row, col_count: usize) -> Vec<JsonValue> {
    let cols = row.columns_ref();
    (0..col_count)
        .map(|i| {
            let Some(value) = row.as_ref(i) else {
                return JsonValue::Null;
            };
            let col_type = cols.get(i).map(|c| c.column_type());
            col_type
                .and_then(|ty| temporal_text(value, ty, cols[i].decimals()))
                .map(JsonValue::String)
                .unwrap_or_else(|| mysql_value_to_json_typed(value, col_type))
        })
        .collect()
}

/// 从结果行集中提取列名（取首行的列元数据）并一并转换为 JSON 行矩阵。
/// 行集为空时返回空列名与空行集，调用方可自行回退到其它方式获取列名。
#[cfg(test)]
fn rows_to_columns_and_json(rows: &[Row]) -> (Vec<String>, Vec<Vec<JsonValue>>) {
    let columns: Vec<String> = match rows.first() {
        Some(first) => first
            .columns_ref()
            .iter()
            .map(|c| c.name_str().to_string())
            .collect(),
        None => Vec::new(),
    };
    let json_rows = rows_to_json_with_columns(rows, columns.len());
    (columns, json_rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::db::mysql_rows::json_to_mysql_value;

    #[test]
    fn test_mysql_value_to_json_null() {
        let result = mysql_value_to_json(&MyValue::NULL);
        assert!(result.is_null());
    }

    #[test]
    fn test_mysql_value_to_json_int() {
        let result = mysql_value_to_json(&MyValue::Int(42));
        assert_eq!(result, serde_json::json!(42));

        let result = mysql_value_to_json(&MyValue::Int(-100));
        assert_eq!(result, serde_json::json!(-100));
    }

    #[test]
    fn test_mysql_value_to_json_uint() {
        let result = mysql_value_to_json(&MyValue::UInt(999));
        assert_eq!(result, serde_json::json!(999u64));
    }

    #[test]
    fn test_mysql_value_to_json_float() {
        let result = mysql_value_to_json(&MyValue::Float(1.25));
        assert_eq!(result, serde_json::json!(1.25f32));
    }

    #[test]
    fn test_mysql_value_to_json_double() {
        let result = mysql_value_to_json(&MyValue::Double(6.5));
        assert_eq!(result, serde_json::json!(6.5f64));
    }

    #[test]
    fn test_mysql_value_to_json_bytes_string() {
        let result = mysql_value_to_json(&MyValue::Bytes(b"hello world".to_vec()));
        assert_eq!(result, serde_json::json!("hello world"));
    }

    #[test]
    fn test_mysql_value_to_json_bytes_numeric_string() {
        // MySQL 有时以字节返回数字
        let result = mysql_value_to_json(&MyValue::Bytes(b"12345".to_vec()));
        assert_eq!(result, serde_json::json!(12345));
    }

    #[test]
    fn test_mysql_value_to_json_bytes_numeric_string_with_leading_zero_keeps_string() {
        let result = mysql_value_to_json(&MyValue::Bytes(b"0200046921690429".to_vec()));
        assert_eq!(result, serde_json::json!("0200046921690429"));
    }

    #[test]
    fn test_mysql_value_to_json_bytes_negative_numeric_string_with_leading_zero_keeps_string() {
        let result = mysql_value_to_json(&MyValue::Bytes(b"-0123".to_vec()));
        assert_eq!(result, serde_json::json!("-0123"));
    }

    #[test]
    fn test_mysql_value_to_json_date() {
        let result = mysql_value_to_json(&MyValue::Date(2024, 1, 15, 0, 0, 0, 0));
        assert_eq!(result, serde_json::json!("2024-01-15"));
    }

    #[test]
    fn test_mysql_value_to_json_datetime() {
        let result = mysql_value_to_json(&MyValue::Date(2024, 1, 15, 10, 30, 45, 0));
        assert_eq!(result, serde_json::json!("2024-01-15 10:30:45"));
    }

    #[test]
    fn test_mysql_value_to_json_time() {
        let result = mysql_value_to_json(&MyValue::Time(false, 0, 10, 30, 45, 0));
        assert_eq!(result, serde_json::json!("10:30:45"));
    }

    #[test]
    fn test_mysql_value_to_json_time_negative() {
        let result = mysql_value_to_json(&MyValue::Time(true, 1, 2, 30, 0, 0));
        // 1 day + 2 hours = 26 hours
        assert_eq!(result, serde_json::json!("-26:30:00"));
    }

    #[test]
    fn test_mysql_value_to_json_uint_beyond_js_safe() {
        // 超出 JS Number.MAX_SAFE_INTEGER，应以字符串形式输出避免精度丢失
        let result = mysql_value_to_json(&MyValue::UInt(3258946454736595494));
        assert_eq!(result, serde_json::json!("3258946454736595494"));
    }

    #[test]
    fn test_mysql_value_to_json_bytes_big_int_string() {
        let result = mysql_value_to_json(&MyValue::Bytes(b"3258946454736595494".to_vec()));
        assert_eq!(result, serde_json::json!("3258946454736595494"));
    }

    #[test]
    fn test_roundtrip_int() {
        let original = MyValue::Int(42);
        let json = mysql_value_to_json(&original);
        let back = json_to_mysql_value(&json);
        assert_eq!(back, MyValue::Int(42));
    }

    #[test]
    fn test_roundtrip_string() {
        let original = MyValue::Bytes(b"hello world".to_vec());
        let json = mysql_value_to_json(&original);
        let back = json_to_mysql_value(&json);
        assert_eq!(back, MyValue::Bytes(b"hello world".to_vec()));
    }

    #[test]
    fn test_roundtrip_null() {
        let original = MyValue::NULL;
        let json = mysql_value_to_json(&original);
        let back = json_to_mysql_value(&json);
        assert_eq!(back, MyValue::NULL);
    }

    #[test]
    fn test_value_to_json_typed_varchar_keeps_numeric_string() {
        // VARCHAR 列内全为数字时也应保留字符串（如电话号码、邮编）
        let v = MyValue::Bytes(b"13800001111".to_vec());
        let out = super::mysql_value_to_json_typed(&v, Some(ColumnType::MYSQL_TYPE_VAR_STRING));
        assert_eq!(out, serde_json::json!("13800001111"));
    }

    #[test]
    fn test_value_to_json_typed_numeric_column_parses_number() {
        // 数值列（如 BIGINT 以字节返回）应解析为数字
        let v = MyValue::Bytes(b"12345".to_vec());
        let out = super::mysql_value_to_json_typed(&v, Some(ColumnType::MYSQL_TYPE_LONGLONG));
        assert_eq!(out, serde_json::json!(12345));
    }

    #[test]
    fn test_value_to_json_typed_decimal_column_parses_float() {
        let v = MyValue::Bytes(b"123.45".to_vec());
        let out = super::mysql_value_to_json_typed(&v, Some(ColumnType::MYSQL_TYPE_NEWDECIMAL));
        assert_eq!(out, serde_json::json!(123.45));
    }

    #[test]
    fn decimal_column_keeps_digits_beyond_f64() {
        let json = |text: &str| {
            let value = MyValue::Bytes(text.as_bytes().to_vec());
            mysql_value_to_json_typed(&value, Some(ColumnType::MYSQL_TYPE_NEWDECIMAL))
        };
        for text in [
            "12345678901234567890.123456789",
            "0.1234567890123456",
            "9007199254740993",
        ] {
            assert_eq!(json(text), serde_json::json!(text));
        }
        assert_eq!(json("-12.50"), serde_json::json!(-12.5));
        assert_eq!(json("7"), serde_json::json!(7));
        // 单精度浮点数不带出转换误差。
        assert_eq!(
            mysql_value_to_json(&MyValue::Float(1.1)),
            serde_json::json!(1.1)
        );
    }

    #[test]
    fn bit_column_is_shown_as_a_number() {
        for (bytes, expected) in [
            (&[1][..], serde_json::json!(1)),
            (&[0], serde_json::json!(0)),
            (&[0, 0x35], serde_json::json!(53)),
            (&[2, 5], serde_json::json!(517)),
            (&[0xff; 8], serde_json::json!("18446744073709551615")),
        ] {
            let value = MyValue::Bytes(bytes.to_vec());
            assert_eq!(
                mysql_value_to_json_typed(&value, Some(ColumnType::MYSQL_TYPE_BIT)),
                expected
            );
        }
        assert!(
            mysql_value_to_json_typed(&MyValue::NULL, Some(ColumnType::MYSQL_TYPE_BIT)).is_null()
        );
    }

    #[test]
    fn temporal_text_matches_text_protocol() {
        let date = |h, us| MyValue::Date(2024, 1, 5, h, 0, 0, us);
        for (value, ty, decimals, expected) in [
            (date(0, 0), ColumnType::MYSQL_TYPE_DATE, 0, "2024-01-05"),
            (
                date(0, 0),
                ColumnType::MYSQL_TYPE_DATETIME,
                0,
                "2024-01-05 00:00:00",
            ),
            (
                date(8, 120_000),
                ColumnType::MYSQL_TYPE_TIMESTAMP,
                3,
                "2024-01-05 08:00:00.120",
            ),
            (
                MyValue::Time(true, 4, 2, 3, 4, 5),
                ColumnType::MYSQL_TYPE_TIME,
                6,
                "-98:03:04.000005",
            ),
            (
                MyValue::Time(false, 0, 1, 2, 3, 0),
                ColumnType::MYSQL_TYPE_TIME,
                0,
                "01:02:03",
            ),
        ] {
            assert_eq!(temporal_text(&value, ty, decimals).unwrap(), expected);
        }
        assert_eq!(
            temporal_text(&MyValue::Int(1), ColumnType::MYSQL_TYPE_LONG, 0),
            None
        );
    }

    #[test]
    fn binary_keys_round_trip() {
        for (bytes, expected) in [
            (&b"readable"[..], "readable"),
            (&[0xff, 0x00, 0x1a], "0xFF001A"),
            (&[1, 0, 0, 0], "0x01000000"),
            (b"0xAB", "0x30784142"),
            (b"0xABC", "0xABC"),
            (b"", ""),
        ] {
            let json = mysql_binary_key_to_json(&MyValue::Bytes(bytes.to_vec()));
            assert_eq!(json, serde_json::json!(expected));
            let restored = binary_key_bytes(expected).unwrap_or(expected.as_bytes().to_vec());
            assert_eq!(restored, bytes);
        }
    }

    #[test]
    fn test_value_to_json_typed_unknown_column_falls_back_to_heuristic() {
        // 列类型未知时退回启发式：纯数字字节串被解析为数字
        let v = MyValue::Bytes(b"42".to_vec());
        let out = super::mysql_value_to_json_typed(&v, None);
        assert_eq!(out, serde_json::json!(42));
    }

    #[test]
    fn test_value_to_json_typed_text_column_keeps_string() {
        // TEXT（以 BLOB 类型返回）为非数值列，应保留字符串
        let v = MyValue::Bytes(b"007".to_vec());
        let out = super::mysql_value_to_json_typed(&v, Some(ColumnType::MYSQL_TYPE_BLOB));
        assert_eq!(out, serde_json::json!("007"));
    }

    #[test]
    fn test_rows_to_json_with_columns_empty() {
        let rows: Vec<Row> = Vec::new();
        assert!(super::rows_to_json_with_columns(&rows, 3).is_empty());
    }

    #[test]
    fn test_rows_to_columns_and_json_empty() {
        let rows: Vec<Row> = Vec::new();
        let (columns, json_rows) = super::rows_to_columns_and_json(&rows);
        assert!(columns.is_empty());
        assert!(json_rows.is_empty());
    }
}
