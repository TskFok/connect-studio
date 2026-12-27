//! 从 `SHOW CREATE TABLE` 读取列和索引的原定义，供修改时保留请求无法表达的属性。
//!
//! `MODIFY COLUMN` 和 `CHANGE COLUMN` 用给出的定义替换整列，没写出的属性都会丢失，而字符集、生成列
//! 表达式等属性不在请求里。因此以 `SHOW CREATE TABLE` 中的原定义为底，只替换请求能表达的部分。

use crate::db_ws::db::mysql_ddl::build_default_clause;
use crate::db_ws::db::sql_utils::{esc_id, esc_str, mysql_quoted_end};
use crate::db_ws::models::types::{AlterColumnRequest, ColumnInfo};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClauseKind {
    Type,
    /// `CHARACTER SET` 与 `COLLATE`。
    Charset,
    Generated,
    Nullability,
    Default,
    OnUpdate,
    AutoIncrement,
    Invisible,
    Comment,
    /// 请求无法表达、需要原样保留的属性，如 `SRID`、`COLUMN_FORMAT` 和 MariaDB 的 `CHECK`。
    Other,
}

/// `start` 处的词的结束位置；括号连同其中的内容算一个词。
pub(super) fn token_end(sql: &str, start: usize) -> usize {
    let tail = &sql[start..];
    let Some(first) = tail.chars().next() else {
        return sql.len();
    };
    match first {
        '\'' | '"' | '`' => mysql_quoted_end(sql, start, first, first != '`'),
        '(' => {
            let mut at = start + 1;
            while at < sql.len() && !sql[at..].starts_with(')') {
                at = token_end(sql, at);
            }
            (at + 1).min(sql.len())
        }
        _ if tail.starts_with("/*") => tail.find("*/").map_or(sql.len(), |end| start + end + 2),
        c if is_word(c) => tail
            .find(|c| !is_word(c))
            .map_or(sql.len(), |len| start + len),
        c => start + c.len_utf8(),
    }
}

/// 整段内容是否恰好是一个词，即一个完整的字符串、名称或括号；引号或括号没有闭合时返回 `false`。
pub(super) fn is_one_token(sql: &str) -> bool {
    // 没有闭合时，后面的内容会被一并算入。
    !sql.is_empty() && token_end(&format!("{sql} "), 0) == sql.len()
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '$') || !c.is_ascii()
}

/// 依次返回各个词的起止位置，跳过空白。
fn tokens(sql: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        at += sql[at..].find(|c: char| !c.is_whitespace())?;
        let start = at;
        at = token_end(sql, start);
        Some((start, at))
    })
}

/// `SHOW CREATE TABLE` 括号内的各项：列、索引和约束。
fn table_items(create_table: &str) -> impl Iterator<Item = &str> {
    let body = tokens(create_table)
        .find(|(start, _)| create_table[*start..].starts_with('('))
        .map_or("", |(start, end)| &create_table[start + 1..end - 1]);
    let mut item_start = 0;
    tokens(body)
        .filter(|(start, end)| &body[*start..*end] == ",")
        .map(|(start, _)| start)
        .chain([body.len()])
        .map(move |separator| {
            let item = body[item_start..separator].trim();
            item_start = separator + 1;
            item
        })
}

/// `sql_quote_show_create=0` 时名称不带引号，`ANSI_QUOTES` 时用双引号。
fn is_name(word: &str, name: &str) -> bool {
    word == name || word == esc_id(name) || word == ansi_id(name)
}

/// 在 `SHOW CREATE TABLE` 的结果中找到该列，返回列名之后的定义。
fn find_column<'a>(create_table: &'a str, column: &str) -> Option<&'a str> {
    table_items(create_table).find_map(|item| {
        let end = token_end(item, 0);
        is_name(&item[..end], column).then(|| item[end..].trim())
    })
}

/// 全文索引的 `WITH PARSER ...`；使用内置解析器时返回 `None`。
pub fn find_fulltext_parser<'a>(create_table: &'a str, index: &str) -> Option<&'a str> {
    table_items(create_table).find_map(|item| {
        let mut words = tokens(item).map(|(start, end)| &item[start..end]);
        if words.next()? != "FULLTEXT" || words.next()? != "KEY" || !is_name(words.next()?, index) {
            return None;
        }
        // 输出为 `/*!50100 WITH PARSER `ngram` */`。
        words.find_map(|word| {
            let option = word.strip_prefix("/*!")?.strip_suffix("*/")?;
            let option = option
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .trim();
            option.starts_with("WITH PARSER ").then_some(option)
        })
    })
}

fn ansi_id(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// 以 `word` 开头的属性；不是属性开头时返回 `None`。
fn clause_kind(word: &str) -> Option<ClauseKind> {
    let word = word.to_ascii_uppercase();
    Some(match word.as_str() {
        "CHARACTER" | "COLLATE" => ClauseKind::Charset,
        "GENERATED" | "AS" => ClauseKind::Generated,
        "NOT" | "NULL" => ClauseKind::Nullability,
        "DEFAULT" => ClauseKind::Default,
        "ON" => ClauseKind::OnUpdate,
        "AUTO_INCREMENT" => ClauseKind::AutoIncrement,
        "INVISIBLE" => ClauseKind::Invisible,
        "COMMENT" => ClauseKind::Comment,
        "CHECK" | "COMPRESSED" | "WITHOUT" => ClauseKind::Other,
        // MySQL 用版本注释输出旧版本不认识的属性，如 `/*!80023 INVISIBLE */`。
        _ if word.starts_with("/*") && word.contains("INVISIBLE") => ClauseKind::Invisible,
        _ if word.starts_with("/*") => ClauseKind::Other,
        _ => return None,
    })
}

/// 将列定义拆成各个属性，保留原文。
fn split_clauses(definition: &str) -> Vec<(ClauseKind, &str)> {
    let mut clauses = Vec::new();
    let mut current = (ClauseKind::Type, 0);
    let mut previous = "";
    for (start, end) in tokens(definition) {
        let word = &definition[start..end];
        // `DEFAULT NULL`、`NOT NULL` 和 `GENERATED ALWAYS AS` 的后续词不是新的属性。
        let continues = start == 0
            || ["DEFAULT", "NOT", "ALWAYS"]
                .iter()
                .any(|keyword| previous.eq_ignore_ascii_case(keyword));
        if let Some(kind) = clause_kind(word).filter(|_| !continues) {
            clauses.push((current.0, definition[current.1..start].trim()));
            current = (kind, start);
        } else if previous.eq_ignore_ascii_case("NOT") && !word.eq_ignore_ascii_case("NULL") {
            // 如 `NOT SECONDARY`。
            current.0 = ClauseKind::Other;
        }
        previous = word;
    }
    clauses.push((current.0, definition[current.1..].trim()));
    clauses
}

fn is_character_type(column_type: &str) -> bool {
    let name = &column_type[..token_end(column_type, 0)];
    [
        "char",
        "varchar",
        "tinytext",
        "text",
        "mediumtext",
        "longtext",
        "enum",
        "set",
    ]
    .iter()
    .any(|character_type| name.eq_ignore_ascii_case(character_type))
}

/// 合并原定义与请求。`current` 是请求所依据的列信息，与它相同的默认值视为没有改动。
pub fn merge_column_definition(
    create_table: &str,
    current: &ColumnInfo,
    request: &AlterColumnRequest,
) -> Result<String, String> {
    let definition = find_column(create_table, &current.name)
        .ok_or_else(|| format!("无法读取列 `{}` 的原定义", current.name))?;
    let clauses = split_clauses(definition);
    let original = |kind: ClauseKind| {
        clauses
            .iter()
            .filter(move |(clause, _)| *clause == kind)
            .map(|(_, text)| text.to_string())
    };
    let extra: Vec<String> = request
        .extra
        .split_whitespace()
        .map(str::to_ascii_uppercase)
        .collect();
    let requests = |words: &[&str]| extra.iter().any(|word| words.contains(&word.as_str()));

    let mut parts = vec![request.column_type.clone()];
    if request.column_type == current.column_type || is_character_type(&request.column_type) {
        parts.extend(original(ClauseKind::Charset));
    }

    let generated = requests(&["GENERATED", "VIRTUAL", "STORED", "PERSISTENT"]);
    if generated {
        let expression = original(ClauseKind::Generated)
            .next()
            .ok_or_else(|| format!("列 `{}` 已不是生成列，请刷新表结构后重试", current.name))?;
        parts.push(expression);
    }

    // MariaDB 的生成列不接受 NULL / NOT NULL，未改动时不主动写出。
    if generated && request.nullable == current.nullable {
        parts.extend(original(ClauseKind::Nullability));
    } else {
        parts.push(if request.nullable { "NULL" } else { "NOT NULL" }.to_string());
    }

    if request.default_value == current.default_value {
        // `DEFAULT NULL` 等同于没有默认值，留着会与改成的 NOT NULL 冲突。
        parts.extend(
            original(ClauseKind::Default)
                .filter(|clause| !clause.eq_ignore_ascii_case("DEFAULT NULL")),
        );
    } else if let Some(default) = &request.default_value {
        parts.push(build_default_clause(&request.column_type, default));
    }

    if let Some(on) = extra.iter().position(|word| word == "ON") {
        parts.push(extra[on..extra.len().min(on + 3)].join(" "));
    }
    if requests(&["AUTO_INCREMENT"]) {
        parts.push("AUTO_INCREMENT".to_string());
    }
    if requests(&["INVISIBLE"]) {
        parts.extend(original(ClauseKind::Invisible));
    }
    if !request.comment.is_empty() {
        parts.push(format!("COMMENT {}", esc_str(&request.comment)));
    }
    // MariaDB 要求 CHECK 位于列定义末尾；其中引用的列名须随改名更新，JSON 列就带有这样的约束。
    parts.extend(
        original(ClauseKind::Other)
            .map(|clause| clause.replace(&esc_id(&current.name), &esc_id(&request.new_name))),
    );
    Ok(parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 与 MySQL 8 的输出格式一致。
    const CREATE_TABLE: &str = r#"CREATE TABLE `t(,)` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT COMMENT 'a,b) `name` it''s \\',
  `name` varchar(20) CHARACTER SET latin1 COLLATE latin1_bin NOT NULL DEFAULT '' COMMENT 'old',
  `total` int GENERATED ALWAYS AS (((`a` + 1) * length(_utf8mb4'\') NOT NULL'))) STORED NOT NULL,
  `flag` bit(1) DEFAULT b'1',
  `uid` varchar(36) DEFAULT (lower(uuid())) /*!80023 INVISIBLE */,
  `at` datetime(3) NULL DEFAULT CURRENT_TIMESTAMP(3) ON UPDATE CURRENT_TIMESTAMP(3),
  `pos` point NOT NULL /*!80003 SRID 4326 */ COMMENT 'p',
  `a``b` int DEFAULT NULL,
  PRIMARY KEY (`id`),
  KEY `name` (`name`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4"#;

    fn column(
        name: &str,
        column_type: &str,
        nullable: bool,
        default_value: Option<&str>,
        extra: &str,
    ) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            column_type: column_type.into(),
            nullable,
            key: String::new(),
            default_value: default_value.map(str::to_string),
            extra: extra.into(),
            comment: String::new(),
        }
    }

    /// 只把注释改为 `c` 的请求。
    fn comment_request(column: &ColumnInfo) -> AlterColumnRequest {
        AlterColumnRequest {
            old_name: column.name.clone(),
            new_name: column.name.clone(),
            column_type: column.column_type.clone(),
            nullable: column.nullable,
            default_value: column.default_value.clone(),
            extra: column.extra.clone(),
            comment: "c".into(),
            is_primary: None,
            column_placement: None,
        }
    }

    fn merge(column: &ColumnInfo, edit: impl FnOnce(&mut AlterColumnRequest)) -> String {
        let mut request = comment_request(column);
        edit(&mut request);
        merge_column_definition(CREATE_TABLE, column, &request).unwrap()
    }

    #[test]
    fn fulltext_parser_is_read_from_its_own_index() {
        let create_table = r#"CREATE TABLE `t` (
  `body` text COMMENT 'FULLTEXT KEY `plain` /*!50100 WITH PARSER `x` */',
  KEY `k` (`id`) COMMENT '/*!50100 WITH PARSER `x` */',
  FULLTEXT KEY `plain` (`body`) COMMENT '/*!50100 WITH PARSER `x` */',
  FULLTEXT KEY `f``t` (`a`,`body`) COMMENT 'x, y' /*!80000 INVISIBLE */ /*!50100 WITH PARSER `ngram` */ 
) ENGINE=InnoDB"#;
        for (index, expected) in [
            ("k", None),
            ("plain", None),
            ("f`t", Some("WITH PARSER `ngram`")),
            ("missing", None),
        ] {
            assert_eq!(
                find_fulltext_parser(create_table, index),
                expected,
                "{index}"
            );
        }
        assert_eq!(
            find_fulltext_parser(
                "CREATE TABLE \"t\" (\n  FULLTEXT KEY \"i\" (\"a\") /*!50100 WITH PARSER \"ngram\" */ \n)",
                "i"
            ),
            Some("WITH PARSER \"ngram\"")
        );
    }

    #[test]
    fn comment_only_change_keeps_every_other_attribute() {
        for (column, expected) in [
            (
                column("id", "bigint unsigned", false, None, "auto_increment"),
                "bigint unsigned NOT NULL AUTO_INCREMENT COMMENT 'c'",
            ),
            (
                column("name", "varchar(20)", false, Some(""), ""),
                "varchar(20) CHARACTER SET latin1 COLLATE latin1_bin NOT NULL DEFAULT '' COMMENT 'c'",
            ),
            (
                column("total", "int", false, None, "STORED GENERATED"),
                "int GENERATED ALWAYS AS (((`a` + 1) * length(_utf8mb4'\\') NOT NULL'))) STORED \
                 NOT NULL COMMENT 'c'",
            ),
            (
                column("flag", "bit(1)", true, Some("b'1'"), ""),
                "bit(1) NULL DEFAULT b'1' COMMENT 'c'",
            ),
            (
                column("uid", "varchar(36)", true, Some("lower(uuid())"), "DEFAULT_GENERATED INVISIBLE"),
                "varchar(36) NULL DEFAULT (lower(uuid())) /*!80023 INVISIBLE */ COMMENT 'c'",
            ),
            (
                column(
                    "at",
                    "datetime(3)",
                    true,
                    Some("CURRENT_TIMESTAMP(3)"),
                    "DEFAULT_GENERATED on update CURRENT_TIMESTAMP(3)",
                ),
                "datetime(3) NULL DEFAULT CURRENT_TIMESTAMP(3) ON UPDATE CURRENT_TIMESTAMP(3) COMMENT 'c'",
            ),
            (
                column("pos", "point", false, None, ""),
                "point NOT NULL COMMENT 'c' /*!80003 SRID 4326 */",
            ),
            (column("a`b", "int", true, None, ""), "int NULL COMMENT 'c'"),
        ] {
            assert_eq!(merge(&column, |_| ()), expected);
        }
    }

    #[test]
    fn requested_changes_replace_only_their_own_attribute() {
        let name = column("name", "varchar(20)", false, Some(""), "");
        assert_eq!(
            merge(&name, |r| r.column_type = "varchar(50)".into()),
            "varchar(50) CHARACTER SET latin1 COLLATE latin1_bin NOT NULL DEFAULT '' COMMENT 'c'"
        );
        // 新类型没有字符集。
        assert_eq!(
            merge(&name, |r| {
                r.column_type = "int".into();
                r.default_value = Some("0".into());
            }),
            "int NOT NULL DEFAULT '0' COMMENT 'c'"
        );
        assert_eq!(
            merge(&name, |r| {
                r.default_value = None;
                r.comment.clear();
            }),
            "varchar(20) CHARACTER SET latin1 COLLATE latin1_bin NOT NULL"
        );

        let flag = column("flag", "bit(1)", true, Some("b'1'"), "");
        assert_eq!(
            merge(&flag, |r| r.default_value = Some("b'0'".into())),
            "bit(1) NULL DEFAULT b'0' COMMENT 'c'"
        );

        // 改为 NOT NULL 时不留下冲突的 DEFAULT NULL。
        let plain = column("a`b", "int", true, None, "");
        assert_eq!(
            merge(&plain, |r| r.nullable = false),
            "int NOT NULL COMMENT 'c'"
        );

        // 清除额外属性只去掉 ON UPDATE，不影响默认值。
        let at = column(
            "at",
            "datetime(3)",
            true,
            Some("CURRENT_TIMESTAMP(3)"),
            "DEFAULT_GENERATED on update CURRENT_TIMESTAMP(3)",
        );
        assert_eq!(
            merge(&at, |r| r.extra.clear()),
            "datetime(3) NULL DEFAULT CURRENT_TIMESTAMP(3) COMMENT 'c'"
        );
    }

    #[test]
    fn mariadb_check_follows_the_renamed_column() {
        let create_table = "CREATE TABLE `t` (\n  `j` longtext CHARACTER SET utf8mb4 COLLATE \
                            utf8mb4_bin DEFAULT NULL CHECK (json_valid(`j`))\n)";
        let json = column("j", "longtext", true, None, "");
        let mut request = comment_request(&json);
        request.new_name = "k".into();
        assert_eq!(
            merge_column_definition(create_table, &json, &request).unwrap(),
            "longtext CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NULL COMMENT 'c' \
             CHECK (json_valid(`k`))"
        );
    }

    #[test]
    fn stale_column_information_is_rejected() {
        let missing = column("gone", "int", true, None, "");
        let ordinary = column("flag", "bit(1)", true, None, "VIRTUAL GENERATED");
        for column in [missing, ordinary] {
            let request = comment_request(&column);
            assert!(merge_column_definition(CREATE_TABLE, &column, &request).is_err());
        }
    }
}
