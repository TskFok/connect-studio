//! 客户端构建：连接 URL、TLS 材料、Sentinel 发现与 SSH 传输。

use std::sync::Arc;

use ::redis::{Client, ClientTlsConfig, TlsCertificates, Value};

use crate::redis_ws::{
    domain::{
        validate_certificate_pem, validate_private_key_pem, ConnectionEndpoint, ConnectionProfile,
        ConnectionTarget,
    },
    error::AppError,
    persistence::{ConnectionSecrets, SshHostKeyStore},
};

use crate::shared::ssh_transport::SshHost;

use crate::redis_ws::redis::{
    routed_connection::RoutedClient,
    ssh::{SshTarget, SshTransport},
    standalone_transport::{StandaloneClient, TlsClientMaterial, TunneledClient},
    ClusterNodeConnectionFactory,
};

use super::*;

pub fn connection_url(
    profile: &ConnectionProfile,
    password: Option<&str>,
) -> Result<String, AppError> {
    connection_url_with_database(profile, password, profile.database)
}

pub(super) async fn connect_handle_with_transport(
    profile: &ConnectionProfile,
    secrets: &ConnectionSecrets,
    terminal_host: Option<SshHost>,
    ssh_host_keys: Arc<SshHostKeyStore>,
    injected_ssh: Option<SshTransport>,
) -> Result<(ConnectionHandle, Option<ConnectionEndpoint>), AppError> {
    profile.validate()?;
    let target = ConnectionTarget::try_from(profile)?;
    let cluster_tls = if matches!(target, ConnectionTarget::Cluster(_)) && profile.tls {
        Some(tls_client_material(profile, secrets)?)
    } else {
        None
    };
    let cluster_node_factory = if matches!(target, ConnectionTarget::Cluster(_)) {
        Some(Arc::new(ClusterNodeConnectionFactory::new(
            profile.username.clone(),
            secrets.password.clone(),
            cluster_tls.clone(),
        )?))
    } else {
        None
    };
    let ssh = if injected_ssh.is_some() {
        injected_ssh
    } else if let Some(config) = profile.ssh.as_ref() {
        let target = match terminal_host {
            Some(host) => SshTarget::Terminal(host),
            None => SshTarget::manual(config, secrets)?,
        };
        Some(SshTransport::connect(target, ssh_host_keys).await?)
    } else {
        None
    };
    let (client, endpoint) =
        discover_client(profile, secrets, &target, ssh.as_ref(), cluster_tls).await?;
    Ok((
        ConnectionHandle {
            published_token: None,
            client,
            profile: profile.clone(),
            target,
            cluster_node_factory,
            _ssh: ssh,
        },
        endpoint,
    ))
}

pub(super) async fn discover_client(
    profile: &ConnectionProfile,
    secrets: &ConnectionSecrets,
    target: &ConnectionTarget,
    ssh: Option<&SshTransport>,
    cluster_tls: Option<TlsClientMaterial>,
) -> Result<(RoutedClient, Option<ConnectionEndpoint>), AppError> {
    match target {
        ConnectionTarget::Standalone => Ok((
            RoutedClient::Standalone(build_standalone_client(profile, secrets, ssh).await?),
            None,
        )),
        ConnectionTarget::Cluster(cluster) => Ok((
            RoutedClient::cluster(
                cluster,
                profile.username.as_deref(),
                secrets.password.as_deref(),
                cluster_tls,
            )
            .await?,
            None,
        )),
        ConnectionTarget::Sentinel(sentinel) => {
            discover_sentinel_client(profile, secrets, sentinel, ssh).await
        }
    }
}

pub(super) async fn discover_sentinel_client(
    profile: &ConnectionProfile,
    secrets: &ConnectionSecrets,
    sentinel: &crate::redis_ws::domain::SentinelConfig,
    ssh: Option<&SshTransport>,
) -> Result<(RoutedClient, Option<ConnectionEndpoint>), AppError> {
    let mut last_error = AppError::ConnectionFailed;
    for node in &sentinel.nodes {
        let attempt = async {
            let mut seed_profile = profile.clone();
            seed_profile.sentinel = None;
            seed_profile.host = node.host.clone();
            seed_profile.port = node.port;
            seed_profile.username = sentinel.username.clone();
            seed_profile.database = 0;
            seed_profile.tls = sentinel.tls;
            let mut seed_secrets = secrets.clone();
            seed_secrets.password = secrets.sentinel_password.clone();
            let seed = build_standalone_client(&seed_profile, &seed_secrets, ssh).await?;
            let mut connection = seed.connection().await?;
            let address = ::redis::cmd("SENTINEL")
                .arg("GET-MASTER-ADDR-BY-NAME")
                .arg(&sentinel.master_name)
                .query_async::<Option<(String, u16)>>(&mut connection)
                .await
                .map_err(map_connection_error)?
                .ok_or(AppError::ConnectionFailed)?;
            let endpoint = crate::redis_ws::domain::ConnectionEndpoint {
                host: address.0,
                port: address.1,
            };
            let mut master_profile = profile.clone();
            master_profile.sentinel = None;
            master_profile.host = endpoint.host.clone();
            master_profile.port = endpoint.port;
            let master = build_standalone_client(&master_profile, secrets, ssh).await?;
            let mut connection = master.connection().await?;
            let role = ::redis::cmd("ROLE")
                .query_async::<Vec<Value>>(&mut connection)
                .await
                .map_err(map_connection_error)?;
            if role
                .first()
                .and_then(|value| ::redis::from_redis_value::<String>(value.clone()).ok())
                .as_deref()
                != Some("master")
            {
                return Err(AppError::ConnectionFailed);
            }
            Ok((RoutedClient::Standalone(master), Some(endpoint)))
        }
        .await;
        match attempt {
            Ok(client) => return Ok(client),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

pub(super) async fn build_standalone_client(
    profile: &ConnectionProfile,
    secrets: &ConnectionSecrets,
    ssh: Option<&SshTransport>,
) -> Result<StandaloneClient, AppError> {
    let direct = build_client(profile, secrets)?;
    let Some(ssh) = ssh else {
        return Ok(StandaloneClient::Direct(direct));
    };
    let original_endpoint = ConnectionEndpoint {
        host: profile.host.clone(),
        port: profile.port,
    };
    let tls = profile
        .tls
        .then(|| tls_client_material(profile, secrets))
        .transpose()?;
    TunneledClient::from_ssh_transport(
        direct
            .get_connection_info()
            .redis_settings()
            .clone()
            .set_skip_set_lib_name(),
        original_endpoint,
        tls,
        ssh,
    )
    .await
    .map(StandaloneClient::Tunneled)
}

pub(super) fn tls_client_material(
    profile: &ConnectionProfile,
    secrets: &ConnectionSecrets,
) -> Result<TlsClientMaterial, AppError> {
    let root_cert = if let Some(certificate) = secrets.ca_certificate.as_deref() {
        validate_certificate_pem(certificate)?;
        Some(certificate.as_bytes().to_vec())
    } else {
        None
    };
    let (client_cert, client_key) = match (
        secrets.client_certificate.as_deref(),
        secrets.client_key.as_deref(),
    ) {
        (Some(certificate), Some(key)) => {
            validate_certificate_pem(certificate)?;
            validate_private_key_pem(key)?;
            (
                Some(certificate.as_bytes().to_vec()),
                Some(key.as_bytes().to_vec()),
            )
        }
        (None, None) => (None, None),
        _ => return Err(AppError::InvalidInput),
    };
    Ok(TlsClientMaterial {
        root_cert,
        client_cert,
        client_key,
        verify_server_cert: profile.verify_server_cert,
    })
}

pub(super) fn build_client(
    profile: &ConnectionProfile,
    secrets: &ConnectionSecrets,
) -> Result<Client, AppError> {
    build_client_with_database(profile, secrets, profile.database)
}

pub(super) fn build_client_with_database(
    profile: &ConnectionProfile,
    secrets: &ConnectionSecrets,
    database: u8,
) -> Result<Client, AppError> {
    let url = if database == profile.database {
        connection_url(profile, secrets.password.as_deref())?
    } else {
        connection_url_with_database(profile, secrets.password.as_deref(), database)?
    };
    if !profile.tls {
        return Client::open(url).map_err(|_| AppError::InvalidConnection);
    }

    let root_cert = if let Some(certificate) = secrets.ca_certificate.as_deref() {
        validate_certificate_pem(certificate)?;
        Some(certificate.as_bytes().to_vec())
    } else {
        None
    };
    let client_tls = match (
        secrets.client_certificate.as_deref(),
        secrets.client_key.as_deref(),
    ) {
        (Some(certificate), Some(key)) => {
            validate_certificate_pem(certificate)?;
            validate_private_key_pem(key)?;
            Some(ClientTlsConfig {
                client_cert: certificate.as_bytes().to_vec(),
                client_key: key.as_bytes().to_vec(),
            })
        }
        (None, None) => None,
        _ => return Err(AppError::InvalidInput),
    };

    Client::build_with_tls(
        url,
        TlsCertificates {
            client_tls,
            root_cert,
        },
    )
    .map_err(|_| AppError::InvalidInput)
}

pub fn connection_url_with_database(
    profile: &ConnectionProfile,
    password: Option<&str>,
    database: u8,
) -> Result<String, AppError> {
    profile.validate()?;
    if database > 15 {
        return Err(AppError::InvalidConnection);
    }
    let host = standalone_host(&profile.host)?;
    let credentials = match (profile.username.as_deref(), password) {
        (Some(username), Some(password)) => {
            format!("{}:{}@", percent_encode(username), percent_encode(password))
        }
        (Some(username), None) => format!("{}@", percent_encode(username)),
        (None, Some(password)) => format!(":{}@", percent_encode(password)),
        (None, None) => String::new(),
    };
    let scheme = if profile.tls { "rediss" } else { "redis" };
    let insecure_fragment = if profile.tls && !profile.verify_server_cert {
        "#insecure"
    } else {
        ""
    };
    Ok(format!(
        "{scheme}://{credentials}{host}:{}/{}{insecure_fragment}",
        profile.port, database
    ))
}

pub fn validate_ttl(ttl_ms: i64) -> Result<(), AppError> {
    if ttl_ms < 0 {
        Err(AppError::CommandFailed)
    } else {
        Ok(())
    }
}

pub(in crate::redis_ws::redis) fn standalone_host(host: &str) -> Result<String, AppError> {
    let host = host.trim();
    if host.parse::<std::net::Ipv6Addr>().is_ok() {
        return Ok(format!("[{host}]"));
    }
    if host.is_empty()
        || host
            .bytes()
            .any(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_')))
    {
        return Err(AppError::InvalidConnection);
    }
    Ok(host.to_owned())
}

pub(super) fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

pub(super) fn map_connection_error(error: ::redis::RedisError) -> AppError {
    crate::redis_ws::redis::standalone_transport::map_connection_error(error)
}

pub(super) fn validate_connection_id(connection_id: &str) -> Result<(), AppError> {
    if connection_id.trim().is_empty() {
        Err(AppError::InvalidInput)
    } else {
        Ok(())
    }
}
