//! 把连接地址与请求路径解析为实际发出的地址，并据此判断请求是否会修改数据。
//!
//! 判断与发送使用同一个解析结果，路径写法不会造成两者不一致。
//! 前端的 `request-safety.ts` 用相同规则提前提示，两端以 `fixtures/request-safety.json` 对照。

use super::validate_http_url;
use reqwest::{Method, Url};

/// 请求的影响范围。只读连接只允许 `Safe`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RequestLevel {
    Safe,
    Write,
    Destructive,
    ClusterAdmin,
}

/// 可视为读取的 POST 端点，与前端的 `READ_POST_ROUTES` 一致。必须整条路径匹配：
/// `/索引/_doc/_search` 会写入 ID 为 `_search` 的文档，只看其中一段会误判为搜索。
///
/// `{name}` 为索引或旧版类型名，不能以下划线开头；`{id}` 为文档、管道或模板的标识。
const READ_POST_ROUTES: &[&str] = &[
    "_search",
    "{name}/_search",
    "{name}/{name}/_search",
    "_search/template",
    "{name}/_search/template",
    "{name}/{name}/_search/template",
    "_search/scroll",
    "_search/scroll/{id}",
    "{name}/_search/point_in_time",
    "_msearch",
    "{name}/_msearch",
    "{name}/{name}/_msearch",
    "_msearch/template",
    "{name}/_msearch/template",
    "{name}/{name}/_msearch/template",
    "_count",
    "{name}/_count",
    "{name}/{name}/_count",
    "_validate/query",
    "{name}/_validate/query",
    "{name}/{name}/_validate/query",
    "{name}/_explain/{id}",
    "{name}/{name}/{id}/_explain",
    "_field_caps",
    "{name}/_field_caps",
    "{name}/_terms_enum",
    "_sql",
    "_sql/translate",
    "_sql/close",
    "{name}/_eql/search",
    "_rank_eval",
    "{name}/_rank_eval",
    "_async_search",
    "{name}/_async_search",
    "_analyze",
    "{name}/_analyze",
    "_ingest/pipeline/_simulate",
    "_ingest/pipeline/{id}/_simulate",
    "_index_template/_simulate",
    "_index_template/_simulate/{id}",
    "_index_template/_simulate_index/{id}",
];

const ADMIN_ROOTS: &[&str] = &[
    "_security",
    "_ilm",
    "_slm",
    "_snapshot",
    "_license",
    "_watcher",
    "_aliases",
    "_index_template",
    "_component_template",
];

/// 已解析、可以发送的请求目标。
#[derive(Debug)]
pub(super) struct RequestTarget {
    pub method: Method,
    pub url: Url,
    pub level: RequestLevel,
}

pub(super) fn resolve(base_url: &str, method: &str, path: &str) -> Result<RequestTarget, String> {
    let method = match method.to_ascii_uppercase().as_str() {
        "GET" => Method::GET,
        "HEAD" => Method::HEAD,
        "OPTIONS" => Method::OPTIONS,
        "POST" => Method::POST,
        "PUT" => Method::PUT,
        "PATCH" => Method::PATCH,
        "DELETE" => Method::DELETE,
        _ => return Err("暂不支持该 HTTP Method。".into()),
    };
    if path.starts_with("//")
        || path.contains('\\')
        || path.bytes().any(|byte| byte < 0x20 || byte == 0x7f)
    {
        return Err("请求路径无效，请使用当前连接下的路径。".into());
    }
    let base_url = base_url.trim().trim_end_matches('/');
    let base = validate_http_url(base_url)?;
    let absolute = ["http://", "https://"].iter().any(|scheme| {
        path.get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
    });
    let mut url = validate_http_url(&if absolute {
        path.to_owned()
    } else {
        let separator = if path.starts_with('/') { "" } else { "/" };
        format!("{base_url}{separator}{path}")
    })?;
    if url.origin() != base.origin() {
        return Err("请求地址必须与当前 Elasticsearch 连接同源。".into());
    }
    // 片段不会发送。
    url.set_fragment(None);
    let relative = url
        .path()
        .strip_prefix(base.path().trim_end_matches('/'))
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        .ok_or("请求路径不能离开当前连接的地址。")?;
    let segments: Vec<_> = relative
        .strip_prefix('/')
        .unwrap_or_default()
        .trim_end_matches('/')
        .split('/')
        .collect();
    let level = classify(&method, &segments);
    Ok(RequestTarget { method, url, level })
}

/// 解码百分号编码；编码无效时保留原文。
fn decode(segment: &str) -> String {
    let mut decoded = Vec::with_capacity(segment.len());
    let mut bytes = segment.bytes();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            decoded.push(byte);
            continue;
        }
        let mut digit = || char::from(bytes.next()?).to_digit(16);
        let (Some(high), Some(low)) = (digit(), digit()) else {
            return segment.to_owned();
        };
        decoded.push((high * 16 + low) as u8);
    }
    String::from_utf8(decoded).unwrap_or_else(|_| segment.to_owned())
}

fn matches_placeholder(placeholder: &str, segment: &str) -> bool {
    if segment.is_empty() {
        return false;
    }
    let decoded = decode(segment);
    // 代理可能先解码再转发，编码的斜杠不能藏下另一条路径。
    if decoded.split('/').any(|part| part == "." || part == "..") {
        return false;
    }
    placeholder == "{id}"
        || decoded == "_all"
        || !decoded.split('/').any(|part| part.starts_with('_'))
}

fn is_read_post(segments: &[&str]) -> bool {
    READ_POST_ROUTES.iter().any(|route| {
        route.split('/').count() == segments.len()
            && route.split('/').zip(segments).all(|(expected, segment)| {
                if expected.starts_with('{') {
                    matches_placeholder(expected, segment)
                } else {
                    expected == *segment
                }
            })
    })
}

/// 无法识别的请求一律按写入处理。
fn classify(method: &Method, segments: &[&str]) -> RequestLevel {
    // 匹配高危端点时解码并忽略大小写，宁可多拦截。
    let decoded: Vec<_> = segments
        .iter()
        .map(|segment| decode(segment).to_lowercase())
        .collect();
    let names: Vec<_> = decoded.iter().flat_map(|name| name.split('/')).collect();
    let has = |candidates: &[&str]| names.iter().any(|name| candidates.contains(name));
    let root = names.first().copied().unwrap_or_default();
    let second = names.get(1).copied().unwrap_or_default();

    if has(&["_delete_by_query", "_close", "_forcemerge"]) {
        return RequestLevel::Destructive;
    }
    if method == Method::DELETE {
        return if root == "_search" && second == "scroll" {
            RequestLevel::Write
        } else {
            RequestLevel::Destructive
        };
    }
    if has(&["_bulk", "_update_by_query"]) || root == "_reindex" {
        return RequestLevel::Write;
    }
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
        || (method == Method::POST && is_read_post(segments))
    {
        return RequestLevel::Safe;
    }
    if ADMIN_ROOTS.contains(&root)
        || (root == "_cluster" && matches!(second, "settings" | "reroute"))
        || (root == "_ingest" && second == "pipeline")
        || (root == "_tasks" && has(&["_cancel"]))
        || has(&["_rollover", "_settings", "_open", "_shrink", "_split"])
    {
        return RequestLevel::ClusterAdmin;
    }
    RequestLevel::Write
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Case {
        name: String,
        base_url: Option<String>,
        method: String,
        path: String,
        level: String,
    }

    // 前端的 `request-safety.test.ts` 读取同一文件。
    #[test]
    fn classifies_the_cases_shared_with_the_frontend() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("fixtures/request-safety.json")).unwrap();
        assert!(cases.len() > 80);
        for case in cases {
            let base_url = case
                .base_url
                .as_deref()
                .unwrap_or("https://es.example.com:9200");
            let level = match resolve(base_url, &case.method, &case.path) {
                Ok(target) => match target.level {
                    RequestLevel::Safe => "safe",
                    RequestLevel::Write => "write",
                    RequestLevel::Destructive => "destructive",
                    RequestLevel::ClusterAdmin => "clusterAdmin",
                },
                Err(_) => "invalid",
            };
            assert_eq!(
                level, case.level,
                "{}：{} {}",
                case.name, case.method, case.path
            );
        }
    }

    #[test]
    fn the_sent_url_is_the_classified_one() {
        let url = |base: &str, path: &str| resolve(base, "GET", path).unwrap().url.to_string();
        let base = "https://proxy.example.com/es/";
        for (path, expected) in [
            ("/", "https://proxy.example.com/es/"),
            (
                "_search?q=a b",
                "https://proxy.example.com/es/_search?q=a%20b",
            ),
            ("/a/%2e%2e/b#c", "https://proxy.example.com/es/b"),
            (
                "https://PROXY.example.com/es/a",
                "https://proxy.example.com/es/a",
            ),
        ] {
            assert_eq!(url(base, path), expected);
        }
    }

    #[test]
    fn errors_do_not_echo_credentials() {
        let error = resolve(
            "https://es.example.com",
            "GET",
            "https://user:hunter2@es.example.com/",
        )
        .unwrap_err();
        assert!(!error.contains("hunter2"));
    }
}
