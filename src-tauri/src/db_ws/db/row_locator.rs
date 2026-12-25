//! MySQL、PostgreSQL 单行更新与删除共用的主键校验。

use serde_json::Value as JsonValue;
use std::collections::HashMap;

/// 按表的真实主键取出定位值，顺序与 `primary_key_columns` 一致。
///
/// 缺少任一主键列时返回 `missing_message`，避免按部分主键匹配到多行；
/// 主键之外的列不参与定位。
pub fn primary_key_entries<T>(
    primary_key_columns: &[String],
    values: &HashMap<String, JsonValue>,
    missing_message: &str,
    convert: impl Fn(&JsonValue) -> T,
) -> Result<Vec<(String, T)>, String> {
    if primary_key_columns.is_empty() {
        return Err("表没有主键，无法安全定位要修改的行".to_string());
    }
    primary_key_columns
        .iter()
        .map(|column| {
            values
                .get(column)
                .map(|value| (column.clone(), convert(value)))
                .ok_or_else(|| missing_message.to_string())
        })
        .collect()
}

/// 取出每个待删除行的完整主键；任一行缺列时整批拒绝。
pub fn primary_key_rows<T>(
    primary_key_columns: &[String],
    rows: &[HashMap<String, JsonValue>],
    convert: impl Fn(&JsonValue) -> T,
) -> Result<Vec<Vec<(String, T)>>, String> {
    rows.iter()
        .map(|row| {
            primary_key_entries(primary_key_columns, row, "存在主键信息不完整的行", &convert)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn columns(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn row(value: JsonValue) -> HashMap<String, JsonValue> {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn entries_follow_primary_key_order_and_ignore_other_columns() {
        let values = row(json!({"a": 1, "we\"ir`d": 2, "note": "x"}));
        let entries = primary_key_entries(
            &columns(&["we\"ir`d", "a"]),
            &values,
            "缺列",
            JsonValue::clone,
        );
        assert_eq!(
            entries.unwrap(),
            vec![
                ("we\"ir`d".to_string(), json!(2)),
                ("a".to_string(), json!(1))
            ]
        );
    }

    #[test]
    fn missing_primary_key_columns_are_rejected() {
        let key = columns(&["tenant", "id"]);
        for values in [json!({"tenant": 1}), json!({"tenant": 1, "ID": 2})] {
            let result = primary_key_entries(&key, &row(values), "缺列", JsonValue::clone);
            assert_eq!(result, Err("缺列".to_string()));
        }
    }

    #[test]
    fn tables_without_primary_key_are_rejected() {
        let result = primary_key_entries(&[], &row(json!({"id": 1})), "缺列", JsonValue::clone);
        assert_eq!(
            result,
            Err("表没有主键，无法安全定位要修改的行".to_string())
        );
    }

    #[test]
    fn one_incomplete_row_rejects_the_whole_delete() {
        let key = columns(&["tenant", "id"]);
        let complete = || row(json!({"tenant": 1, "id": 2}));
        let rows = primary_key_rows(&key, &[complete(), complete()], JsonValue::clone);
        assert_eq!(rows.unwrap().len(), 2);
        // 各行列名彼此一致但都不完整，也必须拒绝。
        let partial = || row(json!({"tenant": 1}));
        for rows in [vec![complete(), partial()], vec![partial(), partial()]] {
            assert_eq!(
                primary_key_rows(&key, &rows, JsonValue::clone),
                Err("存在主键信息不完整的行".to_string())
            );
        }
    }
}
