//! 测试用的进程内 SSH 服务端：按指定要求认证，允许端口转发，并记录收到的每个密码。

use parking_lot::Mutex;
use russh::keys::{Algorithm, PrivateKey, PublicKey};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session, VerifiedPublicKey};
use russh::{Channel, MethodKind, MethodSet};
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};

/// 服务端放行所需的认证。
#[derive(Clone)]
pub(crate) enum Require {
    Password(String),
    Key(PublicKey),
    /// 公钥通过后仍需密码，如堡垒机的两步认证。
    KeyThenPassword(PublicKey, String),
}

#[derive(Default)]
struct Log {
    connections: usize,
    passwords: Vec<String>,
}

pub(crate) struct TestServer {
    pub port: u16,
    pub host_key: PublicKey,
    log: Arc<Mutex<Log>>,
}

impl TestServer {
    /// 在当前 tokio 运行时中启动，随运行时结束。
    pub async fn start(require: Require) -> Self {
        Self::start_with_keys(require, vec![random_key()]).await
    }

    /// 同时提供多把主机密钥；`host_key` 是其中第一把。
    pub async fn start_with_keys(require: Require, keys: Vec<PrivateKey>) -> Self {
        let host_key = keys[0].public_key().clone();
        let config = Arc::new(server::Config {
            keys,
            auth_rejection_time: std::time::Duration::ZERO,
            ..Default::default()
        });
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Log::default()));
        let handler = Handler {
            require,
            key_accepted: false,
            log: log.clone(),
        };
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                handler.log.lock().connections += 1;
                let (config, handler) = (config.clone(), handler.clone());
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, socket, handler).await {
                        let _ = session.await;
                    }
                });
            }
        });
        Self {
            port,
            host_key,
            log,
        }
    }

    pub fn connections(&self) -> usize {
        self.log.lock().connections
    }

    /// 取出至今收到的全部密码，无论是否通过。
    pub fn take_passwords(&self) -> Vec<String> {
        std::mem::take(&mut self.log.lock().passwords)
    }
}

pub(crate) fn random_key() -> PrivateKey {
    PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519).unwrap()
}

pub(crate) fn random_ecdsa_key() -> PrivateKey {
    let algorithm = Algorithm::Ecdsa {
        curve: russh::keys::EcdsaCurve::NistP256,
    };
    PrivateKey::random(&mut russh::keys::key::safe_rng(), algorithm).unwrap()
}

#[derive(Clone)]
struct Handler {
    require: Require,
    key_accepted: bool,
    log: Arc<Mutex<Log>>,
}

fn reject(next: MethodKind, partial_success: bool) -> Result<Auth, russh::Error> {
    Ok(Auth::Reject {
        proceed_with_methods: Some(MethodSet::from(&[next][..])),
        partial_success,
    })
}

impl server::Handler for Handler {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        _user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        match &self.require {
            Require::Password(_) => reject(MethodKind::Password, false),
            Require::Key(expected) if expected.key_data() == key.public_key.key_data() => {
                Ok(Auth::Accept)
            }
            Require::KeyThenPassword(expected, _)
                if expected.key_data() == key.public_key.key_data() =>
            {
                self.key_accepted = true;
                reject(MethodKind::Password, true)
            }
            Require::Key(_) | Require::KeyThenPassword(..) => reject(MethodKind::PublicKey, false),
        }
    }

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.log.lock().passwords.push(password.to_owned());
        match &self.require {
            Require::Password(expected) if expected == password => Ok(Auth::Accept),
            Require::KeyThenPassword(_, expected) if self.key_accepted && expected == password => {
                Ok(Auth::Accept)
            }
            Require::Password(_) => reject(MethodKind::Password, false),
            Require::Key(_) | Require::KeyThenPassword(..) => reject(MethodKind::PublicKey, false),
        }
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _originator: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let target = (host.to_owned(), port as u16);
        reply.accept().await;
        tokio::spawn(async move {
            if let Ok(mut socket) = TcpStream::connect(target).await {
                let _ =
                    tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut socket).await;
            }
        });
        Ok(())
    }
}
