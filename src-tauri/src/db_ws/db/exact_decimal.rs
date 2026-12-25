//! 十进制文本到 JSON 数字的无损转换，MySQL 与 PostgreSQL 共用。

use serde_json::Value as JsonValue;

/// 整数须在 JS 安全范围内，小数最多 15 位有效数字（f64 保证还原），否则返回 `None`。
/// 小数末尾的 0 不影响数值，不计入有效数字。
pub fn exact_decimal_to_json(text: &str) -> Option<JsonValue> {
    if let Ok(n) = text.parse::<i64>() {
        return (-9_007_199_254_740_991..=9_007_199_254_740_991)
            .contains(&n)
            .then(|| JsonValue::from(n));
    }
    let (integer, fraction) = text.strip_prefix('-').unwrap_or(text).split_once('.')?;
    let digits = format!("{integer}{}", fraction.trim_end_matches('0'));
    let digits = digits.trim_start_matches('0');
    if digits.len() > 15 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number = text.parse::<f64>().ok()?;
    // 过小的值会下溢为 0 或丢失精度。
    if !digits.is_empty() && !number.is_normal() {
        return None;
    }
    serde_json::Number::from_f64(number).map(JsonValue::Number)
}
