use crate::db_ws::db::dialect::{
    MYSQL_DIALECT, POSTGRES_DIALECT, SQLITE_DIALECT, SQLSERVER_DIALECT,
};
use crate::db_ws::db::sql_import::statements::starts_with_explain;
use crate::db_ws::db::sql_script::{split_sql_statements_for_dialect, SqlImportDialect};
use crate::db_ws::models::types::DatabaseType;
use std::collections::HashSet;

/// Escape a MySQL identifier by doubling internal backticks and wrapping in backticks.
/// Prevents SQL injection through identifier names (database, table, column, index, trigger).
pub fn esc_id(name: &str) -> String {
    MYSQL_DIALECT.identifier(name)
}

/// Escape a MySQL string literal by doubling single quotes and wrapping in single quotes.
/// Also doubles backslashes so generated SQL preserves literal `\` under MySQL's default
/// backslash-escape string mode.
pub fn esc_str(value: &str) -> String {
    MYSQL_DIALECT.string_literal(value)
}

pub fn mysql_count_query(schema: &str, table: &str, where_sql: &str) -> String {
    MYSQL_DIALECT.count_query(schema, table, where_sql)
}

pub fn mysql_sql_editor_allowed_on_read_only_connection(sql: &str) -> bool {
    MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql)
}

pub fn pg_id(name: &str) -> String {
    POSTGRES_DIALECT.identifier(name)
}

/// PostgreSQL 字符串字面值转义（仅双写单引号，不像 MySQL 还需处理反斜杠，
/// 因为 PostgreSQL 默认 `standard_conforming_strings = on`）。
pub fn pg_str(value: &str) -> String {
    POSTGRES_DIALECT.string_literal(value)
}

pub fn postgres_count_query(schema: &str, table: &str, where_sql: &str) -> String {
    POSTGRES_DIALECT.count_query(schema, table, where_sql)
}

pub fn postgres_sql_editor_allowed_on_read_only_connection(sql: &str) -> bool {
    POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql)
}

pub fn sqlite_id(name: &str) -> String {
    SQLITE_DIALECT.identifier(name)
}

pub fn sqlite_str(value: &str) -> String {
    SQLITE_DIALECT.string_literal(value)
}

pub fn sqlite_paginated_select(
    columns_sql: &str,
    schema: &str,
    table: &str,
    where_sql: &str,
    order_sql: &str,
    limit: u64,
    offset: u64,
) -> String {
    SQLITE_DIALECT.paginated_select(
        columns_sql,
        schema,
        table,
        where_sql,
        order_sql,
        limit,
        offset,
    )
}

pub fn sqlite_count_query(schema: &str, table: &str, where_sql: &str) -> String {
    SQLITE_DIALECT.count_query(schema, table, where_sql)
}

pub fn sqlserver_id(name: &str) -> String {
    SQLSERVER_DIALECT.identifier(name)
}

pub fn sqlserver_str(value: &str) -> String {
    SQLSERVER_DIALECT.string_literal(value)
}

pub fn sqlserver_paginated_select(
    columns_sql: &str,
    schema: &str,
    table: &str,
    where_sql: &str,
    order_sql: &str,
    limit: u64,
    offset: u64,
) -> String {
    SQLSERVER_DIALECT.paginated_select(
        columns_sql,
        schema,
        table,
        where_sql,
        order_sql,
        limit,
        offset,
    )
}

pub fn sqlserver_count_query(schema: &str, table: &str, where_sql: &str) -> String {
    SQLSERVER_DIALECT.count_query(schema, table, where_sql)
}

pub fn sqlserver_sql_editor_allowed_on_read_only_connection(sql: &str) -> bool {
    SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql)
}

/// 默认值是否为数字字面量。
/// Rust 的 `f64` 解析还接受 `inf`、`infinity`、`nan`，它们在 SQL 中不是数字；这些写法都不含数字字符。
pub(crate) fn is_numeric_default(value: &str) -> bool {
    value.contains(|c: char| c.is_ascii_digit()) && value.parse::<f64>().is_ok()
}

#[cfg(test)]
mod sqlserver_tests {
    use super::*;

    #[test]
    fn sqlserver_helpers_escape_identifier_and_literal() {
        assert_eq!(sqlserver_id("a]b"), "[a]]b]");
        assert_eq!(sqlserver_str("Bob's"), "'Bob''s'");
    }

    #[test]
    fn sqlserver_helpers_build_paginated_select_and_count() {
        assert_eq!(
            sqlserver_paginated_select(
                "[id]",
                "dbo",
                "users",
                " WHERE [id] > 10",
                " ORDER BY [id] ASC",
                25,
                50,
            ),
            "SELECT [id] FROM [dbo].[users] WHERE [id] > 10 ORDER BY [id] ASC OFFSET 50 ROWS FETCH NEXT 25 ROWS ONLY"
        );
        assert_eq!(
            sqlserver_count_query("dbo", "users", ""),
            "SELECT COUNT_BIG(*) as cnt FROM [dbo].[users]"
        );
    }

    #[test]
    fn sqlserver_helper_exposes_read_only_sql_guard() {
        assert!(sqlserver_sql_editor_allowed_on_read_only_connection(
            "SELECT * FROM sys.objects"
        ));
        assert!(!sqlserver_sql_editor_allowed_on_read_only_connection(
            "EXEC sp_who2"
        ));
    }
}

/// MySQL 语句中由点连接的名称，如 `` db.`table`.col ``。
struct MysqlQualifiedName {
    start: usize,
    /// 第一个点之后的位置；只有一段时等于 `start`。
    rest: usize,
    parts: Vec<String>,
    /// 第一段是否带标识符引号。
    quoted: bool,
}

fn is_mysql_identifier_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$' || !c.is_ascii()
}

/// 跳过从 `start` 处引号开始的内容，返回结束引号之后的位置。双写的引号视为转义。
pub(crate) fn mysql_quoted_end(
    sql: &str,
    start: usize,
    quote: char,
    backslash_escapes: bool,
) -> usize {
    let mut chars = sql[start + 1..].char_indices().peekable();
    while let Some((offset, c)) = chars.next() {
        if c == '\\' && backslash_escapes {
            chars.next();
        } else if c == quote && chars.next_if(|(_, next)| *next == quote).is_none() {
            return start + 1 + offset + 1;
        }
    }
    sql.len()
}

/// 依次列出字符串与注释之外的名称；`@` 之后的变量名和主机名不算。
fn mysql_qualified_names(sql: &str, sql_mode: &str) -> Vec<MysqlQualifiedName> {
    let has_mode = |name: &str| sql_mode.split(',').any(|mode| mode == name);
    let ansi_quotes = has_mode("ANSI_QUOTES");
    let backslash_escapes = !has_mode("NO_BACKSLASH_ESCAPES");
    let quotes_name = |c: char| c == '`' || (ansi_quotes && c == '"');
    let starts_name = |at: usize| {
        let next = sql[at..].chars().next();
        next.is_some_and(|c| quotes_name(c) || is_mysql_identifier_char(c))
    };
    let mut names = Vec::new();
    let mut i = 0;
    while let Some(c) = sql[i..].chars().next() {
        let tail = &sql[i..];
        if c == '\'' || (c == '"' && !ansi_quotes) {
            i = mysql_quoted_end(sql, i, c, backslash_escapes);
        } else if tail.starts_with("/*") {
            i = tail.find("*/").map_or(sql.len(), |end| i + end + 2);
        } else if c == '#'
            || (tail.starts_with("--") && !tail[2..].starts_with(|c: char| !c.is_whitespace()))
        {
            i = tail.find('\n').map_or(sql.len(), |end| i + end);
        } else if starts_name(i) {
            let start = i;
            let mut rest = start;
            let mut parts = Vec::new();
            loop {
                let from = i;
                if let Some(quote) = sql[from..].chars().next().filter(|c| quotes_name(*c)) {
                    i = mysql_quoted_end(sql, from, quote, false);
                    let inner = sql[from + 1..i].strip_suffix(quote).unwrap_or_default();
                    parts.push(inner.replace(&format!("{quote}{quote}"), &quote.to_string()));
                } else {
                    let len = sql[from..].find(|c| !is_mysql_identifier_char(c));
                    i = len.map_or(sql.len(), |len| from + len);
                    parts.push(sql[from..i].to_string());
                }
                if !(sql[i..].starts_with('.') && starts_name(i + 1)) {
                    break;
                }
                i += 1;
                if parts.len() == 1 {
                    rest = i;
                }
            }
            if !sql[..start].ends_with('@') {
                names.push(MysqlQualifiedName {
                    start,
                    rest,
                    parts,
                    quoted: quotes_name(c),
                });
            }
        } else {
            i += c.len_utf8();
        }
    }
    names
}

/// `SHOW CREATE VIEW` 的定义（已去掉库名）中可能是表或视图的名称。
/// 服务器给出的名称总带反引号，列总由表名限定；单独出现且不在 `AS` 之后的才算。
pub(crate) fn mysql_view_references(ddl: &str) -> HashSet<String> {
    mysql_qualified_names(ddl, "")
        .into_iter()
        .filter(|name| {
            let before = ddl[..name.start].trim_end();
            let is_alias = before
                .rsplit(char::is_whitespace)
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case("AS"));
            name.quoted && name.parts.len() == 1 && !is_alias
        })
        .flat_map(|name| name.parts)
        .collect()
}

/// 去掉 MySQL DDL 中的库名限定，便于导入到任意目标库（由客户端先 `USE` 或导入时指定库）。
///
/// `SHOW CREATE` 给出的表和视图总带反引号，触发器和事件则保留用户写下的原文，库名可能不带反引号。
/// 不带反引号的 `x.y` 也可能是列引用：语句中另有名为 `x` 的表或别名时，触发器正文里的 `x.y` 保持原样，
/// 以免改变含义。
pub fn strip_export_schema_qualifiers(ddl: &str, schema: &str) -> String {
    strip_program_schema_qualifiers(ddl, schema, "")
}

/// 同 [`strip_export_schema_qualifiers`]，按 `sql_mode` 识别 `ddl` 中的引号和反斜杠。
pub fn strip_program_schema_qualifiers(ddl: &str, schema: &str, sql_mode: &str) -> String {
    let names = mysql_qualified_names(ddl, sql_mode);
    let body_start = names
        .iter()
        .find(|name| {
            !name.quoted && name.parts.len() == 1 && name.parts[0].eq_ignore_ascii_case("EACH")
        })
        .map_or(0, |name| name.start);
    let may_be_table = ["new", "old"]
        .iter()
        .any(|row| schema.eq_ignore_ascii_case(row))
        || names
            .iter()
            .any(|name| name.parts.last().is_some_and(|last| last == schema));
    // 纯数字的库名必须带反引号，不带时是小数。
    let is_number = schema.chars().all(|c| c.is_ascii_digit());

    let mut out = String::with_capacity(ddl.len());
    let mut copied = 0;
    for name in &names {
        let is_schema = name.quoted
            || (!is_number && (name.parts.len() > 2 || name.start < body_start || !may_be_table));
        if name.parts.len() > 1 && name.parts[0] == schema && is_schema {
            out.push_str(&ddl[copied..name.start]);
            copied = name.rest;
        }
    }
    out.push_str(&ddl[copied..]);
    out
}

/// 跳过单引号字符串的剩余部分；没有闭合或可能以 `\'` 结束时返回 `None`。
///
/// `\'` 是否结束字符串取决于引擎和 `NO_BACKSLASH_ESCAPES`；其余内容在各种规则下都不会越过结束引号。
fn skip_string_literal(chars: &mut std::str::Chars) -> Option<()> {
    loop {
        match chars.next()? {
            '\'' => return Some(()),
            '\\' if chars.next()? == '\'' => return None,
            _ => {}
        }
    }
}

/// WHERE 子句中字符串以外的文本，每个字符串替换为一个空格。
///
/// 各引擎对字符串起止的判断可能不同时返回 `None`：带引号的标识符含单引号或反斜杠、
/// 美元引号，以及 MySQL 的 `#` 注释。
fn where_text_outside_strings(clause: &str) -> Option<String> {
    let mut outside = String::new();
    let mut chars = clause.chars();
    while let Some(c) = chars.next() {
        let close = match c {
            '\'' => {
                skip_string_literal(&mut chars)?;
                outside.push(' ');
                continue;
            }
            '"' | '`' => c,
            '[' => ']',
            '#' | '$' => return None,
            _ => {
                outside.push(c);
                continue;
            }
        };
        outside.push(c);
        loop {
            let inner = chars.next()?;
            if matches!(inner, '\'' | '\\') {
                return None;
            }
            outside.push(inner);
            if inner == close {
                break;
            }
        }
    }
    Some(outside)
}

/// 校验客户端传入的 where_clause，拒绝可能导致 SQL 注入的模式（防御深度加固）。
/// 前端通过 WhereFilterBuilder 生成的子句应已安全，此校验防止绕过前端直接调用时的注入。
/// 筛选值写在字符串里，不会被当作 SQL，不受限制；无法确定字符串的起止时检查全文。
/// 返回 Ok(()) 表示通过，Err(msg) 表示拒绝。
pub fn validate_where_clause(clause: &str) -> Result<(), String> {
    let clause = clause.trim();
    if clause.is_empty() {
        return Ok(());
    }
    let outside = where_text_outside_strings(clause);
    let clause = outside.as_deref().unwrap_or(clause);
    if clause.contains(';') {
        return Err("WHERE 子句包含非法字符".to_string());
    }
    if clause.contains("--") {
        return Err("WHERE 子句包含非法注释".to_string());
    }
    if clause.contains("/*") || clause.contains("*/") {
        return Err("WHERE 子句包含非法注释".to_string());
    }
    // 正规化空白：把所有空白字符（空格/制表/换行/回车等）压成单个空格，并在首尾补空格。
    // 这样 `UNION\tSELECT`、`UNION\nSELECT` 等用非空格分隔的绕过手段也能被关键字匹配到。
    let normalized = clause.split_whitespace().collect::<Vec<_>>().join(" ");
    let upper = format!(" {} ", normalized.to_uppercase());
    // 拒绝 UNION 等可能用于注入的关键字（仅在未加引号时危险，此处保守拒绝）
    for kw in [
        " UNION ",
        " UNION(",
        " INTO OUTFILE ",
        " INTO DUMPFILE ",
        " LOAD_FILE(",
        " BENCHMARK(",
        " SLEEP(",
        " EXECUTE ",
        " EXECUTE(",
        " LOAD DATA ",
    ] {
        if upper.contains(kw) {
            return Err("WHERE 子句包含非法关键字".to_string());
        }
    }
    Ok(())
}

/// 单条 SQL 最大长度，防止异常输入导致内存/CPU 压力
pub const MAX_SQL_LENGTH: usize = 1_000_000;

/// 校验 SQL 编辑器提交的 SQL 文本，避免空语句或异常超长输入。
pub fn validate_sql_input(sql: &str) -> Result<(), String> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err("SQL 语句不能为空".to_string());
    }
    if trimmed.len() > MAX_SQL_LENGTH {
        return Err(format!(
            "SQL 语句过长，超过最大限制 {} 字节",
            MAX_SQL_LENGTH
        ));
    }
    Ok(())
}

/// 拼出实际执行的 EXPLAIN 语句；已经是 EXPLAIN 的（前面可以有注释）原样使用。
/// SQL Server 没有 EXPLAIN 语句，不使用此函数；SQLite 不支持 `analyze`，由调用方拒绝。
pub fn explain_statement(dialect: SqlImportDialect, sql: &str, analyze: bool) -> String {
    if starts_with_explain(dialect, sql) {
        return sql.to_string();
    }
    let prefix = match (dialect, analyze) {
        (SqlImportDialect::Sqlite, _) => "EXPLAIN QUERY PLAN",
        (_, true) => "EXPLAIN ANALYZE",
        (_, false) => "EXPLAIN",
    };
    format!("{prefix} {sql}")
}

/// 执行计划只接受一条语句：多条一起发送时，`EXPLAIN` 只作用于第一条，后面的会被真正执行。
/// 返回去掉末尾分号及其后注释的语句，否则 MySQL 会为这段注释多返回一个空结果。
pub fn single_explain_statement(
    dialect: SqlImportDialect,
    explain_stmt: &str,
) -> Result<String, String> {
    let mut statements = split_sql_statements_for_dialect(dialect, explain_stmt);
    match (statements.pop(), statements.is_empty()) {
        (Some(statement), true) => Ok(statement),
        (None, _) => Err("SQL 语句不能为空".to_string()),
        _ => Err("执行计划一次只支持一条语句，请选中要分析的语句后重试".to_string()),
    }
}

/// 校验存储引擎名（防御深度）：仅允许字母、数字、下划线（如 InnoDB / MyISAM / MEMORY）。
/// engine 无法用 esc_id/esc_str（它是裸 SQL 片段），故用白名单拒绝注入字符。
pub fn validate_engine_name(engine: &str) -> Result<(), String> {
    let e = engine.trim();
    if e.is_empty() {
        return Err("存储引擎名不能为空".to_string());
    }
    if e.len() > 64 {
        return Err("存储引擎名过长".to_string());
    }
    if e.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Ok(())
    } else {
        Err("存储引擎名包含非法字符".to_string())
    }
}

/// 列类型中需要逐字符检查的文本：去掉字符串，以及只有该数据库支持的写法。
/// 引号或括号没有闭合，或内容会跳出当前列定义时返回 `None`。
fn column_type_outside_quotes(database_type: DatabaseType, column_type: &str) -> Option<String> {
    let postgres = database_type == DatabaseType::Postgres;
    let mut outside = String::new();
    let mut depth = 0usize;
    let mut chars = column_type.chars();
    while let Some(c) = chars.next() {
        match c {
            // 双写的引号相当于两个相邻的字符串或标识符，不需要特殊处理。
            '\'' => {
                skip_string_literal(&mut chars)?;
                continue;
            }
            // 带引号的类型名，如 `public."MyEnum"`。
            '"' if postgres => {
                chars.find(|c| *c == '"')?;
                continue;
            }
            // 数组维度，如 `text[]`、`integer[3]`。
            '[' if postgres => {
                chars.find(|c| !c.is_ascii_digit()).filter(|c| *c == ']')?;
                continue;
            }
            // 枚举取值，如 `Enum8('a' = 1)`。
            '=' if database_type == DatabaseType::ClickHouse && depth > 0 => continue,
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            // 括号外的逗号会开始另一列或另一个修改操作。
            ',' if depth == 0 => return None,
            _ => {}
        }
        outside.push(c);
    }
    (depth == 0).then_some(outside)
}

/// 校验列类型片段（防御深度）：如 `varchar(255)`、`int unsigned`、`decimal(10,2)`、`enum('a','b')`。
/// column_type 是裸 SQL 片段无法转义，拒绝分号、反引号、反斜杠、注释符等危险字符；
/// 枚举取值等引号里的内容不会被当作 SQL，不受这些限制。
pub fn validate_column_type(database_type: DatabaseType, column_type: &str) -> Result<(), String> {
    let t = column_type.trim();
    if t.is_empty() {
        return Err("列类型不能为空".to_string());
    }
    let Some(t) = column_type_outside_quotes(database_type, t) else {
        return Err("列类型包含非法字符".to_string());
    };
    if t.len() > 255 {
        return Err("列类型过长".to_string());
    }
    if t.contains(';')
        || t.contains('`')
        || t.contains('\\')
        || t.contains("--")
        || t.contains("/*")
        || t.contains("*/")
    {
        return Err("列类型包含非法字符".to_string());
    }
    let ok = t.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, ' ' | '(' | ')' | ',' | '.' | '_' | '-' | '+')
    });
    if ok {
        Ok(())
    } else {
        Err("列类型包含非法字符".to_string())
    }
}

/// 校验列 extra 片段（防御深度）：如 `auto_increment`、`ON UPDATE CURRENT_TIMESTAMP`。
/// 允许为空；拒绝分号、反引号、注释符等危险字符。
pub fn validate_column_extra(extra: &str) -> Result<(), String> {
    let e = extra.trim();
    if e.is_empty() {
        return Ok(());
    }
    if e.len() > 128 {
        return Err("列 extra 过长".to_string());
    }
    if e.contains(';')
        || e.contains('`')
        || e.contains('\\')
        || e.contains("--")
        || e.contains("/*")
        || e.contains("*/")
    {
        return Err("列 extra 包含非法字符".to_string());
    }
    let ok = e
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '(' | ')'));
    if ok {
        Ok(())
    } else {
        Err("列 extra 包含非法字符".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_defaults_exclude_words_accepted_by_f64() {
        for number in [
            "1.5", "-3", "+5", "1e5", ".5", "5.", "-1.5E-3", "1e400", "007",
        ] {
            assert!(is_numeric_default(number), "{number}");
        }
        for text in [
            "inf",
            "-inf",
            "+Infinity",
            "INFINITY",
            "nan",
            "NaN",
            "-nan",
            "",
            ".",
            "1a",
            "0x10",
        ] {
            assert!(!is_numeric_default(text), "{text}");
        }
    }

    #[test]
    fn test_esc_id_simple() {
        assert_eq!(esc_id("users"), "`users`");
    }

    #[test]
    fn test_esc_id_with_backtick() {
        assert_eq!(esc_id("my`table"), "`my``table`");
    }

    #[test]
    fn test_esc_id_empty() {
        assert_eq!(esc_id(""), "``");
    }

    #[test]
    fn test_esc_id_multiple_backticks() {
        assert_eq!(esc_id("a`b`c"), "`a``b``c`");
    }

    #[test]
    fn test_esc_str_simple() {
        assert_eq!(esc_str("hello"), "'hello'");
    }

    #[test]
    fn test_strip_export_schema_qualifiers() {
        let ddl = "CREATE TABLE `mydb`.`users` (`id` int)";
        assert_eq!(
            strip_export_schema_qualifiers(ddl, "mydb"),
            "CREATE TABLE `users` (`id` int)"
        );
        assert_eq!(
            strip_export_schema_qualifiers("CREATE TABLE `users` (`id` int)", "mydb"),
            "CREATE TABLE `users` (`id` int)"
        );
    }

    #[test]
    fn test_strip_export_schema_qualifiers_with_backtick_in_name() {
        let schema = "db`x";
        let ddl = format!("VIEW {}.`v` AS SELECT 1", esc_id(schema));
        let stripped = strip_export_schema_qualifiers(&ddl, schema);
        assert_eq!(stripped, "VIEW `v` AS SELECT 1");
    }

    #[test]
    fn strip_export_schema_qualifiers_handles_original_trigger_text() {
        let strip = |ddl: &str| strip_export_schema_qualifiers(ddl, "shop");
        assert_eq!(
            strip(
                "CREATE DEFINER=root@shop.local TRIGGER shop.t BEFORE INSERT ON shop.child FOR EACH ROW \
                 BEGIN\n-- shop.a\n# shop.b\nSET NEW.x = 'it''s \\' shop.c', NEW.y = \"shop.d\"; /* shop.e */ \
                 INSERT INTO shop.log SELECT shop.f(shop.u.id), my_shop.g FROM other.shop, `shop`.u; END"
            ),
            "CREATE DEFINER=root@shop.local TRIGGER t BEFORE INSERT ON child FOR EACH ROW \
             BEGIN\n-- shop.a\n# shop.b\nSET NEW.x = 'it''s \\' shop.c', NEW.y = \"shop.d\"; /* shop.e */ \
             INSERT INTO shop.log SELECT shop.f(u.id), my_shop.g FROM other.shop, u; END",
            "其他库的同名表使 `shop.x` 可能是列引用，只去掉确定的库名"
        );
        assert_eq!(
            strip("CREATE TRIGGER t BEFORE INSERT ON child FOR EACH ROW INSERT INTO shop.log SELECT shop.f(1)"),
            "CREATE TRIGGER t BEFORE INSERT ON child FOR EACH ROW INSERT INTO log SELECT f(1)"
        );
    }

    #[test]
    fn strip_program_schema_qualifiers_follows_sql_mode() {
        let ddl = r#"RETURN (SELECT 'C:\', shop.f("shop"."a""b") FROM "shop"."t", `shop`.`u`)"#;
        assert_eq!(
            strip_program_schema_qualifiers(ddl, "shop", "ANSI_QUOTES,NO_BACKSLASH_ESCAPES"),
            r#"RETURN (SELECT 'C:\', f("a""b") FROM "t", `u`)"#
        );
        // 默认模式下双引号是字符串，反斜杠转义其后的引号。
        assert_eq!(
            strip_program_schema_qualifiers(
                r#"SELECT "shop.a", 'x\' shop.b', shop.f()"#,
                "shop",
                ""
            ),
            r#"SELECT "shop.a", 'x\' shop.b', f()"#
        );
    }

    #[test]
    fn strip_export_schema_qualifiers_keeps_tables_named_like_the_schema() {
        let strip = |ddl: &str| strip_export_schema_qualifiers(ddl, "shop");
        assert_eq!(
            strip(
                "CREATE TRIGGER shop.t BEFORE INSERT ON shop.shop FOR EACH ROW \
                 SET NEW.n = (SELECT shop.n FROM shop JOIN u ON shop.id = u.id)"
            ),
            "CREATE TRIGGER t BEFORE INSERT ON shop FOR EACH ROW \
             SET NEW.n = (SELECT shop.n FROM shop JOIN u ON shop.id = u.id)"
        );
        assert_eq!(
            strip("VIEW `shop`.`v` AS select `shop`.`shop`.`id` AS `id` from `shop`.`shop`"),
            "VIEW `v` AS select `shop`.`id` AS `id` from `shop`"
        );
        assert_eq!(
            strip_export_schema_qualifiers(
                "CREATE TRIGGER new.t BEFORE INSERT ON new.child FOR EACH ROW SET new.id = 1.5",
                "new"
            ),
            "CREATE TRIGGER t BEFORE INSERT ON child FOR EACH ROW SET new.id = 1.5"
        );
        assert_eq!(
            strip_export_schema_qualifiers("SELECT 1.5", "1"),
            "SELECT 1.5"
        );
    }

    #[test]
    fn test_esc_str_with_quote() {
        assert_eq!(esc_str("it's"), "'it''s'");
    }

    #[test]
    fn test_esc_str_empty() {
        assert_eq!(esc_str(""), "''");
    }

    #[test]
    fn test_esc_str_multiple_quotes() {
        assert_eq!(esc_str("a'b'c"), "'a''b''c'");
    }

    #[test]
    fn test_esc_id_preserves_normal_chars() {
        assert_eq!(esc_id("my_table_123"), "`my_table_123`");
    }

    #[test]
    fn test_esc_str_preserves_backslash() {
        assert_eq!(esc_str("path\\to\\file"), "'path\\\\to\\\\file'");
    }

    #[test]
    fn test_esc_str_escapes_backslash_before_double_quote() {
        assert_eq!(esc_str("value\\\"quoted"), "'value\\\\\"quoted'");
    }

    #[test]
    fn test_mysql_dialect_builds_common_sql_fragments() {
        let dialect = crate::db_ws::db::dialect::MySqlDialect;
        assert_eq!(dialect.identifier("my`table"), "`my``table`");
        assert_eq!(dialect.string_literal("it's"), "'it''s'");
        assert_eq!(dialect.table_ref("app`db", "users"), "`app``db`.`users`");
        assert_eq!(
            dialect.count_query("app", "users", " WHERE `name` = 'a'"),
            "SELECT COUNT(*) as cnt FROM `app`.`users` WHERE `name` = 'a'"
        );
    }

    #[test]
    fn test_mysql_dialect_read_only_sql_rules() {
        let dialect = crate::db_ws::db::dialect::MySqlDialect;
        assert!(dialect.sql_editor_allowed_on_read_only_connection("SELECT 1"));
        assert!(dialect
            .sql_editor_allowed_on_read_only_connection("WITH a AS (SELECT 1) SELECT * FROM a"));
        assert!(dialect.sql_editor_allowed_on_read_only_connection("USE app"));
        assert!(!dialect.sql_editor_allowed_on_read_only_connection("UPDATE users SET name = 'x'"));
        assert!(!dialect.sql_editor_allowed_on_read_only_connection("DROP TABLE users"));
    }

    #[test]
    fn test_validate_where_clause_empty() {
        assert!(validate_where_clause("").is_ok());
        assert!(validate_where_clause("  ").is_ok());
    }

    #[test]
    fn test_validate_where_clause_safe() {
        assert!(validate_where_clause("`name` = 'foo'").is_ok());
        assert!(validate_where_clause("`id` > 1 AND `status` = 'active'").is_ok());
        assert!(validate_where_clause("`col` IS NULL").is_ok());
        assert!(validate_where_clause("`col` LIKE '%search%'").is_ok());
    }

    #[test]
    fn where_clause_allows_any_text_inside_string_values() {
        for clause in [
            "`a` = 'x; y'",
            "`a` = 'it''s -- /* ok */'",
            r"`a` = 'C:\\' AND `b` LIKE '% UNION SELECT %'",
            "[a] IN (N'EXECUTE ;', N'中文; ')",
            "\"a\" = 'sleep(1); drop' OR \"b\" = 1",
            r"[path] = 'C:\'",
        ] {
            assert_eq!(validate_where_clause(clause), Ok(()), "{clause}");
        }
        for clause in [
            "`a` = 'x'; DROP TABLE t",
            "`a` = 'x' UNION SELECT 1",
            "`a` = 'x'UNION SELECT 1",
            "`a` = 'x' -- '",
            "`a` = 'x' /* '*/ OR 1=1 -- '",
            // 以下各例中字符串的起止因引擎而异，不能据此跳过检查。
            r"`a` = 'x\'; DROP TABLE t; -- '",
            "\"x'\" = 1; DROP TABLE t; --'",
            "`x'` = 1; DROP TABLE t; --'",
            "[x'] = 1; DROP TABLE t; --'",
            "1 = 1 # '\n; DROP TABLE t; -- '",
            "a = $$'$$; DROP TABLE t; --'",
            "`a` = 'x; DROP TABLE t",
        ] {
            assert!(validate_where_clause(clause).is_err(), "{clause}");
        }
    }

    #[test]
    fn test_validate_where_clause_rejects_semicolon() {
        assert!(validate_where_clause("1=1; DROP TABLE users").is_err());
    }

    #[test]
    fn test_validate_where_clause_rejects_comments() {
        assert!(validate_where_clause("1=1 -- comment").is_err());
        assert!(validate_where_clause("1=1/*comment*/").is_err());
    }

    #[test]
    fn test_validate_where_clause_rejects_union() {
        assert!(validate_where_clause("1=1 UNION SELECT 1").is_err());
    }

    #[test]
    fn test_validate_where_clause_rejects_execute() {
        assert!(validate_where_clause("`id` = 1 EXECUTE cmd").is_err());
        assert!(validate_where_clause("`id` = 1 execute cmd").is_err());
    }

    #[test]
    fn test_validate_where_clause_rejects_load_data() {
        assert!(validate_where_clause("`id` = 1 AND LOAD DATA INFILE '/tmp/x'").is_err());
        assert!(validate_where_clause("load data infile '/tmp/x'").is_err());
    }

    #[test]
    fn test_validate_where_clause_rejects_union_with_whitespace_bypass() {
        // 用制表符/换行分隔 UNION，正规化空白后仍应被拒绝
        assert!(validate_where_clause("1=1 UNION\tSELECT 1").is_err());
        assert!(validate_where_clause("1=1 UNION\nSELECT 1").is_err());
        assert!(validate_where_clause("1=1\tUNION SELECT 1").is_err());
    }

    #[test]
    fn test_validate_sql_input_empty() {
        assert!(validate_sql_input("").is_err());
        assert!(validate_sql_input("   ").is_err());
    }

    #[test]
    fn test_validate_sql_input_length_limit() {
        // 恰好等于上限时应允许
        let ok_sql = "A".repeat(MAX_SQL_LENGTH);
        assert!(validate_sql_input(&ok_sql).is_ok());

        // 超过上限时应拒绝
        let long_sql = "A".repeat(MAX_SQL_LENGTH + 1);
        assert!(validate_sql_input(&long_sql).is_err());
    }

    #[test]
    fn explain_statement_keeps_existing_prefix() {
        for (dialect, prefix) in EXPLAIN_DIALECTS {
            assert_eq!(
                explain_statement(dialect, "SELECT 1", false),
                format!("{prefix} SELECT 1")
            );
            for sql in [
                "explain SELECT 1",
                "EXPLAIN(SELECT 1)",
                "EXPLAIN/* c */SELECT 1",
            ] {
                assert_eq!(explain_statement(dialect, sql, false), sql);
            }
        }
        let postgres = |sql| explain_statement(SqlImportDialect::Postgres, sql, true);
        assert_eq!(postgres("SELECT 1"), "EXPLAIN ANALYZE SELECT 1");
        assert_eq!(postgres("-- c\nSELECT 1"), "EXPLAIN ANALYZE -- c\nSELECT 1");
        assert_eq!(postgres("-- c\nEXPLAIN SELECT 1"), "-- c\nEXPLAIN SELECT 1");
    }

    const EXPLAIN_DIALECTS: [(SqlImportDialect, &str); 4] = [
        (SqlImportDialect::MySql, "EXPLAIN"),
        (SqlImportDialect::Postgres, "EXPLAIN"),
        (SqlImportDialect::ClickHouse, "EXPLAIN"),
        (SqlImportDialect::Sqlite, "EXPLAIN QUERY PLAN"),
    ];

    /// 注释之后是 EXPLAIN 的不再补前缀，是其他语句的照常补上；两种情况都保留原文。
    #[test]
    fn explain_statement_looks_past_leading_comments() {
        use SqlImportDialect::{ClickHouse, MySql, Postgres};
        let check = |dialect, prefix, comment: &str| {
            let explained = format!("{comment}Explain SELECT 1");
            assert_eq!(explain_statement(dialect, &explained, false), explained);
            for statement in ["SELECT 1", "EXPLAINED", "EXPLAIN_x()", "'EXPLAIN'"] {
                let sql = format!("{comment}{statement}");
                assert_eq!(
                    explain_statement(dialect, &sql, false),
                    format!("{prefix} {sql}")
                );
            }
        };
        for (dialect, prefix) in EXPLAIN_DIALECTS {
            for comment in [
                "-- 说明\n",
                "-- EXPLAIN\r\n",
                "/* 说明 */",
                "/* a\n * EXPLAIN */\n\t",
                "-- a\n\n/* b */ -- c\n/**/ ",
            ] {
                check(dialect, prefix, comment);
            }
        }
        for (dialect, comment) in [
            (MySql, "# 说明\n"),
            (MySql, "#说明\n-- b\n"),
            (MySql, "/* a /* b */"),
            (ClickHouse, "# 说明\n"),
            (ClickHouse, "#!说明\n"),
            (ClickHouse, "// 说明\n"),
            (ClickHouse, "/* a /* b */ c */"),
            (Postgres, "/* a /* b */ c */"),
            (Postgres, "/*! c */"),
        ] {
            check(dialect, "EXPLAIN", comment);
        }
    }

    /// 误判为已带 EXPLAIN 会让后面的语句真正执行。
    #[test]
    fn explain_statement_adds_prefix_when_explain_is_not_executed() {
        use SqlImportDialect::{ClickHouse, MySql, Postgres, Sqlite};
        for (dialect, sql) in [
            (MySql, "/*!99999 EXPLAIN */ DELETE FROM t"),
            (MySql, "/*! EXPLAIN */ DELETE FROM t"),
            (MySql, "/*M!999999 EXPLAIN */ DELETE FROM t"),
            (MySql, "-- c\n/*!99999 c */ EXPLAIN SELECT 1"),
            (MySql, "--1 EXPLAIN SELECT 1"),
            (Postgres, "/* /* */ EXPLAIN */ DELETE FROM t"),
            (ClickHouse, "/* /* */ EXPLAIN */ DROP TABLE t"),
            (Postgres, "# c\nEXPLAIN SELECT 1"),
            (Postgres, "/* EXPLAIN SELECT 1"),
            (Postgres, "-- EXPLAIN SELECT 1"),
            (Postgres, "DELETE FROM t -- c\nEXPLAIN"),
        ] {
            assert_eq!(
                explain_statement(dialect, sql, false),
                format!("EXPLAIN {sql}")
            );
        }
        let sql = "/* /* */ DELETE FROM t -- */ EXPLAIN";
        assert_eq!(
            explain_statement(Sqlite, sql, false),
            format!("EXPLAIN QUERY PLAN {sql}")
        );
    }

    #[test]
    fn test_validate_engine_name() {
        assert!(validate_engine_name("InnoDB").is_ok());
        assert!(validate_engine_name("MyISAM").is_ok());
        assert!(validate_engine_name("MEMORY").is_ok());
        assert!(validate_engine_name("").is_err());
        assert!(validate_engine_name("InnoDB; DROP TABLE t").is_err());
        assert!(validate_engine_name("InnoDB`").is_err());
        assert!(validate_engine_name("Inno DB").is_err());
    }

    const ALL_DATABASES: [DatabaseType; 5] = [
        DatabaseType::MySql,
        DatabaseType::Postgres,
        DatabaseType::Sqlite,
        DatabaseType::SqlServer,
        DatabaseType::ClickHouse,
    ];

    #[test]
    fn test_validate_column_type() {
        for database_type in ALL_DATABASES {
            let validate = |column_type| validate_column_type(database_type, column_type);
            assert!(validate("varchar(255)").is_ok());
            assert!(validate("int unsigned").is_ok());
            assert!(validate("decimal(10,2)").is_ok());
            assert!(validate("enum('a','b')").is_ok());
            assert!(validate("bigint unsigned").is_ok());
            assert!(validate("").is_err());
            assert!(validate("int; DROP TABLE t").is_err());
            assert!(validate("int`").is_err());
            assert!(validate("int -- x").is_err());
            assert!(validate("int/*x*/").is_err());
            assert!(validate("varchar(255)中").is_err());
            // 括号外的逗号和多余的右括号会跳出当前列定义。
            assert!(validate("int, DROP COLUMN b").is_err());
            assert!(validate("int) ENGINE Memory AS SELECT (1").is_err());
            assert!(validate("varchar(255").is_err());
        }
    }

    #[test]
    fn column_type_allows_any_text_inside_string_literals() {
        let many = format!("enum({})", vec!["'一个比较长的状态名称'"; 100].join(","));
        for database_type in ALL_DATABASES {
            let validate = |column_type| validate_column_type(database_type, column_type);
            for column_type in [
                "enum('男','女')",
                "set('a;b','`c`','-- d','/* e */')",
                "enum('it''s','')",
                r"enum('a\\','b\\''c','d\n')",
                &many,
            ] {
                assert_eq!(validate(column_type), Ok(()), "{column_type}");
            }
            for column_type in [
                "enum('a",
                "enum('a''",
                r"enum('a\'); DROP TABLE t; -- ')",
                r"enum('a\\\'')",
                "enum('a'); DROP TABLE t",
                "enum('a''b';'c')",
                "enum('a') COMMENT '中' \"",
            ] {
                assert!(validate(column_type).is_err(), "{column_type}");
            }
        }
        assert!(validate_column_type(DatabaseType::MySql, "enum('a') COMMENT \"中\"").is_err());
    }

    #[test]
    fn column_type_allows_postgres_arrays_and_quoted_names_only_for_postgres() {
        for column_type in [
            "text[]",
            "integer[]",
            "integer[3]",
            "integer[3][]",
            "character varying(10)[]",
            "numeric(10,2)[]",
            "timestamp(3) without time zone[]",
            "\"MyEnum\"",
            "\"Status\"[]",
            "public.\"MyEnum\"",
            "\"My Schema\".\"订单状态\"[]",
            // 双引号内除双引号外都是名称的一部分，包括单引号和反斜杠。
            "\"a\"\"b\"",
            "\"it's; -- /* \\\"",
        ] {
            for database_type in ALL_DATABASES {
                assert_eq!(
                    validate_column_type(database_type, column_type).is_ok(),
                    database_type == DatabaseType::Postgres,
                    "{database_type:?} {column_type}"
                );
            }
        }
        for column_type in [
            "\"MyEnum",
            "MyEnum\"",
            "\"a\"\"",
            "\"a\"\"b",
            "\"MyEnum\"; DROP TABLE t",
            "\"MyEnum\" -- x",
            "\"MyEnum\"/*x*/",
            "\"MyEnum\", DROP COLUMN \"b\"",
            "\"MyEnum\") AS SELECT (1",
            "\"a\"中",
            "'\"' ; \"'\"",
            "text[",
            "text]",
            "text[[]]",
            "text[a]",
            "text[-1]",
            "text[1;2]",
            "text['a']",
            "text[(1)]",
            "text[\"a\"]",
            "text[]; DROP TABLE t",
            "Enum8('a' = 1)",
            "$$a$$",
        ] {
            assert!(
                validate_column_type(DatabaseType::Postgres, column_type).is_err(),
                "{column_type}"
            );
        }
    }

    #[test]
    fn column_type_allows_enum_values_only_for_clickhouse() {
        for column_type in [
            "Enum8('a' = 1, 'b' = 2)",
            "Enum16('a;b' = -1, '男'=1000)",
            "Array(Nullable(Enum8('a' = 1)))",
        ] {
            for database_type in ALL_DATABASES {
                assert_eq!(
                    validate_column_type(database_type, column_type).is_ok(),
                    database_type == DatabaseType::ClickHouse,
                    "{database_type:?} {column_type}"
                );
            }
        }
        for column_type in [
            "Enum8('a' = 1",
            "Enum8('a = 1)",
            "Enum8('a' = 1); DROP TABLE t",
            "Enum8('a' = 1) -- x",
            "Enum8('a' = 1 /* x */)",
            "Enum8('a' = 1), b Int32",
            "Int32) ENGINE = Memory AS SELECT (1",
            "Int32 = 1",
            "Array(String)[]",
            "\"String\"",
        ] {
            assert!(
                validate_column_type(DatabaseType::ClickHouse, column_type).is_err(),
                "{column_type}"
            );
        }
    }

    #[test]
    fn test_validate_column_extra() {
        assert!(validate_column_extra("").is_ok());
        assert!(validate_column_extra("auto_increment").is_ok());
        assert!(validate_column_extra("ON UPDATE CURRENT_TIMESTAMP").is_ok());
        assert!(validate_column_extra("auto_increment; DROP TABLE t").is_err());
        assert!(validate_column_extra("x`y").is_err());
        assert!(validate_column_extra("a, ADD COLUMN b INT").is_err());
    }
}
