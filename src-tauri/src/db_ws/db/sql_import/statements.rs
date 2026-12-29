//! 导入语句的摘要、关键字切分与显式事务语句识别。

use crate::db_ws::db::sql_script::{split_sql_statements_for_dialect, SqlImportDialect};

/// 失败详情中语句摘要的最大字符数。
const MAX_IMPORT_FAILURE_STATEMENT_PREVIEW_CHARS: usize = 160;

pub fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

pub fn summarize_import_statement(stmt: &str) -> String {
    let mut preview = String::new();
    let mut char_count = 0usize;
    let mut truncated = false;
    for word in stmt.split_whitespace() {
        if !preview.is_empty() {
            if char_count >= MAX_IMPORT_FAILURE_STATEMENT_PREVIEW_CHARS {
                truncated = true;
                break;
            }
            preview.push(' ');
            char_count += 1;
        }
        for ch in word.chars() {
            if char_count >= MAX_IMPORT_FAILURE_STATEMENT_PREVIEW_CHARS {
                truncated = true;
                break;
            }
            preview.push(ch);
            char_count += 1;
        }
        if truncated {
            break;
        }
    }
    if truncated {
        preview.push_str("...");
    }
    preview
}

fn read_pg_dollar_quote_tag_str(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'$') {
        return None;
    }
    let end = bytes[1..].iter().position(|&b| b == b'$')? + 1;
    let body = &bytes[1..end];
    let valid = if body.is_empty() {
        true
    } else {
        (body[0].is_ascii_alphabetic() || body[0] == b'_')
            && body.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
    };
    valid.then_some(&s[..=end])
}

/// 各方言的注释与引号规则。
#[derive(Debug, Clone, Copy)]
struct CommentRules {
    /// 决定行注释与反斜杠规则，与切分器共用。
    dialect: SqlImportDialect,
    /// 块注释可以嵌套。
    nested: bool,
    /// 把 MySQL 条件注释 `/*!50003 ... */` 的内容当作代码。
    run_conditional: bool,
}

impl CommentRules {
    /// 块注释不嵌套，条件注释视为普通注释。
    fn basic(dialect: SqlImportDialect) -> Self {
        Self {
            dialect,
            nested: false,
            run_conditional: false,
        }
    }

    fn for_dialect(dialect: SqlImportDialect) -> Self {
        Self {
            nested: matches!(
                dialect,
                SqlImportDialect::Postgres
                    | SqlImportDialect::SqlServer
                    | SqlImportDialect::ClickHouse
            ),
            run_conditional: dialect == SqlImportDialect::MySql,
            ..Self::basic(dialect)
        }
    }

    fn starts_line_comment(self, rest: &str) -> bool {
        self.dialect.starts_line_comment(rest)
            || (self.dialect == SqlImportDialect::ClickHouse && rest.starts_with("//"))
    }

    /// `rest` 以 `/*` 开头，返回整段注释的长度；未闭合时直到末尾。
    fn block_comment_len(self, rest: &str) -> usize {
        let mut depth = 1usize;
        let mut pos = 2;
        while let Some(found) = rest[pos..].find(['*', '/']) {
            pos += found;
            if rest[pos..].starts_with("*/") {
                pos += 2;
                depth -= 1;
                if depth == 0 {
                    return pos;
                }
            } else if self.nested && rest[pos..].starts_with("/*") {
                pos += 2;
                depth += 1;
            } else {
                pos += 1;
            }
        }
        rest.len()
    }
}

/// `/*!50003 ` 或 MariaDB `/*M!100100 ` 开头标记的长度。
pub fn conditional_comment_marker_len(rest: &str) -> Option<usize> {
    let after = rest
        .strip_prefix("/*!")
        .or_else(|| rest.strip_prefix("/*M!"))?;
    Some(rest.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LexemeKind {
    Comment,
    /// 引号字符串、带引号的标识符与 dollar-quote。
    Quoted,
    Word,
    Symbol,
}

#[derive(Debug, Clone, Copy)]
struct Lexeme<'a> {
    kind: LexemeKind,
    text: &'a str,
    start: usize,
}

/// 逐个产出 `sql` 中的词素，跳过空白。
struct SqlLexer<'a> {
    sql: &'a str,
    pos: usize,
    rules: CommentRules,
}

impl<'a> SqlLexer<'a> {
    fn new(sql: &'a str, rules: CommentRules) -> Self {
        Self { sql, pos: 0, rules }
    }

    fn quoted_len(&self, rest: &str, close: char) -> usize {
        let before = &self.sql[..self.sql.len() - rest.len()];
        let backslash_escapes = self.rules.dialect.backslash_escapes(before, close);
        let mut chars = rest.char_indices().skip(1).peekable();
        while let Some((index, c)) = chars.next() {
            if backslash_escapes && c == '\\' {
                chars.next();
            } else if c == close && chars.next_if(|&(_, next)| next == close).is_none() {
                return index + c.len_utf8();
            }
        }
        rest.len()
    }

    fn lexeme_at(&self, rest: &str, first: char) -> (LexemeKind, usize) {
        if self.rules.starts_line_comment(rest) {
            return (LexemeKind::Comment, rest.find('\n').unwrap_or(rest.len()));
        }
        if self.rules.run_conditional {
            if let Some(len) = conditional_comment_marker_len(rest) {
                return (LexemeKind::Comment, len);
            }
            if rest.starts_with("*/") {
                return (LexemeKind::Comment, 2);
            }
        }
        if rest.starts_with("/*") {
            return (LexemeKind::Comment, self.rules.block_comment_len(rest));
        }
        match first {
            '\'' | '"' | '`' => return (LexemeKind::Quoted, self.quoted_len(rest, first)),
            '[' => return (LexemeKind::Quoted, self.quoted_len(rest, ']')),
            _ => {}
        }
        if let Some(tag) = read_pg_dollar_quote_tag_str(rest) {
            let body = &rest[tag.len()..];
            let len = body.find(tag).map_or(rest.len(), |end| end + 2 * tag.len());
            return (LexemeKind::Quoted, len);
        }
        if first.is_ascii_alphabetic() || first == '_' || first == '@' {
            let len = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '@' || c == '.'))
                .unwrap_or(rest.len());
            return (LexemeKind::Word, len);
        }
        (LexemeKind::Symbol, first.len_utf8())
    }
}

impl<'a> Iterator for SqlLexer<'a> {
    type Item = Lexeme<'a>;

    fn next(&mut self) -> Option<Lexeme<'a>> {
        let rest = self.sql[self.pos..].trim_start();
        let first = rest.chars().next()?;
        let start = self.sql.len() - rest.len();
        let (kind, len) = self.lexeme_at(rest, first);
        self.pos = start + len;
        Some(Lexeme {
            kind,
            text: &rest[..len],
            start,
        })
    }
}

/// 从 SQL 语句中按顺序提取顶层关键字/标识符（跳过空白、注释、引号字符串和方括号标识符）。
fn extract_sql_keyword_tokens(sql: &str, limit: Option<usize>, rules: CommentRules) -> Vec<String> {
    SqlLexer::new(sql, rules)
        .filter(|lexeme| lexeme.kind == LexemeKind::Word)
        .take(limit.unwrap_or(usize::MAX))
        .map(|word| word.text.to_ascii_uppercase())
        .collect()
}

/// 跳过开头的空白与注释后，`sql` 是否以 `EXPLAIN` 开头。
/// MySQL 条件注释里的内容是否执行取决于服务器版本，以它开头的一律视为不是。
pub fn starts_with_explain(dialect: SqlImportDialect, sql: &str) -> bool {
    let rules = CommentRules::for_dialect(dialect);
    SqlLexer::new(sql, rules)
        .find(|lexeme| {
            lexeme.kind != LexemeKind::Comment
                || (rules.run_conditional && conditional_comment_marker_len(lexeme.text).is_some())
        })
        .is_some_and(|first| {
            first.kind == LexemeKind::Word && first.text.eq_ignore_ascii_case("EXPLAIN")
        })
}

fn is_sqlserver_routine_definition(tokens: &[String]) -> bool {
    let first = tokens.first().map(String::as_str);
    let target = match first {
        Some("CREATE") => {
            if tokens.get(1).map(String::as_str) == Some("OR")
                && tokens.get(2).map(String::as_str) == Some("ALTER")
            {
                tokens.get(3).map(String::as_str)
            } else {
                tokens.get(1).map(String::as_str)
            }
        }
        Some("ALTER") => tokens.get(1).map(String::as_str),
        _ => None,
    };
    matches!(target, Some("PROCEDURE" | "PROC" | "FUNCTION" | "TRIGGER"))
}

/// MySQL 自定义分隔符之间可以有多条以分号隔开的语句，服务器会依次执行，因此安全检查要逐条进行。
/// 其他方言的语句已按各自规则拆开，原样返回。
fn import_statement_parts(dialect: SqlImportDialect, stmt: &str) -> Vec<String> {
    if dialect == SqlImportDialect::MySql && stmt.contains(';') {
        split_sql_statements_for_dialect(SqlImportDialect::MySql, stmt)
    } else {
        vec![stmt.to_string()]
    }
}

/// 语句体内的 `BEGIN`、`COMMIT` 与 `END` 不在导入时执行。
fn is_mysql_stored_program_definition(stmt: &str, rules: CommentRules) -> bool {
    let tokens = extract_sql_keyword_tokens(stmt, Some(8), rules);
    tokens.first().is_some_and(|token| token == "CREATE")
        && tokens.iter().any(|token| {
            matches!(
                token.as_str(),
                "TRIGGER" | "EVENT" | "PROCEDURE" | "FUNCTION"
            )
        })
}

/// PostgreSQL 与 MySQL 中改变事务状态的语句。`chain` 表示随即开启新的事务。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TransactionControl {
    Begin,
    /// 包括 PostgreSQL 的 `PREPARE TRANSACTION`：改动交由服务器保存，不随会话结束而丢失。
    Commit {
        chain: bool,
    },
    Rollback {
        chain: bool,
    },
    RollbackToSavepoint,
}

/// 逐条识别语句中的事务控制；自定义分隔符之间可以有多条语句，其余情况只返回一项。
pub(super) fn transaction_controls(
    dialect: SqlImportDialect,
    stmt: &str,
) -> Vec<Option<TransactionControl>> {
    let rules = CommentRules::for_dialect(dialect);
    let is_postgres = dialect == SqlImportDialect::Postgres;
    import_statement_parts(dialect, stmt)
        .iter()
        .map(|part| {
            let tokens = extract_sql_keyword_tokens(part, Some(5), rules);
            let token = |index: usize| tokens.get(index).map_or("", String::as_str);
            let chain = token(1) == "AND" && token(2) == "CHAIN"
                || token(2) == "AND" && token(3) == "CHAIN";
            match (token(0), token(1)) {
                // MariaDB 的 `BEGIN NOT ATOMIC` 是复合语句。
                ("BEGIN", "NOT") | ("COMMIT" | "ROLLBACK", "PREPARED") => None,
                ("BEGIN", _) | ("START", "TRANSACTION") => Some(TransactionControl::Begin),
                ("COMMIT", _) => Some(TransactionControl::Commit { chain }),
                ("END", _) if is_postgres => Some(TransactionControl::Commit { chain }),
                ("PREPARE", "TRANSACTION") if is_postgres => {
                    Some(TransactionControl::Commit { chain: false })
                }
                ("ROLLBACK", "TO") => Some(TransactionControl::RollbackToSavepoint),
                ("ROLLBACK", "WORK" | "TRANSACTION") if token(2) == "TO" => {
                    Some(TransactionControl::RollbackToSavepoint)
                }
                ("ROLLBACK", _) => Some(TransactionControl::Rollback { chain }),
                ("ABORT", _) if is_postgres => Some(TransactionControl::Rollback { chain }),
                _ => None,
            }
        })
        .collect()
}

pub fn is_explicit_transaction_statement(dialect: SqlImportDialect, stmt: &str) -> bool {
    if dialect == SqlImportDialect::SqlServer {
        let tokens = extract_sql_keyword_tokens(stmt, None, CommentRules::basic(dialect));
        if is_sqlserver_routine_definition(&tokens) {
            return false;
        }
        for i in 0..tokens.len() {
            match tokens[i].as_str() {
                "BEGIN" => {
                    let next = tokens.get(i + 1).map(String::as_str);
                    if matches!(next, Some("TRAN" | "TRANSACTION")) {
                        return true;
                    }
                    if next == Some("DISTRIBUTED")
                        && matches!(
                            tokens.get(i + 2).map(String::as_str),
                            Some("TRAN" | "TRANSACTION")
                        )
                    {
                        return true;
                    }
                }
                "COMMIT" | "ROLLBACK" => return true,
                _ => {}
            }
        }
        return false;
    }

    let is_mysql = dialect == SqlImportDialect::MySql;
    let is_postgres = dialect == SqlImportDialect::Postgres;
    let rules = if is_postgres {
        CommentRules::for_dialect(dialect)
    } else {
        CommentRules::basic(dialect)
    };
    if is_mysql {
        let parts = import_statement_parts(dialect, stmt);
        if parts.len() > 1 {
            return !is_mysql_stored_program_definition(stmt, rules)
                && parts
                    .iter()
                    .any(|part| is_explicit_transaction_statement(dialect, part));
        }
    }
    let tokens = extract_sql_keyword_tokens(stmt, Some(4), rules);
    match tokens.first().map(String::as_str) {
        Some("BEGIN") => true,
        Some("START") => tokens.get(1).map(String::as_str) == Some("TRANSACTION"),
        Some("COMMIT") => true,
        Some("END") => matches!(
            tokens.get(1).map(String::as_str),
            None | Some("TRANSACTION" | "WORK" | "AND")
        ),
        Some("ABORT") => is_postgres,
        // 与预备语句 `PREPARE name AS ...` 不同，两阶段提交会结束当前事务。
        Some("PREPARE") => is_postgres && tokens.get(1).map(String::as_str) == Some("TRANSACTION"),
        Some("ROLLBACK") => {
            let is_savepoint_rollback = tokens.get(1).map(String::as_str) == Some("TO")
                || (matches!(
                    tokens.get(1).map(String::as_str),
                    Some("TRANSACTION" | "WORK")
                ) && tokens.get(2).map(String::as_str) == Some("TO"));
            !is_savepoint_rollback
        }
        Some("SET") if is_mysql => {
            let var = match tokens.get(1).map(String::as_str) {
                Some("SESSION" | "LOCAL") => tokens.get(2).map(String::as_str),
                other => other,
            };
            matches!(
                var,
                Some("AUTOCOMMIT" | "@@AUTOCOMMIT" | "@@SESSION.AUTOCOMMIT" | "@@LOCAL.AUTOCOMMIT")
            )
        }
        _ => false,
    }
}

/// 找出一条导入语句（或批次）中需要用户确认的高危语句，返回去掉注释的原文，供确认框展示。
/// 规则与前端 `dangerousSql.ts` 一致，修改时需同步。
pub fn find_dangerous_statements(dialect: SqlImportDialect, stmt: &str) -> Vec<String> {
    let rules = CommentRules::for_dialect(dialect);
    let parts = import_statement_parts(dialect, stmt);
    // 定义体不在导入时执行，这里只按原文开头匹配，不因注释或空白增加提示。
    if parts.len() > 1 && is_mysql_stored_program_definition(stmt, rules) {
        return parts
            .into_iter()
            .filter(|part| {
                ["TRUNCATE", "DROP DATABASE", "DROP SCHEMA"]
                    .iter()
                    .any(|prefix| starts_with_ignore_ascii_case(part, prefix))
            })
            .collect();
    }
    parts
        .iter()
        .flat_map(|part| {
            let found = dangerous_statements_in_part(dialect, part, rules);
            if !found.is_empty() || !rules.run_conditional {
                return found;
            }
            // 服务器版本低于条件注释的要求时会跳过其内容，因此也按普通注释检查一次。
            let skipped = CommentRules {
                run_conditional: false,
                ..rules
            };
            dangerous_statements_in_part(dialect, part, skipped)
        })
        .collect()
}

fn dangerous_statements_in_part(
    dialect: SqlImportDialect,
    part: &str,
    rules: CommentRules,
) -> Vec<String> {
    // SQL Server 批次内的语句可以不用分号隔开。相关关键字都是保留字，不会是未加引号的标识符，因此检查整个批次。
    let whole_batch = dialect == SqlImportDialect::SqlServer;
    if whole_batch
        && is_sqlserver_routine_definition(&extract_sql_keyword_tokens(part, Some(4), rules))
    {
        return Vec::new();
    }
    let mut words = SqlLexer::new(part, rules)
        .filter(|lexeme| lexeme.kind == LexemeKind::Word)
        .peekable();
    let mut starts = Vec::new();
    let mut at_start = true;
    while let Some(word) = words.next() {
        let next = words
            .peek()
            .map(|next| next.text.to_ascii_uppercase())
            .unwrap_or_default();
        let dangerous = match word.text.to_ascii_uppercase().as_str() {
            "TRUNCATE" => at_start || next == "TABLE",
            "DROP" => next == "DATABASE" || next == "SCHEMA",
            _ => false,
        };
        if dangerous {
            starts.push(word.start);
        }
        if !whole_batch {
            break;
        }
        at_start = false;
    }
    starts
        .iter()
        .enumerate()
        .map(|(i, &start)| {
            let end = starts.get(i + 1).copied().unwrap_or(part.len());
            first_statement_without_comments(&part[start..end], rules)
        })
        .collect()
}

/// 截取到第一个分号为止，注释换成空格。
fn first_statement_without_comments(sql: &str, rules: CommentRules) -> String {
    let mut out = String::new();
    let mut copied = 0;
    for lexeme in SqlLexer::new(sql, rules) {
        if lexeme.text == ";" {
            break;
        }
        out.push_str(&sql[copied..lexeme.start]);
        out.push_str(match lexeme.kind {
            LexemeKind::Comment => " ",
            _ => lexeme.text,
        });
        copied = lexeme.start + lexeme.text.len();
    }
    out.trim_end().to_string()
}

pub fn format_explicit_transaction_error(
    statement_index: u32,
    stmt: &str,
    rollback_outcome: Option<Result<(), String>>,
) -> String {
    let preview = summarize_import_statement(stmt);
    match rollback_outcome {
        None => format!(
            "开启整体事务导入时不支持脚本内包含显式事务控制语句（第 {} 条：{}），请移除相关事务语句或取消勾选「失败或中断时整体回滚」后重试。",
            statement_index, preview
        ),
        Some(Ok(())) => format!(
            "开启整体事务导入时不支持脚本内包含显式事务控制语句（第 {} 条：{}），已回滚此前已执行的语句，请移除相关事务语句或取消勾选「失败或中断时整体回滚」后重试。",
            statement_index, preview
        ),
        Some(Err(rb_err)) => format!(
            "开启整体事务导入时不支持脚本内包含显式事务控制语句（第 {} 条：{}），且回滚事务失败：{}",
            statement_index, preview, rb_err
        ),
    }
}
