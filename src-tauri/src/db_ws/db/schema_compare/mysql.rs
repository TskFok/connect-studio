//! MySQL 与 MariaDB 的结构对比快照。
//!
//! 各版本的 `COLUMN_DEFAULT` 写法不同，在这里统一为同一种形式，对比和同步都以它为准：
//! 字面量不带引号（二进制列写成 `0x…`）；表达式为 SQL 原文，并在 `extra` 中带有
//! `DEFAULT_GENERATED`；时间列上的当前时间写成 `CURRENT_TIMESTAMP`，不带该标记。

use crate::db_ws::db::connection::get_conn_with_retry;
use crate::db_ws::db::mysql_column_definition::{is_one_token, token_end};
use crate::db_ws::db::mysql_ddl::{is_bit_value, is_column_type, is_datetime_type};
use crate::db_ws::db::sql_utils::esc_id;
use crate::db_ws::models::types::ColumnSnapshot;
use mysql_async::{params, prelude::Queryable, Pool};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use super::{
    column_names, exact_name, rows_to_tables, ColumnOrder, ColumnRules, NameKey, NameKeys,
    SchemaNames, SnapshotRow, TableSnapshot,
};

pub(crate) const COLUMN_RULES: ColumnRules = ColumnRules {
    order: ColumnOrder::Position,
    comparable_expression: comparable_generation_expression,
};

/// 表名区分大小写时的规则；字段名始终不区分。
pub(crate) const CASE_SENSITIVE_NAME_KEYS: NameKeys = NameKeys {
    table: NameKey::Rule(exact_name),
    column: NameKey::Rule(column_name_key),
};

/// 表名是否区分大小写取决于服务器的 `lower_case_table_names`。
pub(crate) async fn load_name_keys(pool: &Pool, names: &SchemaNames) -> Result<NameKeys, String> {
    let mut conn = get_conn_with_retry(pool).await?;
    let setting: Option<u8> = conn
        .query_first("SELECT @@lower_case_table_names")
        .await
        .map_err(|e| format!("查询 lower_case_table_names 失败: {e}"))?;
    if !ignores_table_case(setting)? {
        return Ok(CASE_SENSITIVE_NAME_KEYS);
    }
    // 服务器的大小写对照表与 Unicode 不同，由它自己转换；名称中不可能出现 `\0`。
    let sent = names.tables.iter().map(String::as_str).collect::<Vec<_>>();
    let lowered: Option<Option<String>> = conn
        .exec_first(
            "SELECT LOWER(CONVERT(:names USING utf8mb3))",
            params! { "names" => sent.join("\0") },
        )
        .await
        .map_err(|e| format!("查询表名的小写形式失败: {e}"))?;
    Ok(NameKeys {
        table: listed_table_key(&names.tables, &lowered.flatten().unwrap_or_default())?,
        ..CASE_SENSITIVE_NAME_KEYS
    })
}

/// 1 按小写存储，2 保留写法但按小写比较，判断是否同名的结果一致。
fn ignores_table_case(setting: Option<u8>) -> Result<bool, String> {
    match setting {
        Some(0) => Ok(false),
        Some(1 | 2) => Ok(true),
        _ => Err(format!("无法识别 lower_case_table_names 的值 {setting:?}")),
    }
}

/// `lowered` 是服务器返回的、以 `\0` 分隔且顺序不变的小写名称。
fn listed_table_key(names: &BTreeSet<String>, lowered: &str) -> Result<NameKey, String> {
    let lowered = lowered.split('\0').map(str::to_string).collect::<Vec<_>>();
    if !names.is_empty() && lowered.len() != names.len() {
        return Err("服务器返回的小写表名数量不一致".to_string());
    }
    Ok(NameKey::Listed(
        names.iter().cloned().zip(lowered).collect(),
    ))
}

/// 服务器的大小写对照表比 Unicode 旧，这里只折叠它与 Unicode 一致的常用拉丁、希腊和西里尔字母。
fn column_name_key(name: &str) -> String {
    name.chars()
        .map(|character| match character {
            '\0'..='\u{21F}' | '\u{386}'..='\u{3CE}' | '\u{400}'..='\u{481}' => {
                character.to_lowercase().next().unwrap_or(character)
            }
            _ => character,
        })
        .collect()
}

pub(crate) const EXPRESSION_DEFAULT: &str = "DEFAULT_GENERATED";

/// 服务器在 `COLUMN_DEFAULT` 中书写默认值的方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefaultStyle {
    /// MySQL 5.7 与 MariaDB 10.2.7 之前：不带引号的字面量。
    Literal,
    /// MySQL 8.0：二进制列的字面量写成 `0x…`；表达式带 `DEFAULT_GENERATED` 标记，其中的引号和反斜杠被转义。
    MySql8,
    /// MariaDB 10.2.7 起：SQL 原文，没有默认值的可空列为 `NULL`。
    Sql,
}

impl DefaultStyle {
    fn from_version(version: &str) -> Self {
        let mut numbers = version
            .split(|c: char| !c.is_ascii_digit())
            .map(|number| number.parse::<u32>().unwrap_or(0));
        let number = [(); 3].map(|()| numbers.next().unwrap_or(0));
        if version.to_ascii_lowercase().contains("mariadb") {
            if number >= [10, 2, 7] {
                Self::Sql
            } else {
                Self::Literal
            }
        } else if number >= [8, 0, 0] {
            Self::MySql8
        } else {
            Self::Literal
        }
    }
}

/// 当前时间函数的精度；`text` 不是当前时间函数时返回 `None`。
fn current_timestamp_precision(text: &str) -> Option<u8> {
    let (name, precision) = match text.split_once('(') {
        Some((name, rest)) => (name, rest.strip_suffix(')')?.trim()),
        None => (text, ""),
    };
    let is_function = ["CURRENT_TIMESTAMP", "NOW", "LOCALTIMESTAMP", "LOCALTIME"]
        .iter()
        .any(|function| name.eq_ignore_ascii_case(function));
    match precision {
        _ if !is_function => None,
        "" => Some(0),
        digits => digits.parse().ok().filter(|precision| *precision <= 6),
    }
}

fn with_precision(function: &str, precision: u8) -> String {
    match precision {
        0 => function.to_string(),
        _ => format!("{function}({precision})"),
    }
}

/// 还原反斜杠转义和双写的单引号。
fn unescape(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        result.push(match c {
            '\\' => match chars.next() {
                Some('0') => '\0',
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some('b') => '\u{8}',
                Some('Z') => '\u{1a}',
                Some(escaped) => escaped,
                None => '\\',
            },
            '\'' => {
                chars.next_if_eq(&'\'');
                '\''
            }
            _ => c,
        });
    }
    result
}

/// 把 `GENERATION_EXPRESSION` 还原为 SQL 原文：MySQL 8.0 转义了其中的引号和反斜杠。
pub(crate) fn generation_expression_sql(version: &str, expression: String) -> String {
    match DefaultStyle::from_version(version) {
        DefaultStyle::MySql8 => unescape(&expression),
        DefaultStyle::Literal | DefaultStyle::Sql => expression,
    }
}

/// 把表达式中对 `columns` 的引用统一大小写，字符串、函数名等其他内容保持原文。
///
/// 服务器查找字段时不区分大小写，但保存的写法不同：MySQL 保留输入的写法，MariaDB 改为字段的实际名称。
/// 因此两端写法不同不代表表达式不同，执行修改也未必能让它们一致，还可能重建整张表。
pub(crate) fn comparable_expression(expression: &str, columns: &[String]) -> String {
    let mut result = String::with_capacity(expression.len());
    let mut at = 0;
    while at < expression.len() {
        // `token_end` 把括号连同内容算作一个词，这里需要逐个查看其中的词。
        let end = if expression[at..].starts_with('(') {
            at + 1
        } else {
            token_end(expression, at)
        };
        let word = &expression[at..end];
        let key = column_name_key(word);
        let is_reference = match word.chars().next() {
            Some('`') => columns
                .iter()
                .any(|name| column_name_key(&esc_id(name)) == key),
            Some('\'' | '"') => false,
            _ => {
                !expression[end..].trim_start().starts_with('(')
                    && columns.iter().any(|name| column_name_key(name) == key)
            }
        };
        result.push_str(if is_reference { &key } else { word });
        at = end;
    }
    result
}

/// 生成列表达式用于比较的形式。
///
/// 除字段引用的大小写外，各版本保存同一表达式的写法也不同：MySQL 8.0 会补上 `_utf8mb4`，
/// MariaDB 省略最外层的括号。
pub(crate) fn comparable_generation_expression(expression: &str, columns: &[String]) -> String {
    let expression = strip_introducers(expression);
    let mut expression = expression.trim();
    while expression.starts_with('(') && is_one_token(expression) {
        expression = expression[1..expression.len() - 1].trim();
    }
    comparable_expression(expression, columns)
}

/// 用于比较的默认值：表达式不区分字段引用的大小写，字面量保持原文。
///
/// 只有本模块生成的快照带 `EXPRESSION_DEFAULT` 标记，其他引擎的默认值总是原样返回。
pub(super) fn comparable_default<'a>(
    column: &'a ColumnSnapshot,
    columns: &[(String, ColumnSnapshot)],
) -> Option<Cow<'a, str>> {
    let default = column.default_value.as_deref()?;
    let is_expression = column
        .extra
        .split_whitespace()
        .any(|word| word == EXPRESSION_DEFAULT);
    if !is_expression {
        return Some(Cow::Borrowed(default));
    }
    let names = column_names(columns);
    Some(Cow::Owned(comparable_expression(default, &names)))
}

/// 去掉字符串前的 `_utf8mb4`：MySQL 8.0 会补上建表连接的字符集，MariaDB 不会。
/// 本应用的连接都使用 utf8mb4，去掉后含义不变。
fn strip_introducers(sql: &str) -> String {
    let mut result = String::with_capacity(sql.len());
    let mut at = 0;
    while at < sql.len() {
        let end = if sql[at..].starts_with('(') {
            at + 1
        } else {
            token_end(sql, at)
        };
        let word = &sql[at..end];
        if word != "_utf8mb4" || !sql[end..].starts_with('\'') {
            result.push_str(word);
        }
        at = end;
    }
    result
}

/// 把服务器返回的默认值和 `extra` 转换为模块说明中的统一形式。
fn normalize_default(
    style: DefaultStyle,
    column_type: &str,
    default: Option<String>,
    extra: &str,
) -> (Option<String>, String) {
    let is_marked = |word: &str| word.eq_ignore_ascii_case(EXPRESSION_DEFAULT);
    let marked = extra.split_whitespace().any(is_marked);
    // MariaDB 的 `on update` 后面是 `current_timestamp()`。
    let attributes = extra
        .split_whitespace()
        .filter(|word| !is_marked(word))
        .map(|word| match current_timestamp_precision(word) {
            Some(precision) => with_precision("CURRENT_TIMESTAMP", precision),
            None => word.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ");

    let Some(default) = default.filter(|text| style != DefaultStyle::Sql || text != "NULL") else {
        // 有标记却没有默认值时保留标记，由同步计划阻断。
        let extra = if marked {
            extra.to_string()
        } else {
            attributes
        };
        return (None, extra);
    };
    let is_expression = marked || style == DefaultStyle::Sql;
    let mut default = if marked {
        strip_introducers(&unescape(&default))
    } else {
        default
    };

    if let Some(precision) = current_timestamp_precision(&default) {
        let column_precision = column_type
            .split_once('(')
            .and_then(|(_, rest)| rest.split(')').next()?.parse().ok())
            .unwrap_or(0);
        if is_datetime_type(column_type) && precision == column_precision {
            let default = with_precision("CURRENT_TIMESTAMP", precision);
            return (Some(default), attributes);
        }
        if is_expression {
            default = match precision {
                0 => "now()".to_string(),
                _ => with_precision("now", precision),
            };
        }
    }

    // MySQL 8.0 不允许这些类型使用字面量默认值，MariaDB 允许；统一视为表达式。
    let requires_expression = is_column_type(
        column_type,
        &[
            "tinytext",
            "text",
            "mediumtext",
            "longtext",
            "tinyblob",
            "blob",
            "mediumblob",
            "longblob",
            "json",
        ],
    );
    let is_string = default.starts_with('\'') && is_one_token(&default);
    let is_literal = !is_expression
        || (!requires_expression
            && (is_string || is_bit_value(&default) || default.parse::<f64>().is_ok()));
    if !is_literal {
        let extra = format!("{EXPRESSION_DEFAULT} {attributes}");
        return (Some(default), extra.trim_end().to_string());
    }
    if is_expression && is_string {
        default = unescape(&default[1..default.len() - 1]);
    }
    // MySQL 8.0 的字面量已是十六进制；`binary` 列末尾补齐的 `\0` 不算内容。
    if is_column_type(column_type, &["binary", "varbinary"])
        && !default.is_empty()
        && (style != DefaultStyle::MySql8 || is_expression)
    {
        let content = if is_column_type(column_type, &["binary"]) {
            default.trim_end_matches('\0')
        } else {
            &default
        };
        let hex: String = content.bytes().map(|byte| format!("{byte:02X}")).collect();
        default = format!("0x{hex}");
    }
    (Some(default), attributes)
}

/// MariaDB 与 MySQL 5.7 的 `information_schema` 比较名称时忽略大小写，`Users` 与 `users` 并存时
/// 须再按字节比较，否则两张表的字段会混在一起。
pub(crate) fn snapshot_sql(has_generation_expression: bool) -> String {
    let generation_expression = if has_generation_expression {
        "c.GENERATION_EXPRESSION"
    } else {
        "NULL"
    };
    format!(
        "SELECT t.TABLE_NAME AS table_name, \
            c.COLUMN_NAME AS column_name, \
            c.ORDINAL_POSITION AS ordinal_position, \
            c.COLUMN_TYPE AS column_type, \
            c.IS_NULLABLE = 'YES' AS nullable, \
            c.COLUMN_DEFAULT AS default_value, \
            c.COLUMN_KEY = 'PRI' AS primary_key, \
            c.EXTRA AS extra, \
            {generation_expression} AS generation_expression, \
            c.COLUMN_COMMENT AS comment \
     FROM information_schema.TABLES t \
     JOIN information_schema.COLUMNS c \
       ON c.TABLE_SCHEMA = t.TABLE_SCHEMA AND c.TABLE_NAME = t.TABLE_NAME \
      AND CAST(c.TABLE_NAME AS BINARY) = CAST(t.TABLE_NAME AS BINARY) \
     WHERE t.TABLE_SCHEMA = :schema \
       AND t.TABLE_TYPE = 'BASE TABLE' \
     ORDER BY t.TABLE_NAME, c.ORDINAL_POSITION, c.COLUMN_NAME"
    )
}

/// 主键字段的序号。MySQL 5.7 逐行匹配关联的 `information_schema` 表，合并到快照查询会慢数倍。
const PRIMARY_KEY_SQL: &str = "SELECT TABLE_NAME, COLUMN_NAME, SEQ_IN_INDEX \
     FROM information_schema.STATISTICS \
     WHERE TABLE_SCHEMA = :schema AND INDEX_NAME = 'PRIMARY'";

/// MySQL 5.6 与 MariaDB 10.2 之前没有 `GENERATION_EXPRESSION`。
pub(crate) async fn supports_generation_expression(
    conn: &mut mysql_async::Conn,
) -> Result<bool, String> {
    let rows: Vec<mysql_async::Row> = conn
        .exec(
            "SELECT 1 \
             FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = 'information_schema' \
               AND TABLE_NAME = 'COLUMNS' \
               AND COLUMN_NAME = 'GENERATION_EXPRESSION' \
             LIMIT 1",
            (),
        )
        .await
        .map_err(|error| format!("查询 MySQL 生成列元数据能力失败: {error}"))?;
    Ok(!rows.is_empty())
}

pub(crate) async fn load_snapshot(pool: &Pool, schema: &str) -> Result<Vec<TableSnapshot>, String> {
    let mut conn = get_conn_with_retry(pool).await?;
    let has_generation_expression = supports_generation_expression(&mut conn).await?;
    let rows: Vec<mysql_async::Row> = conn
        .exec(
            snapshot_sql(has_generation_expression),
            params! { "schema" => schema },
        )
        .await
        .map_err(|e| format!("查询 MySQL 对比元数据失败: {}", e))?;
    let primary_keys: Vec<(String, String, u32)> = conn
        .exec(PRIMARY_KEY_SQL, params! { "schema" => schema })
        .await
        .map_err(|e| format!("查询 MySQL 主键字段顺序失败: {}", e))?;
    let primary_keys = primary_keys
        .into_iter()
        .map(|(table, column, ordinal)| ((table, column), ordinal))
        .collect::<BTreeMap<_, _>>();
    let version: Option<String> = conn
        .query_first("SELECT VERSION()")
        .await
        .map_err(|e| format!("查询 MySQL 版本失败: {}", e))?;
    let version = version.unwrap_or_default();
    let style = DefaultStyle::from_version(&version);
    let mapped = rows
        .into_iter()
        .map(|row| {
            let column_type = row.get::<String, _>("column_type").unwrap_or_default();
            let (default_value, extra) = normalize_default(
                style,
                &column_type,
                row.get::<Option<String>, _>("default_value").flatten(),
                &row.get::<String, _>("extra").unwrap_or_default(),
            );
            let generation_expression = row
                .get::<Option<String>, _>("generation_expression")
                .flatten()
                .filter(|expression| !expression.is_empty())
                .map(|expression| generation_expression_sql(&version, expression));
            let name = (
                row.get::<String, _>("table_name").unwrap_or_default(),
                row.get::<String, _>("column_name").unwrap_or_default(),
            );
            let primary_key_ordinal = primary_keys.get(&name).copied();
            SnapshotRow {
                table_name: name.0,
                column_name: name.1,
                details: ColumnSnapshot {
                    ordinal_position: row.get::<u32, _>("ordinal_position").unwrap_or_default(),
                    column_type,
                    nullable: row.get::<i8, _>("nullable").unwrap_or_default() != 0,
                    default_value,
                    primary_key: row.get::<i8, _>("primary_key").unwrap_or_default() != 0,
                    primary_key_ordinal,
                    extra,
                    generation_expression,
                    comment: row.get::<String, _>("comment").unwrap_or_default(),
                },
            }
        })
        .collect();
    Ok(rows_to_tables(mapped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_generation_expressions_escaped_by_mysql_8() {
        let escaped = r"concat(`a`,_utf8mb4\'it\\\'s \\\\ `A`\',_utf8mb4\'\')";
        let plain = r"concat(`a`,_utf8mb4'it\'s \\ `A`',_utf8mb4'')";
        assert_eq!(
            generation_expression_sql("8.0.46", escaped.to_string()),
            plain
        );
        for version in ["5.7.44-log", "11.4.14-MariaDB-ubu2404"] {
            assert_eq!(generation_expression_sql(version, plain.to_string()), plain);
        }
    }

    #[test]
    fn comparable_expressions_ignore_case_only_in_column_references() {
        let columns = ["name", "upper", "a`b", "É", "'a'"].map(str::to_string);
        let same = |left: &str, right: &str| {
            comparable_expression(left, &columns) == comparable_expression(right, &columns)
        };
        for (left, right) in [
            ("ucase(`Name`)", "ucase(`name`)"),
            ("ucase(Name)", "ucase(name)"),
            ("Name + (1 * NAME)", "name + (1 * name)"),
            // 函数与字段同名。
            ("upper(`Upper`)", "upper(`upper`)"),
            ("upper(Upper)", "upper(upper)"),
            ("`A``B` + 1", "`a``b` + 1"),
            ("ucase(`É`)", "ucase(`é`)"),
            (
                "concat(`Name`,'it\\'s `Name`')",
                "concat(`name`,'it\\'s `Name`')",
            ),
        ] {
            assert!(same(left, right), "{left} / {right}");
        }
        for (left, right) in [
            ("concat(`name`,'A')", "concat(`name`,'a')"),
            ("concat(`name`,\"A\")", "concat(`name`,\"a\")"),
            ("concat(`name`,'Name')", "concat(`name`,'name')"),
            ("concat(`name`,'`Name`')", "concat(`name`,'`name`')"),
            (
                "concat(`name`,'it\\'s `Name`')",
                "concat(`name`,'it\\'s `name`')",
            ),
            ("concat(`name`,_latin1'A')", "concat(`name`,_latin1'a')"),
            (
                "json_extract(`name`,'$.Name')",
                "json_extract(`name`,'$.name')",
            ),
            // 不是本表字段的名称，以及与字段同名的函数，都保持原文。
            ("ucase(`Other`)", "ucase(`other`)"),
            ("UPPER(`name`)", "upper(`name`)"),
            ("ucase(`name`)", "lcase(`name`)"),
            ("ucase(`name`)", "ucase(`upper`)"),
        ] {
            assert!(!same(left, right), "{left} / {right}");
        }
    }

    /// 同一条建表语句在 MySQL 5.7、MySQL 8.0 和 MariaDB 11.4 上保存的表达式，取自各服务器的实际输出。
    #[test]
    fn comparable_generation_expressions_ignore_how_each_version_stores_them() {
        let columns = ["a", "x", "doc"].map(str::to_string);
        let comparable = |version: &str, expression: &str| {
            let expression = generation_expression_sql(version, expression.to_string());
            comparable_generation_expression(&expression, &columns)
        };
        for (mysql57, mysql8, mariadb) in [
            (
                r"concat(`a`,'it\'s')",
                r"concat(`a`,_utf8mb4\'it\\\'s\')",
                r"concat(`a`,'it\'s')",
            ),
            ("(`X` + 1)", "(`X` + 1)", "`X` + 1"),
            (
                "json_unquote(json_extract(`doc`,'$.a'))",
                r"json_unquote(json_extract(`doc`,_utf8mb4\'$.a\'))",
                "json_unquote(json_extract(`doc`,'$.a'))",
            ),
        ] {
            let expected = comparable("5.7.44", mysql57);
            assert_eq!(comparable("8.0.46", mysql8), expected);
            assert_eq!(comparable("11.4.14-MariaDB-ubu2404", mariadb), expected);
        }
        for (left, right) in [
            ("(`x` + 1)", "(`x` * 100)"),
            ("concat(`a`,'A')", "concat(`a`,'a')"),
            ("concat(`a`,'_utf8mb4')", "concat(`a`,'')"),
            ("((`a` + `x`) * 2)", "(`a` + (`x` * 2))"),
        ] {
            assert_ne!(comparable("5.7.44", left), comparable("5.7.44", right));
        }
    }

    #[test]
    fn table_case_follows_the_server_setting() {
        assert_eq!(ignores_table_case(Some(0)), Ok(false));
        assert_eq!(ignores_table_case(Some(1)), Ok(true));
        assert_eq!(ignores_table_case(Some(2)), Ok(true));
        for unknown in [None, Some(3)] {
            assert!(ignores_table_case(unknown).is_err(), "{unknown:?}");
        }
    }

    #[test]
    fn lowercase_table_names_from_the_server_must_be_complete() {
        let names = ["Users", "users", "É"].map(str::to_string).into();
        let key = listed_table_key(&names, "users\0users\0é").unwrap();
        assert_eq!(key.of("Users"), key.of("users"));
        assert_eq!(key.of("É"), "é");
        // 查询没有返回内容，或数量不符时不能猜测。
        for incomplete in ["", "users\0users"] {
            assert!(listed_table_key(&names, incomplete).is_err());
        }
        assert!(listed_table_key(&BTreeSet::new(), "").is_ok());
    }

    #[test]
    fn default_style_follows_the_server_version() {
        for (version, expected) in [
            ("5.7.44", DefaultStyle::Literal),
            ("8.0.46-0ubuntu0.22.04.1", DefaultStyle::MySql8),
            ("9.1.0", DefaultStyle::MySql8),
            ("10.1.48-MariaDB", DefaultStyle::Literal),
            ("10.2.7-MariaDB", DefaultStyle::Sql),
            ("11.4.14-MariaDB-ubu2404", DefaultStyle::Sql),
        ] {
            assert_eq!(DefaultStyle::from_version(version), expected, "{version}");
        }
    }

    /// 同一个默认值在三种服务器上的写法，取自各服务器的实际输出。
    #[test]
    fn equivalent_defaults_are_normalized_to_the_same_form() {
        let marker = EXPRESSION_DEFAULT;
        for (column_type, mysql57, mysql8, mariadb, expected) in [
            ("varchar(50)", None, (None, ""), Some("NULL"), (None, "")),
            (
                "varchar(50)",
                Some("NULL"),
                (Some("NULL"), ""),
                Some("'NULL'"),
                (Some("NULL"), ""),
            ),
            (
                "varchar(50)",
                Some("abc"),
                (Some("abc"), ""),
                Some("'abc'"),
                (Some("abc"), ""),
            ),
            (
                "varchar(50)",
                Some(""),
                (Some(""), ""),
                Some("''"),
                (Some(""), ""),
            ),
            (
                "varchar(50)",
                Some("it's \\ \n"),
                (Some("it's \\ \n"), ""),
                Some(r"'it''s \\ \n'"),
                (Some("it's \\ \n"), ""),
            ),
            // 文本恰好与函数同名时仍是文本。
            (
                "varchar(50)",
                Some("uuid()"),
                (Some("uuid()"), ""),
                Some("'uuid()'"),
                (Some("uuid()"), ""),
            ),
            (
                "int(11)",
                Some("-5"),
                (Some("-5"), ""),
                Some("-5"),
                (Some("-5"), ""),
            ),
            (
                "bit(3)",
                Some("b'101'"),
                (Some("b'101'"), ""),
                Some("b'101'"),
                (Some("b'101'"), ""),
            ),
            (
                "binary(3)",
                Some("a\0\0"),
                (Some("0x61"), ""),
                Some(r"'a\0\0'"),
                (Some("0x61"), ""),
            ),
            (
                "datetime(3)",
                Some("CURRENT_TIMESTAMP(3)"),
                (Some("CURRENT_TIMESTAMP(3)"), marker),
                Some("current_timestamp(3)"),
                (Some("CURRENT_TIMESTAMP(3)"), ""),
            ),
            (
                "timestamp",
                Some("CURRENT_TIMESTAMP"),
                (Some("now()"), marker),
                Some("current_timestamp()"),
                (Some("CURRENT_TIMESTAMP"), ""),
            ),
        ] {
            let expected = (expected.0.map(str::to_string), expected.1.to_string());
            for (style, default, extra) in [
                (DefaultStyle::Literal, mysql57, ""),
                (DefaultStyle::MySql8, mysql8.0, mysql8.1),
                (DefaultStyle::Sql, mariadb, ""),
            ] {
                assert_eq!(
                    normalize_default(style, column_type, default.map(str::to_string), extra),
                    expected,
                    "{style:?} {column_type} {default:?}"
                );
            }
        }
        // MySQL 5.7 没有表达式默认值。
        for (column_type, mysql8, mariadb, expected) in [
            ("varchar(36)", "uuid()", "uuid()", "uuid()"),
            ("varchar(36)", "now()", "current_timestamp()", "now()"),
            ("int", "(1 + 2)", "(1 + 2)", "(1 + 2)"),
            ("text", r"_utf8mb4\'uuid()\'", "'uuid()'", "'uuid()'"),
            (
                "varchar(50)",
                r"concat(_utf8mb4\'a\\\'_utf8mb4\',_utf8mb4\'\\\\\')",
                r"concat('a\'_utf8mb4','\\')",
                r"concat('a\'_utf8mb4','\\')",
            ),
        ] {
            for (style, default, extra) in [
                (DefaultStyle::MySql8, mysql8, marker),
                (DefaultStyle::Sql, mariadb, ""),
            ] {
                assert_eq!(
                    normalize_default(style, column_type, Some(default.into()), extra),
                    (Some(expected.to_string()), marker.to_string()),
                    "{style:?} {column_type} {default}"
                );
            }
        }
    }

    #[test]
    fn on_update_is_kept_and_normalized() {
        for (style, default, extra) in [
            (
                DefaultStyle::Literal,
                "CURRENT_TIMESTAMP",
                "on update CURRENT_TIMESTAMP",
            ),
            (
                DefaultStyle::MySql8,
                "CURRENT_TIMESTAMP",
                "DEFAULT_GENERATED on update CURRENT_TIMESTAMP",
            ),
            (
                DefaultStyle::Sql,
                "current_timestamp()",
                "on update current_timestamp()",
            ),
        ] {
            assert_eq!(
                normalize_default(style, "timestamp", Some(default.into()), extra),
                (
                    Some("CURRENT_TIMESTAMP".to_string()),
                    "on update CURRENT_TIMESTAMP".to_string()
                )
            );
        }
        // 精度与列不同的当前时间不能写成 CURRENT_TIMESTAMP，保留为表达式。
        assert_eq!(
            normalize_default(
                DefaultStyle::MySql8,
                "datetime(3)",
                Some("now()".into()),
                EXPRESSION_DEFAULT
            ),
            (Some("now()".to_string()), EXPRESSION_DEFAULT.to_string())
        );
    }

    #[test]
    fn mysql_snapshot_query_reads_all_base_table_columns_once() {
        let sql = snapshot_sql(true);
        assert!(sql.contains("information_schema.TABLES"));
        assert!(sql.contains("information_schema.COLUMNS"));
        assert!(sql.contains("TABLE_TYPE = 'BASE TABLE'"));
        assert!(sql.contains("t.TABLE_SCHEMA = :schema"));
        assert!(!sql.contains(":table"));
        assert!(sql.contains("c.GENERATION_EXPRESSION AS generation_expression"));
        assert!(snapshot_sql(false).contains("NULL AS generation_expression"));
    }
}
