#[derive(Clone, Copy, Debug)]
pub(crate) enum ReadMode {
    Full,
    Preview { max_bytes: usize },
}

pub(crate) fn read_mode(
    mode: Option<&str>,
    preview_bytes: Option<usize>,
) -> Result<ReadMode, String> {
    match mode {
        None | Some("full") => Ok(ReadMode::Full),
        Some("preview") => Ok(ReadMode::Preview {
            max_bytes: preview_bytes.unwrap_or(16 * 1024),
        }),
        Some(_) => Err("不支持的响应读取模式。".into()),
    }
}

pub(crate) struct ReadResult {
    pub body_text: String,
    pub total_bytes: u64,
    pub truncated: bool,
}

pub(crate) const MAX_SAFE_BYTES: u64 = 9_007_199_254_740_991;

fn checked_total_bytes(total: u64, count: u64) -> Result<u64, String> {
    total
        .checked_add(count)
        .filter(|total| *total <= MAX_SAFE_BYTES)
        .ok_or_else(|| "响应字节数超出 JavaScript 安全整数范围。".into())
}

/// 逐块读取到响应结束：预览模式只保留前缀，但仍统计完整字节数。
pub(crate) async fn read_response(
    mut response: reqwest::Response,
    mode: ReadMode,
    charset: Option<&str>,
) -> Result<ReadResult, String> {
    let mut body = BodyCollector::new(mode);
    while let Some(chunk) = response.chunk().await.map_err(super::map_reqwest_error)? {
        body.push(&chunk)?;
    }
    body.finish(charset)
}

struct BodyCollector {
    mode: ReadMode,
    max_bytes: usize,
    retained: Vec<u8>,
    total_bytes: u64,
}

impl BodyCollector {
    fn new(mode: ReadMode) -> Self {
        Self {
            mode,
            max_bytes: match mode {
                ReadMode::Full => usize::MAX,
                ReadMode::Preview { max_bytes } => max_bytes,
            },
            retained: Vec::new(),
            total_bytes: 0,
        }
    }

    fn push(&mut self, chunk: &[u8]) -> Result<(), String> {
        self.total_bytes = checked_total_bytes(self.total_bytes, chunk.len() as u64)?;
        let keep = chunk
            .len()
            .min(self.max_bytes.saturating_sub(self.retained.len()));
        self.retained.extend_from_slice(&chunk[..keep]);
        Ok(())
    }

    fn finish(self, charset: Option<&str>) -> Result<ReadResult, String> {
        let Self {
            mode,
            max_bytes,
            retained,
            total_bytes,
        } = self;
        let mut truncated = total_bytes > retained.len() as u64;
        let encoding = charset
            .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
            .unwrap_or(encoding_rs::UTF_8);
        let mut body_text = if matches!(mode, ReadMode::Full) {
            encoding.decode(&retained).0.into_owned()
        } else {
            // 截断前缀不是流终点：解码器保留未完成字符，不将其变为损坏字符。
            let mut decoder = encoding.new_decoder();
            let capacity = decoder
                .max_utf8_buffer_length(retained.len())
                .ok_or("响应解码大小超出可用范围。")?;
            let mut text = String::with_capacity(capacity);
            let (result, consumed, _) = decoder.decode_to_string(&retained, &mut text, !truncated);
            debug_assert_eq!(result, encoding_rs::CoderResult::InputEmpty);
            debug_assert_eq!(consumed, retained.len());
            text
        };
        if matches!(mode, ReadMode::Preview { .. }) && body_text.len() > max_bytes {
            let mut end = max_bytes;
            while !body_text.is_char_boundary(end) {
                end -= 1;
            }
            body_text.truncate(end);
            truncated = true;
        }
        Ok(ReadResult {
            body_text,
            total_bytes,
            truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn collect(bytes: &[u8], mode: ReadMode, charset: Option<&str>) -> Result<ReadResult, String> {
        let mut body = BodyCollector::new(mode);
        // 小分块覆盖多字节字符与预览上限跨块的情况。
        for chunk in bytes.chunks(7) {
            body.push(chunk)?;
        }
        body.finish(charset)
    }

    #[test]
    fn preview_preserves_utf8_and_counts_to_eof() {
        let input = format!("{}中😀尾", "a".repeat(16383));
        let result = collect(
            input.as_bytes(),
            ReadMode::Preview { max_bytes: 16384 },
            None,
        )
        .unwrap();
        assert_eq!(result.body_text, "a".repeat(16383));
        assert_eq!(result.total_bytes, input.len() as u64);
        assert!(result.truncated);
    }
    #[test]
    fn exact_limit_and_full() {
        for mode in [ReadMode::Full, ReadMode::Preview { max_bytes: 7 }] {
            let result = collect("中😀".as_bytes(), mode, None).unwrap();
            assert_eq!(result.body_text, "中😀");
            assert_eq!(result.total_bytes, 7);
            assert!(!result.truncated);
        }
    }
    #[tokio::test]
    async fn reads_response_to_eof_and_rejects_incomplete_bodies() {
        for (declared_length, complete) in [(10, true), (20, false)] {
            for mode in [ReadMode::Full, ReadMode::Preview { max_bytes: 4 }] {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let url = format!(
                    "http://{}/?fixture-query-secret",
                    listener.local_addr().unwrap()
                );
                let server = std::thread::spawn(move || {
                    let (mut socket, _) = listener.accept().unwrap();
                    let _request_len = socket.read(&mut [0; 4096]).unwrap();
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Length: {declared_length}\r\nConnection: close\r\n\r\n0123456789"
                    )
                    .unwrap();
                });
                let client = reqwest::Client::builder().no_proxy().build().unwrap();
                let response = client.get(url).send().await.unwrap();
                let result = read_response(response, mode, None).await;
                server.join().unwrap();
                if complete {
                    let result = result.unwrap();
                    assert_eq!(result.total_bytes, 10);
                    assert_eq!(result.truncated, matches!(mode, ReadMode::Preview { .. }));
                } else {
                    assert!(!result.err().unwrap().contains("fixture-query-secret"));
                }
            }
        }
    }
    #[test]
    fn large_preview_retains_only_the_limit() {
        let chunk = vec![b'x'; 64 * 1024];
        let mut body = BodyCollector::new(ReadMode::Preview { max_bytes: 16384 });
        for _ in 0..1600 {
            body.push(&chunk).unwrap();
        }
        assert_eq!(body.retained.len(), 16384);
        let result = body.finish(None).unwrap();
        assert_eq!(result.total_bytes, 100 * 1024 * 1024);
        assert_eq!(result.body_text.len(), 16384);
        assert!(result.truncated);
    }
    #[test]
    fn malformed_utf8_and_zero_preview_are_bounded() {
        let result = collect(
            &[0xff, 0xff, 0xff],
            ReadMode::Preview { max_bytes: 2 },
            None,
        )
        .unwrap();
        assert!(result.body_text.len() <= 2);
        let expanded = collect(&[0xff, 0xff], ReadMode::Preview { max_bytes: 2 }, None).unwrap();
        assert!(expanded.truncated);
        assert!(expanded.body_text.len() <= 2);
        assert!(result.truncated);
        let result = collect(b"error body", ReadMode::Preview { max_bytes: 0 }, None).unwrap();
        assert!(result.body_text.is_empty());
        assert_eq!(result.total_bytes, 10);
        assert!(result.truncated);
        assert!(matches!(read_mode(None, None).unwrap(), ReadMode::Full));
        assert!(read_mode(Some("invalid"), None).is_err());
    }

    #[test]
    fn preview_preserves_bom_decoding_without_changing_raw_byte_count() {
        let result = collect(b"\xef\xbb\xbf{}", ReadMode::Preview { max_bytes: 10 }, None).unwrap();
        assert_eq!(result.body_text, "{}");
        assert_eq!(result.total_bytes, 5);
        assert!(!result.truncated);
    }

    #[test]
    fn preview_decodes_declared_charset_without_partial_characters() {
        let result = collect(
            &[0xe9],
            ReadMode::Preview { max_bytes: 8 },
            Some("windows-1252"),
        )
        .unwrap();
        assert_eq!(result.body_text, "é");
        assert_eq!(result.total_bytes, 1);
        assert!(!result.truncated);
        let (gbk, _, _) = encoding_rs::GBK.encode("中文");
        let result = collect(&gbk, ReadMode::Preview { max_bytes: 3 }, Some("gbk")).unwrap();
        assert_eq!(result.body_text, "中");
        assert_eq!(result.total_bytes, 4);
        assert!(result.truncated);
    }

    #[test]
    fn full_preserves_charset_and_bom_decoding() {
        let result = collect(&[0xe9], ReadMode::Full, Some("windows-1252")).unwrap();
        assert_eq!(result.body_text, "é");
        assert_eq!(result.total_bytes, 1);
        assert_eq!(
            collect(b"\xef\xbb\xbf{}", ReadMode::Full, None)
                .unwrap()
                .body_text,
            "{}"
        );
    }

    #[test]
    fn unsafe_js_byte_counts_return_errors() {
        assert_eq!(
            checked_total_bytes(MAX_SAFE_BYTES - 1, 1).unwrap(),
            MAX_SAFE_BYTES
        );
        assert!(checked_total_bytes(MAX_SAFE_BYTES, 1).is_err());
        assert!(checked_total_bytes(u64::MAX, 1).is_err());
    }
}
