use parking_lot::Mutex;
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;

use crate::redis_ws::{
    domain::{
        ClusterConfig, ConnectionEndpoint, ConnectionProfile, ConnectionTarget, GetSlowLogsInput,
        GetStreamConsumerGroupsInput, GetStreamPendingEntriesInput, ModuleCapabilities,
        ModuleSummary, PublishPubSubInput, SelectDatabaseInput, SentinelConfig, StopProfilerInput,
    },
    error::AppError,
    persistence::{ConnectionSecrets, ProfileRepository, SecretStore},
};

use crate::shared::ssh_transport::{SshCredential, SshHost, SshHostError};
use crate::shared::terminal_hosts::{TerminalHosts, TERMINAL_UNAVAILABLE};

use super::{
    build_client, build_standalone_client, command_result, connection_url,
    discover_sentinel_client, validate_ttl, ConnectionHandle, RedisClusterScanBackend,
    RedisOperations, RedisService,
};

struct EmptyProfiles;

impl ProfileRepository for EmptyProfiles {
    fn load(&self) -> Result<Vec<ConnectionProfile>, AppError> {
        Ok(Vec::new())
    }

    fn save(&self, _profiles: &[ConnectionProfile]) -> Result<(), AppError> {
        Ok(())
    }
}

struct EmptySecrets;

impl SecretStore for EmptySecrets {
    fn read(&self, _connection_id: &str) -> Result<Option<ConnectionSecrets>, AppError> {
        Ok(None)
    }

    fn write(&self, _connection_id: &str, _secrets: &ConnectionSecrets) -> Result<(), AppError> {
        Ok(())
    }

    fn delete(&self, _connection_id: &str) -> Result<(), AppError> {
        Ok(())
    }
}

fn valid_profile() -> ConnectionProfile {
    ConnectionProfile {
        ssh: None,
        sentinel: None,
        cluster: None,
        id: "local".into(),
        name: "Local".into(),
        host: "127.0.0.1".into(),
        port: 6379,
        username: None,
        database: 0,
        has_password: false,
        tls: false,
        verify_server_cert: true,
        ca_certificate_name: None,
        client_certificate_name: None,
        has_ca_certificate: false,
        has_client_certificate: false,
    }
}

async fn spawn_cluster_scan_node(cursor: u64, keys: Vec<Vec<u8>>) -> ConnectionEndpoint {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        loop {
            let mut line = String::new();
            if stream.read_line(&mut line).await.unwrap() == 0 {
                return;
            }
            let count: usize = line.trim().strip_prefix('*').unwrap().parse().unwrap();
            let mut args = Vec::with_capacity(count);
            for _ in 0..count {
                line.clear();
                stream.read_line(&mut line).await.unwrap();
                let length: usize = line.trim().strip_prefix('$').unwrap().parse().unwrap();
                let mut data = vec![0_u8; length + 2];
                stream.read_exact(&mut data).await.unwrap();
                args.push(data[..length].to_vec());
            }
            if args.first().map(Vec::as_slice) == Some(b"SCAN") {
                let mut reply = format!(
                    "*2\r\n${}\r\n{}\r\n*{}\r\n",
                    cursor.to_string().len(),
                    cursor,
                    keys.len()
                )
                .into_bytes();
                for key in &keys {
                    reply.extend_from_slice(format!("${}\r\n", key.len()).as_bytes());
                    reply.extend_from_slice(key);
                    reply.extend_from_slice(b"\r\n");
                }
                stream.get_mut().write_all(&reply).await.unwrap();
            } else {
                stream.get_mut().write_all(b"+OK\r\n").await.unwrap();
            }
        }
    });
    ConnectionEndpoint {
        host: "127.0.0.1".into(),
        port,
    }
}

#[tokio::test]
async fn production_cluster_backend_preserves_binary_keys_and_advances_cursor() {
    let visible_endpoint = spawn_cluster_scan_node(17, vec![b"visible".to_vec()]).await;
    let binary_endpoint = spawn_cluster_scan_node(23, vec![vec![0xff, 0, b'k']]).await;
    let nodes = vec![
        crate::redis_ws::redis::ClusterScanNode {
            node_id: "visible-node".into(),
            endpoint: visible_endpoint,
        },
        crate::redis_ws::redis::ClusterScanNode {
            node_id: "binary-node".into(),
            endpoint: binary_endpoint,
        },
    ];
    let initial = crate::redis_ws::redis::ClusterScanState::new(
        5,
        vec![
            crate::redis_ws::redis::NodeScanCursor {
                node_id: "visible-node".into(),
                cursor: 0,
            },
            crate::redis_ws::redis::NodeScanCursor {
                node_id: "binary-node".into(),
                cursor: 41,
            },
        ],
    )
    .encode()
    .unwrap();
    let backend = RedisClusterScanBackend {
        key_type: None,
        factory: Arc::new(
            crate::redis_ws::redis::ClusterNodeConnectionFactory::new(None, None, None).unwrap(),
        ),
    };

    let page = crate::redis_ws::redis::scan_cluster(&backend, 5, &nodes, Some(&initial), "*", 100)
        .await
        .unwrap();
    assert_eq!(page.keys, vec![b"visible".to_vec(), vec![0xff, 0, b'k']]);
    assert!(page.node_failures.is_empty());
    let known =
        std::collections::HashSet::from(["visible-node".to_owned(), "binary-node".to_owned()]);
    let state = crate::redis_ws::redis::ClusterScanState::decode(&page.cursor, 5, &known).unwrap();
    assert_eq!(state.cursor_for("visible-node"), Some(17));
    assert_eq!(state.cursor_for("binary-node"), Some(23));
}

#[tokio::test]
async fn production_cluster_backend_records_only_successful_endpoints_in_shared_factory() {
    let successful_endpoint = spawn_cluster_scan_node(0, vec![b"visible".to_vec()]).await;
    let factory = Arc::new(
        crate::redis_ws::redis::ClusterNodeConnectionFactory::new(None, None, None).unwrap(),
    );
    let backend = RedisClusterScanBackend {
        key_type: None,
        factory: factory.clone(),
    };
    let successful_node = crate::redis_ws::redis::ClusterScanNode {
        node_id: "recorded-node".into(),
        endpoint: successful_endpoint.clone(),
    };

    let page = crate::redis_ws::redis::scan_cluster(
        &backend,
        6,
        std::slice::from_ref(&successful_node),
        None,
        "*",
        100,
    )
    .await
    .unwrap();
    assert!(page.node_failures.is_empty());
    assert_eq!(
        factory.connection_endpoint("recorded-node"),
        Some(successful_endpoint.clone())
    );

    let failed_node = crate::redis_ws::redis::ClusterScanNode {
        node_id: "recorded-node".into(),
        endpoint: ConnectionEndpoint {
            host: "?".into(),
            port: successful_endpoint.port,
        },
    };
    let failed_page = crate::redis_ws::redis::scan_cluster(
        &backend,
        7,
        std::slice::from_ref(&failed_node),
        None,
        "*",
        100,
    )
    .await
    .unwrap();
    assert_eq!(failed_page.node_failures.len(), 1);
    assert_eq!(
        factory.connection_endpoint("recorded-node"),
        Some(successful_endpoint)
    );
    assert_eq!(factory.connection_endpoint("unknown-node"), None);
}

const TEST_TLS_CERT: &str = r#"-----BEGIN CERTIFICATE-----
MIIBxTCCAWugAwIBAgIUJrqzrus0OeHJc4plw8TswbjYNhAwCgYIKoZIzj0EAwIw
GDEWMBQGA1UEAwwNUmVkaXggVGVzdCBDQTAeFw0yNjA5MDIwOTIzMDRaFw0zNjA4
MzAwOTIzMDRaMBkxFzAVBgNVBAMMDmNhY2hlLmludGVybmFsMFkwEwYHKoZIzj0C
AQYIKoZIzj0DAQcDQgAE9vYoE+AAk3CmXwFFM/EtIcDg4oscPWEiTb+FOm0VsiIu
973FLq4/eXTDtzxbZ/TlTgxUYq0+zKgSTNzo7bZ7E6OBkTCBjjAMBgNVHRMBAf8E
AjAAMA4GA1UdDwEB/wQEAwIHgDATBgNVHSUEDDAKBggrBgEFBQcDATAZBgNVHREE
EjAQgg5jYWNoZS5pbnRlcm5hbDAdBgNVHQ4EFgQUW2ST5EeDywrEQXCq6V/szpaX
SnkwHwYDVR0jBBgwFoAU8665SzPKr5cvfi3TMbORTiT7Av4wCgYIKoZIzj0EAwID
SAAwRQIhAIf4cSkcsInz1Gs/XcFflIkmZzkM5ikRYN598hQP19WIAiBxGKqXQQmD
kOq6G4FuxZ3fU3d5yW+BLVwSneRiIaCbww==
-----END CERTIFICATE-----
"#;
const TEST_TLS_KEY: &str = r#"-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgmIYd7cs7Gxzdq0rS
Ymnw0YzaAQkbf2ywPQ+isYIgv++hRANCAAT29igT4ACTcKZfAUUz8S0hwODiixw9
YSJNv4U6bRWyIi73vcUurj95dMO3PFtn9OVODFRirT7MqBJM3OjttnsT
-----END PRIVATE KEY-----
"#;

async fn spawn_tls_sentinel_fixture(response: String) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let certs = CertificateDer::pem_slice_iter(TEST_TLS_CERT.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_slice(TEST_TLS_KEY.as_bytes()).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server_names = Arc::new(Mutex::new(Vec::new()));
    let observed = server_names.clone();
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let config = Arc::new(config.clone());
            let observed = observed.clone();
            let response = response.clone();
            tokio::spawn(async move {
                let Ok(start) = tokio_rustls::LazyConfigAcceptor::new(
                    rustls::server::Acceptor::default(),
                    socket,
                )
                .await
                else {
                    return;
                };
                observed.lock().push(
                    start
                        .client_hello()
                        .server_name()
                        .unwrap_or_default()
                        .to_owned(),
                );
                let Ok(stream) = start.into_stream(config).await else {
                    return;
                };
                let mut stream = BufReader::new(stream);
                loop {
                    let mut line = String::new();
                    if !matches!(stream.read_line(&mut line).await, Ok(size) if size > 0) {
                        return;
                    }
                    let count: usize = line.trim().strip_prefix('*').unwrap().parse().unwrap();
                    let mut args = Vec::with_capacity(count);
                    for _ in 0..count {
                        line.clear();
                        stream.read_line(&mut line).await.unwrap();
                        let length: usize = line.trim().strip_prefix('$').unwrap().parse().unwrap();
                        let mut data = vec![0; length + 2];
                        stream.read_exact(&mut data).await.unwrap();
                        args.push(data[..length].to_vec());
                    }
                    let reply = if args.first().map(Vec::as_slice) == Some(b"PING") {
                        "+PONG\r\n"
                    } else {
                        &response
                    };
                    if stream.get_mut().write_all(reply.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (address, server_names)
}

async fn spawn_recording_sentinel_fixture(
    discovered: Option<ConnectionEndpoint>,
    primary: bool,
) -> (SocketAddr, Arc<Mutex<Vec<Vec<String>>>>, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let active = Arc::new(AtomicUsize::new(0));
    let observed_commands = Arc::clone(&commands);
    let observed_active = Arc::clone(&active);
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            observed_active.fetch_add(1, Ordering::SeqCst);
            let commands = Arc::clone(&observed_commands);
            let active = Arc::clone(&observed_active);
            let discovered = discovered.clone();
            tokio::spawn(async move {
                struct ActiveGuard(Arc<AtomicUsize>);
                impl Drop for ActiveGuard {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::SeqCst);
                    }
                }
                let _active = ActiveGuard(active);
                let mut stream = BufReader::new(stream);
                loop {
                    let mut line = String::new();
                    if stream.read_line(&mut line).await.unwrap() == 0 {
                        return;
                    }
                    let count: usize = line.trim().strip_prefix('*').unwrap().parse().unwrap();
                    let mut args = Vec::with_capacity(count);
                    for _ in 0..count {
                        line.clear();
                        stream.read_line(&mut line).await.unwrap();
                        let length: usize = line.trim().strip_prefix('$').unwrap().parse().unwrap();
                        let mut data = vec![0; length + 2];
                        stream.read_exact(&mut data).await.unwrap();
                        args.push(String::from_utf8(data[..length].to_vec()).unwrap());
                    }
                    commands.lock().push(args.clone());
                    let response = match args.first().map(String::as_str) {
                        Some("AUTH") => "+OK\r\n".into(),
                        Some("SENTINEL") => discovered.as_ref().map_or_else(
                            || "$-1\r\n".into(),
                            |endpoint| {
                                format!(
                                    "*2\r\n${}\r\n{}\r\n${}\r\n{}\r\n",
                                    endpoint.host.len(),
                                    endpoint.host,
                                    endpoint.port.to_string().len(),
                                    endpoint.port
                                )
                            },
                        ),
                        Some("ROLE") if primary => "*1\r\n$6\r\nmaster\r\n".into(),
                        Some("PING") => "+PONG\r\n".into(),
                        Some("INFO") => "$21\r\nredis_version:7.0.0\r\n\r\n".into(),
                        _ => "+OK\r\n".into(),
                    };
                    stream
                        .get_mut()
                        .write_all(response.as_bytes())
                        .await
                        .unwrap();
                }
            });
        }
    });
    (address, commands, active)
}

async fn wait_for_connection_count(active: &AtomicUsize, expected: usize) {
    tokio::time::timeout(Duration::from_secs(1), async {
        while active.load(Ordering::SeqCst) != expected {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn sentinel_over_ssh_tls_forwards_each_target_and_uses_original_sni_without_direct_dials() {
    let (unavailable_sentinel_address, unavailable_sni) =
        spawn_tls_sentinel_fixture("$-1\r\n".into()).await;
    let (sentinel_address, sentinel_sni) =
        spawn_tls_sentinel_fixture("*2\r\n$16\r\nprimary.internal\r\n$4\r\n6379\r\n".into()).await;
    let (primary_address, primary_sni) =
        spawn_tls_sentinel_fixture("*1\r\n$6\r\nmaster\r\n".into()).await;
    let unavailable_sentinel_endpoint = ConnectionEndpoint {
        host: "sentinel-one.internal".into(),
        port: 26379,
    };
    let sentinel_endpoint = ConnectionEndpoint {
        host: "sentinel-two.internal".into(),
        port: 26379,
    };
    let primary_endpoint = ConnectionEndpoint {
        host: "primary.internal".into(),
        port: 6379,
    };
    let (transport, backend) = crate::redis_ws::redis::ssh::test_forwarding_transport(vec![
        (
            unavailable_sentinel_endpoint.clone(),
            unavailable_sentinel_address,
        ),
        (sentinel_endpoint.clone(), sentinel_address),
        (primary_endpoint.clone(), primary_address),
    ]);
    let mut profile = valid_profile();
    profile.host = "sentinel-one.internal".into();
    profile.port = 26379;
    profile.tls = true;
    profile.verify_server_cert = false;
    profile.ssh = Some(
        serde_json::from_value(serde_json::json!({
            "host": "jump.internal",
            "port": 22,
            "username": "operator"
        }))
        .unwrap(),
    );
    let sentinel = SentinelConfig {
        master_name: "redix-primary".into(),
        nodes: vec![
            unavailable_sentinel_endpoint.clone(),
            sentinel_endpoint.clone(),
        ],
        username: None,
        has_password: false,
        tls: true,
    };
    profile.sentinel = Some(sentinel.clone());

    let result = discover_sentinel_client(
        &profile,
        &ConnectionSecrets::default(),
        &sentinel,
        Some(&transport),
    )
    .await;
    assert!(
        result.is_ok(),
        "sentinel discovery failed after forwards {:?}: {:?}",
        backend.forwarded_targets(),
        result.as_ref().err()
    );
    let (client, endpoint) = result.unwrap();
    assert_eq!(endpoint, Some(primary_endpoint.clone()));
    assert!(client.standalone_client().is_ok());
    assert_eq!(
        backend.forwarded_targets(),
        vec![
            unavailable_sentinel_endpoint,
            sentinel_endpoint,
            primary_endpoint
        ]
    );
    assert_eq!(unavailable_sni.lock().as_slice(), ["sentinel-one.internal"]);
    assert_eq!(sentinel_sni.lock().as_slice(), ["sentinel-two.internal"]);
    assert_eq!(primary_sni.lock().as_slice(), ["primary.internal"]);
}

#[tokio::test]
async fn sentinel_ssh_service_publication_keeps_credentials_and_forward_lifetimes_separate() {
    let failed_seed_endpoint = ConnectionEndpoint {
        host: "sentinel-one.internal".into(),
        port: 26379,
    };
    let seed_endpoint = ConnectionEndpoint {
        host: "sentinel-two.internal".into(),
        port: 26379,
    };
    let primary_endpoint = ConnectionEndpoint {
        host: "primary.internal".into(),
        port: 6379,
    };
    let (failed_seed_address, failed_seed_commands, failed_seed_active) =
        spawn_recording_sentinel_fixture(None, false).await;
    let (seed_address, seed_commands, _) =
        spawn_recording_sentinel_fixture(Some(primary_endpoint.clone()), false).await;
    let (primary_address, primary_commands, _) = spawn_recording_sentinel_fixture(None, true).await;
    let (transport, backend) = crate::redis_ws::redis::ssh::test_forwarding_transport(vec![
        (failed_seed_endpoint.clone(), failed_seed_address),
        (seed_endpoint.clone(), seed_address),
        (primary_endpoint.clone(), primary_address),
    ]);
    let mut profile = valid_profile();
    profile.host = failed_seed_endpoint.host.clone();
    profile.port = failed_seed_endpoint.port;
    profile.username = Some("redis-user".into());
    profile.has_password = true;
    profile.ssh = Some(
        serde_json::from_value(serde_json::json!({
            "host": "jump.internal",
            "port": 22,
            "username": "operator"
        }))
        .unwrap(),
    );
    profile.sentinel = Some(SentinelConfig {
        master_name: "redix-primary".into(),
        nodes: vec![failed_seed_endpoint.clone(), seed_endpoint.clone()],
        username: Some("sentinel-user".into()),
        has_password: true,
        tls: false,
    });
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![profile])));
    let secrets = Arc::new(MutableSecrets(Mutex::new(Some(ConnectionSecrets {
        password: Some("redis-pass".into()),
        sentinel_password: Some("sentinel-pass".into()),
        ..ConnectionSecrets::default()
    }))));
    let mut service =
        RedisService::new(profiles, secrets).with_test_ssh_transport(transport.clone());

    service.open_connection("local").await.unwrap();
    wait_for_connection_count(failed_seed_active.as_ref(), 0).await;
    let primary_local_endpoint = {
        let active = service.active.read().await;
        let handle = active.get("local").unwrap();
        let crate::redis_ws::redis::RoutedClient::Standalone(
            crate::redis_ws::redis::StandaloneClient::Tunneled(client),
        ) = &handle.client
        else {
            panic!("sentinel SSH publication must retain the tunneled primary")
        };
        client.local_endpoint.clone()
    };
    drop(service.test_ssh_transport.take());
    drop(transport);
    assert_eq!(
        service
            .execute_command("local", "PING")
            .await
            .unwrap()
            .value,
        serde_json::json!("PONG")
    );

    for commands in [&failed_seed_commands, &seed_commands] {
        let commands = commands.lock();
        assert!(commands.iter().any(|command| {
            command
                == &[
                    "AUTH".to_owned(),
                    "sentinel-user".to_owned(),
                    "sentinel-pass".to_owned(),
                ]
        }));
        assert!(!commands.iter().flatten().any(|arg| arg == "redis-pass"));
    }
    {
        let primary_commands = primary_commands.lock();
        assert!(primary_commands.iter().any(|command| {
            command
                == &[
                    "AUTH".to_owned(),
                    "redis-user".to_owned(),
                    "redis-pass".to_owned(),
                ]
        }));
        assert!(!primary_commands
            .iter()
            .flatten()
            .any(|arg| arg == "sentinel-pass"));
    }
    let forwarded = backend.forwarded_targets();
    assert_eq!(forwarded[0], failed_seed_endpoint);
    assert_eq!(forwarded[1], seed_endpoint);
    assert!(forwarded[2..]
        .iter()
        .all(|target| target == &primary_endpoint));

    assert_eq!(
        tokio::net::TcpListener::bind((
            primary_local_endpoint.host.as_str(),
            primary_local_endpoint.port,
        ))
        .await
        .unwrap_err()
        .kind(),
        std::io::ErrorKind::AddrInUse,
    );
    service.close_connection("local").await.unwrap();
    // Windows 连接已关闭的端口可能等待数秒；重绑直接验证监听器已释放。
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            match tokio::net::TcpListener::bind((
                primary_local_endpoint.host.as_str(),
                primary_local_endpoint.port,
            ))
            .await
            {
                Ok(listener) => break listener,
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {}
                Err(error) => panic!("failed to rebind primary SSH forward listener: {error}"),
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("closing the handle must release the primary SSH forward listener");
}

#[tokio::test]
async fn standalone_ssh_tls_keeps_the_original_endpoint_for_sni_and_owns_its_forward() {
    let original = ConnectionEndpoint {
        host: "cache.internal".into(),
        port: 6380,
    };
    let (_unused_listener, address) = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        (listener, address)
    };
    let (transport, _) =
        crate::redis_ws::redis::ssh::test_forwarding_transport(vec![(original.clone(), address)]);
    let mut profile = valid_profile();
    profile.host = original.host.clone();
    profile.port = original.port;
    profile.tls = true;
    profile.verify_server_cert = false;
    profile.ssh = Some(
        serde_json::from_value(serde_json::json!({
            "host": "jump.internal",
            "port": 22,
            "username": "operator"
        }))
        .unwrap(),
    );

    let client = build_standalone_client(&profile, &ConnectionSecrets::default(), Some(&transport))
        .await
        .unwrap();
    let crate::redis_ws::redis::StandaloneClient::Tunneled(client) = client else {
        panic!("SSH + TLS must use the tunneled standalone path");
    };
    assert_eq!(client.original_endpoint, original);
    assert_eq!(client.local_endpoint.host, "127.0.0.1");
    assert!(client.tls.is_some());
}

struct MutableProfiles(Mutex<Vec<ConnectionProfile>>);

impl ProfileRepository for MutableProfiles {
    fn load(&self) -> Result<Vec<ConnectionProfile>, AppError> {
        Ok(self.0.lock().clone())
    }

    fn save(&self, profiles: &[ConnectionProfile]) -> Result<(), AppError> {
        *self.0.lock() = profiles.to_vec();
        Ok(())
    }
}

struct MutableSecrets(Mutex<Option<ConnectionSecrets>>);

impl SecretStore for MutableSecrets {
    fn read(&self, _: &str) -> Result<Option<ConnectionSecrets>, AppError> {
        Ok(self.0.lock().clone())
    }

    fn write(&self, _: &str, secrets: &ConnectionSecrets) -> Result<(), AppError> {
        *self.0.lock() = Some(secrets.clone());
        Ok(())
    }

    fn delete(&self, _: &str) -> Result<(), AppError> {
        *self.0.lock() = None;
        Ok(())
    }
}

async fn spawn_keyspace_redis_fixture(keyspace: &'static str, dbsize: u64) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut stream = BufReader::new(stream);
                loop {
                    let mut line = String::new();
                    if stream.read_line(&mut line).await.unwrap() == 0 {
                        return;
                    }
                    let count: usize = line.trim().strip_prefix('*').unwrap().parse().unwrap();
                    let mut args = Vec::with_capacity(count);
                    for _ in 0..count {
                        line.clear();
                        stream.read_line(&mut line).await.unwrap();
                        let length: usize = line.trim().strip_prefix('$').unwrap().parse().unwrap();
                        let mut data = vec![0; length + 2];
                        stream.read_exact(&mut data).await.unwrap();
                        args.push(String::from_utf8(data[..length].to_vec()).unwrap());
                    }
                    let response = match args.as_slice() {
                        [command] if command == "PING" => "+PONG\r\n".to_owned(),
                        [command, section] if command == "INFO" && section == "server" => {
                            let body = "# Server\r\nredis_version:7.2.5\r\n";
                            format!("${}\r\n{}\r\n", body.len(), body)
                        }
                        [command, section] if command == "INFO" && section == "keyspace" => {
                            if keyspace.starts_with('-') {
                                keyspace.to_owned()
                            } else {
                                format!("${}\r\n{}\r\n", keyspace.len(), keyspace)
                            }
                        }
                        [command] if command == "DBSIZE" => format!(":{dbsize}\r\n"),
                        _ => "+OK\r\n".to_owned(),
                    };
                    stream.write_all(response.as_bytes()).await.unwrap();
                }
            });
        }
    });
    port
}

async fn load_fixture_database_overview(
    keyspace: &'static str,
    dbsize: u64,
    database: u8,
) -> Result<Vec<crate::redis_ws::domain::DatabaseOverview>, AppError> {
    let port = spawn_keyspace_redis_fixture(keyspace, dbsize).await;
    let mut profile = valid_profile();
    profile.port = port;
    profile.database = database;
    let service = RedisService::new(
        Arc::new(MutableProfiles(Mutex::new(vec![profile]))),
        Arc::new(EmptySecrets),
    );
    service.open_connection("local").await.unwrap();
    service.get_database_overview("local").await
}

#[tokio::test]
async fn standalone_database_overview_fills_empty_databases_from_explicit_keyspace() {
    let databases =
        load_fixture_database_overview("# Keyspace\r\ndb2:keys=7,expires=3,avg_ttl=1200\r\n", 7, 0)
            .await
            .unwrap();

    assert_eq!(databases.len(), 16);
    assert_eq!(
        databases[0],
        crate::redis_ws::domain::DatabaseOverview {
            database: 0,
            key_count: Some(0),
            expires: Some(0),
            avg_ttl_ms: Some(0),
        }
    );
    assert_eq!(
        databases[2],
        crate::redis_ws::domain::DatabaseOverview {
            database: 2,
            key_count: Some(7),
            expires: Some(3),
            avg_ttl_ms: Some(1200),
        }
    );
    assert_eq!(
        databases[15],
        crate::redis_ws::domain::DatabaseOverview {
            database: 15,
            key_count: Some(0),
            expires: Some(0),
            avg_ttl_ms: Some(0),
        }
    );
}

#[tokio::test]
async fn standalone_database_overview_uses_current_dbsize_without_keyspace_section() {
    let databases = load_fixture_database_overview("# Stats\r\nkeyspace_hits:9\r\n", 4, 5)
        .await
        .unwrap();

    assert_eq!(
        databases,
        vec![crate::redis_ws::domain::DatabaseOverview {
            database: 5,
            key_count: Some(4),
            expires: None,
            avg_ttl_ms: None,
        }]
    );
}

#[tokio::test]
async fn standalone_database_overview_fills_an_explicit_empty_keyspace() {
    let databases = load_fixture_database_overview("# Keyspace\r\n", 99, 4)
        .await
        .unwrap();

    assert_eq!(databases.len(), 16);
    for (database, overview) in databases.iter().enumerate() {
        assert_eq!(overview.database, database as u8);
        assert_eq!(overview.key_count, Some(0));
        assert_eq!(overview.expires, Some(0));
        assert_eq!(overview.avg_ttl_ms, Some(0));
    }
}

#[tokio::test]
async fn standalone_database_overview_uses_only_current_dbsize_when_info_is_denied() {
    let databases = load_fixture_database_overview("-NOPERM keyspace access denied\r\n", 11, 6)
        .await
        .unwrap();

    assert_eq!(
        databases,
        vec![crate::redis_ws::domain::DatabaseOverview {
            database: 6,
            key_count: Some(11),
            expires: None,
            avg_ttl_ms: None,
        }]
    );
}

#[tokio::test]
async fn standalone_database_overview_rejects_malformed_keyspace_counts() {
    let result = load_fixture_database_overview(
        "# Keyspace\r\ndb2:keys=invalid,expires=3,avg_ttl=1200\r\n",
        7,
        0,
    )
    .await;

    assert_eq!(result, Err(AppError::PersistenceFailed));
}

#[test]
fn ssh_connection_snapshot_loads_migrated_local_paths_from_secret_store() {
    let mut profile = valid_profile();
    profile.ssh = Some(
        serde_json::from_value(serde_json::json!({
            "host": "jump.example", "port": 22, "username": "operator",
            "has_identity_file": true, "has_known_hosts_file": true
        }))
        .unwrap(),
    );
    let expected = ConnectionSecrets {
        ssh_identity_file: Some("/private/key".into()),
        ssh_known_hosts_file: Some("/private/known_hosts".into()),
        ..Default::default()
    };
    let service = RedisService::new(
        Arc::new(MutableProfiles(Mutex::new(vec![profile.clone()]))),
        Arc::new(MutableSecrets(Mutex::new(Some(expected.clone())))),
    );
    assert_eq!(service.connection_secrets(&profile).unwrap(), expected);
}

// Pause the real client's PING so tests can order lifecycle operations without sleeps.
struct PausedRedis {
    port: u16,
    ping: oneshot::Receiver<()>,
    resume: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl PausedRedis {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ping_tx, ping) = oneshot::channel();
        let (resume, resume_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut gate = Some((ping_tx, resume_rx));
            loop {
                let mut line = String::new();
                if stream.read_line(&mut line).await.unwrap() == 0 {
                    break;
                }
                let count: usize = line.trim().strip_prefix('*').unwrap().parse().unwrap();
                let mut args = Vec::new();
                for _ in 0..count {
                    line.clear();
                    stream.read_line(&mut line).await.unwrap();
                    let length: usize = line.trim().strip_prefix('$').unwrap().parse().unwrap();
                    let mut data = vec![0; length + 2];
                    stream.read_exact(&mut data).await.unwrap();
                    args.push(String::from_utf8(data[..length].to_vec()).unwrap());
                }
                let response = match args[0].as_str() {
                    "PING" => {
                        let (ping_tx, resume_rx) = gate.take().unwrap();
                        ping_tx.send(()).unwrap();
                        resume_rx.await.unwrap();
                        "+PONG\r\n"
                    }
                    "INFO" => "$21\r\nredis_version:7.0.0\r\n\r\n",
                    _ => "+OK\r\n",
                };
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        Self {
            port,
            ping,
            resume: Some(resume),
            task,
        }
    }

    async fn wait_for_ping(&mut self) {
        tokio::time::timeout(Duration::from_secs(5), &mut self.ping)
            .await
            .unwrap()
            .unwrap();
    }

    fn resume(&mut self) {
        self.resume.take().unwrap().send(()).unwrap();
    }

    fn profile(&self) -> ConnectionProfile {
        let mut profile = valid_profile();
        profile.port = self.port;
        profile
    }
}

impl Drop for PausedRedis {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test]
async fn lifecycle_open_exposes_the_published_connection_token() {
    let mut server = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![server.profile()])));
    let service = Arc::new(RedisService::new(profiles, Arc::new(EmptySecrets)));
    let opening_service = Arc::clone(&service);
    let opening = tokio::spawn(async move { opening_service.open_connection("local").await });
    server.wait_for_ping().await;
    let attempt = service.capture_capability_token("local").await;
    server.resume();
    let info = serde_json::to_value(opening.await.unwrap().unwrap()).unwrap();
    let published = info["connection_token"]
        .as_str()
        .expect("published connection token")
        .parse::<u64>()
        .unwrap();
    assert_ne!(published, attempt);
    assert_eq!(published, service.capture_capability_token("local").await);
    service
        .cache_capabilities_if_current(
            "local",
            published,
            ModuleCapabilities::from_modules(Vec::new()),
        )
        .await;
    assert!(service
        .close_connection_if_current("local", published)
        .await
        .unwrap());
    assert!(service.client("local").await.is_err());
    assert!(!service.capabilities.read().await.contains_key("local"));
    assert!(!service
        .close_connection_if_current("local", published)
        .await
        .unwrap());
}

#[tokio::test]
async fn lifecycle_stale_cleanup_preserves_newer_pending_and_published_connections() {
    let mut first = PausedRedis::start().await;
    let mut second = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![first.profile()])));
    let service = Arc::new(RedisService::new(profiles.clone(), Arc::new(EmptySecrets)));
    let opening_service = Arc::clone(&service);
    let opening = tokio::spawn(async move { opening_service.open_connection("local").await });
    first.wait_for_ping().await;
    first.resume();
    let old_token = opening
        .await
        .unwrap()
        .unwrap()
        .connection_token
        .unwrap()
        .parse()
        .unwrap();

    profiles.save(&[second.profile()]).unwrap();
    let opening_service = Arc::clone(&service);
    let opening = tokio::spawn(async move { opening_service.open_connection("local").await });
    second.wait_for_ping().await;
    let pending_generation = service.capture_capability_token("local").await;
    assert!(service
        .close_connection_if_current("local", old_token)
        .await
        .unwrap());
    assert!(!service.active.read().await.contains_key("local"));
    assert_eq!(
        service
            .ensure_generation_current("local", pending_generation)
            .await,
        Err(AppError::OperationCancelled)
    );
    assert!(
        !service
            .cache_capabilities_if_current(
                "local",
                pending_generation,
                ModuleCapabilities::from_modules(Vec::new())
            )
            .await
    );
    assert_eq!(
        service
            .register_observability_if_current("local", pending_generation, || Ok(()))
            .await,
        Err(AppError::OperationCancelled)
    );
    second.resume();
    let new_token = opening
        .await
        .unwrap()
        .unwrap()
        .connection_token
        .unwrap()
        .parse()
        .unwrap();

    assert!(!service
        .close_connection_if_current("local", old_token)
        .await
        .unwrap());
    assert_eq!(service.capture_capability_token("local").await, new_token);
    assert_eq!(service.profile("local").await.unwrap().port, second.port);
    assert!(service
        .close_connection_if_current("local", new_token)
        .await
        .unwrap());
}

#[tokio::test]
async fn lifecycle_cleanup_removes_the_old_handle_after_a_newer_attempt_fails() {
    let mut server = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![server.profile()])));
    let service = Arc::new(RedisService::new(profiles.clone(), Arc::new(EmptySecrets)));
    let opening_service = Arc::clone(&service);
    let opening = tokio::spawn(async move { opening_service.open_connection("local").await });
    server.wait_for_ping().await;
    server.resume();
    let old_token = opening
        .await
        .unwrap()
        .unwrap()
        .connection_token
        .unwrap()
        .parse()
        .unwrap();
    let unavailable = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut failed_profile = server.profile();
    failed_profile.port = unavailable.local_addr().unwrap().port();
    drop(unavailable);
    profiles.save(&[failed_profile]).unwrap();
    assert!(service.open_connection("local").await.is_err());
    {
        let _generation = service.generations.read().await;
        assert!(!service.pending_attempts.lock().await.contains_key("local"));
    }
    assert!(service
        .select_database(SelectDatabaseInput {
            connection_id: "local".into(),
            database: 1
        })
        .await
        .is_err());
    {
        let _generation = service.generations.read().await;
        assert!(!service.pending_attempts.lock().await.contains_key("local"));
    }
    assert!(service.active.read().await.contains_key("local"));
    assert!(service
        .close_connection_if_current("local", old_token)
        .await
        .unwrap());
    assert!(!service.active.read().await.contains_key("local"));
}

#[tokio::test]
async fn lifecycle_aborting_an_open_clears_its_pending_attempt() {
    let mut server = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![server.profile()])));
    let service = Arc::new(RedisService::new(profiles, Arc::new(EmptySecrets)));
    let opening_service = Arc::clone(&service);
    let opening = tokio::spawn(async move { opening_service.open_connection("local").await });
    server.wait_for_ping().await;
    opening.abort();
    assert!(opening.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let generation = service.generations.read().await;
            let pending = service.pending_attempts.lock().await;
            if !pending.contains_key("local") {
                break;
            }
            drop(pending);
            drop(generation);
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("aborted connection must clear its pending token");
    assert!(!service.active.read().await.contains_key("local"));
}

#[tokio::test]
async fn lifecycle_conditional_cleanup_of_unknown_connection_does_not_create_a_generation() {
    let service = RedisService::new(
        Arc::new(MutableProfiles(Mutex::new(vec![]))),
        Arc::new(EmptySecrets),
    );
    assert!(!service
        .close_connection_if_current("missing", 0)
        .await
        .unwrap());
    assert!(!service.generations.read().await.contains_key("missing"));
}

#[tokio::test]
async fn lifecycle_connection_test_does_not_issue_a_cleanup_token() {
    let mut server = PausedRedis::start().await;
    let profile = server.profile();
    let service = Arc::new(RedisService::new(
        Arc::new(MutableProfiles(Mutex::new(vec![]))),
        Arc::new(EmptySecrets),
    ));
    let testing = tokio::spawn(async move {
        service
            .test_connection(&profile, &ConnectionSecrets::default())
            .await
    });
    server.wait_for_ping().await;
    server.resume();
    let info = serde_json::to_value(testing.await.unwrap().unwrap()).unwrap();
    assert!(info.get("connection_token").is_none());
}

#[tokio::test]
async fn lifecycle_close_cancels_an_open_waiting_for_redis() {
    let mut server = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![server.profile()])));
    let service = Arc::new(RedisService::new(profiles, Arc::new(EmptySecrets)));
    let opening_service = Arc::clone(&service);
    let opening = tokio::spawn(async move { opening_service.open_connection("local").await });
    server.wait_for_ping().await;

    service.close_connection("local").await.unwrap();
    server.resume();

    assert_eq!(opening.await.unwrap(), Err(AppError::OperationCancelled));
    assert!(service.client("local").await.is_err());
    assert!(!service.capabilities.read().await.contains_key("local"));
}

#[tokio::test]
async fn lifecycle_open_rejects_a_profile_edited_during_connection() {
    let mut server = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![server.profile()])));
    let service = Arc::new(RedisService::new(profiles.clone(), Arc::new(EmptySecrets)));
    let opening_service = Arc::clone(&service);
    let opening = tokio::spawn(async move { opening_service.open_connection("local").await });
    server.wait_for_ping().await;
    let mut edited = server.profile();
    edited.name = "Edited".into();
    profiles.save(&[edited]).unwrap();
    server.resume();

    assert_eq!(opening.await.unwrap(), Err(AppError::OperationCancelled));
    assert!(service.client("local").await.is_err());
}

async fn assert_rotation_cancels_connection(select_database: bool) {
    let mut server = PausedRedis::start().await;
    let mut profile = server.profile();
    profile.has_password = true;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![profile])));
    let secrets = Arc::new(MutableSecrets(Mutex::new(Some(ConnectionSecrets {
        password: Some("original".into()),
        ..ConnectionSecrets::default()
    }))));
    let service = Arc::new(RedisService::new(profiles.clone(), secrets.clone()));
    let opening_service = Arc::clone(&service);
    let opening = tokio::spawn(async move {
        if select_database {
            opening_service
                .select_database(SelectDatabaseInput {
                    connection_id: "local".into(),
                    database: 2,
                })
                .await
                .map(|_| ())
        } else {
            opening_service.open_connection("local").await.map(|_| ())
        }
    });
    server.wait_for_ping().await;
    secrets
        .write(
            "local",
            &ConnectionSecrets {
                password: Some("rotated".into()),
                ..ConnectionSecrets::default()
            },
        )
        .unwrap();
    server.resume();

    assert_eq!(opening.await.unwrap(), Err(AppError::OperationCancelled));
    assert!(service.client("local").await.is_err());
    assert_eq!(profiles.load().unwrap()[0].database, 0);
}

#[tokio::test]
async fn lifecycle_open_rejects_credentials_rotated_during_connection() {
    assert_rotation_cancels_connection(false).await;
}

#[tokio::test]
async fn lifecycle_open_snapshot_waits_for_profile_transaction_rollback() {
    let mut server = PausedRedis::start().await;
    let original = server.profile();
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![original.clone()])));
    let service = Arc::new(RedisService::new(profiles.clone(), Arc::new(EmptySecrets)));
    let transaction = service.profile_transaction().await;
    let mut uncommitted = original.clone();
    uncommitted.name = "Uncommitted".into();
    profiles.save(&[uncommitted]).unwrap();
    let opening_service = Arc::clone(&service);
    let opening = tokio::spawn(async move { opening_service.open_connection("local").await });
    let ping_arrived = tokio::time::timeout(Duration::from_millis(100), &mut server.ping).await;
    profiles.save(std::slice::from_ref(&original)).unwrap();
    drop(transaction);
    if ping_arrived.is_err() {
        server.wait_for_ping().await;
    }
    server.resume();
    opening.await.unwrap().unwrap();

    assert_eq!(service.profile("local").await.unwrap(), original);
}

#[tokio::test]
async fn lifecycle_database_publication_waits_for_profile_transaction_rollback() {
    let mut server = PausedRedis::start().await;
    let original = server.profile();
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![original.clone()])));
    let service = Arc::new(RedisService::new(profiles.clone(), Arc::new(EmptySecrets)));
    let selecting_service = Arc::clone(&service);
    let mut selecting = tokio::spawn(async move {
        selecting_service
            .select_database(SelectDatabaseInput {
                connection_id: "local".into(),
                database: 2,
            })
            .await
    });
    server.wait_for_ping().await;
    let transaction = service.profile_transaction().await;
    server.resume();
    let early_result = tokio::time::timeout(Duration::from_millis(100), &mut selecting).await;
    profiles.save(&[original]).unwrap();
    drop(transaction);
    match early_result {
        Ok(result) => {
            result.unwrap().unwrap();
        }
        Err(_) => {
            selecting.await.unwrap().unwrap();
        }
    }

    assert_eq!(profiles.load().unwrap()[0].database, 2);
    assert_eq!(service.profile("local").await.unwrap().database, 2);
}

#[tokio::test]
async fn lifecycle_close_can_cancel_publication_waiting_for_profile_transaction() {
    let mut server = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![server.profile()])));
    let service = Arc::new(RedisService::new(profiles, Arc::new(EmptySecrets)));
    let opening_service = Arc::clone(&service);
    let mut opening = tokio::spawn(async move { opening_service.open_connection("local").await });
    server.wait_for_ping().await;
    let transaction = service.profile_transaction().await;
    server.resume();
    let early_result = tokio::time::timeout(Duration::from_millis(100), &mut opening).await;
    let close_result =
        tokio::time::timeout(Duration::from_secs(1), service.close_connection("local")).await;
    drop(transaction);

    close_result
        .expect("publication must not hold the generation lock while waiting for the transaction")
        .unwrap();
    let result = match early_result {
        Ok(result) => result.unwrap(),
        Err(_) => opening.await.unwrap(),
    };
    assert_eq!(result, Err(AppError::OperationCancelled));
    assert!(service.client("local").await.is_err());
}

#[tokio::test]
async fn lifecycle_database_selection_rejects_credentials_rotated_during_connection() {
    assert_rotation_cancels_connection(true).await;
}

#[tokio::test]
async fn lifecycle_old_open_cannot_replace_a_newer_connection() {
    let mut first = PausedRedis::start().await;
    let mut second = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![first.profile()])));
    let service = Arc::new(RedisService::new(profiles.clone(), Arc::new(EmptySecrets)));
    let opening_service = Arc::clone(&service);
    let older = tokio::spawn(async move { opening_service.open_connection("local").await });
    first.wait_for_ping().await;

    profiles.save(&[second.profile()]).unwrap();
    let opening_service = Arc::clone(&service);
    let newer = tokio::spawn(async move { opening_service.open_connection("local").await });
    second.wait_for_ping().await;
    second.resume();
    newer.await.unwrap().unwrap();
    first.resume();

    assert_eq!(older.await.unwrap(), Err(AppError::OperationCancelled));
    assert_eq!(service.profile("local").await.unwrap().port, second.port);
}

#[tokio::test]
async fn lifecycle_new_open_cancels_older_attempt_before_it_finishes_connecting() {
    let mut first = PausedRedis::start().await;
    let mut second = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![first.profile()])));
    let service = Arc::new(RedisService::new(profiles.clone(), Arc::new(EmptySecrets)));
    let opening_service = Arc::clone(&service);
    let older = tokio::spawn(async move { opening_service.open_connection("local").await });
    first.wait_for_ping().await;
    profiles.save(&[second.profile()]).unwrap();
    let opening_service = Arc::clone(&service);
    let newer = tokio::spawn(async move { opening_service.open_connection("local").await });
    second.wait_for_ping().await;

    first.resume();
    assert_eq!(older.await.unwrap(), Err(AppError::OperationCancelled));
    assert!(service.client("local").await.is_err());
    second.resume();
    newer.await.unwrap().unwrap();
    assert_eq!(service.profile("local").await.unwrap().port, second.port);
}

#[tokio::test]
async fn lifecycle_publication_expires_capability_probes_started_during_open() {
    let mut server = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![server.profile()])));
    let service = Arc::new(RedisService::new(profiles, Arc::new(EmptySecrets)));
    let opening_service = Arc::clone(&service);
    let opening = tokio::spawn(async move { opening_service.open_connection("local").await });
    server.wait_for_ping().await;
    let token = service.capture_capability_token("local").await;
    server.resume();
    opening.await.unwrap().unwrap();

    assert!(
        !service
            .cache_capabilities_if_current(
                "local",
                token,
                ModuleCapabilities::from_modules(Vec::new()),
            )
            .await
    );
    assert!(!service.capabilities.read().await.contains_key("local"));
}

#[tokio::test]
async fn lifecycle_close_prevents_pending_database_selection_from_restoring_deleted_profile() {
    let mut server = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![server.profile()])));
    let service = Arc::new(RedisService::new(profiles.clone(), Arc::new(EmptySecrets)));
    let selecting_service = Arc::clone(&service);
    let selection = tokio::spawn(async move {
        selecting_service
            .select_database(SelectDatabaseInput {
                connection_id: "local".into(),
                database: 2,
            })
            .await
    });
    server.wait_for_ping().await;

    profiles.save(&[]).unwrap();
    service.close_connection("local").await.unwrap();
    server.resume();

    assert_eq!(selection.await.unwrap(), Err(AppError::OperationCancelled));
    assert!(profiles.load().unwrap().is_empty());
    assert!(service.client("local").await.is_err());
}

#[tokio::test]
async fn lifecycle_database_selection_does_not_overwrite_profile_edits() {
    let mut server = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![server.profile()])));
    let service = Arc::new(RedisService::new(profiles.clone(), Arc::new(EmptySecrets)));
    let selecting_service = Arc::clone(&service);
    let selection = tokio::spawn(async move {
        selecting_service
            .select_database(SelectDatabaseInput {
                connection_id: "local".into(),
                database: 2,
            })
            .await
    });
    server.wait_for_ping().await;
    let mut edited = server.profile();
    edited.name = "Updated while connecting".into();
    profiles.save(&[edited.clone()]).unwrap();
    server.resume();

    assert_eq!(selection.await.unwrap(), Err(AppError::OperationCancelled));
    assert_eq!(profiles.load().unwrap(), vec![edited]);
    assert!(service.client("local").await.is_err());
}

#[tokio::test]
async fn lifecycle_database_selection_preserves_unrelated_profile_edits() {
    let mut server = PausedRedis::start().await;
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![server.profile()])));
    let service = Arc::new(RedisService::new(profiles.clone(), Arc::new(EmptySecrets)));
    let selecting_service = Arc::clone(&service);
    let selection = tokio::spawn(async move {
        selecting_service
            .select_database(SelectDatabaseInput {
                connection_id: "local".into(),
                database: 2,
            })
            .await
    });
    server.wait_for_ping().await;
    let mut unrelated = valid_profile();
    unrelated.id = "other".into();
    profiles
        .save(&[server.profile(), unrelated.clone()])
        .unwrap();
    server.resume();

    assert_eq!(selection.await.unwrap().unwrap().database, 2);
    let saved = profiles.load().unwrap();
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[1], unrelated);
    assert_eq!(saved[0].database, 2);
}

#[test]
fn builds_a_standalone_url_with_encoded_credentials_and_database() {
    let mut profile = valid_profile();
    profile.username = Some("user name".into());
    profile.database = 3;

    let url = connection_url(&profile, Some("p@ss word")).unwrap();

    assert_eq!(url, "redis://user%20name:p%40ss%20word@127.0.0.1:6379/3");
}

#[test]
fn builds_rediss_url_when_tls_is_enabled() {
    let mut profile = valid_profile();
    profile.tls = true;

    assert_eq!(
        connection_url(&profile, Some("secret")).unwrap(),
        "rediss://:secret@127.0.0.1:6379/0"
    );
}

#[test]
fn appends_insecure_marker_only_when_server_verification_is_disabled() {
    let mut profile = valid_profile();
    profile.tls = true;
    profile.verify_server_cert = false;

    assert!(connection_url(&profile, None)
        .unwrap()
        .ends_with("/0#insecure"));
}

#[test]
fn builds_tls_client_without_network_io() {
    let mut profile = valid_profile();
    profile.tls = true;

    assert!(build_client(&profile, &ConnectionSecrets::default()).is_ok());
}

#[test]
fn rejects_incomplete_mtls_material_before_building_a_client() {
    let mut profile = valid_profile();
    profile.tls = true;
    let secrets = ConnectionSecrets {
        client_certificate: Some("certificate".into()),
        ..ConnectionSecrets::default()
    };

    assert_eq!(
        build_client(&profile, &secrets).unwrap_err(),
        AppError::InvalidInput
    );
}

#[test]
fn rejects_negative_ttl_without_exposing_the_value() {
    let error = validate_ttl(-1).unwrap_err();

    assert_eq!(error, AppError::CommandFailed);
    assert_eq!(error.to_string(), "Redis 命令执行失败");
}

#[test]
fn serializes_redis_map_as_pair_array_with_array_kind() {
    let result = command_result(::redis::Value::Map(vec![(
        ::redis::Value::SimpleString("field".into()),
        ::redis::Value::Int(1),
    )]))
    .unwrap();

    assert_eq!(result.kind, "array");
    assert_eq!(result.value, serde_json::json!([["field", 1]]));
}

#[tokio::test]
async fn rejects_observability_operations_without_active_connection() {
    let service = RedisService::new(Arc::new(EmptyProfiles), Arc::new(EmptySecrets));

    let error = service
        .get_slow_logs(GetSlowLogsInput {
            connection_id: "local".into(),
            count: 50,
        })
        .await
        .unwrap_err();
    assert_eq!(error, AppError::ConnectionFailed);

    let error = service
        .publish_pub_sub(PublishPubSubInput {
            connection_id: "local".into(),
            channel: "events".into(),
            message: "hello".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(error, AppError::ConnectionFailed);
}

#[tokio::test]
async fn node_scoped_operation_dials_the_same_snapshot_that_passed_the_cluster_gate() {
    let (original_address, original_commands, _) =
        spawn_recording_sentinel_fixture(None, false).await;
    let (replacement_address, replacement_commands, _) =
        spawn_recording_sentinel_fixture(None, false).await;
    let gate = Arc::new(super::NodeScopedSnapshotGate::default());
    let service = Arc::new(
        RedisService::new(Arc::new(EmptyProfiles), Arc::new(EmptySecrets))
            .with_test_node_scoped_snapshot_gate(Arc::clone(&gate)),
    );
    let handle = |address: SocketAddr, target: ConnectionTarget| {
        let mut profile = valid_profile();
        profile.port = address.port();
        if let ConnectionTarget::Cluster(cluster) = &target {
            profile.cluster = Some(cluster.clone());
        }
        ConnectionHandle {
            published_token: None,
            client: crate::redis_ws::redis::RoutedClient::Standalone(
                crate::redis_ws::redis::StandaloneClient::Direct(
                    ::redis::Client::open(format!("redis://{address}/")).unwrap(),
                ),
            ),
            profile,
            target,
            cluster_node_factory: None,
            _ssh: None,
        }
    };
    service.active.write().await.insert(
        "local".into(),
        handle(original_address, ConnectionTarget::Standalone),
    );

    let operation_service = Arc::clone(&service);
    let operation = tokio::spawn(async move { operation_service.clear_slow_logs("local").await });
    tokio::time::timeout(Duration::from_secs(1), gate.captured.notified())
        .await
        .expect("node-scoped operation must pause after its target snapshot");
    service.active.write().await.insert(
        "local".into(),
        handle(
            replacement_address,
            ConnectionTarget::Cluster(ClusterConfig {
                nodes: vec![ConnectionEndpoint {
                    host: "127.0.0.1".into(),
                    port: replacement_address.port(),
                }],
                read_from_replicas: false,
            }),
        ),
    );
    gate.resume.notify_one();

    tokio::time::timeout(Duration::from_secs(1), operation)
        .await
        .expect("node-scoped operation must finish after the snapshot gate resumes")
        .unwrap()
        .unwrap();
    let forbidden = vec!["SLOWLOG".to_owned(), "RESET".to_owned()];
    assert_eq!(
        original_commands
            .lock()
            .iter()
            .filter(|command| command == &&forbidden)
            .count(),
        1
    );
    assert_eq!(
        replacement_commands
            .lock()
            .iter()
            .filter(|command| command == &&forbidden)
            .count(),
        0
    );
    assert_eq!(
        service.clear_slow_logs("local").await,
        Err(AppError::UnsupportedFeature)
    );
    assert!(!replacement_commands
        .lock()
        .iter()
        .any(|command| command == &forbidden));
}

#[tokio::test]
async fn rejects_stream_group_operations_without_active_connection() {
    let service = RedisService::new(Arc::new(EmptyProfiles), Arc::new(EmptySecrets));

    let error = service
        .get_stream_consumer_groups(GetStreamConsumerGroupsInput {
            connection_id: "local".into(),
            key: "events".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(error, AppError::ConnectionFailed);

    let error = service
        .get_stream_pending_entries(GetStreamPendingEntriesInput {
            connection_id: "local".into(),
            key: "events".into(),
            group: "workers".into(),
            count: 0,
            consumer: None,
        })
        .await
        .unwrap_err();
    assert_eq!(error, AppError::InvalidConnection);
}

#[tokio::test]
async fn stopping_a_missing_profiler_session_is_idempotent() {
    let service = RedisService::new(Arc::new(EmptyProfiles), Arc::new(EmptySecrets));

    service
        .stop_profiler(StopProfilerInput {
            connection_id: "local".into(),
            session_id: "missing-session".into(),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn close_connection_removes_cached_module_capabilities() {
    let service = RedisService::new(Arc::new(EmptyProfiles), Arc::new(EmptySecrets));
    service.capabilities.write().await.insert(
        "cached".into(),
        ModuleCapabilities::from_modules(vec![ModuleSummary {
            name: "RedisJSON".into(),
            version: Some("2.0.0".into()),
        }]),
    );

    service.close_connection("cached").await.unwrap();

    assert!(!service.capabilities.read().await.contains_key("cached"));
}

#[tokio::test]
async fn capability_cache_ignores_stale_probe_results_after_session_bump() {
    let service = RedisService::new(Arc::new(EmptyProfiles), Arc::new(EmptySecrets));
    let capabilities = ModuleCapabilities::from_modules(vec![ModuleSummary {
        name: "RedisJSON".into(),
        version: Some("2.0.0".into()),
    }]);

    let token = service.capture_capability_token("cached").await;
    service.bump_connection_generation("cached").await;

    assert!(
        !service
            .cache_capabilities_if_current("cached", token, capabilities.clone())
            .await
    );
    assert!(!service.capabilities.read().await.contains_key("cached"));
}

#[tokio::test]
async fn capability_cache_reuses_snapshot_when_generation_is_unchanged() {
    let service = RedisService::new(Arc::new(EmptyProfiles), Arc::new(EmptySecrets));
    let capabilities = ModuleCapabilities::from_modules(vec![ModuleSummary {
        name: "RedisJSON".into(),
        version: Some("2.0.0".into()),
    }]);

    let token = service.capture_capability_token("cached").await;
    assert!(
        service
            .cache_capabilities_if_current("cached", token, capabilities.clone())
            .await
    );
    assert_eq!(
        service.capabilities.read().await.get("cached"),
        Some(&capabilities)
    );
}

#[tokio::test]
async fn capability_session_bump_cannot_pass_a_blocked_cache_write() {
    let service = Arc::new(RedisService::new(
        Arc::new(EmptyProfiles),
        Arc::new(EmptySecrets),
    ));
    let capabilities = ModuleCapabilities::from_modules(vec![ModuleSummary {
        name: "RedisJSON".into(),
        version: Some("2.0.0".into()),
    }]);
    let token = service.capture_capability_token("cached").await;
    let capabilities_guard = service.capabilities.write().await;
    let initial_generation_guard = service.generations.write().await;

    let cache_service = Arc::clone(&service);
    let cache_capabilities = capabilities.clone();
    let cache_task = tokio::spawn(async move {
        cache_service
            .cache_capabilities_if_current("cached", token, cache_capabilities)
            .await
    });

    drop(initial_generation_guard);
    tokio::task::yield_now().await;

    let (bump_started_tx, mut bump_started_rx) = oneshot::channel();
    let bump_service = Arc::clone(&service);
    let bump_task = tokio::spawn(async move {
        let next = bump_service.bump_connection_generation("cached").await;
        let _ = bump_started_tx.send(());
        next
    });

    tokio::task::yield_now().await;
    tokio::task::yield_now().await;
    assert!(
        matches!(
            bump_started_rx.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ),
        "generation bump must wait until the pending capability cache write finishes"
    );

    drop(capabilities_guard);

    assert!(cache_task.await.unwrap());
    assert_eq!(bump_task.await.unwrap(), 1);
    service.capabilities.write().await.remove("cached");
    assert!(!service.capabilities.read().await.contains_key("cached"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn observability_registration_and_close_are_serialized_by_generation() {
    let service = Arc::new(RedisService::new(
        Arc::new(EmptyProfiles),
        Arc::new(EmptySecrets),
    ));
    let token = service.bump_connection_generation("observed").await;
    let entered = Arc::new(std::sync::Barrier::new(2));
    let resume = Arc::new(std::sync::Barrier::new(2));
    let start_service = Arc::clone(&service);
    let start_entered = Arc::clone(&entered);
    let start_resume = Arc::clone(&resume);
    let start = tokio::spawn(async move {
        start_service
            .register_observability_if_current("observed", token, || {
                start_entered.wait();
                start_resume.wait();
                Ok(())
            })
            .await
    });
    entered.wait();

    let close_service = Arc::clone(&service);
    let mut close = tokio::spawn(async move { close_service.close_connection("observed").await });
    assert!(tokio::time::timeout(Duration::from_millis(100), &mut close)
        .await
        .is_err());
    resume.wait();

    start.await.unwrap().unwrap();
    close.await.unwrap().unwrap();
}

#[tokio::test]
async fn stale_observability_prepare_cannot_register_after_replace() {
    let service = RedisService::new(Arc::new(EmptyProfiles), Arc::new(EmptySecrets));
    let token = service.bump_connection_generation("observed").await;
    service.bump_connection_generation("observed").await;
    let registered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let attempted = Arc::clone(&registered);

    assert_eq!(
        service
            .register_observability_if_current("observed", token, || {
                attempted.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })
            .await,
        Err(AppError::OperationCancelled)
    );
    assert!(!registered.load(std::sync::atomic::Ordering::SeqCst));
}

/// 固定返回一台终端主机或一个错误。
struct StubTerminalHosts(Result<SshHost, SshHostError>);

impl TerminalHosts for StubTerminalHosts {
    fn resolve<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> futures_util::future::BoxFuture<'a, Result<SshHost, SshHostError>> {
        assert_eq!(connection_id, "term-bastion");
        Box::pin(async { self.0.clone() })
    }

    fn known_hosts_path(&self) -> Result<std::path::PathBuf, String> {
        unreachable!("Redis 只在初始化时读取 known_hosts 路径")
    }
}

fn terminal_ssh_profile(host: &str, port: u16) -> ConnectionProfile {
    let mut profile = valid_profile();
    profile.host = host.into();
    profile.port = port;
    profile.ssh = Some(
        serde_json::from_value(serde_json::json!({
            "terminal_ssh_connection_id": "term-bastion",
            "host": "106.14.192.55",
            "port": 10022,
            "username": "ops",
            "auth_method": "agent",
            "has_password": false
        }))
        .unwrap(),
    );
    profile
}

async fn spawn_standalone_redis() -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server_addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut stream = BufReader::new(stream);
                loop {
                    let mut line = String::new();
                    if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
                        break;
                    }
                    let Some(count) = line
                        .trim()
                        .strip_prefix('*')
                        .and_then(|v| v.parse::<usize>().ok())
                    else {
                        break;
                    };
                    let mut args = Vec::new();
                    for _ in 0..count {
                        line.clear();
                        if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let length: usize = line.trim().strip_prefix('$').unwrap().parse().unwrap();
                        let mut data = vec![0; length + 2];
                        if stream.read_exact(&mut data).await.is_err() {
                            return;
                        }
                        args.push(String::from_utf8(data[..length].to_vec()).unwrap());
                    }
                    let response = match args.first().map(String::as_str) {
                        Some("PING") => "+PONG\r\n",
                        Some("INFO") => "$21\r\nredis_version:7.0.0\r\n\r\n",
                        _ => "+OK\r\n",
                    };
                    if stream.write_all(response.as_bytes()).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    (server_addr, server_task)
}

#[tokio::test]
async fn terminal_ssh_hosts_open_with_every_auth_type_without_sending_the_passphrase() {
    use crate::redis_ws::persistence::SshHostKeyStore;
    use crate::terminal::tunnel_host::fixtures;

    let (redis, server_task) = spawn_standalone_redis().await;
    for case in fixtures::cases() {
        let (server, host) = fixtures::start(&case).await;
        let directory = tempfile::tempdir().unwrap();
        let host_keys = Arc::new(SshHostKeyStore::new(
            directory.path().join("redis_known_hosts"),
            directory.path().join("known_hosts"),
        ));
        let profile = terminal_ssh_profile("127.0.0.1", redis.port());
        let service = RedisService::with_ssh_host_keys(
            Arc::new(MutableProfiles(Mutex::new(vec![profile]))),
            Arc::new(EmptySecrets),
            host_keys.clone(),
        )
        .with_terminal_hosts(Arc::new(StubTerminalHosts(Ok(host))));

        let Err(AppError::SshHostKeyUnknown(challenge)) = service.open_connection("local").await
        else {
            panic!("{}：未知主机必须先确认指纹", case.name);
        };
        assert!(server.take_passwords().is_empty(), "{}", case.name);
        tokio::task::spawn_blocking(move || host_keys.trust(challenge))
            .await
            .unwrap()
            .unwrap();

        let info = service
            .open_connection("local")
            .await
            .unwrap_or_else(|error| panic!("{}：{error}", case.name));
        assert_eq!(info.server_version, "7.0.0");
        assert_eq!(
            server.take_passwords(),
            case.expected_passwords(),
            "{}",
            case.name
        );
    }
    server_task.abort();
}

#[tokio::test]
async fn unusable_terminal_ssh_hosts_report_a_specific_reason() {
    for (error, code) in [
        (SshHostError::NotFound, "TERMINAL_SSH_HOST_UNUSABLE"),
        (SshHostError::MissingPassword, "TERMINAL_SSH_HOST_UNUSABLE"),
        (SshHostError::RelativeKeyPath, "TERMINAL_SSH_HOST_UNUSABLE"),
        (
            SshHostError::Unavailable(TERMINAL_UNAVAILABLE),
            "TERMINAL_WORKSPACE_UNAVAILABLE",
        ),
    ] {
        let profile = terminal_ssh_profile("redis.internal", 6379);
        let service = RedisService::new(
            Arc::new(MutableProfiles(Mutex::new(vec![profile]))),
            Arc::new(EmptySecrets),
        )
        .with_terminal_hosts(Arc::new(StubTerminalHosts(Err(error))));
        let failure = service.open_connection("local").await.unwrap_err();
        let wire = serde_json::to_value(failure).unwrap();
        assert_eq!(wire["code"], code);
        assert_eq!(wire["message"], error.message());
    }
}

#[tokio::test]
async fn open_connection_with_terminal_ssh_overlay_publishes_and_preserves_persisted_profile() {
    let (server_addr, server_task) = spawn_standalone_redis().await;

    let profile = terminal_ssh_profile("redis.internal", 6379);
    let persisted_profile = profile.clone();

    let (transport, _backend) = crate::redis_ws::redis::ssh::test_forwarding_transport(vec![(
        ConnectionEndpoint {
            host: "redis.internal".into(),
            port: 6379,
        },
        server_addr,
    )]);
    let profiles = Arc::new(MutableProfiles(Mutex::new(vec![profile])));
    let service = Arc::new(
        RedisService::new(profiles.clone(), Arc::new(EmptySecrets))
            .with_terminal_hosts(Arc::new(StubTerminalHosts(Ok(SshHost {
                host: "106.14.192.55".into(),
                port: 10022,
                username: "ops".into(),
                credentials: vec![SshCredential::Password("terminal-db-secret".into())],
            }))))
            .with_test_ssh_transport(transport),
    );

    let info = service.open_connection("local").await.unwrap();
    assert_eq!(info.server_version, "7.0.0");
    assert!(info.connection_token.is_some());
    assert_eq!(service.profile("local").await.unwrap(), persisted_profile);
    assert_eq!(profiles.load().unwrap()[0], persisted_profile);

    let switched = service
        .select_database(SelectDatabaseInput {
            connection_id: "local".into(),
            database: 2,
        })
        .await
        .unwrap();
    let mut expected_switched = persisted_profile;
    expected_switched.database = 2;
    assert_eq!(switched, expected_switched);
    assert_eq!(service.profile("local").await.unwrap(), expected_switched);
    assert_eq!(profiles.load().unwrap()[0], expected_switched);
    server_task.abort();
}
