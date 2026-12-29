use crate::db_ws::db::sql_import::statements::conditional_comment_marker_len;
use crate::db_ws::db::sql_tokens::{sql_tokens, SqlToken, SqlTokenKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MySqlDialect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PostgresDialect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqliteDialect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqlServerDialect;

/// 把 MySQL 或 PostgreSQL 语句拆成词并忽略注释：单词转为大写，字符串和带引号的标识符保留原文，其余逐字符返回。
/// 引号或块注释未闭合时返回 `None`，由调用方按不可判定处理。
///
/// MySQL `/*! */` 与 MariaDB `/*M! */` 的内容是否执行取决于服务器及其版本。这里返回其中的词，并把
/// 开头标记（连同版本号）和结尾的 `*/` 各作为一个词，使调用方不会把注释内外的词当作相邻。
/// 内容被跳过时，如果注释的结束位置或语句的划分会改变，返回 `None`。
fn statement_tokens(sql: &str, postgres: bool) -> Option<Vec<String>> {
    let bytes = sql.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80;
    // 服务器跳过条件注释时不识别引号和行注释，只查找这两个标记。
    let has_comment_mark = |text: &[u8]| text.windows(2).any(|w| w == b"/*" || w == b"*/");
    let mut tokens = Vec::new();
    let mut in_conditional = false;
    // 上一个未加引号的名称的结束位置，紧随其后的 `.` 是分隔符而不是小数点。
    let mut name_end = None;
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        let rest = &bytes[i..];
        let start = i;
        if byte.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // MySQL 的 `--` 后须有空白才是注释，`1--1` 是减负数。
        let line_comment = if postgres {
            rest.starts_with(b"--")
        } else {
            byte == b'#'
                || (rest.starts_with(b"--") && rest.get(2).is_none_or(|b| *b <= b' ' || *b == 0x7f))
        };
        if line_comment {
            i += rest
                .iter()
                .position(|b| *b == b'\n' || (postgres && *b == b'\r'))
                .unwrap_or(rest.len());
            let comment = &bytes[start..i];
            if in_conditional && has_comment_mark(comment) {
                return None;
            }
            // MySQL 的行注释不在单独的回车处结束，但用户可能以为其后的语句会执行。
            if !postgres && comment.trim_ascii_end().contains(&b'\r') {
                return None;
            }
            continue;
        }
        if in_conditional && rest.starts_with(b"*/") {
            in_conditional = false;
            i += 2;
            tokens.push("*/".to_string());
            continue;
        }
        if rest.starts_with(b"/*") {
            // 版本号取 5 位还是 6 位因服务器而异，多出的数字属于内容；这里跳过所有数字，以免遗漏紧随其后的关键字。
            let marker = (!postgres)
                .then(|| conditional_comment_marker_len(&sql[i..]))
                .flatten();
            let Some(len) = marker else {
                i = block_comment_end(bytes, i, postgres)?;
                continue;
            };
            if in_conditional {
                return None;
            }
            in_conditional = true;
            i += len;
            // 版本号末尾的数字可能属于内容，并与后面的小数点或指数组成数字。
            if decimal_end(bytes, i - 1).is_some() {
                return None;
            }
            tokens.push(sql[start..i].to_string());
            continue;
        }

        // MySQL 的 `1.5INTO` 是数字和关键字；`t.1e5into` 中 `.` 之后的则是名称。
        let may_be_decimal = match byte {
            b'.' => name_end != Some(i) && rest.get(1).is_some_and(u8::is_ascii_digit),
            _ => byte.is_ascii_digit() && !bytes[..i].ends_with(b"."),
        };
        if !postgres && may_be_decimal {
            if let Some(end) = decimal_end(bytes, i) {
                i = end;
                tokens.push(sql[start..i].to_string());
                continue;
            }
        }

        // MySQL 的用户变量名可以含 `.`，`@a. INTO` 中的点不是分隔符。
        if !postgres && byte == b'@' && rest.get(1) != Some(&b'@') && !bytes[..i].ends_with(b"@") {
            tokens.push("@".to_string());
            i += 1;
            let name = bytes[i..].iter();
            let length = name
                .take_while(|b| is_word(**b) || matches!(b, b'.' | b'$'))
                .count();
            if length > 0 {
                tokens.push(sql[i..i + length].to_uppercase());
                i += length;
            }
            continue;
        }

        if is_word(byte) {
            // 标识符可以含 `$`，数字不可以，后者紧跟的 `$` 可能是美元引号。
            let dollar = !byte.is_ascii_digit();
            while bytes
                .get(i)
                .is_some_and(|b| is_word(*b) || (dollar && *b == b'$'))
            {
                i += 1;
            }
            // PostgreSQL 只有 E'' 字符串把反斜杠当转义。
            if postgres && sql[start..i].eq_ignore_ascii_case("E") && bytes.get(i) == Some(&b'\'') {
                i = quoted_end(bytes, i, true)?;
                tokens.push(sql[start..i].to_string());
            } else {
                tokens.push(sql[start..i].to_uppercase());
                name_end = Some(i);
            }
            continue;
        }
        i = match byte {
            b'\'' | b'"' => quoted_end(bytes, i, !postgres)?,
            b'`' if !postgres => quoted_end(bytes, i, false)?,
            b'$' if postgres => match dollar_quote_tag(&sql[i..]) {
                Some(tag) => {
                    let body = i + tag.len();
                    body + sql[body..].find(tag)? + tag.len()
                }
                None => i + 1,
            },
            _ => i + 1,
        };
        if in_conditional && (byte == b';' || has_comment_mark(&bytes[start..i])) {
            return None;
        }
        tokens.push(sql[start..i].to_string());
    }
    (!in_conditional).then_some(tokens)
}

/// `start` 处是带小数点或指数的数字时返回其结束位置；整数、十六进制数和以数字开头的名称返回 `None`。
fn decimal_end(bytes: &[u8], start: usize) -> Option<usize> {
    let digits_end = |from: usize| {
        let digits = bytes[from..].iter().take_while(|b| b.is_ascii_digit());
        from + digits.count()
    };
    let mut end = digits_end(start);
    let has_point = bytes.get(end) == Some(&b'.');
    if has_point {
        end = digits_end(end + 1);
    }
    let signed = matches!(bytes.get(end + 1), Some(b'+' | b'-'));
    let exponent = end + 1 + usize::from(signed);
    let has_exponent = matches!(bytes.get(end), Some(b'e' | b'E'))
        && bytes.get(exponent).is_some_and(u8::is_ascii_digit);
    if has_exponent {
        end = digits_end(exponent);
    }
    (has_point || has_exponent).then_some(end)
}

fn quoted_end(bytes: &[u8], start: usize, backslash_escapes: bool) -> Option<usize> {
    let quote = bytes[start];
    let mut i = start + 1;
    loop {
        match *bytes.get(i)? {
            b'\\' if backslash_escapes => i += 2,
            b if b == quote && bytes.get(i + 1) == Some(&quote) => i += 2,
            b if b == quote => return Some(i + 1),
            _ => i += 1,
        }
    }
}

fn block_comment_end(bytes: &[u8], start: usize, nested: bool) -> Option<usize> {
    let mut depth = 1;
    let mut i = start + 2;
    while depth > 0 {
        let rest = bytes.get(i..).filter(|rest| !rest.is_empty())?;
        if rest.starts_with(b"*/") {
            depth -= 1;
            i += 2;
        } else if nested && rest.starts_with(b"/*") {
            depth += 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    Some(i)
}

/// `sql` 以美元引号开头时返回其标记，如 `$$`、`$tag$`；`$1` 这类参数返回 `None`。
fn dollar_quote_tag(sql: &str) -> Option<&str> {
    let end = sql[1..].find('$')? + 1;
    let name = &sql.as_bytes()[1..end];
    let valid = name
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b >= 0x80)
        && !name.first().is_some_and(u8::is_ascii_digit);
    valid.then(|| &sql[..=end])
}

/// 供判断 SQLite 和 SQL Server 语句。两者都接受垂直制表符作空白，`sql_tokens` 则把它当作符号，一并去掉。
fn tokens_without_comments(sql: &str, nested_comments: bool) -> Vec<SqlToken<'_>> {
    sql_tokens(sql, nested_comments)
        .filter(|token| token.kind != SqlTokenKind::Comment && !token.is("\u{b}"))
        .collect()
}

/// 各词以一个空格相连并转为大写，供按文本判断 SQLite 和 SQL Server 语句的开头。
fn upper_text(tokens: &[SqlToken]) -> String {
    tokens
        .iter()
        .map(|token| token.text)
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

/// SQLite 或 SQL Server 语句是否以 WITH 开头，且各个 CTE 之后的主语句是 SELECT。
///
/// 只有 SQLite 支持 RECURSIVE 和 MATERIALIZED；SQL Server 遇到它们会报语法错误，不会执行。
/// 以下两种写法只有 SQL Server 支持，由 `sqlserver` 开启：
/// - `XMLNAMESPACES (...)`：没有 AS，只能是 WITH 后的第一项。
/// - 主查询以括号开头，如 `(SELECT ...) UNION ALL (SELECT ...)`；此时其后的括号都必须配对。
fn with_main_statement_is_select(tokens: &[SqlToken], sqlserver: bool) -> bool {
    /// 跳过已读入的左括号对应的内容，包括右括号。
    fn skip_parentheses<'a>(tokens: &mut impl Iterator<Item = &'a SqlToken<'a>>) -> bool {
        let mut depth = 1;
        for token in tokens {
            if token.is("(") {
                depth += 1;
            } else if token.is(")") {
                depth -= 1;
                if depth == 0 {
                    return true;
                }
            }
        }
        false
    }

    fn parentheses_match<'a>(tokens: &mut impl Iterator<Item = &'a SqlToken<'a>>) -> bool {
        while let Some(token) = tokens.next() {
            if token.is(")") || (token.is("(") && !skip_parentheses(tokens)) {
                return false;
            }
        }
        true
    }

    let mut tokens = tokens.iter().peekable();
    if tokens.next_if(|token| token.is("WITH")).is_none() {
        return false;
    }
    let mut name = tokens.next();
    // 加了引号的 `[XMLNAMESPACES]` 是普通 CTE 名称。
    let mut may_omit_as = sqlserver && name.is_some_and(|token| token.is("XMLNAMESPACES"));
    // SQL Server 的 CTE 可以就叫 recursive，此时其后是 AS 或列名。
    if name.is_some_and(|token| token.is("RECURSIVE")) {
        name = tokens
            .next_if(|token| token.is_name() && !token.is("AS"))
            .or(name);
    }
    loop {
        if !name.is_some_and(SqlToken::is_name) {
            return false;
        }
        let parenthesized = tokens.next_if(|token| token.is("(")).is_some();
        if parenthesized && !skip_parentheses(&mut tokens) {
            return false;
        }
        if tokens.next_if(|token| token.is("AS")).is_some() {
            tokens.next_if(|token| token.is("NOT"));
            tokens.next_if(|token| token.is("MATERIALIZED"));
            if tokens.next_if(|token| token.is("(")).is_none() || !skip_parentheses(&mut tokens) {
                return false;
            }
        } else if !(may_omit_as && parenthesized) {
            return false;
        }
        may_omit_as = false;
        if tokens.next_if(|token| token.is(",")).is_none() {
            let mut main = tokens.clone();
            let mut parenthesized = false;
            while sqlserver && tokens.next_if(|token| token.is("(")).is_some() {
                parenthesized = true;
            }
            return tokens.next().is_some_and(|token| token.is("SELECT"))
                && (!parenthesized || parentheses_match(&mut main));
        }
        name = tokens.next();
    }
}

/// 一次提交的语句会全部执行，因此每一条都必须只读。
fn every_statement(tokens: &[String], is_read_only: impl Fn(&[String]) -> bool) -> bool {
    tokens
        .split(|token| token == ";")
        .filter(|statement| !statement.is_empty())
        .all(is_read_only)
}

/// 语句以查询的关键字开头，前面可以有左括号。
fn starts_with_query(statement: &[String]) -> bool {
    statement
        .iter()
        .find(|token| *token != "(")
        .is_some_and(|token| matches!(token.as_str(), "SELECT" | "WITH" | "TABLE" | "VALUES"))
}

/// 语句是查询，且不含会写入的部分：SELECT INTO、可写 CTE、WITH 之后的 DML 主语句。
///
/// INTO 是保留字，INSERT 和 MERGE 必带 INTO。DELETE、UPDATE 只有在含 WITH 的语句里才可能是写操作；
/// PostgreSQL 允许它们不加引号当列名，无法区分时按写操作处理，加引号后可正常使用。
fn is_read_only_query(statement: &[String], postgres: bool) -> bool {
    let has_with = statement.iter().any(|token| token == "WITH");
    starts_with_query(statement)
        && !statement.iter().enumerate().any(|(i, token)| {
            let before = statement[..i]
                .iter()
                .rev()
                .take(3)
                .map(String::as_str)
                .collect::<Vec<_>>();
            // 这些词之后的 DELETE、UPDATE 只能是名称，不会开始一条语句。
            let may_be_dml =
                has_with && !matches!(before.first(), Some(&("." | "AS" | "SELECT" | ",")));
            let into_is_name = match before[..] {
                // MySQL 的 `@.` 是变量名。
                [".", "@", ..] => false,
                // PostgreSQL 的 `1. INTO` 是数字和关键字；MySQL 的数字已包含小数点。
                [".", name, ..] => !(postgres && name.starts_with(|c: char| c.is_ascii_digit())),
                // 只有 PostgreSQL 允许 `AS into`；`t.as INTO`、`1 AS as INTO` 中的 as 是名称。
                ["AS", previous, ..] => postgres && !matches!(previous, "." | "AS"),
                _ => false,
            };
            match token.as_str() {
                "INTO" if into_is_name => false,
                // MySQL 的 SELECT ... INTO @var 只写会话变量。
                "INTO" => statement.get(i + 1).is_none_or(|next| next != "@"),
                "DELETE" => may_be_dml,
                // SELECT ... FOR [NO KEY] UPDATE
                "UPDATE" => may_be_dml && !matches!(before[..], ["FOR", ..] | ["KEY", "NO", "FOR"]),
                _ => false,
            }
        })
}

impl MySqlDialect {
    pub fn identifier(&self, name: &str) -> String {
        format!("`{}`", name.replace('`', "``"))
    }

    pub fn string_literal(&self, value: &str) -> String {
        format!("'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
    }

    pub fn table_ref(&self, schema: &str, table: &str) -> String {
        format!("{}.{}", self.identifier(schema), self.identifier(table))
    }

    pub fn count_query(&self, schema: &str, table: &str, where_sql: &str) -> String {
        format!(
            "SELECT COUNT(*) as cnt FROM {}{}",
            self.table_ref(schema, table),
            where_sql
        )
    }

    pub fn sql_editor_allowed_on_read_only_connection(&self, sql: &str) -> bool {
        statement_tokens(sql, false).is_some_and(|tokens| {
            !tokens.is_empty() && every_statement(&tokens, |s| self.statement_is_read_only(s))
        })
    }

    /// 先预处理这条语句、再以文本协议或二进制协议执行时，结果是否与直接执行相同。只考虑查询。
    pub fn query_can_be_prepared(&self, sql: &str) -> bool {
        // 驱动把 `:name` 换成参数，而且不了解 sql_mode，可能连字符串里的内容也换掉。
        let has_named_parameter = sql
            .as_bytes()
            .windows(2)
            .any(|pair| pair[0] == b':' && matches!(pair[1], b'a'..=b'z' | b'_'));
        !has_named_parameter
            && statement_tokens(sql, false).is_some_and(|tokens| {
                // MySQL 预处理语句后，@@error_count 会把上一条语句的警告也算作错误。
                starts_with_query(&tokens) && !tokens.iter().any(|token| token == "ERROR_COUNT")
            })
    }

    /// EXPLAIN 及其同义词 DESCRIBE、DESC 不会写入 DML 的目标表，带 ANALYZE 也一样。
    fn statement_is_read_only(&self, statement: &[String]) -> bool {
        matches!(
            statement.first().map(String::as_str),
            Some("SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN" | "USE")
        ) || is_read_only_query(statement, false)
    }
}

pub const MYSQL_DIALECT: MySqlDialect = MySqlDialect;

impl PostgresDialect {
    pub fn identifier(&self, name: &str) -> String {
        format!("\"{}\"", name.replace('"', "\"\""))
    }

    pub fn string_literal(&self, value: &str) -> String {
        format!("'{}'", value.replace('\'', "''"))
    }

    pub fn table_ref(&self, schema: &str, table: &str) -> String {
        format!("{}.{}", self.identifier(schema), self.identifier(table))
    }

    pub fn count_query(&self, schema: &str, table: &str, where_sql: &str) -> String {
        format!(
            "SELECT COUNT(*) as cnt FROM {}{}",
            self.table_ref(schema, table),
            where_sql
        )
    }

    pub fn sql_editor_allowed_on_read_only_connection(&self, sql: &str) -> bool {
        statement_tokens(sql, true).is_some_and(|tokens| {
            !tokens.is_empty() && every_statement(&tokens, |s| self.statement_is_read_only(s))
        })
    }

    fn statement_is_read_only(&self, statement: &[String]) -> bool {
        match statement {
            [keyword, ..] if keyword == "SHOW" => true,
            [keyword, explained @ ..] if keyword == "EXPLAIN" => {
                self.explain_is_read_only(explained)
            }
            _ => is_read_only_query(statement, true),
        }
    }

    /// 带 ANALYZE 的 EXPLAIN 会真正执行语句，此时只放行查询；不带 ANALYZE 的只生成计划，一律放行。
    fn explain_is_read_only(&self, explained: &[String]) -> bool {
        match explained.first().map(String::as_str) {
            Some("ANALYZE" | "ANALYSE") => {
                let verbose = explained.get(1).is_some_and(|token| token == "VERBOSE");
                is_read_only_query(&explained[1 + usize::from(verbose)..], true)
            }
            Some("(") => {
                let Some(close) = explained.iter().position(|token| token == ")") else {
                    return false;
                };
                !self.explain_options_enable_analyze(&explained[1..close])
                    || is_read_only_query(&explained[close + 1..], true)
            }
            _ => true,
        }
    }

    /// 选项名和取值都可以加引号；除明确关闭的取值外一律视为启用。
    fn explain_options_enable_analyze(&self, options: &[String]) -> bool {
        let unquoted = |token: &String| token.trim_matches(['\'', '"']).to_uppercase();
        options
            .split(|token| token == ",")
            .filter(|option| {
                option
                    .first()
                    .is_some_and(|name| matches!(unquoted(name).as_str(), "ANALYZE" | "ANALYSE"))
            })
            .any(|option| match option {
                [_, value] => !matches!(unquoted(value).as_str(), "FALSE" | "OFF" | "0"),
                _ => true,
            })
    }
}

pub const POSTGRES_DIALECT: PostgresDialect = PostgresDialect;

impl SqliteDialect {
    pub fn identifier(&self, name: &str) -> String {
        format!("\"{}\"", name.replace('"', "\"\""))
    }

    pub fn string_literal(&self, value: &str) -> String {
        format!("'{}'", value.replace('\'', "''"))
    }

    pub fn table_ref(&self, schema: &str, table: &str) -> String {
        format!("{}.{}", self.identifier(schema), self.identifier(table))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paginated_select(
        &self,
        columns_sql: &str,
        schema: &str,
        table: &str,
        where_sql: &str,
        order_sql: &str,
        limit: u64,
        offset: u64,
    ) -> String {
        format!(
            "SELECT {} FROM {}{}{} LIMIT {} OFFSET {}",
            columns_sql,
            self.table_ref(schema, table),
            where_sql,
            order_sql,
            limit,
            offset
        )
    }

    pub fn count_query(&self, schema: &str, table: &str, where_sql: &str) -> String {
        format!(
            "SELECT COUNT(*) as cnt FROM {}{}",
            self.table_ref(schema, table),
            where_sql
        )
    }

    pub fn sql_editor_allowed_on_read_only_connection(&self, sql: &str) -> bool {
        let tokens = tokens_without_comments(sql, false);
        if tokens.first().is_some_and(|token| token.is("WITH")) {
            return with_main_statement_is_select(&tokens, false)
                && !self.cte_contains_write(&tokens);
        }
        let upper = upper_text(&tokens);
        upper.starts_with("SELECT")
            || upper.starts_with("EXPLAIN")
            || self.is_readonly_pragma(&upper)
    }

    fn is_readonly_pragma(&self, upper_sql: &str) -> bool {
        let allowed = [
            "PRAGMA DATABASE_LIST",
            "PRAGMA TABLE_LIST",
            "PRAGMA TABLE_INFO",
            "PRAGMA TABLE_XINFO",
            "PRAGMA INDEX_LIST",
            "PRAGMA INDEX_INFO",
            "PRAGMA INDEX_XINFO",
            "PRAGMA FOREIGN_KEY_LIST",
            "PRAGMA QUICK_CHECK",
            "PRAGMA INTEGRITY_CHECK",
        ];
        allowed.iter().any(|prefix| upper_sql.starts_with(prefix))
    }

    /// 任意一层 CTE 的内容以写语句开头。
    fn cte_contains_write(&self, tokens: &[SqlToken]) -> bool {
        tokens.windows(3).any(|window| {
            (window[0].is("AS") || window[0].is("MATERIALIZED"))
                && window[1].is("(")
                && ["INSERT", "UPDATE", "DELETE", "REPLACE"]
                    .iter()
                    .any(|keyword| window[2].is(keyword))
        })
    }
}

pub const SQLITE_DIALECT: SqliteDialect = SqliteDialect;

impl SqlServerDialect {
    pub fn identifier(&self, name: &str) -> String {
        format!("[{}]", name.replace(']', "]]"))
    }

    pub fn string_literal(&self, value: &str) -> String {
        format!("'{}'", value.replace('\'', "''"))
    }

    pub fn table_ref(&self, schema: &str, table: &str) -> String {
        format!("{}.{}", self.identifier(schema), self.identifier(table))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paginated_select(
        &self,
        columns_sql: &str,
        schema: &str,
        table: &str,
        where_sql: &str,
        order_sql: &str,
        limit: u64,
        offset: u64,
    ) -> String {
        let order_sql = if order_sql.trim().is_empty() {
            " ORDER BY (SELECT 0)"
        } else {
            order_sql
        };
        format!(
            "SELECT {} FROM {}{}{} OFFSET {} ROWS FETCH NEXT {} ROWS ONLY",
            columns_sql,
            self.table_ref(schema, table),
            where_sql,
            order_sql,
            offset,
            limit
        )
    }

    pub fn count_query(&self, schema: &str, table: &str, where_sql: &str) -> String {
        format!(
            "SELECT COUNT_BIG(*) as cnt FROM {}{}",
            self.table_ref(schema, table),
            where_sql
        )
    }

    pub fn sql_editor_allowed_on_read_only_connection(&self, sql: &str) -> bool {
        // SQL Server 没有 EXPLAIN 语句：它被当作存储过程调用，报“找不到存储过程”后继续执行
        // 后面的语句，`EXPLAIN DELETE ...` 会真正删除数据。
        let text = self.with_ascii_separators(sql);
        // 单独的回车是否结束行注释无法确定，其后可能是会执行的语句。
        let ambiguous_comment = sql_tokens(&text, true).any(|token| {
            token.kind == SqlTokenKind::Comment
                && token.text.starts_with("--")
                && token.text.trim_end_matches('\r').contains('\r')
        });
        !ambiguous_comment
            && !self.is_explain(&tokens_without_comments(&text, true))
            && self.sql_editor_returns_result_set(sql)
    }

    /// 把 `sql_tokens` 不识别的分隔符换成空格，结果只用于判断语句类型。
    ///
    /// SQL Server 的标识符只能含字母、数字和少数 ASCII 符号，`sql_tokens` 则把非 ASCII 字符都算作单词的一部分，
    /// 会漏掉用全角空格分隔的 `SELECT *　INTO　t2`。反引号在 SQL Server 中不是引号，其中的内容同样要检查。
    fn with_ascii_separators(&self, sql: &str) -> String {
        sql.replace(
            |c: char| c == '`' || !(c.is_ascii() || c.is_alphanumeric()),
            " ",
        )
    }

    fn is_explain(&self, tokens: &[SqlToken]) -> bool {
        tokens
            .iter()
            .find(|token| !token.is(";"))
            .is_some_and(|token| token.is("EXPLAIN"))
    }

    /// 查询是否不会留下会话状态。只读检查允许 SET SHOWPLAN，也不拦截省略分号的 `SELECT 1 BEGIN TRAN`。
    pub fn leaves_session_unchanged(&self, sql: &str) -> bool {
        self.sql_editor_allowed_on_read_only_connection(sql)
            && !self.contains_keyword(sql, &["SET", "USE", "BEGIN"])
    }

    fn contains_keyword(&self, sql: &str, keywords: &[&str]) -> bool {
        let text = self.with_ascii_separators(sql);
        let tokens = tokens_without_comments(&text, true);
        (0..tokens.len()).any(|i| self.is_keyword_at(&tokens, i, keywords))
    }

    /// 第 `i` 个词是否为未加引号的关键字。
    ///
    /// 数字和金额之后可以紧跟关键字，`SELECT 1INTO t` 等于 `SELECT 1 INTO t`，因此还要看这类词的结尾。
    fn is_keyword_at(&self, tokens: &[SqlToken], i: usize, keywords: &[&str]) -> bool {
        let is_literal = |token: &SqlToken| {
            token.kind == SqlTokenKind::Word
                && !token
                    .text
                    .starts_with(|c: char| c.is_alphabetic() || matches!(c, '_' | '#' | '@'))
        };
        let token = &tokens[i];
        // `1.e5` 会拆成 `1`、`.`、`e5`。
        let after_literal =
            is_literal(token) || (i >= 2 && tokens[i - 1].is(".") && is_literal(&tokens[i - 2]));
        token.kind == SqlTokenKind::Word
            && keywords.iter().any(|keyword| {
                let text = token.text.to_ascii_uppercase();
                // ADD 全由十六进制数字组成，`0xADD` 整个是二进制常量。
                let hexadecimal = *keyword == "ADD" && text.starts_with("0X");
                text == *keyword || (after_literal && !hexadecimal && text.ends_with(keyword))
            })
    }

    /// 第 `i` 个词是否开始一条须结合前后的词才能识别的写语句。
    ///
    /// CONVERSATION、SEND、RECEIVE、MOVE、LOG 不是保留字，可以不加引号作名称。SEND、RECEIVE、MOVE 不能
    /// 直接跟在查询后面，但在 BEGIN、IF、ELSE、WHILE 和标签之后不需要分号，RECEIVE 还能放在 WAITFOR 的括号里。
    fn is_contextual_write_at(&self, tokens: &[SqlToken], i: usize) -> bool {
        // 名称后面可以出现、语句的参数不能以其开头的词。
        const AFTER_NAME: &[&str] = &[
            ",",
            ")",
            ";",
            "FROM",
            "WHERE",
            "ORDER",
            "FOR",
            "OPTION",
            "UNION",
            "EXCEPT",
            "INTERSECT",
            "SELECT",
        ];
        let is = |i: usize, words: &[&str]| {
            tokens
                .get(i)
                .is_some_and(|token| words.iter().any(|word| token.is(word)))
        };
        let has_argument = |i: usize| i < tokens.len() && !is(i, AFTER_NAME);
        let follows = |keywords: &[&str]| (0..i).any(|j| self.is_keyword_at(tokens, j, keywords));
        let nested =
            || follows(&["BEGIN", "IF", "WHILE", "WAITFOR"]) || (0..i).any(|j| tokens[j].is(":"));
        let starts = |keyword| self.is_keyword_at(tokens, i, &[keyword]);

        // `CASE ... END conversation` 中的 conversation 是别名。
        (starts("END") && is(i + 1, &["CONVERSATION"]) && has_argument(i + 2))
            || (starts("BEGIN") && is(i + 1, &["DIALOG", "CONVERSATION"]))
            || (starts("SEND") && is(i + 1, &["ON"]) && is(i + 2, &["CONVERSATION"]) && nested())
            || (starts("MOVE") && is(i + 1, &["CONVERSATION"]) && has_argument(i + 2) && nested())
            || (starts("RECEIVE") && has_argument(i + 1) && nested())
            // RAISERROR ... WITH LOG 写入服务器错误日志。
            || (i > 0 && starts("LOG") && is(i - 1, &["WITH", ","]) && follows(&["RAISERROR"]))
    }

    /// T-SQL 语句之间可以不写分号，`SELECT 1 DELETE FROM t` 是两条语句，因此检查整个批处理。
    /// 下列关键字都是保留字，未加引号出现即为语句，其中 TRIGGER 用来识别 ENABLE/DISABLE TRIGGER。
    /// 其余写语句由 `is_contextual_write_at` 识别；分号之后则只允许以查询、DECLARE 和 SET 开头。
    pub fn batch_contains_write(&self, sql: &str) -> bool {
        const WRITE_KEYWORDS: &[&str] = &[
            "INSERT",
            "UPDATE",
            "DELETE",
            "MERGE",
            "INTO",
            "TRUNCATE",
            "CREATE",
            "ALTER",
            "DROP",
            "EXEC",
            "EXECUTE",
            "GRANT",
            "REVOKE",
            "DENY",
            "BACKUP",
            "RESTORE",
            "DBCC",
            "KILL",
            "SHUTDOWN",
            "RECONFIGURE",
            "WRITETEXT",
            "UPDATETEXT",
            "ADD",
            "TRIGGER",
            "CHECKPOINT",
            "SETUSER",
            "REVERT",
        ];
        let text = self.with_ascii_separators(sql);
        let tokens = tokens_without_comments(&text, true);
        let mut statement_start = true;
        for (i, token) in tokens.iter().enumerate() {
            if token.is(";") {
                statement_start = true;
                continue;
            }
            let starts_statement = std::mem::take(&mut statement_start);
            if starts_statement
                && !["SELECT", "WITH", "(", "DECLARE", "SET"]
                    .iter()
                    .any(|keyword| token.is(keyword))
            {
                return true;
            }
            // MERGE JOIN、MERGE UNION 是查询提示。
            let hint = token.is("MERGE")
                && tokens
                    .get(i + 1)
                    .is_some_and(|next| next.is("JOIN") || next.is("UNION"));
            if (!hint && self.is_keyword_at(&tokens, i, WRITE_KEYWORDS))
                || self.is_contextual_write_at(&tokens, i)
            {
                return true;
            }
        }
        false
    }

    /// 批处理是否为不写入数据的查询。EXPLAIN 只看开头，只读连接须另行拦截。
    pub fn sql_editor_returns_result_set(&self, sql: &str) -> bool {
        let text = self.with_ascii_separators(sql);
        let tokens = tokens_without_comments(&text, true);
        if self.is_explain(&tokens) {
            return true;
        }
        let start = tokens.iter().take_while(|token| token.is(";")).count();
        let statement = &tokens[start..];
        // 查询可以放在括号里，但括号里不能使用 WITH。
        let is_query = statement
            .iter()
            .find(|token| !token.is("("))
            .is_some_and(|token| token.is("SELECT"))
            || with_main_statement_is_select(statement, true)
            || self.showplan_statement_is_readonly(&upper_text(statement));
        is_query && !self.batch_contains_write(sql)
    }

    fn showplan_statement_is_readonly(&self, upper_sql: &str) -> bool {
        let statements = upper_sql
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        if statements.len() < 3 {
            return false;
        }

        let first = statements.first().copied().unwrap_or_default();
        let last = statements.last().copied().unwrap_or_default();
        let showplan_text = first == "SET SHOWPLAN_TEXT ON" && last == "SET SHOWPLAN_TEXT OFF";
        let showplan_xml = first == "SET SHOWPLAN_XML ON" && last == "SET SHOWPLAN_XML OFF";
        if !showplan_text && !showplan_xml {
            return false;
        }

        let inner = statements[1..statements.len() - 1].join("; ");
        self.sql_editor_returns_result_set(&inner)
    }
}

pub const SQLSERVER_DIALECT: SqlServerDialect = SqlServerDialect;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysql_prepares_only_queries_unaffected_by_it() {
        for sql in [
            "SELECT f FROM t",
            "-- 注释\n(select f from t)",
            "WITH c AS (SELECT 1) SELECT * FROM c",
            "TABLE t",
            "SELECT f, '10:20', DATE_FORMAT(d, '%H:%i'), @n := 1 FROM t",
        ] {
            assert!(MYSQL_DIALECT.query_can_be_prepared(sql), "{sql}");
        }
        for sql in [
            "",
            "SHOW TABLES",
            "CALL p()",
            "UPDATE t SET f = 1",
            "EXPLAIN SELECT f FROM t",
            "/*!50000 SELECT f FROM t */",
            "/*!50000SELECT f FROM t */",
            "SELECT @@/*!50000ERROR_COUNT */",
            "SELECT 1 /*!99999 ' */, @@error_count -- '",
            "SELECT 1 -- c\r'\n, @@error_count -- '",
            "SELECT f FROM t WHERE id = :id",
            r"SELECT f, '\', ':a' FROM t",
            "SELECT @@session.Error_Count",
        ] {
            assert!(!MYSQL_DIALECT.query_can_be_prepared(sql), "{sql}");
        }
    }

    #[test]
    fn postgres_identifier_uses_double_quotes_and_escapes_quotes() {
        assert_eq!(POSTGRES_DIALECT.identifier("user"), "\"user\"");
        assert_eq!(POSTGRES_DIALECT.identifier("a\"b"), "\"a\"\"b\"");
    }

    #[test]
    fn postgres_string_literal_escapes_single_quotes_without_backslash_rules() {
        assert_eq!(POSTGRES_DIALECT.string_literal("it's"), "'it''s'");
        assert_eq!(POSTGRES_DIALECT.string_literal(r"a\b"), r"'a\b'");
    }

    #[test]
    fn postgres_table_ref_uses_schema_and_table() {
        assert_eq!(
            POSTGRES_DIALECT.table_ref("public", "users"),
            "\"public\".\"users\""
        );
    }

    #[test]
    fn postgres_count_query_counts_schema_table_with_where() {
        assert_eq!(
            POSTGRES_DIALECT.count_query("sales", "orders", " WHERE status = 'paid'"),
            "SELECT COUNT(*) as cnt FROM \"sales\".\"orders\" WHERE status = 'paid'"
        );
    }

    #[test]
    fn sqlite_identifier_uses_double_quotes_and_escapes_quotes() {
        assert_eq!(SQLITE_DIALECT.identifier("user"), "\"user\"");
        assert_eq!(SQLITE_DIALECT.identifier("a\"b"), "\"a\"\"b\"");
    }

    #[test]
    fn sqlite_table_ref_uses_schema_and_table() {
        assert_eq!(
            SQLITE_DIALECT.table_ref("main", "users"),
            "\"main\".\"users\""
        );
    }

    #[test]
    fn sqlite_paginated_select_uses_limit_offset() {
        assert_eq!(
            SQLITE_DIALECT.paginated_select(
                "\"id\", \"name\"",
                "main",
                "users",
                " WHERE \"active\" = 1",
                " ORDER BY \"id\" DESC",
                20,
                40,
            ),
            "SELECT \"id\", \"name\" FROM \"main\".\"users\" WHERE \"active\" = 1 ORDER BY \"id\" DESC LIMIT 20 OFFSET 40"
        );
    }

    #[test]
    fn sqlite_count_query_counts_schema_table_with_where() {
        assert_eq!(
            SQLITE_DIALECT.count_query("main", "users", " WHERE \"name\" = 'Alice'"),
            "SELECT COUNT(*) as cnt FROM \"main\".\"users\" WHERE \"name\" = 'Alice'"
        );
    }

    #[test]
    fn sqlite_read_only_sql_editor_allows_safe_read_statements_only() {
        assert!(SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection("SELECT 1"));
        assert!(SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection("EXPLAIN SELECT 1"));
        assert!(
            SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection("PRAGMA table_info(users)")
        );

        assert!(
            !SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection("PRAGMA journal_mode=WAL")
        );
        assert!(!SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection("ATTACH 'x' AS aux"));
        assert!(!SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection("VACUUM"));
        assert!(!SQLITE_DIALECT
            .sql_editor_allowed_on_read_only_connection("INSERT INTO users VALUES (1)"));
        assert!(!SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(
            "WITH x AS (SELECT 1) INSERT INTO users SELECT * FROM x"
        ));
    }

    #[test]
    fn postgres_read_only_sql_editor_allows_query_result_statements_only() {
        assert!(POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection("SELECT 1"));
        assert!(POSTGRES_DIALECT
            .sql_editor_allowed_on_read_only_connection("WITH x AS (SELECT 1) SELECT * FROM x"));
        assert!(POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection("EXPLAIN SELECT 1"));
        assert!(POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection("SHOW search_path"));
        assert!(!POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection("USE mydb"));
        assert!(!POSTGRES_DIALECT
            .sql_editor_allowed_on_read_only_connection("INSERT INTO t VALUES (1)"));
        assert!(
            !POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(
                "WITH changed AS (UPDATE users SET name = 'x' RETURNING id) SELECT * FROM changed"
            )
        );
    }

    #[test]
    fn postgres_read_only_explain_allows_plans_and_analyzed_queries() {
        for sql in [
            "EXPLAIN DELETE FROM t",
            "explain delete from t;",
            "EXPLAIN VERBOSE UPDATE t SET a = 1",
            "EXPLAIN (VERBOSE, FORMAT JSON) INSERT INTO t VALUES (1)",
            "EXPLAIN (ANALYZE false) DELETE FROM t",
            "EXPLAIN (ANALYZE OFF, VERBOSE) DELETE FROM t",
            "EXPLAIN (ANALYZE 0) DELETE FROM t",
            "EXPLAIN (ANALYZE 'off') DELETE FROM t",
            "EXPLAIN ANALYZE SELECT 1",
            "EXPLAIN ANALYZE VERBOSE SELECT * FROM t;",
            "EXPLAIN (ANALYZE, BUFFERS) SELECT * FROM t",
            "EXPLAIN(ANALYZE)SELECT * FROM t",
            "EXPLAIN ANALYZE (SELECT 1) UNION (SELECT 2)",
            "EXPLAIN (SELECT count(*) FROM t)",
            "EXPLAIN ANALYZE TABLE t",
            "EXPLAIN ANALYZE VALUES (1)",
            "EXPLAIN ANALYZE WITH x AS (SELECT 1) SELECT * FROM x",
            "EXPLAIN ANALYZE SELECT * FROM t FOR UPDATE",
            "EXPLAIN ANALYZE SELECT * FROM t FOR NO KEY UPDATE",
            // 字符串、带引号的标识符、注释和列名中的写关键字与分号不是写操作。
            "EXPLAIN ANALYZE SELECT * FROM t WHERE a = 'x; delete from t'",
            r"EXPLAIN ANALYZE SELECT E'it\'s; delete', $$; delete $$, $q$ $$ update $q$",
            "EXPLAIN ANALYZE SELECT \"update\", t.delete, 1 AS insert FROM t",
            "EXPLAIN ANALYZE /* a /* delete */ ; */ SELECT 1 -- ; update",
            "EXPLAIN ANALYZE SELECT deleted_at FROM updates WHERE id = $1",
        ] {
            assert!(
                POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
    }

    #[test]
    fn postgres_read_only_explain_rejects_statements_that_write() {
        for sql in [
            "EXPLAIN ANALYZE DELETE FROM t",
            "explain\nanalyze\ndelete from t",
            "EXPLAIN ANALYSE UPDATE t SET a = 1",
            "EXPLAIN ANALYZE VERBOSE INSERT INTO t VALUES (1)",
            "EXPLAIN/**/ANALYZE/**/DELETE FROM t",
            "EXPLAIN (ANALYZE, BUFFERS) DELETE FROM t",
            "EXPLAIN (BUFFERS, ANALYZE true) DELETE FROM t",
            "EXPLAIN(ANALYSE on)DELETE FROM t",
            "EXPLAIN (\"analyze\") DELETE FROM t",
            "EXPLAIN (ANALYZE false, ANALYZE) DELETE FROM t",
            "EXPLAIN ANALYZE MERGE INTO t USING s ON true WHEN MATCHED THEN DELETE",
            "EXPLAIN ANALYZE WITH x AS (DELETE FROM t RETURNING *) SELECT * FROM x",
            "EXPLAIN ANALYZE WITH x AS (SELECT 1) DELETE FROM t",
            "EXPLAIN ANALYZE SELECT * INTO t2 FROM t",
            "EXPLAIN ANALYZE CREATE TABLE t2 AS SELECT 1",
            "EXPLAIN ANALYZE EXECUTE stmt",
            // 后续语句会随同一次提交执行，即使 EXPLAIN 本身只读。
            "EXPLAIN SELECT 1; DELETE FROM t",
            "EXPLAIN DELETE FROM t; DELETE FROM t",
            r"EXPLAIN SELECT '\'; DELETE FROM t",
            "EXPLAIN SELECT a # 1 FROM t; DELETE FROM t",
            "EXPLAIN SELECT a[b[1]]; DELETE FROM t",
            // 无法判定时拒绝。
            "EXPLAIN SELECT 'unterminated",
            "EXPLAIN /* unterminated",
            "EXPLAIN (ANALYZE",
        ] {
            assert!(
                !POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }

    #[test]
    fn postgres_read_only_queries_reject_embedded_writes() {
        for sql in [
            "SELECT update, delete FROM t WHERE delete = 1 ORDER BY update",
            "SELECT 'delete; into' AS into, t.into, \"into\" FROM t",
            "SELECT 1; SELECT 2;",
            "SELECT * FROM t FOR UPDATE",
            "WITH x AS (SELECT 1) SELECT * FROM x FOR NO KEY UPDATE",
            "WITH x AS (SELECT update, t.delete FROM t) SELECT 1 AS delete FROM x",
            "TABLE t",
            "VALUES (1)",
        ] {
            assert!(
                POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
        for sql in [
            "WITH x AS (SELECT 1) DELETE FROM t",
            "WITH x AS (SELECT 1) UPDATE t SET a = 1",
            "WITH x AS (SELECT 1) INSERT INTO t SELECT * FROM x",
            "WITH x AS (SELECT 1) MERGE INTO t USING x ON true WHEN MATCHED THEN DELETE",
            "WITH x AS(DELETE FROM t RETURNING *) SELECT * FROM x",
            "WITH x AS (/**/ DELETE FROM t RETURNING *) SELECT * FROM x",
            "WITH x AS (WITH y AS (SELECT 1) DELETE FROM t RETURNING *) SELECT * FROM x",
            "WITH RECURSIVE x AS (SELECT 1 a) SEARCH DEPTH FIRST BY a SET o DELETE FROM t",
            "SELECT * INTO t2 FROM t",
            "SELECT 1 INTO TEMP t2",
            "SELECT INTO t2 FROM t",
            "SELECT 1; DELETE FROM t",
            "SHOW search_path; DROP TABLE t",
        ] {
            assert!(
                !POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }

    #[test]
    fn mysql_read_only_queries_reject_embedded_writes() {
        for sql in [
            "SELECT INSERT('abc', 1, 1, 'x'), REPLACE('a', 'b', 'c')",
            "SELECT 'a; delete' FROM t FOR UPDATE",
            "SELECT id INTO @id FROM t",
            "SELECT 1; SHOW TABLES;",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "TABLE t",
            "SHOW CREATE TABLE t",
            "USE app;",
            "-- 说明\nSELECT 1",
            "# 说明\n/* 说明 */ SHOW TABLES",
            "(SELECT 1) UNION (SELECT 2)",
        ] {
            assert!(
                MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
        for sql in [
            "WITH x AS (SELECT 1) DELETE FROM t",
            "WITH x AS (SELECT 1) DELETE t FROM t JOIN x",
            "WITH x AS (SELECT 1) UPDATE (t) SET a = 1",
            "SELECT * FROM t INTO OUTFILE '/tmp/x'",
            "TABLE t INTO DUMPFILE '/tmp/x'",
            "SELECT 1; DELETE FROM t",
            "SELECT 1 /*! INTO OUTFILE '/tmp/x' */",
            "SHOW TABLES; DROP TABLE t",
            "USE app; DELETE FROM t",
            "-- 说明\nDELETE FROM t",
            "/* 说明 */ CALL p()",
            "/*! DELETE FROM t */",
            "(SELECT 1); DROP TABLE t",
            "-- 只有注释",
        ] {
            assert!(
                !MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }

    /// 条件注释是否执行取决于服务器及其版本，两种情况都不能写入。
    #[test]
    fn mysql_read_only_checks_conditional_comments_both_ways() {
        for sql in [
            "SELECT /*!40001 SQL_NO_CACHE */ * FROM t",
            "SELECT /*!40001SQL_NO_CACHE */ * FROM t",
            "SELECT /*!SQL_NO_CACHE*/ * FROM t",
            "SELECT /*M!100100 SQL_NO_CACHE */ * FROM t",
            "SELECT /*!50000 a /* INTO */ , 'INTO', */ b FROM t",
            "SELECT 7 /*!50000INTO @v*/",
            "SELECT 1 /* INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /* 50000INTO */ -- /*!50000INTO",
            "SELECT '/*!50000INTO OUTFILE*/', `/*!50000INTO` FROM t",
            "SELECT 1 /*!50000 + 1 */; SELECT 2",
        ] {
            assert!(
                MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
        for sql in [
            // 版本号之后可以没有空格，位数因服务器而异。
            "SELECT 1 /*!50000 INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /*!50000INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /*!INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /*!080000INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /*!100100INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /*M!INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /*M!100100INTO OUTFILE '/tmp/x' */",
            "SELECT /*!500001 INTO OUTFILE '/tmp/x' */",
            "WITH x AS (SELECT 1) /*!50000DELETE FROM t */",
            // 内容被跳过后，后面的语句才是主语句。
            "/*!99999 SELECT 1 */ DELETE FROM t",
            "/*!99999 EXPLAIN */ DELETE FROM t",
            "(/*!99999 SELECT 1) */ DELETE FROM t",
            "SELECT 1; /*!99999 SELECT 1 */ DELETE FROM t",
            "WITH x AS (SELECT 1) /*!99999 SELECT 1; SELECT 2 */ DELETE FROM t",
            // 注释前后的词在内容被跳过时才相邻，或因此不相邻。
            "SELECT 1 /*!99999 AS */ INTO OUTFILE '/tmp/x'",
            "SELECT 1 INTO /*!99999 @v */ OUTFILE '/tmp/x'",
            "SELECT 1 /*!50000 INTO */ /*!99999 @v */ OUTFILE '/tmp/x'",
            // 被跳过的内容不区分引号和行注释，遇到 `*/` 就结束，遇到 `/*` 则多嵌套一层。
            "SELECT 1 /*!99999 '*/ INTO OUTFILE '/tmp/x' -- '",
            "SELECT 1 /*!99999 `*/ INTO OUTFILE '/tmp/x' -- `",
            "SELECT 1 /*!99999 -- */ INTO OUTFILE '/tmp/x'",
            "SELECT 1 /*!99999 # */ INTO OUTFILE '/tmp/x'",
            "WITH x AS (SELECT 1) /*!99999 '/*' */ SELECT 1; SELECT 2 */ DELETE FROM t",
            // 内容里的普通注释和嵌套的条件注释不影响其后的内容执行。
            "SELECT 1 /*!50000 /* c */ INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /*!50000 /*!99999 c */ INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /*!50000 + 1 */ INTO OUTFILE '/tmp/x'",
            "SELECT 1 /*!50000 + 1",
        ] {
            assert!(
                !MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }

    /// 带小数点或指数的数字到此为止，紧跟的词另算；以数字开头的名称是一个词。
    #[test]
    fn mysql_read_only_separates_numbers_from_following_words() {
        for sql in [
            "SELECT 1.5, .5, 1., 1e5, 1E+5, 1.5e-1, 0x1F, 0b1 FROM t",
            "SELECT 1.5a, 1e5 AS b, 1-.5 FROM t WHERE a>.5",
            "SELECT 1into, t.1into, t.1e5into, d.1.into, 2024_t.5 FROM d.1",
            "SELECT * FROM 2024_logs WHERE 1a = 1.5",
            "SELECT 1.5INTO @v",
            "WITH 1e AS (SELECT 1.5) SELECT * FROM 1e",
        ] {
            assert!(
                MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
        for sql in [
            "SELECT 1.5INTO OUTFILE '/tmp/x'",
            "SELECT 1.INTO OUTFILE '/tmp/x'",
            "SELECT .5INTO OUTFILE '/tmp/x'",
            "SELECT 1e5INTO OUTFILE '/tmp/x'",
            "SELECT 1e+5INTO OUTFILE '/tmp/x'",
            "SELECT 1.5E-1INTO OUTFILE '/tmp/x'",
            "SELECT 1.e1INTO OUTFILE '/tmp/x'",
            "SELECT a+.5INTO OUTFILE '/tmp/x' FROM t",
            "SELECT 0x1F INTO OUTFILE '/tmp/x'",
            // 版本号后的数字可能属于内容。
            "SELECT 1+/*!50000.5INTO OUTFILE '/tmp/x' */",
            "SELECT /*!5000.INTO OUTFILE '/tmp/x' */",
            "SELECT /*!500001.INTO OUTFILE '/tmp/x' */",
            "SELECT /*!500001e1INTO OUTFILE '/tmp/x' */",
            "SELECT 1./*!50000INTO OUTFILE '/tmp/x' */",
        ] {
            assert!(
                !MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }

    /// MySQL 的行注释只在换行符结束。只用回车换行的脚本会被服务器当成一整行，一律拒绝。
    #[test]
    fn mysql_read_only_line_comments_do_not_end_at_carriage_return() {
        for sql in [
            "-- 说明\r\nSELECT 1 -- a\r\n, 2 # b\r\n",
            "--\r\nSELECT 1",
            "#\r\nSELECT 1 # c\r",
            "SELECT 1,\r2",
        ] {
            assert!(
                MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql:?} should be allowed on read-only connections"
            );
        }
        for sql in [
            "SELECT 1 -- c\r'\nINTO OUTFILE '/tmp/x' -- '",
            "SELECT 1 # c\r'\nINTO OUTFILE '/tmp/x' -- '",
            "SELECT 1 --\r'\nINTO OUTFILE '/tmp/x' -- '",
            "SELECT 1 -- c\r/*\n; DELETE FROM t -- */",
            "SELECT 1 -- c\r\nINTO OUTFILE '/tmp/x'",
            "SELECT 1 -- c\rINTO OUTFILE '/tmp/x'",
            "-- c\rDELETE FROM t",
            "-- c\rSELECT 1",
        ] {
            assert!(
                !MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql:?} should be rejected on read-only connections"
            );
        }
        // PostgreSQL 的行注释在回车处也会结束。
        assert!(POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection("-- c\rSELECT 1"));
        assert!(!POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection("-- c\rDELETE FROM t"));
    }

    /// `AS` 和 `.` 之后的 INTO 只有在它们是关键字和分隔符时才是名称。
    #[test]
    fn read_only_checks_into_after_names_ending_with_as_or_dot() {
        for sql in [
            "SELECT t.into, `t`.INTO, t.as, @a.b FROM t",
            "SELECT @as, @a. AS b INTO @v",
            "SELECT @a.into",
        ] {
            assert!(
                MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
        for sql in [
            "SELECT t.as INTO OUTFILE '/tmp/x' FROM t",
            "SELECT @as INTO OUTFILE '/tmp/x'",
            "SELECT 1 $as INTO OUTFILE '/tmp/x'",
            // 用户变量名可以含 `.`。
            "SELECT @a. INTO OUTFILE '/tmp/x'",
            "SELECT @. INTO OUTFILE '/tmp/x'",
            "SELECT @a.as INTO OUTFILE '/tmp/x'",
        ] {
            assert!(
                !MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
        for sql in [
            "SELECT 1 AS into, t.into, t. into FROM t",
            "SELECT 1.5 AS into",
            "SELECT t.as, 1 AS as FROM t",
        ] {
            assert!(
                POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
        for sql in [
            "SELECT t.as INTO t2 FROM t",
            "SELECT 1 AS as INTO t2",
            // `1.` 是数字。
            "SELECT 1. INTO t2",
            "EXPLAIN ANALYZE SELECT t.as INTO t2 FROM t",
        ] {
            assert!(
                !POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }

    #[test]
    fn sqlserver_read_only_batches_reject_embedded_writes() {
        for sql in [
            "SELECT 1; SELECT 2",
            "SELECT 1 SELECT 2",
            ";WITH x AS (SELECT 1 AS id) SELECT * FROM x",
            "SELECT 1; DECLARE @id int; SET @id = 1; SELECT @id",
            "SELECT 'delete', [update], \"drop\", @insert FROM [a]]; delete] -- drop",
            "SELECT * FROM a INNER MERGE JOIN b ON a.id = b.id OPTION (MERGE JOIN, USE HINT('X'))",
        ] {
            assert!(
                SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
        for sql in [
            "SELECT 1; DELETE FROM t",
            "SELECT 1 DELETE FROM t",
            "SELECT 1\nEXEC sp_rename 'a', 'b'",
            "SELECT 1 /* a /* b */ */ drop table t",
            "WITH x AS (SELECT 1 AS id) SELECT * FROM x UPDATE t SET a = 1",
            "SELECT *INTO t2 FROM t",
            "SELECT 1; DISABLE TRIGGER tr ON t",
            "SELECT 1; sp_rename 'a', 'b'",
        ] {
            assert!(
                !SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }

    /// 均在 SQL Server 2022 上确认：查询之后不写分号也会执行。
    #[test]
    fn sqlserver_read_only_rejects_writes_without_separator() {
        for sql in [
            "SELECT 1 ADD SENSITIVITY CLASSIFICATION TO dbo.t.a WITH (LABEL = 'x')",
            "SELECT 1ADD SENSITIVITY CLASSIFICATION TO dbo.t.a WITH (LABEL = 'x')",
            "SELECT 1.ADD SENSITIVITY CLASSIFICATION TO dbo.t.a WITH (LABEL = 'x')",
            "SELECT 1.e5ADD SENSITIVITY CLASSIFICATION TO dbo.t.a WITH (LABEL = 'x')",
            "SELECT 0xADD ADD SIGNATURE TO p BY CERTIFICATE c",
            "SELECT 1 a ADD COUNTER SIGNATURE TO p BY CERTIFICATE c",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c) ADD SIGNATURE TO p BY CERTIFICATE c",
            "SELECT 1 CHECKPOINT",
            "SELECT 1 SETUSER 'u'",
            "SELECT 1 REVERT",
            "SELECT 1 a RAISERROR('x', 1, 1) WITH LOG",
            "SELECT 1 a RAISERROR('x', 1, 1) WITH NOWAIT, log SELECT 2",
            // 会话句柄可以是任意常量表达式。
            "SELECT 1 a END CONVERSATION @h",
            "SELECT 1 a END /* c */ conversation -- c\n@h WITH CLEANUP",
            "SELECT 1 a　END　CONVERSATION　@h",
            "SELECT 1 a END CONVERSATION '00000000-0000-0000-0000-000000000000'",
            "SELECT 1 a END CONVERSATION N'00000000-0000-0000-0000-000000000000'",
            "SELECT 1 a END CONVERSATION (@h)",
            "SELECT 1 a END CONVERSATION CAST(@h AS uniqueidentifier)",
            "SELECT 1e5END CONVERSATION @h",
            "SELECT $1END CONVERSATION @h",
            "SELECT CASE WHEN 1 = 1 THEN 1 END conversation END CONVERSATION @h",
            // `a‿case` 是一个标识符，不是 CASE 表达式的开头。
            "SELECT 1 a‿case END CONVERSATION @h",
            "SELECT 1 a BEGIN DIALOG @h FROM SERVICE s TO SERVICE 's'",
            "SELECT 1BEGIN DIALOG CONVERSATION @h FROM SERVICE s TO SERVICE 's'",
            "SELECT 1 a BEGIN CONVERSATION TIMER (@h) TIMEOUT = 5",
            // 以下语句的首个词不是保留字，只能跟在流程控制之后。
            "SELECT 1 a BEGIN SEND ON CONVERSATION @h ('m') END",
            "SELECT 1 a IF 1 = 1SEND ON CONVERSATION (@h, @g) ('m')",
            "SELECT 1 a IF 1 = 1 MOVE CONVERSATION @h TO @g",
            "SELECT 1 a WHILE 1 = 1 RECEIVE * FROM q",
            "SELECT 1 a IF 1 = 1.RECEIVE TOP (1) message_body FROM q",
            "SELECT 1 a IF 1 = @a‿select RECEIVE @m = message_body FROM q",
            "SELECT 1 a IF 1 = 0 SELECT 2 ELSE RECEIVE message_body FROM q",
            "SELECT 1 a BEGIN TRY RECEIVE * FROM q END TRY BEGIN CATCH END CATCH",
            "SELECT 1 a BEGIN TRY SELECT 1 END TRY BEGIN CATCH RECEIVE * FROM q END CATCH",
            "SELECT 1 a WAITFOR (RECEIVE * FROM q), TIMEOUT 10",
            "SELECT 1 a x: RECEIVE * FROM q",
            "SELECT 1 a BEGIN DISABLE TRIGGER tr ON t END",
            "SELECT 1 a IF 1 = 1 ENABLE TRIGGER ALL ON ALL SERVER",
        ] {
            assert!(
                !SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
            assert!(SQLSERVER_DIALECT.batch_contains_write(sql), "{sql}");
            assert!(!SQLSERVER_DIALECT.leaves_session_unchanged(sql), "{sql}");
        }
    }

    /// 均在 SQL Server 2022 上确认语法有效。
    #[test]
    fn sqlserver_read_only_queries_may_use_unreserved_words_as_names() {
        for sql in [
            "SELECT CASE WHEN 1 = 1 THEN 1 END conversation",
            "SELECT CASE WHEN 1 = 1 THEN 1 END conversation;",
            "SELECT CASE WHEN 1 = 1 THEN 1e5END conversation, 2 b",
            "SELECT CASE WHEN 1 = 1 THEN 1 END conversation FROM t ORDER BY conversation",
            "SELECT CASE WHEN 1 = 1 THEN 1 END conversation WHERE 1 = 1",
            "SELECT CASE WHEN 1 = 1 THEN 1 END conversation UNION SELECT 1",
            "SELECT CASE WHEN 1 = 1 THEN 1 END conversation FOR XML PATH",
            "SELECT CASE WHEN 1 = 1 THEN 1 END conversation OPTION (MAXDOP 1)",
            "SELECT CASE WHEN 1 = 1 THEN 1 END conversation SELECT 2",
            "SELECT * FROM (SELECT CASE WHEN 1 = 1 THEN 1 END conversation) x",
            "SELECT CASE WHEN 1 = 1 THEN 1 END AS conversation, CASE WHEN 1 = 1 THEN 1 END [END]",
            "SELECT send, receive, move, get, conversation, dialog, enable, disable FROM t",
            "SELECT 1 send, 2 AS receive, t.move conversation, log(2) log FROM t",
            "SELECT * FROM send JOIN receive ON receive.id = send.id",
            "SELECT * FROM a JOIN b send ON conversation = 1",
            "SELECT receive * 2 FROM t receive",
            "SELECT * FROM t conversation (NOLOCK)",
            "WITH receive AS (SELECT 1 a), conversation (id) AS (SELECT 2) SELECT * FROM receive",
            "SELECT 'END CONVERSATION @h', [ADD], \"trigger\" -- ADD SIGNATURE\nFROM t /* CHECKPOINT */",
            "SELECT 0xADD, 0x0add a",
            "SELECT 1 last_add, t.address, @revert, #add.a FROM #add",
            "SELECT 1 a IF 1 = 1 SELECT receive, move conversation FROM t",
            "SELECT 1 a WAITFOR DELAY '0:0:0' PRINT 'x' RAISERROR('x', 1, 1) WITH NOWAIT",
        ] {
            assert!(
                SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
    }

    /// 在 PostgreSQL、SQLite 和 SQL Server 上结论相同的语句。
    fn read_only_checks() -> [(&'static str, fn(&str) -> bool); 3] {
        [
            ("postgres", |sql| {
                POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql)
            }),
            ("sqlite", |sql| {
                SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql)
            }),
            ("sqlserver", |sql| {
                SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql)
            }),
        ]
    }

    #[test]
    fn read_only_queries_may_start_with_comments() {
        for (database, allowed) in read_only_checks() {
            for sql in [
                "-- 注释\nSELECT 1",
                "-- 注释\r\nSELECT 1",
                "/* x */ SELECT 1",
                "/* x */SELECT 1",
                "\n  -- a\n/* b\n */\t-- c\nSELECT 1 -- d",
                "-- c\nWITH a AS (SELECT 1) SELECT * FROM a",
                "WITH a AS (SELECT 1) -- c\nSELECT * FROM a",
                "WITH /* c */ a /* ( */ AS (/* ) */ SELECT 1), b AS (SELECT 2) SELECT * FROM a",
                "/* DELETE FROM t; */ SELECT '-- x', '/* y' FROM t",
                "/* - */ -- /*\nSELECT 1",
            ] {
                assert!(allowed(sql), "{database} should allow {sql}");
            }
        }
    }

    #[test]
    fn read_only_comments_do_not_hide_writes() {
        for (database, allowed) in read_only_checks() {
            for sql in [
                "-- SELECT 1\nINSERT INTO t VALUES (1)",
                "/* SELECT 1 */ UPDATE t SET a = 1",
                "/* SELECT */ DELETE FROM t",
                "-- SELECT\nDROP TABLE t",
                "-- c\nCREATE TABLE t (id int)",
                "/**/ALTER TABLE t ADD b int",
                "/* c */ TRUNCATE TABLE t",
                "-- c\nWITH x AS (SELECT 1) DELETE FROM t",
                "/* c */ WITH x AS (SELECT 1) INSERT INTO t SELECT * FROM x",
                "WITH x AS (SELECT 1) /* SELECT */ UPDATE t SET a = 1",
                "-- c\nWITH x AS (DELETE FROM t RETURNING *) SELECT * FROM x",
                "/* c */ WITH x AS (/* c */ UPDATE t SET a = 1 RETURNING *) SELECT * FROM x",
                "WITH x AS/**/(/**/INSERT INTO t VALUES (1) RETURNING *) SELECT * FROM x",
                // 注释里的括号和 SELECT 不能冒充主语句。
                "WITH x AS (SELECT 1 /* ) SELECT */) DELETE FROM t",
                "WITH x AS (SELECT 1 -- ) SELECT\n) DELETE FROM t",
                // 括号、引号里的内容不是语句开头。
                "(DELETE FROM t)",
                "/* c */ (INSERT INTO t VALUES (1))",
                "( -- SELECT\nUPDATE t SET a = 1)",
                "(WITH x AS (SELECT 1) DELETE FROM t)",
                "'SELECT' DELETE FROM t",
                // `#` 不是注释。
                "# c\nSELECT 1",
                "#\nDELETE FROM t",
                // 没有可执行的语句，或注释没有闭合。
                "",
                "-- SELECT 1",
                "/* SELECT 1 */",
                "/* SELECT 1",
                "/* c */ (",
                "()",
            ] {
                assert!(!allowed(sql), "{database} should reject {sql}");
            }
        }
    }

    #[test]
    fn read_only_block_comments_nest_only_where_the_database_nests_them() {
        // 嵌套时 `*/ SELECT 1 /* */` 仍在注释里，不嵌套时首个 `*/` 就结束注释。
        let nested_select = "/* a /* b */ DELETE FROM t */ SELECT 1";
        let nested_delete = "/* a /* b */ SELECT 1 /* */ */ DELETE FROM t";
        let flat_select = "/* a /* b */ SELECT 1";
        for (database, allowed) in read_only_checks() {
            let nests = database != "sqlite";
            assert_eq!(allowed(nested_select), nests, "{database}");
            assert_eq!(allowed(flat_select), !nests, "{database}");
        }
        assert!(!POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(nested_delete));
        assert!(!SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(nested_delete));
        assert!(!SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(
            "/* a /* b */ DELETE FROM t -- */ SELECT 1"
        ));
    }

    #[test]
    fn read_only_parenthesized_queries_follow_database_grammar() {
        for sql in [
            "(SELECT 1)",
            "((SELECT 1))",
            "/* c */ ( -- c\n SELECT 1 )",
            "(SELECT 1) UNION (SELECT 2)",
            "(SELECT 1) ORDER BY 1",
        ] {
            assert!(
                POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql}"
            );
            assert!(
                SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql}"
            );
            assert!(
                !SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql}"
            );
        }
        for sql in [
            "(SELECT 1); DELETE FROM t",
            "(SELECT * INTO t2 FROM t)",
            "((SELECT 1)); DROP TABLE t",
        ] {
            assert!(
                !POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql}"
            );
            assert!(
                !SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql}"
            );
        }
        // PostgreSQL 允许括号里使用 WITH，SQL Server 不允许。
        let with = "(WITH x AS (SELECT 1 AS a) SELECT * FROM x)";
        assert!(POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(with));
        assert!(!SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(with));
        assert!(
            !POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(
                "(WITH x AS (DELETE FROM t RETURNING *) SELECT * FROM x)"
            )
        );
    }

    #[test]
    fn postgres_read_only_explain_and_show_may_follow_comments() {
        for sql in [
            "-- c\nSHOW search_path",
            "/* c */ EXPLAIN DELETE FROM t",
            "-- c\nEXPLAIN ANALYZE SELECT 1",
            "/* c */ TABLE t",
            "-- c\nVALUES (1)",
        ] {
            assert!(
                POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
        for sql in [
            "-- c\nEXPLAIN ANALYZE DELETE FROM t",
            "/* c */ EXPLAIN /* c */ (ANALYZE) UPDATE t SET a = 1",
            "-- c\rDELETE FROM t",
            "-- c\nSELECT 1; DELETE FROM t",
            "(EXPLAIN ANALYZE DELETE FROM t)",
            "/* c */ CALL p()",
            "-- c\nDO $$ BEGIN DELETE FROM t; END $$",
            "/* c */ COPY t FROM '/tmp/x'",
            "-- c\nSET ROLE admin",
        ] {
            assert!(
                !POSTGRES_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }

    #[test]
    fn sqlite_read_only_pragma_and_explain_may_follow_comments() {
        for sql in [
            "-- c\nPRAGMA table_info(users)",
            "/* c */ PRAGMA /* c */ integrity_check",
            "-- c\nEXPLAIN DELETE FROM t",
            "WITH x AS (SELECT ']' AS [a b], \"c)\" FROM t) SELECT * FROM x",
        ] {
            assert!(
                SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
        for sql in [
            "-- c\nPRAGMA journal_mode=WAL",
            "/* PRAGMA table_info(t) */ PRAGMA user_version = 1",
            "-- c\nATTACH 'x' AS aux",
            "/* c */ VACUUM",
            "-- c\nREPLACE INTO t VALUES (1)",
            "-- c\rSELECT 1",
        ] {
            assert!(
                !SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }

    #[test]
    fn sqlserver_read_only_comments_and_parentheses_do_not_hide_writes() {
        for sql in [
            "/* c */ ;WITH x AS (SELECT 1 AS id) SELECT * FROM x",
            "-- c\nSET SHOWPLAN_TEXT ON; /* c */ SELECT * FROM users; SET SHOWPLAN_TEXT OFF",
        ] {
            assert!(
                SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
        for sql in [
            "SELECT 1 DELETE FROM t",
            "-- c\nSELECT 1 DELETE FROM t",
            "(SELECT 1) DELETE FROM t",
            "/* c */ (SELECT 1) EXEC sp_who2",
            "(SELECT 1); DISABLE TRIGGER tr ON t",
            "/* c */ EXEC sp_who2",
            "-- c\nsp_rename 'a', 'b'",
            "/* c */ MERGE t USING s ON 1 = 1 WHEN MATCHED THEN DELETE;",
            "/* SELECT */ SELECT 1 /* c */ INTO t2",
            "-- c\nSET NOCOUNT ON",
            // EXPLAIN 会被当作存储过程名，后面的语句照常执行。
            "-- c\nEXPLAIN DELETE FROM t",
            "/* c */ EXPLAIN SELECT 1",
            "; /* c */ EXPLAIN SELECT 1",
            // 单独的回车是否结束行注释无法确定。
            "-- c\rDELETE FROM t\nSELECT 1",
            "SELECT 1 -- c\rDELETE FROM t",
        ] {
            assert!(
                !SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
        assert!(SQLSERVER_DIALECT.leaves_session_unchanged("-- c\n(SELECT 1)"));
        assert!(!SQLSERVER_DIALECT.leaves_session_unchanged("-- c\nSELECT 1 BEGIN TRAN"));
        assert!(!SQLSERVER_DIALECT.leaves_session_unchanged("/* c */ USE app"));
    }

    #[test]
    fn read_only_queries_may_quote_writes_and_use_any_cte_name() {
        for (database, allowed) in read_only_checks() {
            for sql in [
                "SELECT * FROM logs WHERE msg = 'insert into t'",
                "SELECT \"x into y\" FROM t",
                "WITH c AS (SELECT 1 a) SELECT * FROM c WHERE s = ' as (insert x'",
                "WITH c AS (SELECT ' as (delete ' a) SELECT * FROM c",
                "WITH 订单 AS (SELECT 1 a) SELECT * FROM 订单",
                "WITH c AS (SELECT 1 a)\n\u{b}SELECT * FROM c",
                "WITH c订单 (列) AS (SELECT 1), 明细 AS (SELECT 2 a) SELECT * FROM c订单, 明细",
            ] {
                assert!(allowed(sql), "{database} should allow {sql}");
            }
        }
        for sql in [
            "WITH a#b AS (SELECT 1 a), a@b (x) AS (SELECT 1) SELECT * FROM a#b, a@b",
            "WITH #c AS (SELECT 1 a) SELECT * FROM #c",
            "WITH [a]]) b] AS (SELECT 1 a) SELECT * FROM [a]]) b]",
            "WITH recursive AS (SELECT 1 a) SELECT * FROM recursive",
            "WITH recursive (a) AS (SELECT 1) SELECT * FROM recursive",
            "SELECT [a into b] FROM t",
            "SELECT 1 last_update, t1.no_delete, 1a FROM t1",
            // SQL Server 把全角空格当作分隔符。
            "　SELECT　1",
        ] {
            assert!(
                SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
            assert!(SQLSERVER_DIALECT.leaves_session_unchanged(sql), "{sql}");
        }
        for sql in [
            "WITH RECURSIVE 数 (n) AS NOT MATERIALIZED (SELECT 1) SELECT n FROM 数",
            "WITH `a)` AS MATERIALIZED (SELECT 1 a) SELECT replace(a, 1, 2) FROM `a)`",
        ] {
            assert!(
                SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
    }

    #[test]
    fn only_sqlserver_read_only_queries_may_declare_xml_namespaces() {
        for sql in [
            "WITH XMLNAMESPACES ('urn:a' AS a) SELECT x.value('(/a:b)[1]', 'int') FROM t",
            "WITH XMLNAMESPACES (DEFAULT 'urn:a') SELECT 1 AS n FOR XML PATH('r')",
            "WITH XMLNAMESPACES ('urn:a' AS a), c AS (SELECT 1 n) SELECT * FROM c",
            "WITH XMLNAMESPACES ('urn:a' AS a), c (n) AS (SELECT 1), d AS (SELECT 2 n) SELECT * FROM c, d",
            "WITH XMLNAMESPACES (DEFAULT 'urn:d', 'urn:a' AS a, N'urn:b' AS [b]) SELECT 1 AS [a:n] FOR XML PATH('r')",
            "with XmlNamespaces('urn:a' as a)select 1",
            "-- c\n;WITH/* ( */XMLNAMESPACES -- )\n( /* ) */ 'urn:a' AS a -- )\n)\n/* , */ SELECT 1",
            // 字符串和注释里的括号、写关键字不是语句。
            "WITH XMLNAMESPACES ('urn:) DELETE FROM t' AS a /* ; DELETE FROM t */) SELECT 1",
            // 加方括号后是普通 CTE 名称。
            "WITH XMLNAMESPACES ('urn:a' AS a), [XMLNAMESPACES] AS (SELECT 1 n) SELECT * FROM [XMLNAMESPACES]",
        ] {
            assert!(
                SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
            assert!(SQLSERVER_DIALECT.leaves_session_unchanged(sql), "{sql}");
            assert!(
                !SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "sqlite should reject {sql}"
            );
        }
        for sql in [
            "WITH [XMLNAMESPACES] AS (SELECT 1 n) SELECT * FROM [XMLNAMESPACES]",
            "WITH [XMLNAMESPACES] (n) AS (SELECT 1) SELECT * FROM [XMLNAMESPACES]",
        ] {
            assert!(
                SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql}"
            );
            assert!(
                SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql}"
            );
        }
        // XMLNAMESPACES 在 SQLite 中没有特殊含义。
        assert!(SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(
            "WITH XMLNAMESPACES (n) AS (SELECT 1) SELECT * FROM XMLNAMESPACES"
        ));
    }

    #[test]
    fn sqlserver_read_only_xml_namespaces_do_not_hide_writes() {
        for sql in [
            "WITH XMLNAMESPACES ('urn:a' AS a) INSERT INTO t SELECT 1",
            "WITH XMLNAMESPACES ('urn:a' AS a) INSERT t VALUES (1)",
            "WITH XMLNAMESPACES ('urn:a' AS a) UPDATE t SET a = 1",
            "WITH XMLNAMESPACES ('urn:a' AS a) DELETE FROM t",
            "WITH XMLNAMESPACES ('urn:a' AS a) MERGE t USING s ON 1 = 1 WHEN MATCHED THEN DELETE;",
            "WITH XMLNAMESPACES ('urn:a' AS a) SELECT * INTO t2 FROM t",
            "WITH XMLNAMESPACES ('urn:a' AS a) SELECT *　INTO　t2 FROM t",
            "WITH XMLNAMESPACES ('urn:a' AS a), c AS (SELECT 1 n) DELETE FROM t",
            "WITH XMLNAMESPACES ('urn:a' AS a), c AS (SELECT 1 n) SELECT * INTO t2 FROM c",
            "WITH XMLNAMESPACES ('urn:a' AS a), c AS (DELETE FROM t) SELECT * FROM c",
            "WITH [XMLNAMESPACES] AS (SELECT 1 n) DELETE FROM t",
            // 同一批次中的后续语句。
            "WITH XMLNAMESPACES ('urn:a' AS a) SELECT 1; DELETE FROM t",
            "WITH XMLNAMESPACES ('urn:a' AS a) SELECT 1 DELETE FROM t",
            "WITH XMLNAMESPACES ('urn:a' AS a) SELECT 1\nEXEC sp_rename 'a', 'b'",
            "WITH XMLNAMESPACES ('urn:a' AS a) SELECT 1; DISABLE TRIGGER tr ON t",
            "SELECT 1; WITH XMLNAMESPACES ('urn:a' AS a) DELETE FROM t",
            // 注释和引号里的内容不能冒充主语句或括号。
            "WITH XMLNAMESPACES ('urn:a' AS a) /* SELECT */ DELETE FROM t",
            "WITH XMLNAMESPACES ('urn:a' AS a) -- SELECT\nDELETE FROM t",
            "WITH XMLNAMESPACES ('urn:a' AS a /* ) SELECT 1 */) DELETE FROM t",
            "WITH XMLNAMESPACES ('urn:) SELECT 1' AS a) DELETE FROM t",
            "WITH XMLNAMESPACES ('urn:a' AS [)]) DELETE FROM t",
        ] {
            assert!(
                !SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
            assert!(SQLSERVER_DIALECT.batch_contains_write(sql), "{sql}");
        }
        // 不含写关键字，因结构不符合语法而拒绝。
        for sql in [
            "WITH XMLNAMESPACES ('urn:a' AS a SELECT 1",
            "WITH XMLNAMESPACES ('urn:a' AS a)) SELECT 1",
            "WITH XMLNAMESPACES ('urn:a AS a) SELECT 1",
            "WITH XMLNAMESPACES ('urn:a' AS a)",
            "WITH XMLNAMESPACES ('urn:a' AS a), SELECT 1",
            "WITH XMLNAMESPACES ('urn:a' AS a) c AS (SELECT 1 n) SELECT * FROM c",
            "WITH XMLNAMESPACES SELECT 1",
            "WITH RECURSIVE XMLNAMESPACES ('urn:a' AS a) SELECT 1",
            // 只有未加引号且位于第一项时才能省略 AS。
            "WITH c AS (SELECT 1 n), XMLNAMESPACES ('urn:a' AS a) SELECT * FROM c",
            "WITH XMLNAMESPACES ('urn:a' AS a), XMLNAMESPACES ('urn:b' AS b) SELECT 1",
            "WITH XMLNAMESPACES ('urn:a' AS a), c (n) SELECT * FROM c",
            "WITH [XMLNAMESPACES] ('urn:a' AS a) SELECT 1",
            "WITH \"XMLNAMESPACES\" ('urn:a' AS a) SELECT 1",
            "WITH c ('urn:a' AS a) SELECT 1",
        ] {
            assert!(
                !SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }

    #[test]
    fn only_sqlserver_read_only_queries_may_parenthesize_the_query_after_ctes() {
        for sql in [
            "WITH c AS (SELECT 1 n) (SELECT * FROM c)",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c);",
            "WITH c AS (SELECT 1 n) (((SELECT * FROM c)))",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c) ORDER BY n",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c) UNION ALL (SELECT 2)",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c) UNION ALL SELECT 2 ORDER BY n DESC",
            "WITH c AS (SELECT 1 n) ((SELECT * FROM c) UNION ALL (SELECT 2)) EXCEPT (SELECT 1)",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c) OPTION (MAXDOP 1)",
            "WITH c (n) AS (SELECT 1), d AS (SELECT 2 n) (SELECT * FROM c, d)",
            "WITH XMLNAMESPACES ('urn:a' AS a) (SELECT 1 AS n)",
            "WITH XMLNAMESPACES ('urn:a' AS a), c AS (SELECT 1 n) (SELECT * FROM c) FOR XML PATH('r')",
            // 注释、字符串和带引号的名称中的括号与写语句不影响判断。
            "WITH c AS (SELECT 1 n)/* ) */(-- (\n(SELECT ') DELETE FROM t' [)], \"(\" FROM c))",
        ] {
            assert!(
                SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql}"
            );
            assert!(SQLSERVER_DIALECT.leaves_session_unchanged(sql), "{sql}");
            assert!(
                !SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql}"
            );
        }
        assert!(!SQLSERVER_DIALECT
            .leaves_session_unchanged("WITH c AS (SELECT 1 n) (SELECT * FROM c) BEGIN TRAN"));
    }

    #[test]
    fn read_only_parenthesized_queries_after_ctes_do_not_hide_writes() {
        for sql in [
            "WITH c AS (SELECT 1 n) (SELECT * FROM c) DELETE FROM t",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c); DELETE FROM t",
            "WITH c AS (SELECT 1 n) ((SELECT * FROM c)) UNION ALL (SELECT 2) DELETE FROM t",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c) ORDER BY n UPDATE t SET a = 1",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c)\nEXEC sp_rename 'a', 'b'",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c); DISABLE TRIGGER tr ON t",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c)　DELETE　FROM t",
            "WITH c AS (SELECT 1 n) (SELECT 1DELETE FROM t)",
            "WITH c AS (SELECT 1 n) (SELECT * INTO t2 FROM c)",
            "WITH c AS (SELECT 1 n) ((SELECT * INTO t2 FROM c))",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c) UNION ALL (SELECT * INTO t2 FROM c)",
            "WITH c AS (SELECT 1 n) DELETE FROM t",
            "WITH c AS (SELECT 1 n) (DELETE FROM t)",
            "WITH c AS (SELECT 1 n) (/* SELECT */ DELETE FROM t)",
            "WITH c AS (SELECT 1 n) (SELECT ')' FROM c /* ) */) -- (\nDELETE FROM t",
            "WITH c AS (SELECT ') (SELECT 1)') DELETE FROM t",
            "WITH c AS (SELECT 1 n /* ) (SELECT 1) */) DELETE FROM t",
            "WITH c AS (DELETE FROM t) (SELECT * FROM c)",
            "WITH XMLNAMESPACES ('urn:a' AS a) (SELECT 1 AS n) DELETE FROM t",
            "WITH XMLNAMESPACES ('urn:a' AS a) (SELECT 1 AS n INTO t2)",
            // 括号不配对，或括号中不是查询。
            "WITH c AS (SELECT 1 n (SELECT * FROM c)",
            "WITH c AS (SELECT 1 n)) (SELECT * FROM c)",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c",
            "WITH c AS (SELECT 1 n) ((SELECT * FROM c)",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c))",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c) UNION ALL (SELECT 2",
            "WITH c AS (SELECT 1 n) (SELECT * FROM c /* ) */",
            "WITH c AS (SELECT 1 n) (SELECT ')' FROM c",
            "WITH c AS (SELECT 1 n), (SELECT * FROM c)",
            "WITH c (SELECT * FROM c)",
            "WITH c AS (SELECT 1 n) ()",
            "WITH c AS (SELECT 1 n) (",
            "WITH c AS (SELECT 1 n) (VALUES (1))",
            "WITH c AS (SELECT 1 n) (WITH d AS (SELECT 2 m) SELECT * FROM d)",
        ] {
            assert!(
                !SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql}"
            );
            assert!(!SQLSERVER_DIALECT.leaves_session_unchanged(sql), "{sql}");
            assert!(
                !SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql}"
            );
        }
    }

    #[test]
    fn read_only_quotes_and_names_do_not_hide_writes() {
        for (database, allowed) in read_only_checks() {
            for sql in [
                "WITH c AS (SELECT 1 a) DELETE FROM t",
                "WITH 订单 AS (SELECT 1 a) DELETE FROM t",
                "WITH c AS (SELECT 1 a)\n\u{b}DELETE FROM t",
                "WITH 订单 AS (SELECT 1 a) INSERT INTO t SELECT * FROM 订单",
                "WITH 订单 AS (SELECT 1 a) UPDATE t SET a = 1",
                "WITH 订单 AS (DELETE FROM t RETURNING *) SELECT * FROM 订单",
                "WITH a AS (SELECT 1), 订单 AS (/* c */ UPDATE t SET a = 1) SELECT 1",
                "WITH a AS (WITH b AS (DELETE FROM t RETURNING *) SELECT * FROM b) SELECT 1",
                // 引号里的括号和 SELECT 不能冒充主语句。
                "WITH c AS (SELECT ')' a) DELETE FROM t WHERE s = ') SELECT 1'",
                "WITH \")\" AS (SELECT 1 a) DELETE FROM t",
                "WITH c AS (SELECT ') SELECT 1",
            ] {
                assert!(!allowed(sql), "{database} should reject {sql}");
            }
        }
        for sql in [
            "WITH 订单 AS (SELECT 1 a) REPLACE INTO t SELECT * FROM 订单",
            "WITH 订单 AS MATERIALIZED (REPLACE INTO t VALUES (1)) SELECT 1",
            "WITH [)] AS (SELECT 1 a) DELETE FROM t",
            "WITH `)` AS (SELECT 1 a) DELETE FROM t",
        ] {
            assert!(
                !SQLITE_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
        for sql in [
            "SELECT * INTO t2 FROM t",
            "SELECT *\nINTO\nt2 FROM t",
            "SELECT */**/INTO/**/t2 FROM t",
            "SELECT * -- c\nINTO t2 FROM t",
            "SELECT [a]INTO[t2]FROM t",
            "SELECT 'a'INTO t2",
            "SELECT 名称 INTO 订单2 FROM 订单",
            "WITH c AS (SELECT 1 a) SELECT * INTO t2 FROM c",
            "WITH 订单 AS (SELECT 1 a) SELECT * -- c\nINTO t2 FROM 订单",
            "WITH 订单 AS (SELECT 1 a) MERGE t USING 订单 ON 1 = 1 WHEN MATCHED THEN DELETE;",
            "WITH [)] AS (SELECT 1 a) DELETE FROM t",
            "WITH 订单 AS (SELECT 1 a) SELECT * FROM 订单 DELETE FROM t",
            "SET SHOWPLAN_TEXT ON; SELECT 1 DELETE FROM t; SET SHOWPLAN_TEXT OFF",
            "SET SHOWPLAN_TEXT ON; EXPLAIN DELETE FROM t; SET SHOWPLAN_TEXT OFF",
            // 全角空格、不换行空格、零宽空格和垂直制表符不会成为单词的一部分。
            "SELECT *　INTO　t2 FROM t",
            "SELECT *\u{a0}INTO\u{a0}t2 FROM t",
            "SELECT *\u{b}INTO\u{b}t2 FROM t",
            "SELECT *\u{200b}INTO\u{200b}t2 FROM t",
            "WITH 订单 AS (SELECT 1 a) SELECT *　INTO　t2 FROM 订单",
            "SELECT 1　DELETE FROM t",
            // 反引号不是引号。
            "SELECT ` INTO t2 FROM t `",
            // 数字和金额之后可以紧跟关键字。
            "SELECT 1INTO t2",
            "SELECT 1.5e3INTO t2",
            "SELECT 1.e5INTO t2",
            "SELECT 0x1DELETE FROM t",
            "SELECT $DELETE FROM t",
            "SELECT 1 SELECT£1UPDATE t SET a = 1",
            "WITH 订单 AS (SELECT 1 a) SELECT 1INTO t2",
        ] {
            assert!(
                !SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
            assert!(
                !SQLSERVER_DIALECT.sql_editor_returns_result_set(sql),
                "{sql}"
            );
            assert!(SQLSERVER_DIALECT.batch_contains_write(sql), "{sql}");
        }
        assert!(!SQLSERVER_DIALECT.leaves_session_unchanged("SELECT 1　SET NOCOUNT ON"));
        assert!(!SQLSERVER_DIALECT.leaves_session_unchanged("SELECT 1BEGIN TRAN"));
    }

    #[test]
    fn mysql_read_only_explain_rejects_following_writes() {
        for sql in [
            "EXPLAIN DELETE FROM t",
            "EXPLAIN FORMAT=JSON UPDATE t SET a = 1;",
            "EXPLAIN ANALYZE SELECT * FROM t",
            "DESC t",
            "DESCRIBE t",
            r"EXPLAIN SELECT 'it\'s; x', `a;b` FROM t -- ; tail",
            "EXPLAIN SELECT 1 # ; tail",
            "EXPLAIN SELECT 1 /* ; */;",
        ] {
            assert!(
                MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be allowed on read-only connections"
            );
        }
        for sql in [
            "EXPLAIN SELECT 1; DELETE FROM t",
            "EXPLAIN ANALYZE SELECT 1; DELETE FROM t",
            "DESC t; DELETE FROM t",
            "EXPLAIN SELECT 1--1; DELETE FROM t",
            "EXPLAIN SELECT 1 /*!; DELETE FROM t */",
            "EXPLAIN SELECT 1 /* /* */; DELETE FROM t",
        ] {
            assert!(
                !MYSQL_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }

    #[test]
    fn sqlserver_read_only_rejects_explain_because_following_statement_executes() {
        for sql in [
            "EXPLAIN DELETE FROM t",
            "; EXPLAIN SELECT 1; DELETE FROM t",
            "EXPLAIN SELECT 1",
        ] {
            assert!(
                !SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
            assert!(
                SQLSERVER_DIALECT.sql_editor_returns_result_set(sql),
                "writable connections keep the existing execution path for {sql}"
            );
        }
    }

    #[test]
    fn sqlserver_identifier_uses_brackets_and_escapes_closing_brackets() {
        assert_eq!(SQLSERVER_DIALECT.identifier("user"), "[user]");
        assert_eq!(SQLSERVER_DIALECT.identifier("a]b"), "[a]]b]");
    }

    #[test]
    fn sqlserver_string_literal_escapes_single_quotes() {
        assert_eq!(SQLSERVER_DIALECT.string_literal("it's"), "'it''s'");
        assert_eq!(SQLSERVER_DIALECT.string_literal(r"a\b"), r"'a\b'");
    }

    #[test]
    fn sqlserver_paginated_select_uses_offset_fetch() {
        assert_eq!(
            SQLSERVER_DIALECT.paginated_select(
                "[id], [name]",
                "dbo",
                "users",
                " WHERE [active] = 1",
                " ORDER BY [id] DESC",
                20,
                40,
            ),
            "SELECT [id], [name] FROM [dbo].[users] WHERE [active] = 1 ORDER BY [id] DESC OFFSET 40 ROWS FETCH NEXT 20 ROWS ONLY"
        );
    }

    #[test]
    fn sqlserver_paginated_select_adds_fallback_order_when_empty() {
        assert_eq!(
            SQLSERVER_DIALECT.paginated_select("*", "dbo", "users", "", "", 10, 0),
            "SELECT * FROM [dbo].[users] ORDER BY (SELECT 0) OFFSET 0 ROWS FETCH NEXT 10 ROWS ONLY"
        );
    }

    #[test]
    fn sqlserver_count_query_counts_schema_table_with_where() {
        assert_eq!(
            SQLSERVER_DIALECT.count_query("sales", "orders", " WHERE [status] = 'paid'"),
            "SELECT COUNT_BIG(*) as cnt FROM [sales].[orders] WHERE [status] = 'paid'"
        );
    }

    #[test]
    fn sqlserver_read_only_sql_editor_allows_safe_read_statements_only() {
        assert!(SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection("SELECT 1"));
        assert!(SQLSERVER_DIALECT
            .sql_editor_allowed_on_read_only_connection("WITH x AS (SELECT 1) SELECT * FROM x"));
        assert!(
            SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(
                "SET SHOWPLAN_TEXT ON; SELECT * FROM users; SET SHOWPLAN_TEXT OFF"
            )
        );
        assert!(SQLSERVER_DIALECT
            .sql_editor_allowed_on_read_only_connection("SELECT * FROM sys.tables"));

        for sql in [
            "INSERT INTO users(id) VALUES (1)",
            "UPDATE users SET name = 'x'",
            "DELETE FROM users",
            "MERGE dbo.users AS target USING dbo.tmp AS source ON 1 = 1 WHEN MATCHED THEN UPDATE SET name = source.name",
            "TRUNCATE TABLE users",
            "DROP TABLE users",
            "ALTER TABLE users ADD note nvarchar(100)",
            "CREATE TABLE users(id int)",
            "EXEC sp_who2",
            "WITH changed AS (UPDATE users SET name = 'x' OUTPUT inserted.id) SELECT * FROM changed",
            "WITH x AS (SELECT 1) DELETE FROM users",
            "WITH x AS (SELECT 1 AS id) SELECT * INTO new_users FROM x",
        ] {
            assert!(
                !SQLSERVER_DIALECT.sql_editor_allowed_on_read_only_connection(sql),
                "{sql} should be rejected on read-only connections"
            );
        }
    }
}
