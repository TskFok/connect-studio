use base64::{engine::general_purpose::STANDARD, Engine as _};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::LazyLock,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

#[derive(Deserialize, specta::Type)]
pub struct HttpRequestPayload {
    pub request_id: Option<String>,
    pub timeout_ms: Option<u64>,
    pub method: String,
    pub url: String,
    pub headers: HashMap<String, String>,
    pub body_base64: Option<String>,
    #[serde(default)]
    pub ignore_tls_certificate_errors: bool,
}

#[derive(Serialize, specta::Type)]
#[serde(rename = "ApiHttpResponsePayload")]
pub struct HttpResponsePayload {
    pub status: u16,
    pub status_text: String,
    pub headers: HashMap<String, String>,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_base64: Option<String>,
    pub time_ms: u64,
    pub truncated: bool,
    pub size_bytes: usize,
}

const MAX_HTTP_REDIRECTS: usize = 10;

fn is_same_origin(current: &reqwest::Url, next: &reqwest::Url) -> bool {
    current.scheme() == next.scheme()
        && current.host_str() == next.host_str()
        && current.port_or_known_default() == next.port_or_known_default()
}

fn safe_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > MAX_HTTP_REDIRECTS {
            attempt.error("重定向次数超过 10 次")
        } else if attempt
            .previous()
            .last()
            .is_some_and(|current| is_same_origin(current, attempt.url()))
        {
            attempt.follow()
        } else {
            attempt.error("已阻止跨源重定向")
        }
    })
}

fn format_http_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        return "HTTP 请求超时".to_owned();
    }
    if error.is_redirect() {
        return std::error::Error::source(&error)
            .map(ToString::to_string)
            .unwrap_or_else(|| "已阻止不安全的重定向".to_string());
    }

    error.to_string()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ClientKind {
    Http,
    Sse,
}

fn build_http_client(
    kind: ClientKind,
    ignore_tls_certificate_errors: bool,
) -> Result<reqwest::Client, reqwest::Error> {
    let builder = crate::shared::system_proxy::client_builder();
    // 测试只访问本机服务，不受开发机代理环境变量影响；经代理转发会改变连接数等断言结果。
    #[cfg(test)]
    let builder = builder.no_proxy();
    builder
        .danger_accept_invalid_certs(ignore_tls_certificate_errors)
        .redirect(match kind {
            ClientKind::Http => safe_redirect_policy(),
            // 重定向可能把携带凭据的请求头转发到其他站点，SSE 一律拒绝跟随。
            ClientKind::Sse => reqwest::redirect::Policy::none(),
        })
        .referer(false)
        .build()
}

/// reqwest 只在构建时读取系统代理和系统信任库；定期重建，让这些设置的变更无需重启即可生效。
const CLIENT_MAX_AGE: Duration = Duration::from_secs(60);

/// 按用途和证书校验方式分别缓存，忽略证书错误时建立的连接不会被需要校验的请求复用。
struct HttpClientCache {
    max_age: Duration,
    clients: Mutex<HashMap<(ClientKind, bool), (Instant, reqwest::Client)>>,
}

static HTTP_CLIENTS: LazyLock<HttpClientCache> =
    LazyLock::new(|| HttpClientCache::new(CLIENT_MAX_AGE));

impl HttpClientCache {
    fn new(max_age: Duration) -> Self {
        Self {
            max_age,
            clients: Mutex::default(),
        }
    }

    async fn get(
        &self,
        kind: ClientKind,
        ignore_tls_certificate_errors: bool,
    ) -> Result<reqwest::Client, String> {
        let key = (kind, ignore_tls_certificate_errors);
        if let Some((built_at, client)) = self.clients.lock().get(&key) {
            if built_at.elapsed() < self.max_age {
                return Ok(client.clone());
            }
        }
        // 加载系统信任库是同步 IO，不能占用异步线程，也不持有缓存锁。
        let client = tauri::async_runtime::spawn_blocking(move || {
            build_http_client(kind, ignore_tls_certificate_errors)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
        self.clients
            .lock()
            .insert(key, (Instant::now(), client.clone()));
        Ok(client)
    }
}

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_BODY_BYTES: usize = 10 * 1024 * 1024;
const CANCELLED: &str = "Request cancelled";

#[derive(Default)]
pub struct HttpRequests {
    active: Mutex<HashMap<String, Option<oneshot::Sender<()>>>>,
}

struct Registration<'a>(&'a HttpRequests, String);

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.0.active.lock().remove(&self.1);
    }
}

impl HttpRequests {
    fn cancel(&self, id: &str) -> bool {
        self.active
            .lock()
            .get_mut(id)
            .and_then(Option::take)
            .is_some_and(|sender| sender.send(()).is_ok())
    }

    async fn run<T>(
        &self,
        request_id: Option<String>,
        timeout_ms: Option<u64>,
        request: impl std::future::Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let timeout = timeout_ms
            .filter(|ms| *ms > 0)
            .unwrap_or(DEFAULT_TIMEOUT_MS);
        self.track(request_id, async {
            tokio::time::timeout(Duration::from_millis(timeout), request)
                .await
                .map_err(|_| "HTTP 请求超时".to_owned())?
        })
        .await
    }

    /// 登记可取消的请求；取消或完成后都会移除登记。
    async fn track<T>(
        &self,
        request_id: Option<String>,
        operation: impl std::future::Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let Some(id) = request_id else {
            return operation.await;
        };
        let (sender, receiver) = oneshot::channel();
        {
            let mut active = self.active.lock();
            if active.contains_key(&id) {
                return Err("HTTP 请求 ID 重复".into());
            }
            active.insert(id.clone(), Some(sender));
        }
        let _registration = Registration(self, id);
        tokio::select! {
            biased;
            _ = receiver => Err(CANCELLED.to_owned()),
            response = operation => response,
        }
    }
}

#[tauri::command]
pub fn cancel_http_request(requests: tauri::State<'_, HttpRequests>, request_id: String) -> bool {
    requests.cancel(&request_id)
}

#[tauri::command]
pub async fn http_request(
    requests: tauri::State<'_, HttpRequests>,
    payload: HttpRequestPayload,
) -> Result<HttpResponsePayload, String> {
    requests
        .run(
            payload.request_id.clone(),
            payload.timeout_ms,
            execute_http(payload),
        )
        .await
}

#[derive(Deserialize, specta::Type)]
pub struct SseRequestPayload {
    pub request_id: String,
    pub url: String,
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub ignore_tls_certificate_errors: bool,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum SseEvent {
    Open { status: u16 },
    Chunk { text: String },
    End,
}

/// SSE 由 Rust 发出，前端不再持有任意地址的 HTTP 权限。流不设总超时，用 `cancel_http_request` 中止。
#[tauri::command]
pub async fn sse_request(
    requests: tauri::State<'_, HttpRequests>,
    payload: SseRequestPayload,
    on_event: tauri::ipc::Channel<SseEvent>,
) -> Result<(), String> {
    requests
        .track(
            Some(payload.request_id.clone()),
            execute_sse(payload, |event| {
                on_event.send(event).map_err(|e| e.to_string())
            }),
        )
        .await
}

async fn execute_sse(
    payload: SseRequestPayload,
    emit: impl Fn(SseEvent) -> Result<(), String>,
) -> Result<(), String> {
    let client = HTTP_CLIENTS
        .get(ClientKind::Sse, payload.ignore_tls_certificate_errors)
        .await?;
    let mut req = client.get(&payload.url);
    for (k, v) in &payload.headers {
        req = req.header(k, v);
    }
    let mut resp = req.send().await.map_err(format_http_error)?;
    let status = resp.status();
    if status.is_redirection() {
        return Err(format!(
            "SSE 请求已阻止重定向（HTTP {}），请直接使用目标地址",
            status.as_u16()
        ));
    }
    if status.as_u16() >= 400 {
        return Err(format!(
            "HTTP {}: {}",
            status.as_u16(),
            status.canonical_reason().unwrap_or("")
        ));
    }
    emit(SseEvent::Open {
        status: status.as_u16(),
    })?;
    let mut decoder = encoding_rs::UTF_8.new_decoder();
    let mut decode = |bytes: &[u8], last: bool| -> Result<(), String> {
        let capacity = decoder
            .max_utf8_buffer_length(bytes.len())
            .ok_or("SSE 数据块过大")?;
        let mut text = String::with_capacity(capacity);
        let _ = decoder.decode_to_string(bytes, &mut text, last);
        if text.is_empty() {
            Ok(())
        } else {
            emit(SseEvent::Chunk { text })
        }
    };
    while let Some(chunk) = resp.chunk().await.map_err(format_http_error)? {
        decode(&chunk, false)?;
    }
    decode(&[], true)?;
    emit(SseEvent::End)
}

async fn execute_http(payload: HttpRequestPayload) -> Result<HttpResponsePayload, String> {
    let client = HTTP_CLIENTS
        .get(ClientKind::Http, payload.ignore_tls_certificate_errors)
        .await?;
    // 耗时只统计请求本身，不含偶发的客户端构建。
    let start = Instant::now();

    let method = payload
        .method
        .parse::<reqwest::Method>()
        .map_err(|e| e.to_string())?;

    let mut req = client.request(method, &payload.url);
    for (k, v) in &payload.headers {
        req = req.header(k, v);
    }
    if let Some(body_base64) = payload.body_base64 {
        let bytes = STANDARD
            .decode(body_base64)
            .map_err(|e| format!("invalid request body base64: {e}"))?;
        req = req.body(bytes);
    }

    let resp = req.send().await.map_err(format_http_error)?;
    read_response(resp, start).await
}

async fn read_response(
    mut resp: reqwest::Response,
    start: Instant,
) -> Result<HttpResponsePayload, String> {
    let status = resp.status().as_u16();
    let status_text = resp.status().canonical_reason().unwrap_or("").to_string();

    let mut headers = HashMap::<String, String>::new();
    for (k, v) in resp.headers() {
        let value = String::from_utf8_lossy(v.as_bytes());
        headers
            .entry(k.to_string())
            .and_modify(|previous| previous.push('\n'))
            .or_default()
            .push_str(&value);
    }

    // 在解压之后计数，不依赖 Content-Length，也不按远端声明的长度分配内存。
    let mut bytes = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = resp.chunk().await.map_err(format_http_error)? {
        let remaining = MAX_BODY_BYTES - bytes.len();
        bytes.extend_from_slice(&chunk[..remaining.min(chunk.len())]);
        if chunk.len() > remaining {
            truncated = true;
            break;
        }
    }
    let size_bytes = bytes.len();
    let encoding = headers
        .get("content-type")
        .and_then(|ct| {
            ct.split(';').skip(1).find_map(|param| {
                let (key, value) = param.split_once('=')?;
                key.trim()
                    .eq_ignore_ascii_case("charset")
                    .then(|| {
                        encoding_rs::Encoding::for_label(value.trim().trim_matches('"').as_bytes())
                    })
                    .flatten()
            })
        })
        .unwrap_or(encoding_rs::UTF_8);
    let body = encoding.decode(&bytes).0.into_owned();
    // 仅在 UTF-8 回写会改变已保留的字节时附带原文，包括非 UTF-8 编码和 BOM。
    let body_base64 = (body.as_bytes() != bytes).then(|| STANDARD.encode(&bytes));
    let time_ms = start.elapsed().as_millis() as u64;

    Ok(HttpResponsePayload {
        status,
        status_text,
        headers,
        body,
        body_base64,
        time_ms,
        truncated,
        size_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};
    use std::thread;

    fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0_u8; 1024];
        let mut expected_len = None;

        loop {
            let size = stream.read(&mut chunk).unwrap();
            if size == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..size]);

            if expected_len.is_none() {
                if let Some(header_end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..header_end]);
                    let content_len = headers
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    expected_len = Some(header_end + 4 + content_len);
                }
            }

            if expected_len.is_some_and(|len| bytes.len() >= len) {
                break;
            }
        }

        String::from_utf8(bytes).unwrap()
    }

    fn spawn_http_server<F>(
        expected_requests: usize,
        response_for: F,
    ) -> (SocketAddr, thread::JoinHandle<Vec<String>>)
    where
        F: Fn(usize, &str) -> String + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut requests = Vec::new();
            for index in 0..expected_requests {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_http_request(&mut stream);
                let response = response_for(index, &request);
                stream.write_all(response.as_bytes()).unwrap();
                requests.push(request);
            }
            requests
        });
        (addr, handle)
    }

    fn redirect_response(location: &str) -> String {
        format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }

    fn ok_response() -> String {
        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_string()
    }

    #[test]
    fn http_request_payload_defaults_to_certificate_validation() {
        let payload: HttpRequestPayload = serde_json::from_str(
            r#"{"method":"GET","url":"https://example.com","headers":{},"body_base64":null}"#,
        )
        .unwrap();

        assert!(!payload.ignore_tls_certificate_errors);
    }

    #[test]
    fn builds_http_client_when_certificate_validation_is_ignored() {
        assert!(build_http_client(ClientKind::Http, true).is_ok());
    }

    /// 每个连接持续应答，直到客户端关闭；返回已接受的连接数。
    fn spawn_keepalive_server() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let accepts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = accepts.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut stream = stream.unwrap();
                thread::spawn(move || {
                    let mut request = [0; 4096];
                    while stream.read(&mut request).is_ok_and(|size| size > 0) {
                        if stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            }
        });
        (url, accepts)
    }

    #[tokio::test]
    async fn cached_client_reuses_connections_until_it_expires() {
        for (max_age, expected_accepts) in [(Duration::from_secs(600), 1), (Duration::ZERO, 3)] {
            let (url, accepts) = spawn_keepalive_server();
            let cache = HttpClientCache::new(max_age);
            for _ in 0..3 {
                let client = cache.get(ClientKind::Http, false).await.unwrap();
                let response = client.get(&url).send().await.unwrap();
                assert_eq!(response.text().await.unwrap(), "ok");
            }
            assert_eq!(
                accepts.load(std::sync::atomic::Ordering::SeqCst),
                expected_accepts
            );
            assert_eq!(cache.clients.lock().len(), 1);
        }
    }

    #[tokio::test]
    async fn verifying_client_never_reuses_an_unverified_tls_connection() {
        let (certificate, key) = crate::shared::test_support::ephemeral_certificate();
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let config = std::sync::Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![certificate], key)
                .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}/", listener.local_addr().unwrap());
        let served = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = served.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let session = rustls::ServerConnection::new(config.clone()).unwrap();
                let mut stream = rustls::StreamOwned::new(session, stream.unwrap());
                let counter = counter.clone();
                thread::spawn(move || {
                    let mut request = [0; 4096];
                    while stream.read(&mut request).is_ok_and(|size| size > 0) {
                        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        if stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            }
        });

        let cache = HttpClientCache::new(Duration::from_secs(600));
        let unverified = cache.get(ClientKind::Http, true).await.unwrap();
        let response = unverified.get(&url).send().await.unwrap();
        assert_eq!(response.text().await.unwrap(), "ok");
        let verified = cache.get(ClientKind::Http, false).await.unwrap();
        assert!(verified.get(&url).send().await.is_err());
        assert_eq!(served.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn redirect_origin_requires_matching_scheme_host_and_port() {
        let origin = reqwest::Url::parse("https://api.example.test:8443/start").unwrap();

        assert!(is_same_origin(
            &origin,
            &reqwest::Url::parse("https://api.example.test:8443/next").unwrap()
        ));
        assert!(!is_same_origin(
            &origin,
            &reqwest::Url::parse("http://api.example.test:8443/next").unwrap()
        ));
        assert!(!is_same_origin(
            &origin,
            &reqwest::Url::parse("https://other.example.test:8443/next").unwrap()
        ));
        assert!(!is_same_origin(
            &origin,
            &reqwest::Url::parse("https://api.example.test:9443/next").unwrap()
        ));
    }

    #[test]
    fn follows_same_origin_redirect_without_adding_referer() {
        let (addr, server) = spawn_http_server(2, |index, _| {
            if index == 0 {
                redirect_response("/final")
            } else {
                ok_response()
            }
        });
        let client = build_http_client(ClientKind::Http, false).unwrap();

        let response = tauri::async_runtime::block_on(async {
            client
                .post(format!("http://{addr}/start?query-token=query-secret"))
                .header("X-API-Key", "header-secret")
                .body("body-secret")
                .send()
                .await
                .unwrap()
        });

        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let requests = server.join().unwrap();
        let redirected = requests[1].to_ascii_lowercase();
        assert!(redirected.starts_with("post /final http/1.1"));
        assert!(redirected.contains("x-api-key: header-secret"));
        assert!(redirected.ends_with("body-secret"));
        assert!(!redirected.contains("referer:"));
        assert!(!redirected.contains("query-secret"));
    }

    #[test]
    fn blocks_cross_origin_redirect_before_forwarding_headers_or_body() {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let target_addr = target.local_addr().unwrap();
        let location = format!("http://{target_addr}/stolen?token=location-secret");
        let (source_addr, source) = spawn_http_server(1, move |_, _| redirect_response(&location));
        let client = build_http_client(ClientKind::Http, false).unwrap();

        let error = tauri::async_runtime::block_on(async {
            client
                .post(format!("http://{source_addr}/start"))
                .header("X-API-Key", "header-secret")
                .body("body-secret")
                .send()
                .await
                .unwrap_err()
        });

        source.join().unwrap();
        assert!(error.is_redirect());
        assert_eq!(format_http_error(error), "已阻止跨源重定向");
        assert!(matches!(target.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    }

    #[test]
    fn stops_after_ten_same_origin_redirects() {
        let (addr, server) = spawn_http_server(11, |index, _| {
            redirect_response(&format!("/hop/{}", index + 1))
        });
        let client = build_http_client(ClientKind::Http, false).unwrap();

        let error = tauri::async_runtime::block_on(async {
            client
                .get(format!("http://{addr}/hop/0"))
                .send()
                .await
                .unwrap_err()
        });

        assert!(error.is_redirect());
        assert_eq!(format_http_error(error), "重定向次数超过 10 次");
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 11);
        assert!(requests[10].starts_with("GET /hop/10 HTTP/1.1"));
    }

    fn collect_sse(addr: SocketAddr, path: &str) -> (Result<(), String>, Vec<String>) {
        let events = Mutex::new(Vec::new());
        let payload = SseRequestPayload {
            request_id: "sse".into(),
            url: format!("http://{addr}{path}"),
            headers: HashMap::from([("Accept".into(), "text/event-stream".into())]),
            ignore_tls_certificate_errors: false,
        };
        let result = tauri::async_runtime::block_on(execute_sse(payload, |event| {
            events.lock().push(match event {
                SseEvent::Open { status } => format!("open:{status}"),
                SseEvent::Chunk { text } => text,
                SseEvent::End => "end".into(),
            });
            Ok(())
        }));
        (result, events.into_inner())
    }

    #[test]
    fn sse_streams_utf8_text_across_chunk_boundaries() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_http_request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")
                .unwrap();
            // 在多字节字符中间切开，验证解码器跨块拼接。
            let body = "data: 中文\n\n".as_bytes();
            let (first, rest) = body.split_at(8);
            stream.write_all(first).unwrap();
            stream.flush().unwrap();
            thread::sleep(std::time::Duration::from_millis(50));
            stream.write_all(rest).unwrap();
        });
        let (result, events) = collect_sse(addr, "/events");
        handle.join().unwrap();
        result.unwrap();
        assert_eq!(events.first().map(String::as_str), Some("open:200"));
        assert_eq!(events.last().map(String::as_str), Some("end"));
        assert_eq!(events[1..events.len() - 1].concat(), "data: 中文\n\n");
    }

    #[test]
    fn sse_refuses_redirects_without_following() {
        let (addr, handle) =
            spawn_http_server(1, |_, _| redirect_response("https://evil.example.test/"));
        let (result, events) = collect_sse(addr, "/events");
        let requests = handle.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            result.unwrap_err(),
            "SSE 请求已阻止重定向（HTTP 307），请直接使用目标地址"
        );
        assert!(events.is_empty());
    }

    #[tokio::test]
    async fn cancellation_drops_inflight_operation_and_releases_registration() {
        let requests = HttpRequests::default();
        let (sender, receiver) = oneshot::channel::<Result<(), String>>();
        let operation = async { receiver.await.unwrap() };
        let cancel = async {
            tokio::task::yield_now().await;
            assert!(requests.cancel("test"));
            assert!(!requests.cancel("test"));
        };
        let (result, _) = tokio::join!(
            requests.run(Some("test".into()), Some(1000), operation),
            cancel
        );
        assert_eq!(result.err().as_deref(), Some(CANCELLED));
        assert!(sender.is_closed());
        assert!(requests.active.lock().is_empty());
    }

    #[tokio::test]
    async fn timeout_releases_registration() {
        let requests = HttpRequests::default();
        let result = requests
            .run(
                Some("test".into()),
                Some(5),
                std::future::pending::<Result<(), String>>(),
            )
            .await;
        assert_eq!(result.err().as_deref(), Some("HTTP 请求超时"));
        assert!(requests.active.lock().is_empty());
    }

    #[tokio::test]
    async fn raw_bytes_survive_lossy_decoding_without_duplicating_utf8() {
        for original in [
            vec![0xff, 0, 0x80],
            "中文".as_bytes().to_vec(),
            b"\xef\xbb\xbfok".to_vec(),
        ] {
            let response = tauri::http::Response::new(original.clone());
            let result = read_response(response.into(), Instant::now())
                .await
                .unwrap();
            assert_eq!(result.size_bytes, original.len());
            let payload = serde_json::to_value(&result).unwrap();
            if original == "中文".as_bytes() {
                assert!(payload.get("body_base64").is_none());
                assert_eq!(result.body, "中文");
            } else {
                assert_eq!(
                    STANDARD
                        .decode(payload["body_base64"].as_str().unwrap())
                        .unwrap(),
                    original
                );
            }
        }
    }

    #[tokio::test]
    async fn bounded_body_preserves_both_cookies_and_cleans_up() {
        let requests = HttpRequests::default();
        for extra in [0, 1] {
            let response = tauri::http::Response::builder()
                .header("Set-Cookie", "a=1")
                .header("Set-Cookie", "b=2")
                .body(vec![b'a'; MAX_BODY_BYTES + extra])
                .unwrap();
            let read = read_response(response.into(), Instant::now());
            let result = requests.run(Some("test".into()), None, read).await.unwrap();
            assert!(requests.active.lock().is_empty());
            assert_eq!(result.truncated, extra > 0);
            assert_eq!(result.size_bytes, MAX_BODY_BYTES);
            assert_eq!(result.body.len(), MAX_BODY_BYTES);
            assert_eq!(result.headers["set-cookie"], "a=1\nb=2");
        }
    }
}
