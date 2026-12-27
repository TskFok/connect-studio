//! 用简短中文说明建立数据库连接失败的原因。驱动原文只写日志，无法归类时保留原文。
//! 返回值不带“连接失败”等前缀，由调用方说明是哪个连接失败。

use crate::db_ws::db::postgres_error::error_detail;
use deadpool_postgres::PoolError;
use std::error::Error;
use std::io::{self, ErrorKind};
use tokio_postgres::error::SqlState;

const TLS_UNAVAILABLE: &str = "服务器未启用 SSL / TLS";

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

    log::warn!("MySQL 建立连接失败: {error}");
    match error {
        Error::Server(error) => describe_mysql_login_error(error.code, &error.message),
        Error::Driver(DriverError::ConnectionClosed) => connection_interrupted("MySQL"),
        Error::Driver(DriverError::NoClientSslFlagFromServer) => TLS_UNAVAILABLE.to_string(),
        // 账号不存在时，MySQL 8 会随机要求一种认证方式，以免泄露账号是否存在。
        Error::Driver(DriverError::UnknownAuthPlugin { name }) => {
            format!("请先检查用户名是否正确；若正确，则该账号的认证方式 {name} 暂不支持")
        }
        _ => describe_io_source(error, "MySQL").unwrap_or_else(|| error.to_string()),
    }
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
    describe_io_source(error, "PostgreSQL").unwrap_or(original)
}

fn describe_postgres_login_error(code: &SqlState, message: &str) -> String {
    let summary = if *code == SqlState::INVALID_PASSWORD {
        "用户名或密码不正确"
    } else if *code == SqlState::INVALID_AUTHORIZATION_SPECIFICATION {
        // 文件名不随服务器语言翻译。
        if message.contains("pg_hba.conf") {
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
