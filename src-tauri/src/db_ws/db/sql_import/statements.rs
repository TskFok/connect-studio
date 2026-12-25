//! 导入语句的摘要、关键字切分与显式事务语句识别。

use crate::db_ws::db::sql_script::split_sql_statements;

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

/// 从 SQL 语句中按顺序提取顶层关键字/标识符（跳过空白、注释、引号字符串和方括号标识符）。
fn extract_sql_keyword_tokens(sql: &str, limit: Option<usize>, hash_comments: bool) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut rest = sql;
    while !rest.is_empty() {
        if let Some(max) = limit {
            if tokens.len() >= max {
                break;
            }
        }
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ';');
        if rest.is_empty() {
            break;
        }
        if let Some(after) = rest.strip_prefix("--") {
            rest = after.split_once('\n').map_or("", |(_, tail)| tail);
            continue;
        }
        if hash_comments {
            if let Some(after) = rest.strip_prefix('#') {
                rest = after.split_once('\n').map_or("", |(_, tail)| tail);
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix("/*") {
            rest = after.split_once("*/").map_or("", |(_, tail)| tail);
            continue;
        }
        let first = rest.as_bytes()[0];
        if first == b'\'' {
            let mut inner = &rest[1..];
            while !inner.is_empty() {
                let b = inner.as_bytes()[0];
                if hash_comments && b == b'\\' {
                    inner = &inner[1..];
                    if let Some(ch) = inner.chars().next() {
                        inner = &inner[ch.len_utf8()..];
                    }
                    continue;
                }
                if b == b'\'' {
                    if inner.as_bytes().get(1) == Some(&b'\'') {
                        inner = &inner[2..];
                        continue;
                    }
                    inner = &inner[1..];
                    break;
                }
                let ch = inner.chars().next().unwrap();
                inner = &inner[ch.len_utf8()..];
            }
            rest = inner;
            continue;
        }
        if first == b'"' || first == b'`' || first == b'[' {
            let close = if first == b'[' { b']' } else { first };
            let mut inner = &rest[1..];
            while !inner.is_empty() {
                let b = inner.as_bytes()[0];
                if b == close {
                    if inner.as_bytes().get(1) == Some(&close) {
                        inner = &inner[2..];
                        continue;
                    }
                    inner = &inner[1..];
                    break;
                }
                let ch = inner.chars().next().unwrap();
                inner = &inner[ch.len_utf8()..];
            }
            rest = inner;
            continue;
        }
        if first == b'$' {
            if let Some(tag) = read_pg_dollar_quote_tag_str(rest) {
                let after = &rest[tag.len()..];
                rest = after.split_once(tag).map_or("", |(_, tail)| tail);
                continue;
            }
        }
        if first.is_ascii_alphabetic() || first == b'_' || first == b'@' {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '@' || c == '.'))
                .unwrap_or(rest.len());
            tokens.push(rest[..end].to_ascii_uppercase());
            rest = &rest[end..];
            continue;
        }
        let ch = rest.chars().next().unwrap();
        rest = &rest[ch.len_utf8()..];
    }
    tokens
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
pub fn import_statement_parts(dialect: &str, stmt: &str) -> Vec<String> {
    if dialect.eq_ignore_ascii_case("mysql") && stmt.contains(';') {
        split_sql_statements(stmt)
    } else {
        vec![stmt.to_string()]
    }
}

/// 语句体内的 `BEGIN`、`COMMIT` 与 `END` 不在导入时执行。
fn is_mysql_stored_program_definition(stmt: &str) -> bool {
    let tokens = extract_sql_keyword_tokens(stmt, Some(8), true);
    tokens.first().is_some_and(|token| token == "CREATE")
        && tokens.iter().any(|token| {
            matches!(
                token.as_str(),
                "TRIGGER" | "EVENT" | "PROCEDURE" | "FUNCTION"
            )
        })
}

pub fn is_explicit_transaction_statement(dialect: &str, stmt: &str) -> bool {
    if dialect.eq_ignore_ascii_case("sqlserver") {
        let tokens = extract_sql_keyword_tokens(stmt, None, false);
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

    let is_mysql = dialect.eq_ignore_ascii_case("mysql");
    if is_mysql {
        let parts = import_statement_parts(dialect, stmt);
        if parts.len() > 1 {
            return !is_mysql_stored_program_definition(stmt)
                && parts
                    .iter()
                    .any(|part| is_explicit_transaction_statement(dialect, part));
        }
    }
    let tokens = extract_sql_keyword_tokens(stmt, Some(4), is_mysql);
    match tokens.first().map(String::as_str) {
        Some("BEGIN") => true,
        Some("START") => tokens.get(1).map(String::as_str) == Some("TRANSACTION"),
        Some("COMMIT") => true,
        Some("END") => matches!(
            tokens.get(1).map(String::as_str),
            None | Some("TRANSACTION" | "WORK")
        ),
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
