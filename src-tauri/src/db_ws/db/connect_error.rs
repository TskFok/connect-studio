//! 用简短中文说明建立数据库连接失败的原因。驱动原文只写日志，无法归类时保留原文。
//! 返回值不带“连接失败”等前缀，由调用方说明是哪个连接失败。

use crate::db_ws::db::postgres_error::error_detail;
use deadpool_postgres::PoolError;
use std::error::Error;
use std::io::{self, ErrorKind};
use tokio_postgres::error::SqlState;

const TLS_UNAVAILABLE: &str = "服务器未启用 SSL / TLS";

const CLIENT_CERTIFICATE_REQUIRED: &str =
    "服务器要求有效的客户端证书，请检查填写的客户端 PKCS#12 证书";

const MYSQL_OUTDATED_TLS: &str = "服务器的加密方式过旧，无法建立加密连接，常见于 MySQL 5.7。\
    请升级 MySQL，或取消勾选「使用 SSL / TLS」并改用 SSH 隧道";

/// 证书未通过校验时的处理建议。
pub(super) const CERTIFICATE_ADVICE: &str = "请为服务器安装受信任的证书；\
    自有 CA 签发的证书可选 VERIFY_CA 并填写 CA 证书；\
    仅在可信内网调试时，可选「加密但不校验证书」";

/// 从 rustls 的报错中取出证书未通过校验的原因；其他错误返回 `None`。
///
/// 各驱动包装错误的方式不同，SQL Server 驱动只保留文本，因此统一按文本识别。
pub(super) fn split_certificate_error(message: &str) -> Option<&str> {
    message
        .split_once("invalid peer certificate: ")
        .map(|(_, reason)| reason)
}

/// 证书存在的问题；无法归类时保留原始原因，否则用户无从判断。
pub(super) fn certificate_problem(reason: &str) -> String {
    let problem = if reason.contains("UnsupportedCertVersion") {
        "证书是旧的 X.509 v1 格式"
    } else if reason.contains("CaUsedAsEndEntity") {
        "服务器直接使用了 CA 证书，常见于自签名证书"
    } else if reason.contains("UnknownIssuer") {
        "签发者不受信任"
    } else if reason.contains("not valid for name") || reason.contains("NotValidForName") {
        "证书与主机名不匹配"
    } else if reason.contains("not valid yet") || reason.contains("NotValidYet") {
        "证书尚未生效"
    } else if reason.contains("expired") || reason.contains("Expired") {
        "证书已过期"
    } else {
        return format!("证书无效（{reason}）");
    };
    problem.to_string()
}

/// 从 rustls 的报错中取出服务器发来的 TLS 告警名称。
fn tls_alert(message: &str) -> Option<&str> {
    message
        .split_once("received fatal alert: ")
        .map(|(_, alert)| alert)
}

/// 说明证书导致的握手失败；其他错误返回 `None`。
fn describe_certificate_error(message: &str) -> Option<String> {
    if let Some(reason) = split_certificate_error(message) {
        let problem = certificate_problem(reason);
        return Some(format!(
            "服务器证书未通过校验：{problem}。{CERTIFICATE_ADVICE}"
        ));
    }
    // 服务器不认可客户端证书时，通过 TLS 告警说明原因。
    match tls_alert(message)? {
        "CertificateRequired" => Some(CLIENT_CERTIFICATE_REQUIRED.to_string()),
        "BadCertificate"
        | "UnsupportedCertificate"
        | "CertificateRevoked"
        | "CertificateExpired"
        | "CertificateUnknown"
        | "UnknownCA" => {
            Some("服务器不接受客户端证书，请检查填写的客户端 PKCS#12 证书".to_string())
        }
        _ => None,
    }
}

/// 说明网络层错误；`server` 是数据库产品名。不属于常见网络问题时返回 `None`。
pub(super) fn describe_network_error(
    kind: ErrorKind,
    message: &str,
    server: &str,
) -> Option<String> {
    // 域名解析失败没有对应的 ErrorKind，只能按标准库在 macOS / Linux 上的固定文案识别。
    if message.contains("failed to lookup address information") {
        return Some("找不到该主机，请检查主机地址".to_string());
    }
    match kind {
        ErrorKind::ConnectionRefused => Some(format!(
            "服务器拒绝连接，请检查主机、端口，以及 {server} 是否已启动"
        )),
        ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable => {
            Some("无法到达服务器，请检查网络和主机地址".to_string())
        }
        ErrorKind::TimedOut => Some("连接超时，请检查主机、端口和网络".to_string()),
        ErrorKind::UnexpectedEof
        | ErrorKind::ConnectionReset
        | ErrorKind::ConnectionAborted
        | ErrorKind::BrokenPipe => Some(connection_interrupted(server)),
        _ => None,
    }
}

fn connection_interrupted(server: &str) -> String {
    format!("服务器中断了连接，请确认主机和端口指向 {server}")
}

/// 在错误链中查找网络错误并说明原因。
fn describe_io_source(error: &(dyn Error + 'static), server: &str) -> Option<String> {
    let mut current = Some(error);
    while let Some(error) = current {
        if let Some(error) = error.downcast_ref::<io::Error>() {
            return describe_network_error(error.kind(), &error.to_string(), server);
        }
        current = error.source();
    }
    None
}

pub(super) fn describe_mysql_connect_error(error: &mysql_async::Error) -> String {
    use mysql_async::{DriverError, Error};

    let original = error.to_string();
    log::warn!("MySQL 建立连接失败: {original}");
    match error {
        Error::Server(error) => describe_mysql_login_error(error.code, &error.message),
        Error::Driver(DriverError::ConnectionClosed) => connection_interrupted("MySQL"),
        Error::Driver(DriverError::NoClientSslFlagFromServer) => TLS_UNAVAILABLE.to_string(),
        // 账号不存在时，MySQL 8 会随机要求一种认证方式，以免泄露账号是否存在。
        Error::Driver(DriverError::UnknownAuthPlugin { name }) => {
            format!("请先检查用户名是否正确；若正确，则该账号的认证方式 {name} 暂不支持")
        }
        _ => describe_certificate_error(&original)
            .or_else(|| describe_mysql_outdated_tls(&original))
            .or_else(|| describe_io_source(error, "MySQL"))
            .unwrap_or(original),
    }
}

/// 说明双方没有共同的加密方式导致的握手失败；其他错误返回 `None`。
///
/// MySQL 5.7 只接受 RSA / DHE 密钥交换，或只启用了 TLS 1.0 / 1.1，rustls 都不支持。
/// MySQL 缺少客户端证书时返回登录错误，不会发送这两种告警。
fn describe_mysql_outdated_tls(message: &str) -> Option<String> {
    matches!(tls_alert(message)?, "HandshakeFailure" | "ProtocolVersion")
        .then(|| MYSQL_OUTDATED_TLS.to_string())
}

fn describe_mysql_login_error(code: u16, message: &str) -> String {
    match code {
        // 账号限制了登录主机或要求加密连接时，服务器也返回这个错误号。
        1045 | 1698 => "用户名或密码不正确；也可能是该账号限制了登录主机，或要求使用 SSL / TLS",
        1044 => "该账号没有访问指定数据库的权限",
        1049 => "指定的数据库不存在",
        1130 => "服务器不允许从当前主机连接",
        1129 => "当前主机因多次连接失败已被服务器阻止，请联系数据库管理员解除",
        1040 => "服务器连接数已满，请稍后再试",
        1203 => "该账号的连接数已达上限，请稍后再试",
        1820 | 1862 => "密码已过期，请先修改密码",
        3118 | 4151 => "该账号已被锁定，请联系数据库管理员解锁",
        3159 => "服务器要求加密连接，请勾选「使用 SSL / TLS」",
        _ => return format!("{}（错误 {code}）", message.trim()),
    }
    .to_string()
}

pub(super) fn describe_postgres_connect_error(error: &PoolError) -> String {
    let PoolError::Backend(error) = error else {
        log::warn!("PostgreSQL 建立连接失败: {error}");
        return error.to_string();
    };
    // 驱动自身的文案只有 "db error" 之类的分类，原因在错误链里。
    let original = error_detail(error);
    log::warn!("PostgreSQL 建立连接失败: {original}");
    if let Some(error) = error.as_db_error() {
        return describe_postgres_login_error(error.code(), error.message());
    }
    if error.is_closed() {
        return connection_interrupted("PostgreSQL");
    }
    if original.ends_with("password missing") {
        return "服务器要求密码，请填写密码".to_string();
    }
    if original.ends_with("server does not support TLS") {
        return TLS_UNAVAILABLE.to_string();
    }
    describe_certificate_error(&original)
        .or_else(|| describe_io_source(error, "PostgreSQL"))
        .unwrap_or(original)
}

fn describe_postgres_login_error(code: &SqlState, message: &str) -> String {
    let summary = if *code == SqlState::INVALID_PASSWORD {
        "用户名或密码不正确"
    } else if *code == SqlState::INVALID_AUTHORIZATION_SPECIFICATION {
        // 文件名不随服务器语言翻译；要求客户端证书的提示只能识别英文。
        if message.contains("client certificate") || message.contains("certificate authentication")
        {
            CLIENT_CERTIFICATE_REQUIRED
        } else if message.contains("pg_hba.conf") {
            "服务器的 pg_hba.conf 不允许该账号从当前主机连接；\
             若服务器要求加密，请勾选「使用 SSL / TLS」"
        } else {
            "该账号不存在或不允许登录"
        }
    } else if *code == SqlState::INVALID_CATALOG_NAME {
        "数据库不存在；未填写数据库时，会连接与用户名同名的数据库"
    } else if *code == SqlState::INSUFFICIENT_PRIVILEGE {
        "该账号没有访问指定数据库的权限"
    } else if *code == SqlState::TOO_MANY_CONNECTIONS {
        "连接数已达上限，请稍后再试"
    } else if *code == SqlState::CANNOT_CONNECT_NOW {
        "服务器正在启动或关闭，请稍后再试"
    } else {
        return format!("{}（错误 {}）", message.trim(), code.code());
    };
    summary.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::db::connection::ConnectionManager;
    use crate::db_ws::db::sqlserver_connect_tests::{fixture, server_tls_config};
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// 启动只发送 `reply` 的服务端，返回端口；`wait_for_client` 表示先等客户端发来首个请求。
    fn start_server(reply: Vec<u8>, wait_for_client: bool) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0; 1024];
                if wait_for_client {
                    let _ = stream.read(&mut request);
                }
                let _ = stream.write_all(&reply);
            }
        });
        port
    }

    /// 返回（测试连接，打开连接）两个入口的报错。
    async fn connect_errors(database_type: &str, port: u16) -> (String, String) {
        let config: crate::db_ws::models::types::ConnectionConfig =
            serde_json::from_value(serde_json::json!({
                "database_type": database_type, "name": "t", "host": "127.0.0.1",
                "port": port, "username": "u", "password": "secret-pass", "database": null,
            }))
            .unwrap();
        let tested = ConnectionManager::test_connection(&config).await;
        let opened = ConnectionManager::prepare_connection(config).await;
        (tested.unwrap_err(), opened.err().unwrap())
    }

    async fn assert_connect_error(database_type: &str, port: u16, prefix: &str, expected: &str) {
        let (tested, opened) = connect_errors(database_type, port).await;
        assert_eq!(tested, expected);
        assert_eq!(opened, format!("{prefix}{expected}"));
    }

    fn mysql_error_packet(code: u16, message: &str) -> Vec<u8> {
        let mut packet = vec![message.len() as u8 + 3, 0, 0, 0, 0xff];
        packet.extend(code.to_le_bytes());
        packet.extend(message.as_bytes());
        packet
    }

    fn postgres_error_response(code: &str, message: &str) -> Vec<u8> {
        let fields = format!("SFATAL\0C{code}\0M{message}\0\0");
        let mut response = vec![b'E'];
        response.extend((fields.len() as u32 + 4).to_be_bytes());
        response.extend(fields.as_bytes());
        response
    }

    #[tokio::test]
    async fn mysql_rejections_are_explained_on_both_entry_points() {
        for (code, message, expected) in [
            (
                1130,
                "Host '10.0.0.1' is not allowed to connect to this MySQL server",
                "服务器不允许从当前主机连接",
            ),
            (1040, "Too many connections", "服务器连接数已满，请稍后再试"),
            // 未归类的错误保留服务器的说明和错误号。
            (1105, "Unknown error", "Unknown error（错误 1105）"),
        ] {
            let port = start_server(mysql_error_packet(code, message), false);
            assert_connect_error("mysql", port, "连接 MySQL 失败: ", expected).await;
        }
    }

    #[test]
    fn mysql_login_errors_do_not_show_the_account_or_error_code() {
        for (code, message, expected) in [
            (
                1045,
                "Access denied for user 'root'@'172.17.0.1' (using password: YES)",
                "用户名或密码不正确；也可能是该账号限制了登录主机，或要求使用 SSL / TLS",
            ),
            (1049, "Unknown database 'missing'", "指定的数据库不存在"),
            (
                1044,
                "Access denied for user 'u'@'%' to database 'mysql'",
                "该账号没有访问指定数据库的权限",
            ),
        ] {
            let error = mysql_async::ServerError {
                code,
                message: message.into(),
                state: "28000".into(),
            };
            assert_eq!(describe_mysql_connect_error(&error.into()), expected);
        }
    }

    #[test]
    fn mysql_unsupported_authentication_suggests_checking_the_user_name() {
        let error = mysql_async::DriverError::UnknownAuthPlugin {
            name: "sha256_password".into(),
        };

        assert_eq!(
            describe_mysql_connect_error(&error.into()),
            "请先检查用户名是否正确；若正确，则该账号的认证方式 sha256_password 暂不支持"
        );
    }

    #[tokio::test]
    async fn missing_server_tls_is_explained() {
        let error = mysql_async::DriverError::NoClientSslFlagFromServer;
        assert_eq!(
            describe_mysql_connect_error(&error.into()),
            "服务器未启用 SSL / TLS"
        );

        // PostgreSQL 用单个字符 N 拒绝加密请求。
        let port = start_server(vec![b'N'], true);
        let config = serde_json::from_value(serde_json::json!({
            "database_type": "postgres", "name": "t", "host": "127.0.0.1", "port": port,
            "username": "u", "password": "p", "database": null, "ssl_mode": "required",
        }))
        .unwrap();
        let error = ConnectionManager::test_connection(&config)
            .await
            .unwrap_err();
        assert_eq!(error, "服务器未启用 SSL / TLS");
    }

    /// 启动同意加密并出示 `cert` 的服务端，返回端口。
    /// 客户端先校验证书再校验握手签名，因此私钥不必与证书匹配。
    fn start_tls_server(database_type: &str, cert: CertificateDer<'static>) -> u16 {
        // MySQL 先发送握手包，再收到 36 字节的加密请求；PostgreSQL 收到 8 字节请求后回复 S。
        let (greeting, request_length, reply): (Vec<u8>, usize, &[u8]) = match database_type {
            "mysql" => (mysql_greeting(), 36, b""),
            _ => (Vec::new(), 8, b"S"),
        };
        let key = PrivateKeyDer::from_pem_file(fixture("server-key.pem")).unwrap();
        let tls = server_tls_config(cert, key, rustls::DEFAULT_VERSIONS);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                stream.write_all(&greeting).unwrap();
                stream.read_exact(&mut vec![0; request_length]).unwrap();
                stream.write_all(reply).unwrap();
                // 客户端拒绝证书后会断开，握手失败属于预期。
                let mut tls = rustls::ServerConnection::new(tls.clone()).unwrap();
                let _ = tls.complete_io(&mut stream);
            }
        });
        port
    }

    /// 声明支持 SSL 的 MySQL 握手包。
    fn mysql_greeting() -> Vec<u8> {
        let mut payload = b"\x0a8.0.0\0".to_vec();
        payload.extend(1u32.to_le_bytes());
        payload.extend(b"12345678\0");
        // PROTOCOL_41 | SSL | SECURE_CONNECTION | PLUGIN_AUTH
        let [low1, low2, high1, high2] = 0x0008_8a00_u32.to_le_bytes();
        payload.extend([low1, low2, 45, 2, 0, high1, high2, 21]);
        payload.extend([0; 10]);
        payload.extend(b"123456789012\0mysql_native_password\0");
        let mut packet = vec![payload.len() as u8, 0, 0, 0];
        packet.extend(payload);
        packet
    }

    /// 启动同意加密、收到 ClientHello 后以 `alert` 拒绝握手的 MySQL 服务端，返回端口。
    fn start_mysql_tls_alert_server(alert: rustls::AlertDescription) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                stream.write_all(&mysql_greeting()).unwrap();
                stream.read_exact(&mut [0; 36]).unwrap();
                // 读完整个 ClientHello 再断开，否则客户端可能只看到连接被重置。
                let mut header = [0; 5];
                stream.read_exact(&mut header).unwrap();
                let length = u16::from_be_bytes([header[3], header[4]]);
                stream.read_exact(&mut vec![0; length.into()]).unwrap();
                // TLS 1.2 记录：致命告警
                let record = [21, 3, 3, 0, 2, 2, alert.into()];
                stream.write_all(&record).unwrap();
            }
        });
        port
    }

    #[tokio::test]
    async fn outdated_mysql_tls_is_explained_on_both_entry_points() {
        use rustls::AlertDescription;

        for (alert, expected) in [
            (AlertDescription::HandshakeFailure, MYSQL_OUTDATED_TLS),
            (AlertDescription::ProtocolVersion, MYSQL_OUTDATED_TLS),
            // 其他告警原因不明，保留原文。
            (
                AlertDescription::InternalError,
                "Input/output error: Input/output error: received fatal alert: InternalError",
            ),
        ] {
            for ssl_mode in ["required", "required_insecure"] {
                let port = start_mysql_tls_alert_server(alert);
                let config: crate::db_ws::models::types::ConnectionConfig =
                    serde_json::from_value(serde_json::json!({
                        "database_type": "mysql", "name": "t", "host": "127.0.0.1",
                        "port": port, "username": "u", "password": "p", "database": null,
                        "ssl_mode": ssl_mode,
                    }))
                    .unwrap();

                let tested = ConnectionManager::test_connection(&config).await;
                assert_eq!(tested.unwrap_err(), expected);
                let opened = ConnectionManager::prepare_connection(config).await;
                assert_eq!(
                    opened.err().unwrap(),
                    format!("连接 MySQL 失败: {expected}")
                );
            }
        }
    }

    #[tokio::test]
    async fn untrusted_server_certificates_are_explained() {
        let pem = |name| CertificateDer::from_pem_file(fixture(name)).unwrap();
        let legacy = CertificateDer::from(std::fs::read(fixture("legacy-v1.der")).unwrap());
        for (database_type, prefix) in [
            ("mysql", "连接 MySQL 失败: "),
            ("postgres", "连接 PostgreSQL 失败: "),
        ] {
            for (cert, ssl_mode, ca, problem) in [
                (
                    pem("server-cert.pem"),
                    "verify_ca",
                    "other-ca.pem",
                    "签发者不受信任",
                ),
                (
                    pem("server-cert.pem"),
                    "verify_identity",
                    "ca.pem",
                    "证书与主机名不匹配",
                ),
                (
                    pem("ca.pem"),
                    "verify_ca",
                    "ca.pem",
                    "服务器直接使用了 CA 证书，常见于自签名证书",
                ),
                (
                    legacy.clone(),
                    "verify_ca",
                    "ca.pem",
                    "证书是旧的 X.509 v1 格式",
                ),
            ] {
                let port = start_tls_server(database_type, cert);
                let config: crate::db_ws::models::types::ConnectionConfig =
                    serde_json::from_value(serde_json::json!({
                        "database_type": database_type, "name": "t", "host": "127.0.0.1",
                        "port": port, "username": "u", "password": "p", "database": null,
                        "ssl_mode": ssl_mode, "ssl_ca_path": fixture(ca),
                    }))
                    .unwrap();
                let expected = format!("服务器证书未通过校验：{problem}。{CERTIFICATE_ADVICE}");

                let tested = ConnectionManager::test_connection(&config).await;
                assert_eq!(tested.unwrap_err(), expected);
                let opened = ConnectionManager::prepare_connection(config).await;
                assert_eq!(opened.err().unwrap(), format!("{prefix}{expected}"));
            }
        }
    }

    #[test]
    fn certificate_problems_are_distinguished() {
        use rustls::pki_types::UnixTime;
        use rustls::CertificateError;

        let time = |seconds| UnixTime::since_unix_epoch(std::time::Duration::from_secs(seconds));
        for (error, expected) in [
            (
                CertificateError::ExpiredContext {
                    time: time(2),
                    not_after: time(1),
                },
                "证书已过期",
            ),
            (
                CertificateError::NotValidYetContext {
                    time: time(1),
                    not_before: time(2),
                },
                "证书尚未生效",
            ),
            // 未归类的原因保留原文。
            (CertificateError::Revoked, "证书无效（Revoked）"),
        ] {
            let message = rustls::Error::InvalidCertificate(error).to_string();
            let reason = split_certificate_error(&message).unwrap();
            assert_eq!(certificate_problem(reason), expected);
        }
    }

    #[test]
    fn rejected_client_certificates_are_explained() {
        use rustls::AlertDescription;

        for (alert, expected) in [
            (
                AlertDescription::UnknownCA,
                Some("服务器不接受客户端证书，请检查填写的客户端 PKCS#12 证书"),
            ),
            (
                AlertDescription::CertificateRequired,
                Some(CLIENT_CERTIFICATE_REQUIRED),
            ),
            // 握手失败不一定与证书有关。
            (AlertDescription::HandshakeFailure, None),
        ] {
            let message = rustls::Error::AlertReceived(alert).to_string();
            assert_eq!(describe_certificate_error(&message).as_deref(), expected);
        }
    }

    #[tokio::test]
    async fn postgres_rejections_are_explained_on_both_entry_points() {
        for (code, message, expected) in [
            (
                "28P01",
                "password authentication failed for user \"u\"",
                "用户名或密码不正确",
            ),
            (
                "28000",
                "no pg_hba.conf entry for host \"10.0.0.1\", user \"u\", database \"u\", no encryption",
                "服务器的 pg_hba.conf 不允许该账号从当前主机连接；若服务器要求加密，请勾选「使用 SSL / TLS」",
            ),
            (
                "28000",
                "connection requires a valid client certificate",
                "服务器要求有效的客户端证书，请检查填写的客户端 PKCS#12 证书",
            ),
            (
                "28000",
                "role \"u\" is not permitted to log in",
                "该账号不存在或不允许登录",
            ),
            (
                "3D000",
                "database \"u\" does not exist",
                "数据库不存在；未填写数据库时，会连接与用户名同名的数据库",
            ),
            // 未归类的错误保留服务器的说明和错误号，而不是驱动的 "db error"。
            (
                "55000",
                "database \"u\" is not currently accepting connections",
                "database \"u\" is not currently accepting connections（错误 55000）",
            ),
        ] {
            let port = start_server(postgres_error_response(code, message), true);
            assert_connect_error("postgres", port, "连接 PostgreSQL 失败: ", expected).await;
        }
    }

    #[tokio::test]
    async fn postgres_requests_a_password_when_none_is_configured() {
        // AuthenticationCleartextPassword
        let port = start_server(vec![b'R', 0, 0, 0, 8, 0, 0, 0, 3], true);
        let config = serde_json::from_value(serde_json::json!({
            "database_type": "postgres", "name": "t", "host": "127.0.0.1",
            "port": port, "username": "u", "password": null, "database": null,
        }))
        .unwrap();

        let error = ConnectionManager::test_connection(&config)
            .await
            .unwrap_err();

        assert_eq!(error, "服务器要求密码，请填写密码");
    }

    #[tokio::test]
    async fn network_failures_name_the_database_product() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let refused = listener.local_addr().unwrap().port();
        drop(listener);

        for (database_type, name) in [("mysql", "MySQL"), ("postgres", "PostgreSQL")] {
            let prefix = format!("连接 {name} 失败: ");
            assert_connect_error(
                database_type,
                refused,
                &prefix,
                &format!("服务器拒绝连接，请检查主机、端口，以及 {name} 是否已启动"),
            )
            .await;

            let closing = start_server(Vec::new(), database_type == "postgres");
            assert_connect_error(
                database_type,
                closing,
                &prefix,
                &format!("服务器中断了连接，请确认主机和端口指向 {name}"),
            )
            .await;
        }
    }

    #[test]
    fn network_error_kinds_are_explained_and_others_are_left_to_the_caller() {
        for (kind, message, expected) in [
            (
                ErrorKind::Other,
                "failed to lookup address information: nodename not known",
                Some("找不到该主机，请检查主机地址"),
            ),
            (
                ErrorKind::HostUnreachable,
                "",
                Some("无法到达服务器，请检查网络和主机地址"),
            ),
            (
                ErrorKind::TimedOut,
                "connection timed out",
                Some("连接超时，请检查主机、端口和网络"),
            ),
            (ErrorKind::Other, "unexpected failure", None),
        ] {
            assert_eq!(
                describe_network_error(kind, message, "MySQL").as_deref(),
                expected
            );
        }
    }
}
