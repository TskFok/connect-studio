//! 最小的 SQL 词法扫描，用于解析 SQLite、SQL Server 和 MySQL 按原文保存的对象定义。

use std::iter::Peekable;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlTokenKind {
    /// 未加引号的标识符、关键字或数字。
    Word,
    /// 字符串或带引号的标识符，包含引号本身。
    Quoted,
    Comment,
    /// 其他单个字符。
    Symbol,
}

#[derive(Debug, Clone, Copy)]
pub struct SqlToken<'a> {
    pub kind: SqlTokenKind,
    pub text: &'a str,
    /// 词结束处在原文中的字节位置。
    pub end: usize,
}

impl SqlToken<'_> {
    pub fn is(&self, text: &str) -> bool {
        self.text.eq_ignore_ascii_case(text)
    }

    pub fn is_name(&self) -> bool {
        matches!(self.kind, SqlTokenKind::Word | SqlTokenKind::Quoted)
    }
}

/// 逐个返回 `sql` 中的词。SQL Server 的块注释可以嵌套，SQLite 和 MySQL 的不可以。
pub fn sql_tokens(sql: &str, nested_comments: bool) -> impl Iterator<Item = SqlToken<'_>> {
    let mut position = 0;
    std::iter::from_fn(move || {
        let bytes = sql.as_bytes();
        while bytes.get(position)?.is_ascii_whitespace() {
            position += 1;
        }
        let start = position;
        let (kind, end) = match bytes[start] {
            quote @ (b'\'' | b'"' | b'`') => {
                (SqlTokenKind::Quoted, quoted_end(bytes, start, quote))
            }
            b'[' => (SqlTokenKind::Quoted, quoted_end(bytes, start, b']')),
            _ if bytes[start..].starts_with(b"--") => {
                let length = bytes[start..].iter().position(|byte| *byte == b'\n');
                (
                    SqlTokenKind::Comment,
                    length.map_or(sql.len(), |n| start + n),
                )
            }
            _ if bytes[start..].starts_with(b"/*") => (
                SqlTokenKind::Comment,
                block_comment_end(bytes, start, nested_comments),
            ),
            byte if is_word(byte) => {
                let length = bytes[start..].iter().take_while(|b| is_word(**b)).count();
                (SqlTokenKind::Word, start + length)
            }
            _ => (SqlTokenKind::Symbol, start + 1),
        };
        position = end;
        Some(SqlToken {
            kind,
            text: &sql[start..end],
            end,
        })
    })
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b'@' | b'#') || byte >= 0x80
}

/// 引号内连续两个结束引号表示引号本身。
fn quoted_end(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] != quote {
            i += 1;
        } else if bytes.get(i + 1) == Some(&quote) {
            i += 2;
        } else {
            return i + 1;
        }
    }
    bytes.len()
}

fn block_comment_end(bytes: &[u8], start: usize, nested: bool) -> usize {
    let mut depth = 1;
    let mut i = start + 2;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else if nested && bytes[i..].starts_with(b"/*") {
            depth += 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

/// 读取用 `.` 连接的名称，返回最后一段。
pub fn next_qualified_name<'a>(
    tokens: &mut Peekable<impl Iterator<Item = SqlToken<'a>>>,
) -> Option<SqlToken<'a>> {
    loop {
        let name = tokens.next_if(SqlToken::is_name)?;
        let mut qualified = false;
        // `库..表` 省略了中间的架构名。
        while tokens.next_if(|token| token.is(".")).is_some() {
            qualified = true;
        }
        if !qualified {
            return Some(name);
        }
    }
}

/// 从 `body_start` 起的触发器语句体。编辑表单没有位置放头部的注释，将其移到语句体开头以免丢失。
pub fn trigger_body(sql: &str, body_start: usize, nested_comments: bool) -> String {
    sql_tokens(sql, nested_comments)
        .take_while(|token| token.end <= body_start)
        .filter(|token| token.kind == SqlTokenKind::Comment)
        .map(|token| token.text)
        .chain([sql[body_start..].trim()])
        .collect::<Vec<_>>()
        .join("\n")
}

/// 触发器含有编辑表单无法保留的内容时，说明不能用表单编辑的原因。
pub fn trigger_edit_blocked_reason(features: &[&str]) -> Option<String> {
    (!features.is_empty()).then(|| {
        format!(
            "该触发器包含编辑表单无法保留的内容（{}），请在 SQL 编辑器中修改",
            features.join("、")
        )
    })
}
