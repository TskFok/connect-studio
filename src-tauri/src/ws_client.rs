//! 接口工作台的 WebSocket 客户端。
//!
//! 与 HTTP / SSE 一样由 Rust 发起，并按连接决定是否校验证书；
//! `tauri-plugin-websocket` 的 TLS 配置在插件初始化时就已固定，无法按连接切换。

use crate::db_ws::db::tls::insecure_client_config;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::{
    stream::{SplitSink, SplitStream},
    SinkExt, StreamExt,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    connect_async_tls_with_config,
    tungstenite::{
        client::IntoClientRequest,
        http::{HeaderName, HeaderValue},
        protocol::{frame::coding::CloseCode, CloseFrame},
        Message,
    },
    Connector, MaybeTlsStream, WebSocketStream,
};

#[derive(Deserialize, specta::Type)]
pub struct WsConnectPayload {
    pub url: String,
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub ignore_tls_certificate_errors: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, specta::Type)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum WsEvent {
    Text {
        text: String,
    },
    Binary {
        base64: String,
    },
    /// 收到 Ping / Pong：只说明连接仍然活跃，不是业务消息。
    Heartbeat,
    Close,
    Error {
        message: String,
    },
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Writer = Arc<tokio::sync::Mutex<SplitSink<Socket, Message>>>;

#[derive(Default)]
struct Connections {
    last_id: u32,
    writers: HashMap<u32, Writer>,
}

#[derive(Clone, Default)]
pub struct WebSockets(Arc<Mutex<Connections>>);

impl WebSockets {
    async fn connect(
        &self,
        payload: WsConnectPayload,
        emit: impl Fn(WsEvent) + Send + 'static,
    ) -> Result<u32, String> {
        let (writer, reader) = open(payload).await?.split();
        let id = {
            let mut connections = self.0.lock();
            connections.last_id = connections.last_id.wrapping_add(1);
            let id = connections.last_id;
            connections
                .writers
                .insert(id, Arc::new(tokio::sync::Mutex::new(writer)));
            id
        };
        let sockets = self.clone();
        tauri::async_runtime::spawn(async move {
            receive(reader, move |event| {
                if matches!(event, WsEvent::Close | WsEvent::Error { .. }) {
                    sockets.0.lock().writers.remove(&id);
                }
                emit(event);
            })
            .await;
        });
        Ok(id)
    }

    async fn send(&self, id: u32, text: String) -> Result<(), String> {
        let writer = self.0.lock().writers.get(&id).cloned();
        let writer = writer.ok_or("WebSocket 连接已断开")?;
        let result = writer.lock().await.send(Message::text(text)).await;
        result.map_err(|e| e.to_string())
    }

    /// 发送正常关闭帧；连接已经结束时无需处理。
    async fn disconnect(&self, id: u32) -> Result<(), String> {
        let Some(writer) = self.0.lock().writers.remove(&id) else {
            return Ok(());
        };
        let close = Message::Close(Some(CloseFrame {
            code: CloseCode::Normal,
            reason: "Disconnected by client".into(),
        }));
        let result = writer.lock().await.send(close).await;
        result.map_err(|e| e.to_string())
    }
}

async fn open(payload: WsConnectPayload) -> Result<Socket, String> {
    let mut request = payload
        .url
        .into_client_request()
        .map_err(|e| e.to_string())?;
    for (name, value) in &payload.headers {
        request.headers_mut().insert(
            HeaderName::try_from(name).map_err(|e| e.to_string())?,
            HeaderValue::try_from(value).map_err(|e| e.to_string())?,
        );
    }
    // 每个连接使用独立的 TLS 配置，未校验证书的会话不会被需要校验的连接恢复。
    let connector = payload
        .ignore_tls_certificate_errors
        .then(insecure_client_config)
        .transpose()?
        .map(|config| Connector::Rustls(Arc::new(config)));
    let (socket, _) = connect_async_tls_with_config(request, None, false, connector)
        .await
        .map_err(|e| e.to_string())?;
    Ok(socket)
}

/// 转发收到的消息。收到关闭帧后仍需继续轮询，才能把关闭应答发给对端。
async fn receive(mut reader: SplitStream<Socket>, emit: impl Fn(WsEvent)) {
    while let Some(message) = reader.next().await {
        emit(match message {
            Ok(Message::Text(text)) => WsEvent::Text {
                text: text.to_string(),
            },
            Ok(Message::Binary(bytes)) => WsEvent::Binary {
                base64: STANDARD.encode(bytes),
            },
            Ok(Message::Ping(_) | Message::Pong(_)) => WsEvent::Heartbeat,
            Ok(Message::Close(_)) => WsEvent::Close,
            // 读取时不会产生原始帧。
            Ok(Message::Frame(_)) => continue,
            Err(error) => {
                return emit(WsEvent::Error {
                    message: error.to_string(),
                })
            }
        });
    }
}

#[tauri::command]
pub async fn ws_connect(
    sockets: tauri::State<'_, WebSockets>,
    payload: WsConnectPayload,
    on_event: tauri::ipc::Channel<WsEvent>,
) -> Result<u32, String> {
    sockets
        .connect(payload, move |event| {
            let _ = on_event.send(event);
        })
        .await
}

#[tauri::command]
pub async fn ws_send(
    sockets: tauri::State<'_, WebSockets>,
    id: u32,
    text: String,
) -> Result<(), String> {
    sockets.send(id, text).await
}

#[tauri::command]
pub async fn ws_disconnect(sockets: tauri::State<'_, WebSockets>, id: u32) -> Result<(), String> {
    sockets.disconnect(id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::{
        net::TcpListener,
        sync::mpsc::{unbounded_channel, UnboundedReceiver},
        time::timeout,
    };
    use tokio_tungstenite::{accept_async, accept_hdr_async};

    const WAIT: Duration = Duration::from_secs(5);

    fn payload(url: String, ignore_tls_certificate_errors: bool) -> WsConnectPayload {
        WsConnectPayload {
            url,
            headers: HashMap::from([("X-Token".into(), "abc".into())]),
            ignore_tls_certificate_errors,
        }
    }

    async fn connect(
        sockets: &WebSockets,
        payload: WsConnectPayload,
    ) -> Result<(u32, UnboundedReceiver<WsEvent>), String> {
        let (sender, receiver) = unbounded_channel();
        let id = sockets
            .connect(payload, move |event| {
                let _ = sender.send(event);
            })
            .await?;
        Ok((id, receiver))
    }

    async fn next(events: &mut UnboundedReceiver<WsEvent>) -> WsEvent {
        timeout(WAIT, events.recv()).await.unwrap().unwrap()
    }

    #[test]
    fn payload_defaults_to_certificate_validation() {
        let payload: WsConnectPayload =
            serde_json::from_str(r#"{"url":"wss://example.com","headers":{}}"#).unwrap();
        assert!(!payload.ignore_tls_certificate_errors);
    }

    #[tokio::test]
    async fn untrusted_certificate_is_accepted_only_when_errors_are_ignored() {
        let (certificate, key) = crate::es::security_tests::ephemeral_certificate();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("wss://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                if let Ok(stream) = acceptor.accept(stream).await {
                    let mut socket = accept_async(stream).await.unwrap();
                    socket.send(Message::text("hi")).await.unwrap();
                }
            }
        });

        let sockets = WebSockets::default();
        // 忽略证书的连接成功之后，需要校验的连接仍必须失败。
        let (_, mut events) = connect(&sockets, payload(url.clone(), true)).await.unwrap();
        assert_eq!(next(&mut events).await, WsEvent::Text { text: "hi".into() });
        let error = connect(&sockets, payload(url, false)).await.unwrap_err();
        assert!(error.contains("certificate"), "{error}");
    }

    #[tokio::test]
    async fn forwards_payloads_headers_and_a_clean_close() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut token = None;
            #[allow(clippy::result_large_err)]
            let mut socket = accept_hdr_async(
                stream,
                |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
                    token = request.headers().get("x-token").cloned();
                    Ok(response)
                },
            )
            .await
            .unwrap();
            for message in [
                Message::Ping("p".into()),
                Message::text(r#"{"a":1}"#),
                Message::Pong("p".into()),
                Message::binary(vec![0xff, 0]),
            ] {
                socket.send(message).await.unwrap();
            }
            let mut received = Vec::new();
            while let Some(Ok(message)) = socket.next().await {
                if !message.is_pong() {
                    received.push(message);
                }
            }
            (token, received)
        });

        let sockets = WebSockets::default();
        let (id, mut events) = connect(&sockets, payload(url, false)).await.unwrap();
        for expected in [
            WsEvent::Heartbeat,
            WsEvent::Text {
                text: r#"{"a":1}"#.into(),
            },
            WsEvent::Heartbeat,
            WsEvent::Binary {
                base64: "/wA=".into(),
            },
        ] {
            assert_eq!(next(&mut events).await, expected);
        }
        sockets.send(id, "out".into()).await.unwrap();
        sockets.disconnect(id).await.unwrap();
        assert_eq!(next(&mut events).await, WsEvent::Close);

        let (token, received) = timeout(WAIT, server).await.unwrap().unwrap();
        assert_eq!(token.unwrap(), "abc");
        assert_eq!(received[0], Message::text("out"));
        assert!(
            matches!(&received[1], Message::Close(Some(frame)) if frame.code == CloseCode::Normal)
        );
        assert!(sockets.send(id, "late".into()).await.is_err());
        sockets.disconnect(id).await.unwrap();
    }

    #[tokio::test]
    async fn abrupt_disconnect_is_reported_as_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            drop(accept_async(stream).await.unwrap());
        });
        let sockets = WebSockets::default();
        let (_, mut events) = connect(&sockets, payload(url, false)).await.unwrap();
        assert!(matches!(next(&mut events).await, WsEvent::Error { .. }));
        assert!(sockets.0.lock().writers.is_empty());
    }
}
