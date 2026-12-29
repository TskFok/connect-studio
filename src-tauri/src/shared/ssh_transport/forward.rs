use futures_util::future::BoxFuture;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};

use super::client::{SshClient, SshError};

/// 本地 socket 与远端通道之间的双向字节流。
pub(crate) trait ProxyStream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> ProxyStream for T {}

/// 为每个本地连接打开一条到目标地址的远端通道。
pub(crate) trait ChannelOpener: Send + Sync + 'static {
    fn open<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Box<dyn ProxyStream>, SshError>>;
}

impl ChannelOpener for SshClient {
    fn open<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Box<dyn ProxyStream>, SshError>> {
        Box::pin(async move {
            let stream = self.open_direct_tcpip(host, port).await?;
            Ok(Box::new(stream) as Box<dyn ProxyStream>)
        })
    }
}

/// `127.0.0.1` 上的本地端口转发（等价于 `ssh -L`）。
///
/// 每个本地连接复用同一个 SSH 会话打开一条 direct-tcpip 通道。
/// 释放时关闭监听端口并中止所有进行中的转发连接。
pub(crate) struct LocalForward {
    local_addr: SocketAddr,
    accept_task: JoinHandle<()>,
}

impl LocalForward {
    pub async fn bind(
        opener: Arc<dyn ChannelOpener>,
        target_host: String,
        target_port: u16,
        max_connections: usize,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let local_addr = listener.local_addr()?;
        let accept_task = tokio::spawn(accept_loop(
            listener,
            opener,
            target_host,
            target_port,
            Arc::new(Semaphore::new(max_connections.max(1))),
        ));
        Ok(Self {
            local_addr,
            accept_task,
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_addr.port()
    }

    pub fn close(&self) {
        self.accept_task.abort();
    }
}

impl Drop for LocalForward {
    fn drop(&mut self) {
        self.close();
    }
}

async fn accept_loop(
    listener: TcpListener,
    opener: Arc<dyn ChannelOpener>,
    target_host: String,
    target_port: u16,
    limit: Arc<Semaphore>,
) {
    // 任务被中止时 JoinSet 随之释放，所有转发连接一起中止。
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let socket = match accepted {
                    Ok((socket, _)) => socket,
                    Err(error) => {
                        log::warn!("SSH 本地转发 accept 失败: {error}");
                        break;
                    }
                };
                // 超出并发上限的连接立即关闭，而不是排队占用 socket。
                let Ok(permit) = limit.clone().try_acquire_owned() else {
                    continue;
                };
                let opener = opener.clone();
                let host = target_host.clone();
                connections.spawn(async move {
                    let _permit = permit;
                    proxy_connection(opener.as_ref(), socket, &host, target_port).await;
                });
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

async fn proxy_connection(
    opener: &dyn ChannelOpener,
    mut socket: TcpStream,
    host: &str,
    port: u16,
) {
    let _ = socket.set_nodelay(true);
    let mut channel = match opener.open(host, port).await {
        Ok(channel) => channel,
        Err(error) => {
            log::debug!("SSH 转发通道打开失败: {error}");
            return;
        }
    };
    if let Err(error) = tokio::io::copy_bidirectional(&mut socket, &mut channel).await {
        log::debug!("SSH 转发连接结束: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// 用直连 TCP 代替 SSH 通道，验证转发自身的生命周期语义。
    struct DirectOpener {
        target: SocketAddr,
        opened: AtomicUsize,
    }

    impl ChannelOpener for DirectOpener {
        fn open<'a>(
            &'a self,
            _host: &'a str,
            _port: u16,
        ) -> BoxFuture<'a, Result<Box<dyn ProxyStream>, SshError>> {
            Box::pin(async move {
                self.opened.fetch_add(1, Ordering::SeqCst);
                let stream = TcpStream::connect(self.target)
                    .await
                    .map_err(|error| SshError::Channel(error.to_string()))?;
                Ok(Box::new(stream) as Box<dyn ProxyStream>)
            })
        }
    }

    /// 直接返回通道打开失败，对应 SSH 服务端拒绝 direct-tcpip 请求。
    /// 不用连接已关闭端口来模拟：Windows 会重试约 2 秒才报告连接被拒绝。
    struct FailingOpener {
        attempts: AtomicUsize,
    }

    impl ChannelOpener for FailingOpener {
        fn open<'a>(
            &'a self,
            _host: &'a str,
            _port: u16,
        ) -> BoxFuture<'a, Result<Box<dyn ProxyStream>, SshError>> {
            Box::pin(async move {
                self.attempts.fetch_add(1, Ordering::SeqCst);
                Err(SshError::Channel("administratively prohibited".into()))
            })
        }
    }

    async fn echo_server() -> (SocketAddr, JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let (mut reader, mut writer) = socket.split();
                    let _ = tokio::io::copy(&mut reader, &mut writer).await;
                });
            }
        });
        (address, task)
    }

    #[tokio::test]
    async fn forwards_bytes_and_half_close_in_both_directions() {
        let (target, server) = echo_server().await;
        let opener = Arc::new(DirectOpener {
            target,
            opened: AtomicUsize::new(0),
        });
        let forward = LocalForward::bind(opener.clone(), "db.internal".into(), 3306, 4)
            .await
            .unwrap();
        let mut client = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, forward.local_port()))
            .await
            .unwrap();
        client.write_all(b"ping").await.unwrap();
        client.shutdown().await.unwrap();
        let mut echoed = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), client.read_to_end(&mut echoed))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(echoed, b"ping");
        assert_eq!(opener.opened.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn dropping_forward_closes_listener_and_active_connections() {
        let (target, server) = echo_server().await;
        let opener = Arc::new(DirectOpener {
            target,
            opened: AtomicUsize::new(0),
        });
        let forward = LocalForward::bind(opener, "db.internal".into(), 3306, 4)
            .await
            .unwrap();
        let address = (std::net::Ipv4Addr::LOCALHOST, forward.local_port());
        let mut active = TcpStream::connect(address).await.unwrap();
        active.write_all(b"x").await.unwrap();
        let mut byte = [0];
        active.read_exact(&mut byte).await.unwrap();

        drop(forward);
        let mut rest = Vec::new();
        let read = tokio::time::timeout(Duration::from_secs(2), active.read_to_end(&mut rest))
            .await
            .expect("释放转发后活动连接应被关闭");
        assert!(read.map(|size| size == 0).unwrap_or(true));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(TcpStream::connect(address).await.is_err());
        server.abort();
    }

    #[tokio::test]
    async fn connections_over_the_limit_are_closed_immediately() {
        let (target, server) = echo_server().await;
        let opener = Arc::new(DirectOpener {
            target,
            opened: AtomicUsize::new(0),
        });
        let forward = LocalForward::bind(opener.clone(), "db.internal".into(), 3306, 1)
            .await
            .unwrap();
        let mut first = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, forward.local_port()))
            .await
            .unwrap();
        first.write_all(b"a").await.unwrap();
        let mut byte = [0];
        first.read_exact(&mut byte).await.unwrap();

        let mut second = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, forward.local_port()))
            .await
            .unwrap();
        let mut rest = Vec::new();
        let read = tokio::time::timeout(Duration::from_secs(2), second.read_to_end(&mut rest))
            .await
            .expect("超额连接应被立即关闭");
        assert!(read.map(|size| size == 0).unwrap_or(true));
        assert_eq!(opener.opened.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn channel_open_failure_closes_only_that_local_connection() {
        let opener = Arc::new(FailingOpener {
            attempts: AtomicUsize::new(0),
        });
        let forward = LocalForward::bind(opener.clone(), "db.internal".into(), 3306, 4)
            .await
            .unwrap();
        for _ in 0..2 {
            let mut socket =
                TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, forward.local_port()))
                    .await
                    .unwrap();
            let mut rest = Vec::new();
            let read = tokio::time::timeout(Duration::from_secs(2), socket.read_to_end(&mut rest))
                .await
                .unwrap();
            assert!(read.map(|size| size == 0).unwrap_or(true));
        }
        assert_eq!(opener.attempts.load(Ordering::SeqCst), 2);
    }
}
