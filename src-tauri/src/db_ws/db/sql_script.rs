//! 将 SQL 脚本拆成单条语句（支持一次性拆分与面向大文件的流式读取拆分）。
//!
//! SQL 编辑器使用前端 `splitSqlStatements`，规则和此处一致，修改时需同步；
//! 只有 `INSERT ... FORMAT` 数据体和 PostgreSQL 以外的 dollar-quote 前端不识别。
//! SQLite 的 `CREATE TRIGGER` 是唯一体内含分号的语句，按 sqlite3 命令行的规则整条保留，前端同样实现，
//! 见 [`is_sqlite_trigger_definition`]。
//! PostgreSQL 函数与过程的 `BEGIN ATOMIC ... END` 定义体同样整条保留，见 [`RoutineState`]。
//! - 标准方言（PostgreSQL / SQLite）：按分号拆分，尊重单引号/双引号/反引号、
//!   PostgreSQL dollar-quote（`$$` / `$tag$`）、行注释与 `/* */` 块注释（PostgreSQL 的可以嵌套）。
//! - 各方言的行注释与反斜杠规则见 [`SqlImportDialect::starts_line_comment`] 和
//!   [`SqlImportDialect::backslash_escapes`]。
//! - MySQL：在标准分号规则基础上，支持客户端命令 `DELIMITER`。含 `BEGIN ... END` 的触发器、
//!   事件和例程依靠它保持完整，切分器不解析复合语句。
//! - 按分号拆分的方言不返回只有注释的片段，见 [`has_only_comments`]。
//! - SQL Server：按独立行 `GO [count]` 批处理分隔符拆分，尊重引号、方括号标识符与注释。
//! - ClickHouse：在标准分号规则基础上，保留 `INSERT ... FORMAT` 原始数据体中的非行尾分号。

use crate::db_ws::db::clickhouse::{clickhouse_tokens, ClickHouseToken, ClickHouseTokenKind};
use crate::db_ws::models::types::DatabaseType;
use std::collections::VecDeque;
use std::io::{ErrorKind, Read};

/// 流式读取 SQL 文件时的默认块大小（64 KB）。
pub const STREAM_READ_CHUNK_BYTES: usize = 64 * 1024;
/// 单条 SQL 语句的内存保护上限（128 MB），避免未闭合引号/注释或非 SQL 大文件导致内存无限增长。
pub const MAX_IMPORT_STATEMENT_BYTES: usize = 128 * 1024 * 1024;
/// 语句缓冲区超过该容量并在提交语句后收缩，避免单条大 INSERT 长期占用堆内存。
const STATEMENT_BUFFER_SHRINK_THRESHOLD: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlImportDialect {
    Postgres,
    Sqlite,
    MySql,
    SqlServer,
    ClickHouse,
}

impl From<DatabaseType> for SqlImportDialect {
    fn from(database_type: DatabaseType) -> Self {
        match database_type {
            DatabaseType::MySql => Self::MySql,
            DatabaseType::Postgres => Self::Postgres,
            DatabaseType::Sqlite => Self::Sqlite,
            DatabaseType::SqlServer => Self::SqlServer,
            DatabaseType::ClickHouse => Self::ClickHouse,
        }
    }
}

impl SqlImportDialect {
    /// `rest` 是否以 `--` 或 `#` 行注释开头。切分与高危检查共用此规则，
    /// 与前端 `startsSqlLineComment` 一致，修改时需同步。
    /// ClickHouse 的 `//` 不在此列：切分器不识别。
    pub fn starts_line_comment(self, rest: &str) -> bool {
        match self {
            Self::Postgres | Self::Sqlite | Self::SqlServer => rest.starts_with("--"),
            // `--` 后只认 ASCII 空白与控制字符。
            Self::MySql => {
                rest.starts_with('#')
                    || rest.strip_prefix("--").is_some_and(|after| {
                        after.is_empty()
                            || after.starts_with(|c: char| c == ' ' || c.is_ascii_control())
                    })
            }
            Self::ClickHouse => ["--", "# ", "#!"].iter().any(|p| rest.starts_with(p)),
        }
    }

    /// 切分时块注释是否可以嵌套。SQL Server 按批次切分，不使用此规则。
    fn nests_block_comments(self) -> bool {
        self == Self::Postgres
    }

    /// 紧跟在 `before` 之后的 `quote` 所包内容里，反斜杠是否为转义符。切分与高危检查共用此规则，
    /// 与前端 `quoteUsesBackslashEscapes` 一致，修改时需同步。
    pub fn backslash_escapes(self, before: &str, quote: char) -> bool {
        match self {
            // PostgreSQL 只有 E'...'；`date'...'` 里的 e 属于前一个单词。
            Self::Postgres => {
                quote == '\''
                    && before.strip_suffix(['e', 'E']).is_some_and(|head| {
                        !head.ends_with(|c: char| {
                            c.is_ascii_alphanumeric() || matches!(c, '_' | '$') || !c.is_ascii()
                        })
                    })
            }
            Self::MySql => matches!(quote, '\'' | '"'),
            Self::ClickHouse => matches!(quote, '\'' | '"' | '`'),
            Self::Sqlite | Self::SqlServer => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamedSqlStatement {
    pub sql: String,
    /// 当前语句结束时在源文件中的累计字节偏移（含开头已剥离的 UTF-8 BOM）。
    pub bytes_consumed: u64,
}

#[derive(Debug, Clone)]
struct ReadyStatement {
    sql: String,
    remaining: usize,
    bytes_consumed: u64,
}

fn format_read_err(e: std::io::Error) -> String {
    let hint = match e.kind() {
        ErrorKind::PermissionDenied => "（权限不足，请检查文件或目录是否可读写）",
        ErrorKind::NotFound => "（路径不存在或父目录缺失）",
        ErrorKind::AlreadyExists => "（目标已存在）",
        _ => "",
    };
    format!("读取 SQL 文件失败{}: {}", hint, e)
}

fn read_ignoring_interrupt<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<usize, String> {
    loop {
        match reader.read(buf) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(format_read_err(e)),
        }
    }
}

struct Utf8ChunkReader<R: Read> {
    reader: R,
    chunk_size: usize,
    buf: Vec<u8>,
    carry: [u8; 4],
    carry_len: usize,
    bom_checked: bool,
    bom_buf: [u8; 3],
    bom_len: usize,
    eof: bool,
    utf8_bytes_emitted: u64,
}

impl<R: Read> Utf8ChunkReader<R> {
    fn new(reader: R, chunk_size: usize) -> Self {
        let chunk_size = chunk_size.max(1);
        Self {
            reader,
            chunk_size,
            buf: vec![0u8; chunk_size + 4],
            carry: [0u8; 4],
            carry_len: 0,
            bom_checked: false,
            bom_buf: [0u8; 3],
            bom_len: 0,
            eof: false,
            utf8_bytes_emitted: 0,
        }
    }

    fn total_bytes_emitted(&self) -> u64 {
        self.utf8_bytes_emitted
    }

    /// 读取下一段有效 UTF-8 数据到 `self.buf[..len]`，返回 `(valid_len, chunk_start_offset)`。
    fn read_next_valid_len(&mut self) -> Result<Option<(usize, u64)>, String> {
        if self.eof {
            return Ok(None);
        }

        if !self.bom_checked {
            while self.bom_len < 3 {
                let n =
                    read_ignoring_interrupt(&mut self.reader, &mut self.bom_buf[self.bom_len..])?;
                if n == 0 {
                    self.bom_checked = true;
                    self.eof = true;
                    if self.bom_len == 0 {
                        return Ok(None);
                    }
                    self.buf[..self.bom_len].copy_from_slice(&self.bom_buf[..self.bom_len]);
                    std::str::from_utf8(&self.buf[..self.bom_len])
                        .map_err(|_| "文件不是有效 UTF-8 文本".to_string())?;
                    let start = self.utf8_bytes_emitted;
                    self.utf8_bytes_emitted += self.bom_len as u64;
                    return Ok(Some((self.bom_len, start)));
                }
                self.bom_len += n;
            }
            self.bom_checked = true;
            if self.bom_buf == [0xEF, 0xBB, 0xBF] {
                self.utf8_bytes_emitted = 3;
                self.carry_len = 0;
            } else {
                self.carry[..3].copy_from_slice(&self.bom_buf);
                self.carry_len = 3;
            }
        }

        loop {
            if self.carry_len > 0 {
                self.buf[..self.carry_len].copy_from_slice(&self.carry[..self.carry_len]);
            }
            let read_end = self.carry_len + self.chunk_size;
            let n =
                read_ignoring_interrupt(&mut self.reader, &mut self.buf[self.carry_len..read_end])?;
            if n == 0 {
                self.eof = true;
                if self.carry_len == 0 {
                    return Ok(None);
                }
                let total = self.carry_len;
                self.carry_len = 0;
                std::str::from_utf8(&self.buf[..total])
                    .map_err(|_| "文件不是有效 UTF-8 文本".to_string())?;
                let start = self.utf8_bytes_emitted;
                self.utf8_bytes_emitted += total as u64;
                return Ok(Some((total, start)));
            }

            let total = self.carry_len + n;
            match std::str::from_utf8(&self.buf[..total]) {
                Ok(_) => {
                    self.carry_len = 0;
                    let start = self.utf8_bytes_emitted;
                    self.utf8_bytes_emitted += total as u64;
                    return Ok(Some((total, start)));
                }
                Err(err) => {
                    if err.error_len().is_some() {
                        return Err("文件不是有效 UTF-8 文本".to_string());
                    }
                    let valid_len = err.valid_up_to();
                    let rem = total - valid_len;
                    self.carry[..rem].copy_from_slice(&self.buf[valid_len..total]);
                    self.carry_len = rem;
                    if valid_len > 0 {
                        let start = self.utf8_bytes_emitted;
                        self.utf8_bytes_emitted += valid_len as u64;
                        return Ok(Some((valid_len, start)));
                    }
                }
            }
        }
    }

    fn chunk_str(&self, len: usize) -> &str {
        // 调用方仅传入 read_next_valid_len 验证过的长度。
        std::str::from_utf8(&self.buf[..len]).expect("validated utf-8 chunk")
    }
}

fn check_statement_size_limit(len: usize, max_bytes: usize) -> Result<(), String> {
    if len > max_bytes {
        let max_mb = (max_bytes as f64 / (1024.0 * 1024.0)).max(0.01);
        let limit_label = if max_bytes >= 1024 * 1024 && max_bytes.is_multiple_of(1024 * 1024) {
            format!("{} MB", max_bytes / (1024 * 1024))
        } else if max_bytes >= 1024 * 1024 {
            format!("{:.1} MB", max_mb)
        } else {
            format!("{} 字节", max_bytes)
        };
        return Err(format!(
            "单条 SQL 语句过大（超过 {}），请拆分语句或检查是否存在未闭合的引号或注释。",
            limit_label
        ));
    }
    Ok(())
}

fn clear_and_maybe_shrink(buf: &mut String) {
    if buf.capacity() > STATEMENT_BUFFER_SHRINK_THRESHOLD {
        *buf = String::new();
    } else {
        buf.clear();
    }
}

/// `rest` 为块注释 `/*` 之后的内容，返回注释结束的位置；未闭合时为 `None`。
fn block_comment_end(dialect: SqlImportDialect, rest: &str) -> Option<usize> {
    let mut depth = 1;
    let mut pos = 0;
    loop {
        pos += rest[pos..].find(['*', '/'])?;
        if rest[pos..].starts_with("*/") {
            pos += 2;
            depth -= 1;
            if depth == 0 {
                return Some(pos);
            }
        } else if dialect.nests_block_comments() && rest[pos..].starts_with("/*") {
            pos += 2;
            depth += 1;
        } else {
            pos += 1;
        }
    }
}

/// `sql` 以完整的注释开头时返回其后的内容；不是注释或块注释未闭合时为 `None`。
fn skip_comment(dialect: SqlImportDialect, sql: &str) -> Option<&str> {
    if dialect.starts_line_comment(sql) {
        return Some(sql.split_once('\n').map_or("", |(_, rest)| rest));
    }
    let rest = sql.strip_prefix("/*")?;
    block_comment_end(dialect, rest).map(|end| &rest[end..])
}

fn strip_leading_sql_comments(dialect: SqlImportDialect, sql: &str) -> &str {
    let mut rest = sql.trim_start();
    while let Some(after) = skip_comment(dialect, rest) {
        rest = after.trim_start();
    }
    // 未闭合的块注释一直延续到末尾。
    if rest.starts_with("/*") {
        ""
    } else {
        rest
    }
}

/// `sql` 是否只有空白与注释，发送后服务器无事可做，多数引擎还会报错。
/// MySQL 的条件注释会被执行；未闭合的块注释可能吞掉了后面的语句，留给服务器报错。
fn has_only_comments(dialect: SqlImportDialect, sql: &str) -> bool {
    let mut rest = sql.trim_start();
    while !rest.is_empty() {
        if dialect == SqlImportDialect::MySql
            && (rest.starts_with("/*!") || rest.starts_with("/*M!"))
        {
            return false;
        }
        match skip_comment(dialect, rest) {
            Some(after) => rest = after.trim_start(),
            None => return false,
        }
    }
    true
}

/// 跳过空白与注释后的第一个单词及其后的内容；开头不是单词时返回空单词。
fn next_sqlite_word(sql: &str) -> (&str, &str) {
    let sql = strip_leading_sql_comments(SqlImportDialect::Sqlite, sql);
    let end = sql
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c.is_ascii())
        .unwrap_or(sql.len());
    sql.split_at(end)
}

/// `[EXPLAIN [QUERY PLAN]] CREATE [TEMP | TEMPORARY] TRIGGER …`。
/// 与前端 `SQLITE_TRIGGER_DEFINITION` 一致，修改时需同步。
fn is_sqlite_trigger_definition(sql: &str) -> bool {
    let (mut word, mut rest) = next_sqlite_word(sql);
    let mut skip = |expected: &[&str]| {
        let matched = expected.iter().any(|e| word.eq_ignore_ascii_case(e));
        if matched {
            (word, rest) = next_sqlite_word(rest);
        }
        matched
    };
    if skip(&["EXPLAIN"]) && skip(&["QUERY"]) {
        skip(&["PLAN"]);
    }
    if !skip(&["CREATE"]) {
        return false;
    }
    skip(&["TEMP", "TEMPORARY"]);
    skip(&["TRIGGER"])
}

/// PostgreSQL `CREATE [OR REPLACE] FUNCTION | PROCEDURE ... BEGIN ATOMIC ... END` 的识别进度。
///
/// 定义体内的分号不结束语句。与 psql 相同，用未加引号的 `CASE` 和 `END` 配对找到结尾；
/// 不加引号的列别名 `AS end` 因此会被误判，`pg_get_functiondef` 的输出总是给它加引号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoutineState {
    Start,
    Create,
    Header,
    Begin,
    /// 位于定义体内，值为尚未结束的 `BEGIN` 与 `CASE` 层数。
    Body(usize),
    /// 不是函数或过程定义，或者定义体已经结束。
    Other,
}

impl RoutineState {
    /// 读到下一个未加引号的单词后的状态。与前端 `nextRoutineState` 一致，修改时需同步。
    fn next(self, word: &str) -> Self {
        let is = |keyword: &str| word.eq_ignore_ascii_case(keyword);
        match self {
            Self::Start if is("CREATE") => Self::Create,
            Self::Create if is("OR") || is("REPLACE") => Self::Create,
            Self::Create if is("FUNCTION") || is("PROCEDURE") => Self::Header,
            Self::Start | Self::Create | Self::Other => Self::Other,
            Self::Begin if is("ATOMIC") => Self::Body(1),
            Self::Header | Self::Begin if is("BEGIN") => Self::Begin,
            Self::Header | Self::Begin => Self::Header,
            Self::Body(depth) if is("CASE") => Self::Body(depth + 1),
            Self::Body(1) if is("END") => Self::Other,
            Self::Body(depth) if is("END") => Self::Body(depth - 1),
            Self::Body(depth) => Self::Body(depth),
        }
    }
}

fn current_line_is_only_whitespace(s: &str) -> bool {
    let tail = match s.rfind(['\n', '\r']) {
        Some(pos) => &s[pos + 1..],
        None => s,
    };
    tail.chars().all(char::is_whitespace)
}

/// ClickHouse `INSERT ... FORMAT <格式名>` 的识别进度。
///
/// 列名、表名、别名和函数也可以叫 `format`。与服务器相同，只有括号外、前一个名称或表达式
/// 已经结束时，`FORMAT` 才开始子句；`VALUES` 之后都是数据，不再有子句。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClickHouseFormatState {
    Start,
    /// 位于 `INSERT` 之后、数据之前，`depth` 为括号层数。
    Header {
        depth: usize,
        previous: ClickHouseHeaderToken,
    },
    NotFormatInsert,
    FormatInsert,
}

/// `INSERT` 语句头中前一个词的作用，决定下一个词是名称还是关键字。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClickHouseHeaderToken {
    /// 之后应为名称或表达式。
    ExpectsOperand,
    Dot,
    /// 名称或表达式已经结束。
    OperandEnd,
    /// `FORMAT` 子句的关键字，之后应为格式名。
    Format,
}

impl ClickHouseFormatState {
    /// 读到下一个词后的状态。
    fn next(self, token: ClickHouseToken<'_>) -> Self {
        use ClickHouseHeaderToken::{Dot, ExpectsOperand, Format, OperandEnd};
        /// 这些词之后是名称或表达式，如 `ORDER BY format`。
        const OPERAND_FOLLOWS: &[&str] = &[
            "INSERT",
            "INTO",
            "TABLE",
            "FUNCTION",
            "WITH",
            "RECURSIVE",
            "SELECT",
            "DISTINCT",
            "EXCEPT",
            "AS",
            "FROM",
            "JOIN",
            "ON",
            "USING",
            "WHERE",
            "PREWHERE",
            "HAVING",
            "QUALIFY",
            "BY",
            "WINDOW",
            "OVER",
            "INTERVAL",
            "AND",
            "OR",
            "NOT",
            "IN",
            "LIKE",
            "ILIKE",
            "REGEXP",
            "BETWEEN",
            "DIV",
            "MOD",
            "CASE",
            "WHEN",
            "THEN",
            "ELSE",
        ];

        let (mut depth, previous) = match self {
            Self::Header { depth, previous } => (depth, previous),
            Self::Start if token.is_word("INSERT") => (0, ExpectsOperand),
            Self::Start => return Self::NotFormatInsert,
            Self::NotFormatInsert | Self::FormatInsert => return self,
        };
        let starts_clause = depth == 0 && previous == OperandEnd;
        let previous = match token.kind {
            // `DISTINCT ON (a) format FROM t` 与 `TOP 1 format FROM t` 中的 format 是列名。
            ClickHouseTokenKind::Word | ClickHouseTokenKind::Quoted
                if previous == Format && !token.is_word("FROM") && !token.is_word("AS") =>
            {
                return Self::FormatInsert;
            }
            ClickHouseTokenKind::Word if starts_clause && token.is_word("VALUES") => {
                return Self::NotFormatInsert;
            }
            ClickHouseTokenKind::Word if starts_clause && token.is_word("FORMAT") => Format,
            ClickHouseTokenKind::Word
                if previous != Dot && OPERAND_FOLLOWS.iter().any(|word| token.is_word(word)) =>
            {
                ExpectsOperand
            }
            ClickHouseTokenKind::Word | ClickHouseTokenKind::Quoted => OperandEnd,
            ClickHouseTokenKind::Symbol if token.is_symbol("([{") => {
                depth += 1;
                ExpectsOperand
            }
            ClickHouseTokenKind::Symbol if token.is_symbol(")]}") => {
                depth = depth.saturating_sub(1);
                OperandEnd
            }
            ClickHouseTokenKind::Symbol if token.is_symbol(".") => Dot,
            // `SELECT *` 的星号代表所有列，`a * b` 的是乘号。
            ClickHouseTokenKind::Symbol if token.is_symbol("*") && previous != OperandEnd => {
                OperandEnd
            }
            ClickHouseTokenKind::Symbol => ExpectsOperand,
        };
        Self::Header { depth, previous }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SemicolonPending {
    None,
    /// 可能开始行注释的 `-`、`--` 或 `#`，需看下一个字符才能判断。
    LineComment(&'static str),
    Slash,
    BlockCommentStar,
    /// 可嵌套的块注释内的 `/`。
    BlockCommentSlash,
    DollarTag(String),
    /// 已匹配的自定义分隔符前缀。
    Delimiter(String),
    /// `DELIMITER` 之后、换行之前的内容。
    DelimiterCommand(String),
    ClickHouseLineSemicolon {
        ws_after: String,
        semi_end_offset: u64,
    },
}

const DELIMITER_COMMAND: &str = "DELIMITER";

struct SemicolonSplitter {
    dialect: SqlImportDialect,
    /// `DELIMITER` 设置的分隔符；为 `None` 时按分号拆分。
    delimiter: Option<String>,
    max_statement_bytes: usize,
    current: String,
    /// 当前所在的引号。
    quote: Option<char>,
    backslash_escapes: bool,
    /// 最近一个引号在 `current` 中的结束位置。
    quote_end: Option<usize>,
    dollar_quote_tag: Option<(String, usize)>,
    in_line_comment: bool,
    /// 块注释的嵌套层数；只有 PostgreSQL 会超过 1。
    comment_depth: usize,
    escaped: bool,
    pending: SemicolonPending,
    clickhouse_format_state: ClickHouseFormatState,
    /// `current` 中已计入 `clickhouse_format_state` 的长度。
    clickhouse_format_scanned_len: usize,
    /// SQLite 触发器体内最近一个分号之后的位置；不在触发器定义中时为 `None`。
    sqlite_trigger_segment: Option<usize>,
    /// 仅用于 PostgreSQL。
    routine: RoutineState,
    /// 正在读取的单词在 `current` 中的起始位置。
    word_start: Option<usize>,
}

impl SemicolonSplitter {
    fn new(dialect: SqlImportDialect, max_statement_bytes: usize) -> Self {
        Self {
            dialect,
            delimiter: None,
            max_statement_bytes,
            current: String::new(),
            quote: None,
            backslash_escapes: false,
            quote_end: None,
            dollar_quote_tag: None,
            in_line_comment: false,
            comment_depth: 0,
            escaped: false,
            pending: SemicolonPending::None,
            clickhouse_format_state: ClickHouseFormatState::Start,
            clickhouse_format_scanned_len: 0,
            sqlite_trigger_segment: None,
            routine: RoutineState::Start,
            word_start: None,
        }
    }

    fn reset_statement_state(&mut self) {
        clear_and_maybe_shrink(&mut self.current);
        self.quote_end = None;
        self.clickhouse_format_state = ClickHouseFormatState::Start;
        self.clickhouse_format_scanned_len = 0;
        self.sqlite_trigger_segment = None;
        self.routine = RoutineState::Start;
        self.word_start = None;
    }

    /// 在写入代码字符 `c` 之前调用：单词读完时更新 [`RoutineState`]。
    fn track_routine_word(&mut self, c: char) {
        if self.dialect != SqlImportDialect::Postgres || self.routine == RoutineState::Other {
            return;
        }
        let starts_word = c.is_ascii_alphabetic() || c == '_' || !c.is_ascii();
        match self.word_start {
            None if starts_word => self.word_start = Some(self.current.len()),
            Some(start) if !(starts_word || c.is_ascii_digit() || c == '$') => {
                self.word_start = None;
                // `t.end` 是列名。
                if !self.current[..start].ends_with('.') {
                    self.routine = self.routine.next(&self.current[start..]);
                }
            }
            _ => {}
        }
    }

    /// 当前分号是否位于 SQLite 触发器体内。只有 `; END ;` 才结束定义，与 sqlite3 命令行一致；
    /// `CASE … END;` 的 END 前面不是分号，不会误判。
    fn semicolon_inside_sqlite_trigger(&self) -> bool {
        if self.dialect != SqlImportDialect::Sqlite {
            return false;
        }
        match self.sqlite_trigger_segment {
            None => is_sqlite_trigger_definition(&self.current),
            Some(start) => {
                let (word, rest) = next_sqlite_word(&self.current[start..]);
                !(word.eq_ignore_ascii_case("END")
                    && strip_leading_sql_comments(self.dialect, rest).is_empty())
            }
        }
    }

    fn emit_current(&mut self, bytes_consumed: u64, out: &mut VecDeque<ReadyStatement>) {
        let trimmed = self.current.trim();
        if !has_only_comments(self.dialect, trimmed) {
            out.push_back(ReadyStatement {
                sql: trimmed.to_string(),
                remaining: 1,
                bytes_consumed,
            });
        }
        self.reset_statement_state();
    }

    fn push_char(&mut self, c: char) -> Result<(), String> {
        self.current.push(c);
        check_statement_size_limit(self.current.len(), self.max_statement_bytes)
    }

    fn push_str(&mut self, s: &str) -> Result<(), String> {
        self.current.push_str(s);
        check_statement_size_limit(self.current.len(), self.max_statement_bytes)
    }

    /// 双写引号与 PostgreSQL 换行续写（中间只有空白或注释）都属于同一个字符串，沿用开头的规则。
    fn continues_quote(&self, quote: char) -> bool {
        self.quote_end.is_some_and(|end| {
            self.current[..end].ends_with(quote)
                && strip_leading_sql_comments(self.dialect, &self.current[end..]).is_empty()
        })
    }

    /// 紧跟在标识符之后的 `$` 属于标识符（如 `a$b$`），不开始 dollar-quote。
    fn ends_with_identifier(&self) -> bool {
        let code = &self.current[self.quote_end.unwrap_or(0)..];
        let word = code
            .rfind(|c: char| c.is_ascii() && !c.is_ascii_alphanumeric() && c != '_' && c != '$')
            .map_or(code, |end| &code[end + 1..]);
        word.starts_with(|c: char| !c.is_ascii_digit() && c != '$')
    }

    /// 当前语句除注释外只有 `DELIMITER` 一词。
    fn at_delimiter_command(&self) -> bool {
        let Some(start) = self.current.len().checked_sub(DELIMITER_COMMAND.len()) else {
            return false;
        };
        self.dialect == SqlImportDialect::MySql
            && self.current.as_bytes()[start..].eq_ignore_ascii_case(DELIMITER_COMMAND.as_bytes())
            && strip_leading_sql_comments(self.dialect, &self.current).len()
                == DELIMITER_COMMAND.len()
    }

    /// 与 mysql 客户端一致：取第一个词作为分隔符，可带引号。缺少分隔符时保留原文，由服务器报错。
    fn apply_delimiter_command(&mut self, argument: &str) -> Result<(), String> {
        let delimiter = argument
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_matches(['\'', '"']);
        if delimiter.is_empty() {
            return self.push_str(argument);
        }
        self.delimiter = (delimiter != ";").then(|| delimiter.to_string());
        // 命令之前的注释留给下一条语句。
        self.current
            .truncate(self.current.len() - DELIMITER_COMMAND.len());
        Ok(())
    }

    /// 当前语句是否已进入 `INSERT ... FORMAT` 数据体。
    ///
    /// 只在引号与注释之外遇到 `;` 或 `#` 时调用，此时 `current` 末尾的词已经完整。
    /// 每次只读取新增内容，得出结论后不再读取，长数据体的总时间为 O(N)。
    fn is_clickhouse_format_insert(&mut self) -> bool {
        use ClickHouseFormatState::{FormatInsert, NotFormatInsert};

        let mut state = self.clickhouse_format_state;
        if !matches!(state, FormatInsert | NotFormatInsert) {
            for token in clickhouse_tokens(&self.current[self.clickhouse_format_scanned_len..]) {
                state = state.next(token);
                if matches!(state, FormatInsert | NotFormatInsert) {
                    break;
                }
            }
            self.clickhouse_format_state = state;
            self.clickhouse_format_scanned_len = self.current.len();
        }
        state == FormatInsert
    }

    fn feed_chunk(
        &mut self,
        chunk: &str,
        chunk_start_offset: u64,
        out: &mut VecDeque<ReadyStatement>,
    ) -> Result<(), String> {
        for (rel_idx, c) in chunk.char_indices() {
            let char_end_offset = chunk_start_offset + (rel_idx + c.len_utf8()) as u64;
            self.feed_char(c, char_end_offset, out)?;
        }
        Ok(())
    }

    fn feed_char(
        &mut self,
        c: char,
        char_end_offset: u64,
        out: &mut VecDeque<ReadyStatement>,
    ) -> Result<(), String> {
        match std::mem::replace(&mut self.pending, SemicolonPending::None) {
            SemicolonPending::None => {}
            SemicolonPending::LineComment("-") if c == '-' => {
                self.pending = SemicolonPending::LineComment("--");
                return Ok(());
            }
            SemicolonPending::LineComment(marker) => {
                if self.dialect.starts_line_comment(&format!("{marker}{c}")) {
                    self.push_str(marker)?;
                    self.in_line_comment = true;
                    // `c` 属于注释内容，由下面的行注释状态处理
                } else {
                    self.push_str(&marker[..1])?;
                    if marker == "--" {
                        // 第二个 `-` 仍可能开始注释（`--- x`）或自定义分隔符，重新匹配。
                        self.feed_char('-', char_end_offset, out)?;
                        return self.feed_char(c, char_end_offset, out);
                    }
                    // 不是注释，继续在常规状态处理当前字符 `c`
                }
            }
            SemicolonPending::Slash => {
                if c == '*' {
                    self.push_str("/*")?;
                    self.comment_depth = 1;
                    return Ok(());
                }
                self.push_char('/')?;
            }
            SemicolonPending::BlockCommentStar => {
                if c == '/' {
                    self.push_str("*/")?;
                    self.comment_depth -= 1;
                    return Ok(());
                }
                if c == '*' {
                    self.push_char('*')?;
                    self.pending = SemicolonPending::BlockCommentStar;
                    return Ok(());
                }
                self.push_char('*')?;
                // 继续在块注释状态处理 `c`
            }
            SemicolonPending::BlockCommentSlash => {
                self.push_char('/')?;
                if c == '*' {
                    self.push_char('*')?;
                    self.comment_depth += 1;
                    return Ok(());
                }
                // 继续在块注释状态处理 `c`
            }
            SemicolonPending::DollarTag(mut buf) => {
                if c == '$' {
                    buf.push('$');
                    self.push_str(&buf)?;
                    let body_start = self.current.len();
                    self.dollar_quote_tag = Some((buf, body_start));
                    return Ok(());
                }
                let valid_tag_char = c.is_ascii_alphabetic()
                    || c == '_'
                    || !c.is_ascii()
                    || (buf.len() > 1 && c.is_ascii_digit());
                if valid_tag_char {
                    buf.push(c);
                    check_statement_size_limit(
                        self.current.len() + buf.len(),
                        self.max_statement_bytes,
                    )?;
                    self.pending = SemicolonPending::DollarTag(buf);
                    return Ok(());
                }
                self.push_str(&buf)?;
                // 非 dollar-quote 标签，继续按常规状态处理 `c`
            }
            SemicolonPending::Delimiter(mut matched) => {
                matched.push(c);
                let delimiter = self.delimiter.as_deref().unwrap_or_default();
                if matched == delimiter {
                    self.emit_current(char_end_offset, out);
                    return Ok(());
                }
                if delimiter.starts_with(&matched) {
                    self.pending = SemicolonPending::Delimiter(matched);
                    return Ok(());
                }
                // 分隔符不从首字符开始：首字符按普通代码处理，其余字符重新匹配。
                let mut chars = matched.chars();
                if let Some(first) = chars.next() {
                    self.feed_code_char(first, char_end_offset, out)?;
                }
                for rest in chars {
                    self.feed_char(rest, char_end_offset, out)?;
                }
                return Ok(());
            }
            SemicolonPending::DelimiterCommand(mut argument) => {
                argument.push(c);
                if c == '\n' {
                    return self.apply_delimiter_command(&argument);
                }
                check_statement_size_limit(
                    self.current.len() + argument.len(),
                    self.max_statement_bytes,
                )?;
                self.pending = SemicolonPending::DelimiterCommand(argument);
                return Ok(());
            }
            SemicolonPending::ClickHouseLineSemicolon {
                mut ws_after,
                semi_end_offset,
            } => {
                if c == '\n' || c == '\r' {
                    self.emit_current(char_end_offset, out);
                    return Ok(());
                }
                if c.is_whitespace() {
                    ws_after.push(c);
                    check_statement_size_limit(
                        self.current.len() + 1 + ws_after.len(),
                        self.max_statement_bytes,
                    )?;
                    self.pending = SemicolonPending::ClickHouseLineSemicolon {
                        ws_after,
                        semi_end_offset,
                    };
                    return Ok(());
                }
                self.push_char(';')?;
                self.push_str(&ws_after)?;
                // `;` 后面同行存在非空白字符，不是独立行终止符，继续按常规状态处理 `c`
                let _ = semi_end_offset;
            }
        }

        if self.dollar_quote_tag.is_some() {
            self.push_char(c)?;
            let closed = self
                .dollar_quote_tag
                .as_ref()
                .is_some_and(|(tag, body_start)| {
                    c == '$'
                        && self.current.len() - *body_start >= tag.len()
                        && self.current[*body_start..].ends_with(tag.as_str())
                });
            if closed {
                self.dollar_quote_tag = None;
                self.quote_end = Some(self.current.len());
            }
            return Ok(());
        }

        if self.in_line_comment {
            self.push_char(c)?;
            if c == '\n' {
                self.in_line_comment = false;
            }
            return Ok(());
        }

        if self.comment_depth > 0 {
            if c == '*' {
                self.pending = SemicolonPending::BlockCommentStar;
                return Ok(());
            }
            if c == '/' && self.dialect.nests_block_comments() {
                self.pending = SemicolonPending::BlockCommentSlash;
                return Ok(());
            }
            self.push_char(c)?;
            return Ok(());
        }

        if self.escaped {
            self.push_char(c)?;
            self.escaped = false;
            return Ok(());
        }

        if c == '\\' && self.quote.is_some() && self.backslash_escapes {
            self.escaped = true;
            self.push_char(c)?;
            return Ok(());
        }

        if let Some(quote) = self.quote {
            self.push_char(c)?;
            if c == quote {
                self.quote = None;
                self.quote_end = Some(self.current.len());
            }
            return Ok(());
        }

        if let Some(delimiter) = &self.delimiter {
            if delimiter.starts_with(c) {
                if delimiter.len() == c.len_utf8() {
                    self.emit_current(char_end_offset, out);
                } else {
                    self.pending = SemicolonPending::Delimiter(c.to_string());
                }
                return Ok(());
            }
        }
        self.feed_code_char(c, char_end_offset, out)
    }

    /// 处理引号与注释之外、不属于自定义分隔符的字符。
    fn feed_code_char(
        &mut self,
        c: char,
        char_end_offset: u64,
        out: &mut VecDeque<ReadyStatement>,
    ) -> Result<(), String> {
        self.track_routine_word(c);
        if c.is_whitespace() {
            if self.current.is_empty() {
                return Ok(());
            }
            if self.at_delimiter_command() {
                self.pending = SemicolonPending::DelimiterCommand(String::new());
                return self.feed_char(c, char_end_offset, out);
            }
        }
        if c == '-' {
            self.pending = SemicolonPending::LineComment("-");
            return Ok(());
        }
        if c == '#' {
            if self.dialect == SqlImportDialect::ClickHouse && self.is_clickhouse_format_insert() {
                // FORMAT 数据体不是 SQL：`#` 之后到行尾按原样保留，其中的引号不参与匹配。
                self.push_char(c)?;
                self.in_line_comment = true;
            } else {
                self.pending = SemicolonPending::LineComment("#");
            }
            return Ok(());
        }
        if c == '/' {
            self.pending = SemicolonPending::Slash;
            return Ok(());
        }
        if matches!(c, '\'' | '"' | '`') {
            if !self.continues_quote(c) {
                self.backslash_escapes = self.dialect.backslash_escapes(&self.current, c);
            }
            self.quote = Some(c);
            return self.push_char(c);
        }
        // 分隔符含 `$`（如 `$$`）时，`$` 不再表示 dollar-quote。
        if c == '$'
            && !self.delimiter.as_ref().is_some_and(|d| d.contains('$'))
            && !self.ends_with_identifier()
        {
            self.pending = SemicolonPending::DollarTag("$".to_string());
            return Ok(());
        }
        if c == ';' && self.delimiter.is_none() {
            if self.dialect == SqlImportDialect::ClickHouse && self.is_clickhouse_format_insert() {
                if current_line_is_only_whitespace(&self.current) {
                    self.pending = SemicolonPending::ClickHouseLineSemicolon {
                        ws_after: String::new(),
                        semi_end_offset: char_end_offset,
                    };
                } else {
                    self.push_char(';')?;
                }
                return Ok(());
            }
            if matches!(self.routine, RoutineState::Body(_)) {
                return self.push_char(';');
            }
            if self.semicolon_inside_sqlite_trigger() {
                self.push_char(';')?;
                self.sqlite_trigger_segment = Some(self.current.len());
                return Ok(());
            }
            self.emit_current(char_end_offset, out);
            return Ok(());
        }
        self.push_char(c)
    }

    fn finish(
        &mut self,
        total_bytes: u64,
        out: &mut VecDeque<ReadyStatement>,
    ) -> Result<(), String> {
        match std::mem::replace(&mut self.pending, SemicolonPending::None) {
            SemicolonPending::None => {}
            SemicolonPending::LineComment(marker) => self.push_str(marker)?,
            SemicolonPending::Slash | SemicolonPending::BlockCommentSlash => self.push_char('/')?,
            SemicolonPending::BlockCommentStar => self.push_char('*')?,
            SemicolonPending::DollarTag(buf) | SemicolonPending::Delimiter(buf) => {
                self.push_str(&buf)?
            }
            SemicolonPending::DelimiterCommand(argument) => {
                self.apply_delimiter_command(&argument)?
            }
            SemicolonPending::ClickHouseLineSemicolon { .. } => {
                // EOF 处的独立行分号属于有效语句终止符
                self.emit_current(total_bytes, out);
                return Ok(());
            }
        }
        self.emit_current(total_bytes, out);
        Ok(())
    }
}

#[derive(Debug, Default, Clone)]
struct SqlServerBatchParseState {
    in_single: bool,
    in_double: bool,
    in_bracket: bool,
    /// 块注释的嵌套层数。
    comment_depth: usize,
}

fn sqlserver_go_repeat_count(line: &str) -> Option<usize> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_comment = trimmed
        .split_once("--")
        .map(|(head, _)| head.trim())
        .unwrap_or(trimmed);
    let mut parts = without_comment.split_whitespace();
    let first = parts.next()?;
    if !first.eq_ignore_ascii_case("GO") {
        return None;
    }
    let Some(count) = parts.next() else {
        return Some(1);
    };
    if parts.next().is_some() {
        return None;
    }
    let count = count.parse::<usize>().ok()?;
    (count > 0).then_some(count)
}

fn update_sqlserver_batch_parse_state(line: &str, state: &mut SqlServerBatchParseState) {
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if state.comment_depth > 0 {
            if c == '*' && chars.peek() == Some(&'/') {
                chars.next();
                state.comment_depth -= 1;
            } else if c == '/' && chars.peek() == Some(&'*') {
                chars.next();
                state.comment_depth += 1;
            }
            continue;
        }
        if state.in_single {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                } else {
                    state.in_single = false;
                }
            }
            continue;
        }
        if state.in_double {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                } else {
                    state.in_double = false;
                }
            }
            continue;
        }
        if state.in_bracket {
            if c == ']' {
                if chars.peek() == Some(&']') {
                    chars.next();
                } else {
                    state.in_bracket = false;
                }
            }
            continue;
        }

        if c == '-' && chars.peek() == Some(&'-') {
            break;
        }
        if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            state.comment_depth = 1;
            continue;
        }
        match c {
            '\'' => state.in_single = true,
            '"' => state.in_double = true,
            '[' => state.in_bracket = true,
            _ => {}
        }
    }
}

struct SqlServerBatchSplitter {
    max_statement_bytes: usize,
    state: SqlServerBatchParseState,
    current: String,
    line_buf: String,
}

impl SqlServerBatchSplitter {
    fn new(max_statement_bytes: usize) -> Self {
        Self {
            max_statement_bytes,
            state: SqlServerBatchParseState::default(),
            current: String::new(),
            line_buf: String::new(),
        }
    }

    fn process_complete_line(
        &mut self,
        line_end_offset: u64,
        out: &mut VecDeque<ReadyStatement>,
    ) -> Result<(), String> {
        let can_split = !self.state.in_single
            && !self.state.in_double
            && !self.state.in_bracket
            && self.state.comment_depth == 0;
        if can_split {
            if let Some(repeat) =
                sqlserver_go_repeat_count(self.line_buf.trim_end_matches(['\r', '\n']))
            {
                let batch = self.current.trim();
                if !batch.is_empty() {
                    out.push_back(ReadyStatement {
                        sql: batch.to_string(),
                        remaining: repeat,
                        bytes_consumed: line_end_offset,
                    });
                }
                clear_and_maybe_shrink(&mut self.current);
                clear_and_maybe_shrink(&mut self.line_buf);
                return Ok(());
            }
        }
        update_sqlserver_batch_parse_state(&self.line_buf, &mut self.state);
        self.current.push_str(&self.line_buf);
        clear_and_maybe_shrink(&mut self.line_buf);
        check_statement_size_limit(self.current.len(), self.max_statement_bytes)
    }

    fn feed_chunk(
        &mut self,
        chunk: &str,
        chunk_start_offset: u64,
        out: &mut VecDeque<ReadyStatement>,
    ) -> Result<(), String> {
        let mut offset = chunk_start_offset;
        for segment in chunk.split_inclusive('\n') {
            offset += segment.len() as u64;
            self.line_buf.push_str(segment);
            check_statement_size_limit(
                self.current.len() + self.line_buf.len(),
                self.max_statement_bytes,
            )?;
            if segment.ends_with('\n') {
                self.process_complete_line(offset, out)?;
            }
        }
        Ok(())
    }

    fn finish(
        &mut self,
        total_bytes: u64,
        out: &mut VecDeque<ReadyStatement>,
    ) -> Result<(), String> {
        if !self.line_buf.is_empty() {
            self.process_complete_line(total_bytes, out)?;
        }
        let tail = self.current.trim();
        if !tail.is_empty() {
            out.push_back(ReadyStatement {
                sql: tail.to_string(),
                remaining: 1,
                bytes_consumed: total_bytes,
            });
        }
        clear_and_maybe_shrink(&mut self.current);
        Ok(())
    }
}

enum DialectSplitter {
    Semicolon(SemicolonSplitter),
    SqlServer(SqlServerBatchSplitter),
}

impl DialectSplitter {
    fn new(dialect: SqlImportDialect, max_statement_bytes: usize) -> Self {
        match dialect {
            SqlImportDialect::Postgres
            | SqlImportDialect::Sqlite
            | SqlImportDialect::MySql
            | SqlImportDialect::ClickHouse => {
                Self::Semicolon(SemicolonSplitter::new(dialect, max_statement_bytes))
            }
            SqlImportDialect::SqlServer => {
                Self::SqlServer(SqlServerBatchSplitter::new(max_statement_bytes))
            }
        }
    }

    fn feed_chunk(
        &mut self,
        chunk: &str,
        chunk_start_offset: u64,
        out: &mut VecDeque<ReadyStatement>,
    ) -> Result<(), String> {
        match self {
            Self::Semicolon(splitter) => splitter.feed_chunk(chunk, chunk_start_offset, out),
            Self::SqlServer(splitter) => splitter.feed_chunk(chunk, chunk_start_offset, out),
        }
    }

    fn finish(
        &mut self,
        total_bytes: u64,
        out: &mut VecDeque<ReadyStatement>,
    ) -> Result<(), String> {
        match self {
            Self::Semicolon(splitter) => splitter.finish(total_bytes, out),
            Self::SqlServer(splitter) => splitter.finish(total_bytes, out),
        }
    }
}

/// 按块流式读取 UTF-8 SQL 内容并逐条产出语句的迭代器，峰值内存与文件总大小无关。
pub struct SqlStatementStream<R: Read> {
    reader: Utf8ChunkReader<R>,
    splitter: DialectSplitter,
    ready: VecDeque<ReadyStatement>,
    finished: bool,
}

impl<R: Read> SqlStatementStream<R> {
    pub fn new(reader: R, dialect: SqlImportDialect) -> Self {
        Self::with_limits(
            reader,
            dialect,
            STREAM_READ_CHUNK_BYTES,
            MAX_IMPORT_STATEMENT_BYTES,
        )
    }

    pub fn with_limits(
        reader: R,
        dialect: SqlImportDialect,
        chunk_size: usize,
        max_statement_bytes: usize,
    ) -> Self {
        Self {
            reader: Utf8ChunkReader::new(reader, chunk_size),
            splitter: DialectSplitter::new(dialect, max_statement_bytes),
            ready: VecDeque::new(),
            finished: false,
        }
    }

    fn pop_ready(&mut self) -> Option<StreamedSqlStatement> {
        let front = self.ready.front_mut()?;
        if front.remaining > 1 {
            front.remaining -= 1;
            return Some(StreamedSqlStatement {
                sql: front.sql.clone(),
                bytes_consumed: front.bytes_consumed,
            });
        }
        let item = self.ready.pop_front()?;
        Some(StreamedSqlStatement {
            sql: item.sql,
            bytes_consumed: item.bytes_consumed,
        })
    }

    pub fn next_statement(&mut self) -> Result<Option<StreamedSqlStatement>, String> {
        loop {
            if let Some(stmt) = self.pop_ready() {
                return Ok(Some(stmt));
            }
            if self.finished {
                return Ok(None);
            }
            match self.reader.read_next_valid_len()? {
                Some((valid_len, chunk_start_offset)) => {
                    let chunk = self.reader.chunk_str(valid_len);
                    self.splitter
                        .feed_chunk(chunk, chunk_start_offset, &mut self.ready)?;
                }
                None => {
                    let total_bytes = self.reader.total_bytes_emitted();
                    self.splitter.finish(total_bytes, &mut self.ready)?;
                    self.finished = true;
                }
            }
        }
    }
}

/// 按方言一次性拆分内存中的 SQL 字符串（供查询编辑器、测试等场景复用）。
pub fn split_sql_statements_for_dialect(dialect: SqlImportDialect, sql: &str) -> Vec<String> {
    let mut stream = SqlStatementStream::with_limits(
        sql.as_bytes(),
        dialect,
        STREAM_READ_CHUNK_BYTES,
        usize::MAX,
    );
    let mut statements = Vec::new();
    while let Ok(Some(stmt)) = stream.next_statement() {
        statements.push(stmt.sql);
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split_sql_statements(sql: &str) -> Vec<String> {
        split_sql_statements_for_dialect(SqlImportDialect::Postgres, sql)
    }

    /// 与前端 `dangerousSql.test.ts` 共用用例。
    #[test]
    fn shared_split_cases_match_across_chunk_sizes() {
        #[derive(serde::Deserialize)]
        struct Case {
            name: String,
            dialects: Vec<DatabaseType>,
            sql: String,
            statements: Vec<String>,
            /// 末尾有不返回的注释，最后一条语句不会读到文件末尾。
            #[serde(default)]
            trailing_comment: bool,
        }
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../../src/workspaces/db/__tests__/splitSqlCases.json"
        ))
        .unwrap();
        for case in &cases {
            for dialect in case.dialects.iter().copied().map(SqlImportDialect::from) {
                for chunk_size in 1..=case.sql.len() + 1 {
                    let items =
                        collect_with_chunk_size(dialect, case.sql.as_bytes(), chunk_size).unwrap();
                    let actual: Vec<&str> = items.iter().map(|s| s.sql.as_str()).collect();
                    let label = format!("{dialect:?} {} chunk_size={chunk_size}", case.name);
                    assert_eq!(actual, case.statements, "{label}");
                    if !case.trailing_comment {
                        assert_eq!(
                            items.last().unwrap().bytes_consumed,
                            case.sql.len() as u64,
                            "{label}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn clickhouse_format_payload_keeps_hash_and_dash_text() {
        let sql = "INSERT INTO t FORMAT TabSeparated\n#1 can't;x\n5--1;y\n;\nTRUNCATE t";
        for chunk_size in 1..=sql.len() {
            let items =
                collect_with_chunk_size(SqlImportDialect::ClickHouse, sql.as_bytes(), chunk_size)
                    .unwrap();
            let actual: Vec<&str> = items.iter().map(|s| s.sql.as_str()).collect();
            assert_eq!(
                actual,
                [
                    "INSERT INTO t FORMAT TabSeparated\n#1 can't;x\n5--1;y",
                    "TRUNCATE t"
                ]
            );
        }
    }

    fn assert_clickhouse_split(sql: &str, expected: &[&str]) {
        for chunk_size in 1..=sql.len() + 1 {
            let items =
                collect_with_chunk_size(SqlImportDialect::ClickHouse, sql.as_bytes(), chunk_size)
                    .unwrap();
            let actual: Vec<&str> = items.iter().map(|s| s.sql.as_str()).collect();
            assert_eq!(actual, expected, "chunk_size={chunk_size}");
        }
    }

    #[test]
    fn clickhouse_format_word_outside_format_clause_does_not_merge_statements() {
        assert_clickhouse_split(
            "INSERT INTO t VALUES ('pdf format');\nINSERT INTO t VALUES ('b');\nTRUNCATE TABLE x;",
            &[
                "INSERT INTO t VALUES ('pdf format')",
                "INSERT INTO t VALUES ('b')",
                "TRUNCATE TABLE x",
            ],
        );
        for insert in [
            "INSERT INTO t (format) VALUES (1)",
            "INSERT INTO t (`format`, \"format\") VALUES (1, 2)",
            "INSERT INTO t VALUES (format('{}', 'a')), ('x') -- format CSV\n, ('y')",
            "INSERT INTO t /* format CSV */ VALUES (1)",
            "INSERT INTO t -- format CSV\nVALUES (1)",
            "INSERT INTO t # format CSV\nVALUES (1)",
            "INSERT INTO format VALUES (1)",
            "INSERT INTO db.format (a) VALUES (1)",
            "INSERT INTO `format` SELECT 1",
            "INSERT INTO format SELECT 1",
            "INSERT INTO TABLE FUNCTION format(CSV, 'a') VALUES (1)",
            "INSERT INTO t SETTINGS log_comment = 'format CSV' VALUES (1)",
            "INSERT INTO t SELECT format('{}', a) FROM s",
            "INSERT INTO t SELECT format FROM s",
            "INSERT INTO t SELECT a, format FROM s",
            "INSERT INTO t SELECT s.format FROM s",
            "INSERT INTO t SELECT a AS format FROM s",
            "INSERT INTO t SELECT DISTINCT ON (a) format FROM s",
            "INSERT INTO t SELECT a FROM format WHERE a = 1",
            "INSERT INTO t SELECT a FROM s WHERE format = 1 AND format IN (1)",
            "INSERT INTO t SELECT a FROM s WHERE a = 2 * format GROUP BY a",
            "INSERT INTO t SELECT a FROM s ORDER BY format DESC",
            "INSERT INTO t WITH format AS (SELECT 1) SELECT * FROM format",
            "INSERT INTO t FORMAT",
        ] {
            assert_clickhouse_split(
                &format!("{insert};\nDROP TABLE s;"),
                &[insert, "DROP TABLE s"],
            );
        }
    }

    #[test]
    fn clickhouse_format_clause_keeps_payload_whole() {
        for header in [
            "INSERT INTO t FORMAT Values",
            "insert into t format Values",
            "INSERT INTO t FORMAT `TabSeparated`",
            "INSERT INTO t(a, format) FORMAT TabSeparated",
            "INSERT INTO t (* EXCEPT(b)) FORMAT TabSeparated",
            "INSERT INTO format FORMAT TabSeparated",
            "INSERT INTO db.values FORMAT TabSeparated",
            "INSERT INTO db.table FORMAT TabSeparated",
            "INSERT INTO `a;b` /* ; */ FORMAT /* CSV */ TabSeparated",
            "INSERT INTO t FORMAT # CSV\nTabSeparated",
            "INSERT INTO t SETTINGS async_insert = 1 FORMAT TabSeparated",
            "INSERT INTO t SETTINGS log_comment = 'x' FORMAT TabSeparated",
            "INSERT INTO TABLE FUNCTION file('a', CSV) FORMAT TabSeparated",
            "INSERT INTO t SELECT * FROM input('a String') FORMAT TabSeparated",
            "INSERT INTO t SELECT format FROM input('format String') FORMAT TabSeparated",
            "INSERT INTO t SELECT 2 * a, * FROM input('a Int8') AS s WHERE a > 1 FORMAT TabSeparated",
        ] {
            let insert = format!("{header}\n('a;b'), (1);\n#1 can't;x\nTRUNCATE TABLE x;y");
            assert_clickhouse_split(
                &format!("{insert}\n;\nDROP TABLE s;"),
                &[&insert, "DROP TABLE s"],
            );
        }
    }

    fn collect_with_chunk_size(
        dialect: SqlImportDialect,
        bytes: &[u8],
        chunk_size: usize,
    ) -> Result<Vec<StreamedSqlStatement>, String> {
        let mut stream =
            SqlStatementStream::with_limits(bytes, dialect, chunk_size, MAX_IMPORT_STATEMENT_BYTES);
        let mut out = Vec::new();
        while let Some(stmt) = stream.next_statement()? {
            out.push(stmt);
        }
        Ok(out)
    }

    #[test]
    fn single_statement() {
        assert_eq!(split_sql_statements("SELECT 1"), vec!["SELECT 1"]);
    }

    #[test]
    fn two_statements() {
        assert_eq!(
            split_sql_statements("SELECT 1; SELECT 2"),
            vec!["SELECT 1", "SELECT 2"]
        );
    }

    #[test]
    fn semicolon_in_string() {
        assert_eq!(
            split_sql_statements("INSERT INTO t VALUES ('a;b')"),
            vec!["INSERT INTO t VALUES ('a;b')"]
        );
    }

    #[test]
    fn empty_and_whitespace() {
        assert!(split_sql_statements("").is_empty());
        assert!(split_sql_statements("   ").is_empty());
        assert_eq!(
            split_sql_statements("SELECT 1;\n\n  SELECT 2;"),
            vec!["SELECT 1", "SELECT 2"]
        );
    }

    #[test]
    fn semicolon_in_backtick() {
        assert_eq!(
            split_sql_statements("SELECT `col;name` FROM t"),
            vec!["SELECT `col;name` FROM t"]
        );
    }

    #[test]
    fn semicolon_in_line_comment() {
        assert_eq!(
            split_sql_statements("-- hint USE db;\nSELECT 1"),
            vec!["-- hint USE db;\nSELECT 1"]
        );
    }

    #[test]
    fn semicolon_in_block_comment() {
        assert_eq!(
            split_sql_statements("SELECT /* ; */ 1; SELECT 2"),
            vec!["SELECT /* ; */ 1", "SELECT 2"]
        );
    }

    #[test]
    fn double_hyphen_inside_string_not_comment() {
        assert_eq!(
            split_sql_statements("SELECT '-- not; comment' AS x"),
            vec!["SELECT '-- not; comment' AS x"]
        );
    }

    #[test]
    fn semicolon_inside_postgres_dollar_quote() {
        let sql = r#"
CREATE FUNCTION public.touch_updated_at() RETURNS trigger AS $$
BEGIN
  NEW.updated_at = now();
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER users_touch BEFORE UPDATE ON public.users
FOR EACH ROW EXECUTE FUNCTION public.touch_updated_at();
"#;
        assert_eq!(
            split_sql_statements(sql),
            vec![
                "CREATE FUNCTION public.touch_updated_at() RETURNS trigger AS $$\nBEGIN\n  NEW.updated_at = now();\n  RETURN NEW;\nEND;\n$$ LANGUAGE plpgsql",
                "CREATE TRIGGER users_touch BEFORE UPDATE ON public.users\nFOR EACH ROW EXECUTE FUNCTION public.touch_updated_at()"
            ]
        );
    }

    #[test]
    fn streaming_standard_matches_across_arbitrary_chunk_sizes_and_utf8_bom() {
        let sql = concat!(
            "\u{FEFF}-- 中文注释; 忽略分号\n",
            "INSERT INTO t VALUES ('你好;世界', E'escaped\\';quote', '🚀;emoji');\n",
            "SELECT 1 - 2 / 3 /***/ /* ; */;\n",
            "CREATE FUNCTION f() RETURNS void AS $tag_1$\n",
            "BEGIN\n",
            "  PERFORM '$other$';\n",
            "  PERFORM 1;\n",
            "END;\n",
            "$tag_1$ LANGUAGE plpgsql;\n",
            "SELECT $1, $not_a_tag; SELECT 42;",
        );

        let expected = vec![
            "-- 中文注释; 忽略分号\nINSERT INTO t VALUES ('你好;世界', E'escaped\\';quote', '🚀;emoji')",
            "SELECT 1 - 2 / 3 /***/ /* ; */",
            "CREATE FUNCTION f() RETURNS void AS $tag_1$\nBEGIN\n  PERFORM '$other$';\n  PERFORM 1;\nEND;\n$tag_1$ LANGUAGE plpgsql",
            "SELECT $1, $not_a_tag",
            "SELECT 42",
        ];

        for chunk_size in [1, 2, 3, 4, 5, 7, 13, 64, STREAM_READ_CHUNK_BYTES] {
            let items =
                collect_with_chunk_size(SqlImportDialect::Postgres, sql.as_bytes(), chunk_size)
                    .unwrap_or_else(|e| panic!("chunk_size={chunk_size} failed: {e}"));
            let actual: Vec<&str> = items.iter().map(|s| s.sql.as_str()).collect();
            assert_eq!(actual, expected, "chunk_size={chunk_size}");
            assert_eq!(
                items.last().unwrap().bytes_consumed,
                sql.len() as u64,
                "chunk_size={chunk_size}"
            );
            for pair in items.windows(2) {
                assert!(pair[0].bytes_consumed < pair[1].bytes_consumed);
            }
        }
    }

    fn assert_mysql_split(sql: &str, expected: &[&str]) {
        let dialect = SqlImportDialect::MySql;
        for chunk_size in [1, 2, 3, 5, 11, 64, STREAM_READ_CHUNK_BYTES] {
            let items = collect_with_chunk_size(dialect, sql.as_bytes(), chunk_size).unwrap();
            let actual: Vec<&str> = items.iter().map(|s| s.sql.as_str()).collect();
            assert_eq!(actual, expected, "chunk_size={chunk_size}");
        }
    }

    #[test]
    fn mysql_delimiter_keeps_compound_statements_whole() {
        let body = "CREATE TRIGGER t_ai AFTER INSERT ON t FOR EACH ROW BEGIN\n  \
                    -- 注释里的 ;; // $$\n  SET @a = 'x;;y//z$$';\n  SET @b = 4 / 2;\nEND";
        for delimiter in [";;", "//", "$$", "|", "END_OF"] {
            let sql = format!(
                "SELECT 1;\nDELIMITER {delimiter}\n{body}{delimiter}\nSELECT 2;\n{delimiter}\n\
                 DELIMITER ;\nSELECT 3; SELECT 4"
            );
            assert_mysql_split(
                &sql,
                &["SELECT 1", body, "SELECT 2;", "SELECT 3", "SELECT 4"],
            );
        }
    }

    #[test]
    fn mysql_delimiter_restarts_after_partial_match() {
        assert_mysql_split(
            "DELIMITER //\nSELECT 4 / 2 /* // */ //\nSELECT 1 - 1//\nDELIMITER aab\nSELECT 'x' aaab",
            &["SELECT 4 / 2 /* // */", "SELECT 1 - 1", "SELECT 'x' a"],
        );
        assert_mysql_split("DELIMITER $$\nSELECT $a$; b$$", &["SELECT $a$; b"]);
        assert_mysql_split("DELIMITER ;;\nSELECT 1;", &["SELECT 1;"]);
    }

    #[test]
    fn mysql_delimiter_is_a_command_only_at_statement_start() {
        assert_mysql_split(
            "/* 说明 */\r\n  delimiter // 其余内容忽略\r\nSELECT 1;//\r\nDelimiter ';'\r\nSELECT 2;",
            &["/* 说明 */\r\n  SELECT 1;", "SELECT 2"],
        );
        assert_mysql_split(
            "SELECT 1 AS delimiter ; SELECT\nDELIMITER //\n; -- DELIMITER //\nSELECT 'DELIMITER //\n';",
            &[
                "SELECT 1 AS delimiter",
                "SELECT\nDELIMITER //",
                "-- DELIMITER //\nSELECT 'DELIMITER //\n'",
            ],
        );
        // 缺少分隔符时原样交给服务器报错，不静默丢弃。
        assert_mysql_split("DELIMITER\nSELECT 1;", &["DELIMITER\nSELECT 1"]);
    }

    #[test]
    fn mysql_dump_with_conditional_comments_and_trailing_comment() {
        assert_mysql_split(
            "/*!50003 SET sql_mode = '' */ ;\nDELIMITER ;;\n\
             /*!50003 CREATE*/ /*!50003 TRIGGER t_ai AFTER INSERT ON t FOR EACH ROW \
             BEGIN SET @a = 1; SET @b = 2; END */;;\nDELIMITER ;\n\
             /*!50003 SET sql_mode = @saved_sql_mode */ ;\n\n-- Dump completed on 2026-12-25\n",
            &[
                "/*!50003 SET sql_mode = '' */",
                "/*!50003 CREATE*/ /*!50003 TRIGGER t_ai AFTER INSERT ON t FOR EACH ROW \
                 BEGIN SET @a = 1; SET @b = 2; END */",
                "/*!50003 SET sql_mode = @saved_sql_mode */",
            ],
        );
    }

    #[test]
    fn delimiter_command_is_ignored_by_other_dialects() {
        for dialect in [
            SqlImportDialect::Postgres,
            SqlImportDialect::Sqlite,
            SqlImportDialect::ClickHouse,
        ] {
            assert_eq!(
                split_sql_statements_for_dialect(
                    dialect,
                    "DELIMITER //\nSELECT 1; SELECT 2//\nDELIMITER ;\n-- end"
                ),
                ["DELIMITER //\nSELECT 1", "SELECT 2//\nDELIMITER"],
                "{dialect:?}"
            );
        }
    }

    #[test]
    fn streaming_sqlserver_batches_match_across_chunk_sizes_and_repeat_counts() {
        let sql = "\u{FEFF}CREATE TABLE [dbo].[t] ([id] INT);\r\n\
GO\r\n\
INSERT INTO [dbo].[t] VALUES (1);\n\
GO 3 -- repeat three times\n\
SELECT N'GO\nGO' AS text_val;\n\
/*\nGO\n*/\n\
GO\n\
SELECT 99";

        let expected = vec![
            "CREATE TABLE [dbo].[t] ([id] INT);",
            "INSERT INTO [dbo].[t] VALUES (1);",
            "INSERT INTO [dbo].[t] VALUES (1);",
            "INSERT INTO [dbo].[t] VALUES (1);",
            "SELECT N'GO\nGO' AS text_val;\n/*\nGO\n*/",
            "SELECT 99",
        ];

        for chunk_size in [1, 2, 3, 5, 11, 64] {
            let items =
                collect_with_chunk_size(SqlImportDialect::SqlServer, sql.as_bytes(), chunk_size)
                    .unwrap();
            let actual: Vec<&str> = items.iter().map(|s| s.sql.as_str()).collect();
            assert_eq!(actual, expected, "chunk_size={chunk_size}");
            assert_eq!(items.last().unwrap().bytes_consumed, sql.len() as u64);
        }
    }

    #[test]
    fn streaming_clickhouse_format_payload_matches_across_chunk_sizes() {
        let sql = "CREATE TABLE t (id UInt64, v String) ENGINE = MergeTree ORDER BY id;\n\
INSERT INTO t FORMAT TabSeparated\n\
1\ta;b\n\
;not_terminator\n\
2\tc;d\n\
  ;  \n\
INSERT INTO t VALUES (3, 'x;y');\n\
INSERT INTO t FORMAT JSONEachRow\n\
{\"id\":4,\"v\":\"k;v\"}\n\
;";

        let expected = vec![
            "CREATE TABLE t (id UInt64, v String) ENGINE = MergeTree ORDER BY id",
            "INSERT INTO t FORMAT TabSeparated\n1\ta;b\n;not_terminator\n2\tc;d",
            "INSERT INTO t VALUES (3, 'x;y')",
            "INSERT INTO t FORMAT JSONEachRow\n{\"id\":4,\"v\":\"k;v\"}",
        ];

        for chunk_size in [1, 2, 3, 5, 11, 64] {
            let items =
                collect_with_chunk_size(SqlImportDialect::ClickHouse, sql.as_bytes(), chunk_size)
                    .unwrap();
            let actual: Vec<&str> = items.iter().map(|s| s.sql.as_str()).collect();
            assert_eq!(actual, expected, "chunk_size={chunk_size}");
        }
    }

    #[test]
    fn streaming_rejects_invalid_and_truncated_utf8() {
        for bad in [
            vec![0xFF, 0xFE, 0x00],
            vec![0xEF, 0xBB],               // truncated BOM / UTF-8
            b"SELECT 1; \xE4\xB8".to_vec(), // truncated 3-byte char at EOF
            b"SELECT 1;\n\x80invalid".to_vec(),
        ] {
            for chunk_size in [1, 2, 4, 64] {
                let err = collect_with_chunk_size(SqlImportDialect::Postgres, &bad, chunk_size)
                    .unwrap_err();
                assert_eq!(err, "文件不是有效 UTF-8 文本");
            }
        }
    }

    #[test]
    fn streaming_handles_empty_bom_only_and_short_files() {
        assert!(collect_with_chunk_size(SqlImportDialect::Postgres, b"", 1)
            .unwrap()
            .is_empty());
        assert!(
            collect_with_chunk_size(SqlImportDialect::Postgres, &[0xEF, 0xBB, 0xBF], 1)
                .unwrap()
                .is_empty()
        );
        let short = collect_with_chunk_size(SqlImportDialect::Postgres, b"GO", 1).unwrap();
        assert_eq!(short.len(), 1);
        assert_eq!(short[0].sql, "GO");
        assert_eq!(short[0].bytes_consumed, 2);
    }

    #[test]
    fn streaming_enforces_single_statement_memory_guard() {
        let sql = "SELECT 'aaaaaaaaaaaaaaaaaaaaaaaaaaaa';";
        let mut stream =
            SqlStatementStream::with_limits(sql.as_bytes(), SqlImportDialect::Postgres, 8, 16);
        let err = stream.next_statement().unwrap_err();
        assert!(err.contains("单条 SQL 语句过大"), "{err}");
    }

    #[test]
    fn streaming_yields_first_statement_before_reading_corrupt_tail() {
        let mut data = Vec::new();
        data.extend_from_slice(b"SELECT 1;\n");
        data.resize(STREAM_READ_CHUNK_BYTES * 2, b' ');
        data.extend_from_slice(&[0xFF, 0xFE, 0xFD]);

        let mut stream = SqlStatementStream::new(data.as_slice(), SqlImportDialect::Postgres);
        let first = stream.next_statement().unwrap().unwrap();
        assert_eq!(first.sql, "SELECT 1");
        assert_eq!(first.bytes_consumed, 9);
        // 只有在继续读到尾部损坏块时才会报错
        let err = stream.next_statement().unwrap_err();
        assert_eq!(err, "文件不是有效 UTF-8 文本");
    }
}
