//! 日志写入文件前的脱敏，规则取前端两处日志脱敏的并集
//! （`src/workspaces/es/lib/log-redaction.ts` 与 `src/workspaces/api/lib/errorLogSanitizer.ts`）。
//!
//! 这里只按格式识别凭据，是最后一道兜底：没有字段名的裸密码、含空格且未加引号的值等无法识别。
//! 新增日志时仍不得写入凭据、SQL、命令输出或请求内容。

use regex::Regex;
use std::sync::LazyLock;

const REDACTED: &str = "[REDACTED]";

/// 缺少结尾标记（如内容被截断）时，一直清理到文本末尾。
static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY[A-Z ]*-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY[A-Z ]*-----|\z)",
    )
    .expect("私钥正则有效")
});
static URL_SCHEME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[a-z][a-z0-9+.-]*://").expect("URL 正则有效"));
static FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"([\w.%-]+)(?:\\*["'])?[ \t]*(?:=>|[:=])[ \t]*"#).expect("字段正则有效")
});
static AUTH_SCHEME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?-u:\b)(Bearer|Basic)\s+[a-z0-9._~+/=-]+").expect("认证方案正则有效")
});

pub(super) fn redact(text: &str) -> String {
    let text = PRIVATE_KEY.replace_all(text, "[REDACTED PRIVATE KEY]");
    let text = redact_urls(&text);
    let text = redact_fields(&text);
    AUTH_SCHEME
        .replace_all(&text, format!("$1 {REDACTED}"))
        .into_owned()
}

/// 去掉 URL 中的用户信息，并清空查询串和 fragment。
fn redact_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(scheme) = URL_SCHEME.find(rest) {
        out.push_str(&rest[..scheme.end()]);
        rest = &rest[scheme.end()..];
        rest = &rest[userinfo_len(rest)..];
        let end = rest.find(is_url_end).unwrap_or(rest.len());
        let url = rest[..end].trim_end_matches([')', ',', '.', ';', ':']);
        match url.find(['?', '#']) {
            Some(mark) => {
                out.push_str(&url[..=mark]);
                out.push_str(REDACTED);
            }
            None => out.push_str(url),
        }
        rest = &rest[url.len()..];
    }
    out.push_str(rest);
    out
}

fn is_url_end(c: char) -> bool {
    c.is_whitespace() || "\"'<>`，。；：）」".contains(c)
}

/// `://` 之后用户信息（含末尾的 `@`）的长度，没有时为 0。
fn userinfo_len(rest: &str) -> usize {
    let line = rest.lines().next().unwrap_or_default();
    let token = &line[..line.find(is_url_end).unwrap_or(line.len())];
    let authority = &token[..token.find(['/', '?', '#']).unwrap_or(token.len())];
    if let Some(at) = authority.rfind('@') {
        return at + 1;
    }
    // 密码含未转义的 `/`、`#`、空格等字符时，authority 会提前结束。
    // 正常地址到这里只可能是 `host` 或 `host:端口`，否则按用户信息处理。
    let Some((_, port)) = authority.split_once(':') else {
        return 0;
    };
    let is_port = port.bytes().all(|b| b.is_ascii_digit())
        && (!port.is_empty() || token.len() == authority.len());
    if authority.starts_with('[') || is_port {
        return 0;
    }
    token
        .rfind('@')
        .or_else(|| line.find('@'))
        .map_or(0, |at| at + 1)
}

/// 清理 `password=…`、`"token": "…"`、`secret: Some("…")` 等键值，以及认证和 Cookie 请求头。
fn redact_fields(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut position = 0;
    while let Some(captures) = FIELD.captures_at(text, position) {
        let value_start = captures.get_match().end();
        // 键不敏感时从值的开头继续匹配，避免漏掉 `error: password=…` 中的后一项。
        position = value_start;
        let is_rust_path =
            text[..value_start].ends_with(':') && text[value_start..].starts_with(':');
        let value = &text[value_start..];
        let key = normalize_key(&captures[1]);
        let separator = &captures[0][captures[1].len()..];
        if is_rust_path || !(is_secret_key(&key) || is_ambiguous_field(&key, separator, value)) {
            continue;
        }
        let len = value_len(value, is_header_key(&key));
        if len > 0 {
            out.push_str(&text[copied..value_start]);
            out.push_str(REDACTED);
            position = value_start + len;
            copied = position;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// 只保留小写字母和数字；百分号转义（如 `api%5Fkey`）整体跳过。
/// 源文件名（如 backtrace 中的 `session.rs:12`）不是字段名，返回空串。
fn normalize_key(key: &str) -> String {
    if key.ends_with(".rs") {
        return String::new();
    }
    let mut chars = key.chars();
    let mut normalized = String::with_capacity(key.len());
    while let Some(c) = chars.next() {
        if c == '%' {
            chars.nth(1);
        } else if c.is_ascii_alphanumeric() {
            normalized.push(c.to_ascii_lowercase());
        }
    }
    normalized
}

fn is_secret_key(key: &str) -> bool {
    const PARTS: [&str; 11] = [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "authorization",
        "cookie",
        "credential",
        "apikey",
        "privatekey",
        "session",
    ];
    key == "pwd" || PARTS.iter().any(|part| key.contains(part))
}

/// `auth` 和 `key` 也常出现在说明文字里（如 `password auth: …`、`read private key: No such file`），
/// 只在形式上明确是字段时才清理，否则会抹掉失败原因。
fn is_ambiguous_field(key: &str, separator: &str, value: &str) -> bool {
    matches!(key, "auth" | "key")
        && (separator.contains(['=', '"', '\''])
            || value.starts_with(['"', '\'', '\\', '['])
            || value.starts_with("Some("))
}

/// 请求头的值可以包含空格和分号，未加引号时清理到行尾。
fn is_header_key(key: &str) -> bool {
    key.ends_with("authorization") || key.ends_with("cookie")
}

/// 从值的开头计算需要清理的长度；引号或括号不配对时清理到行尾。
fn value_len(value: &str, is_header: bool) -> usize {
    let line_end = value.find(['\n', '\r']).unwrap_or(value.len());
    if value.trim_start_matches('\\').starts_with(['"', '\'']) {
        quoted_len(value).unwrap_or(line_end)
    } else if is_header {
        line_end
    } else {
        unquoted_len(value).unwrap_or(line_end)
    }
}

/// 引号可能随外层字符串被转义为 `\"`，按开头的反斜杠数量识别同一层的结尾引号。
fn quoted_len(value: &str) -> Option<usize> {
    let bytes = value.as_bytes();
    let level = bytes.iter().take_while(|&&b| b == b'\\').count();
    let quote = *bytes.get(level)?;
    let mut backslashes = 0;
    for (index, &byte) in bytes.iter().enumerate().skip(level + 1) {
        if byte == b'\\' {
            backslashes += 1;
            continue;
        }
        if byte == quote && backslashes % (2 * (level + 1)) == level {
            return Some(index + 1);
        }
        backslashes = 0;
    }
    None
}

/// 到分隔符为止；`Some("a b")`、数组和对象作为一个整体。
fn unquoted_len(value: &str) -> Option<usize> {
    let bytes = value.as_bytes();
    let mut depth = 0usize;
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'"' | b'\'' if depth > 0 => {
                index += quoted_len(&value[index..])?;
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b']' | b'}' if depth == 0 => return Some(index),
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' | b';' | b'&' if depth == 0 => return Some(index),
            _ if depth == 0 && byte.is_ascii_whitespace() => return Some(index),
            _ => {}
        }
        index += 1;
    }
    (depth == 0).then_some(bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `SECRET` 前缀的内容必须全部消失，`KEEP` 必须保留。
    #[track_caller]
    fn assert_redacted(input: &str) {
        let output = redact(input);
        assert!(!output.contains("SECRET"), "{input:?} => {output:?}");
        assert!(output.contains("[REDACTED"), "{input:?} => {output:?}");
        assert_eq!(
            output.matches("KEEP").count(),
            input.matches("KEEP").count(),
            "{input:?} => {output:?}"
        );
    }

    #[test]
    fn url_credentials_are_removed_for_any_scheme() {
        for (input, expected) in [
            ("https://user:SECRET@host.com/a", "https://host.com/a"),
            (
                "连接redis://:SECRET@10.0.0.1:6379/0 失败",
                "连接redis://10.0.0.1:6379/0 失败",
            ),
            ("postgres://u:SEC@RET@db/x", "postgres://db/x"),
            ("mysql://u:SEC/RET#1@db/x", "mysql://db/x"),
            ("https://u:SEC RET@host 超时", "https://host 超时"),
            ("https://u:SEC\"RET@host", "https://host"),
            ("wss://token@host", "wss://host"),
        ] {
            assert_eq!(redact(input), expected);
        }
    }

    #[test]
    fn ordinary_urls_and_diagnostics_are_unchanged() {
        for text in [
            "https://host:8080/users/@me",
            "http://[::1]:9200/_cat",
            "见 https://example.com: 联系 admin@example.com",
            "ssh password auth: Ok(Failure { remaining_methods: MethodSet([PublicKey]), partial_success: false })",
            "failed to read private key: No such file",
            "password auth error (will try keyboard-interactive): Disconnected",
            "终端工作台启动失败: 无法访问系统凭据库，请解锁系统钥匙串/凭据库后重新启动；不会回退到明文存储",
            "打开 C:\\Users\\a\\terminal.db 失败: 拒绝访问 (os error 5)",
            "位于 src/terminal/ssh/session.rs:88:9",
            "  12: connect_studio_lib::terminal::ssh::session::open\n             at ./src/token.rs:3:5",
        ] {
            assert_eq!(redact(text), text);
        }
    }

    #[test]
    fn url_query_and_fragment_are_removed() {
        assert_eq!(
            redact("error sending request for url (https://h/p?access_token=SECRET&q=1): KEEP"),
            "error sending request for url (https://h/p?[REDACTED]): KEEP"
        );
        assert_redacted("https://h/cb#id_token=SECRET KEEP");
        assert_redacted("GET /p?a=KEEP&api%5Fkey=SECRET&b=KEEP");
    }

    #[test]
    fn auth_headers_and_schemes_are_removed() {
        for input in [
            "Authorization: Basic SECRET==\nHost: KEEP",
            "authorization: ApiKey SECRET SECRET\r\nKEEP",
            "Proxy-Authorization=Digest a=\"SECRET\", b=SECRET",
            "Set-Cookie: sid=SECRET; Path=/\nKEEP",
            r#"{"authorization": "Bearer SECRET", "accept": "KEEP"}"#,
            "KEEP bearer SECRET.SECRET-SECRET KEEP",
            "使用Basic SECRET KEEP",
        ] {
            assert_redacted(input);
        }
    }

    #[test]
    fn secret_fields_are_removed_in_common_formats() {
        for input in [
            "password=SECRET KEEP",
            "error: password=SECRET, user=KEEP",
            "host=KEEP;Pwd=SECRET;db=KEEP",
            "a=KEEP&refresh_token=SECRET&b=KEEP",
            "--api-key=SECRET KEEP",
            "client.secret : SECRET KEEP",
            "passphrase='SECRET SECRET' KEEP",
            r#"{"password":"SECRET\"SECRET\\","user":"KEEP"}"#,
            r#"{'x-api-key': 'SECRET', 'user': 'KEEP'}"#,
            r#""{\"token\":\"SECRET \\\" SECRET\",\"user\":\"KEEP\"}""#,
            r#"Config { password: Some("SECRET SECRET"), user: "KEEP" }"#,
            "Config {\n    secret: Some(\n        \"SECRET\",\n    ),\n    user: KEEP\n}",
            r#"{"credentials":{"a":["SECRET","}"]},"user":"KEEP"}"#,
            r#""password" => "SECRET", KEEP"#,
            r#"Key { key: [1, "SECRET"], auth: Some("SECRET"), user: KEEP }"#,
            "key=SECRET 'auth': SECRET KEEP",
            "password=SECRET(SECRET SECRET\nKEEP",
            "password='SECRET SECRET\nKEEP",
        ] {
            assert_redacted(input);
        }
    }

    #[test]
    fn private_keys_are_removed_even_when_truncated() {
        for kind in ["", "RSA ", "OPENSSH ", "ENCRYPTED "] {
            assert_redacted(&format!(
                "KEEP -----BEGIN {kind}PRIVATE KEY-----\nSECRET\nSECRET\n-----END {kind}PRIVATE KEY----- KEEP"
            ));
        }
        assert_redacted("KEEP -----BEGIN PGP PRIVATE KEY BLOCK-----\nSECRET\n-----END PGP PRIVATE KEY BLOCK-----KEEP");
        assert_redacted(r"KEEP -----BEGIN PRIVATE KEY-----\nSECRET\nSECRET");
        let certificate = "-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----";
        assert_eq!(redact(certificate), certificate);
    }

    /// 脱敏会在 panic 钩子里运行，任何输入都不能再次 panic。
    #[test]
    fn arbitrary_input_never_panics() {
        let pieces = [
            "password",
            "=",
            ":",
            "\\",
            "\"",
            "'",
            "(",
            "]",
            "://",
            "@",
            "?",
            "#",
            "%",
            "密",
            "\n",
            " ",
            "a",
            "-----BEGIN PRIVATE KEY-----",
        ];
        // 线性同余足以覆盖组合，且结果可复现。
        let mut seed = 1u32;
        for _ in 0..20_000 {
            let mut text = String::new();
            for _ in 0..12 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                text.push_str(pieces[(seed >> 16) as usize % pieces.len()]);
            }
            redact(&text);
        }
    }
}
