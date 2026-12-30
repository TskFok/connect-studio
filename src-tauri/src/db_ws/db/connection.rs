use crate::db_ws::db::adapter::{
    ClickHouseDatabaseAdapter, DatabaseAdapter, MySqlDatabaseAdapter, PostgresDatabaseAdapter,
    SqlServerDatabaseAdapter, SqliteDatabaseAdapter,
};
use crate::db_ws::db::clickhouse::{self, ClickHousePoolHandle};
use crate::db_ws::db::connect_error::describe_mysql_connect_error;
use crate::db_ws::db::postgres::{self, PostgresPoolHandle};
use crate::db_ws::db::sqlite;
use crate::db_ws::db::sqlserver::{self, SqlServerPoolHandle};
use crate::db_ws::db::ssh_tunnel::{DbEndpoint, SshTunnel};
use crate::db_ws::db::tls::{self, DbTlsMode};
use crate::db_ws::models::types::{ConnectionConfig, DatabaseType};
use mysql_async::prelude::*;
use mysql_async::{Conn, Opts, OptsBuilder, Pool, PoolConstraints, PoolOpts, SslOpts};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 根据连接配置构造 SSL 选项；未启用 SSL 时返回 `None`。
///
/// 证书校验统一由 [`tls::build_client_config`] 构造的 rustls 配置决定。
fn ssl_opts_from_config(config: &ConnectionConfig) -> Result<Option<SslOpts>, String> {
    let Some(mode) = DbTlsMode::from_config(config)? else {
        return Ok(None);
    };
    let client_config = tls::build_client_config(mode, config)?;
    let mut ssl = SslOpts::default().with_rustls_client_config(Some(Arc::new(client_config)));

    if let Some(host) = config
        .ssl_tls_hostname
        .as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        ssl = ssl.with_danger_tls_hostname_override(Some(host.to_string()));
    }

    Ok(Some(ssl))
}

fn is_safe_mysql_charset_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 每次从连接池取得的会话都应已依次执行的初始化 SQL（`SET NAMES` + 用户自定义会话语句）。
pub(crate) fn session_init_from_config(config: &ConnectionConfig) -> Vec<String> {
    let raw = config
        .client_charset
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let charset = raw
        .filter(|s| is_safe_mysql_charset_name(s))
        .unwrap_or("utf8mb4");
    let mut out = vec![format!("SET NAMES {}", charset)];
    if let Some(ref cmds) = config.session_init_commands {
        for c in cmds {
            let t = c.trim();
            if !t.is_empty() {
                out.push(t.to_string());
            }
        }
    }
    out
}

pub(super) fn build_opts(
    host: &str,
    port: u16,
    config: &ConnectionConfig,
    pool_opts: Option<PoolOpts>,
) -> Result<Opts, String> {
    // 归还连接池会重置会话，只有 `setup` 会在重置后重放；`init` 仅在新建物理连接时执行。
    // mysql_async 从末尾开始执行，反转后才是声明的顺序。
    let mut setup = session_init_from_config(config);
    setup.reverse();
    let mut builder = OptsBuilder::default()
        .ip_or_hostname(host)
        .tcp_port(port)
        .user(Some(config.username.as_str()))
        .pass(config.password.as_deref())
        .db_name(config.database.as_deref())
        .setup(setup);
    if let Some(po) = pool_opts {
        builder = builder.pool_opts(po);
    }
    if let Some(ssl) = ssl_opts_from_config(config)? {
        builder = builder.ssl_opts(ssl);
    }
    // 降低长时间空闲后首个包被中间设备掐断的概率。
    builder = builder.tcp_keepalive(Some(Duration::from_millis(30_000)));
    Ok(Opts::from(builder))
}

#[derive(Clone)]
pub enum DatabasePoolHandle {
    MySql(Pool),
    Postgres(PostgresPoolHandle),
    Sqlite(sqlite::SqlitePoolHandle),
    SqlServer(SqlServerPoolHandle),
    ClickHouse(ClickHousePoolHandle),
}

impl DatabasePoolHandle {
    /// 按引擎选择适配器；适配器已覆盖的操作只在这里出现一次引擎分支。
    pub fn into_adapter(self) -> Box<dyn DatabaseAdapter> {
        match self {
            Self::MySql(pool) => Box::new(MySqlDatabaseAdapter::new(pool)),
            Self::Postgres(handle) => Box::new(PostgresDatabaseAdapter::new(handle)),
            Self::Sqlite(handle) => Box::new(SqliteDatabaseAdapter::new(handle.pool)),
            Self::SqlServer(handle) => Box::new(SqlServerDatabaseAdapter::new(handle.pool)),
            Self::ClickHouse(handle) => Box::new(ClickHouseDatabaseAdapter::new(handle)),
        }
    }

    pub fn sqlite_unsupported_error() -> String {
        "SQLite 暂不支持该操作".to_string()
    }

    pub fn sqlite_write_unsupported_error() -> String {
        "SQLite 暂不支持该写操作".to_string()
    }

    pub fn sqlserver_unsupported_error() -> String {
        "SQL Server 暂不支持该操作".to_string()
    }

    pub fn sqlserver_write_unsupported_error() -> String {
        "SQL Server 暂不支持该写操作".to_string()
    }

    pub fn clickhouse_unsupported_error() -> String {
        "ClickHouse 暂不支持该操作".to_string()
    }

    pub fn clickhouse_write_unsupported_error() -> String {
        "ClickHouse 暂不支持该写操作".to_string()
    }
}

/// 活跃的数据库连接
pub struct ActiveConnection {
    pub database: DatabasePoolHandle,
    pub ssh_tunnel: Option<SshTunnel>,
    pub config: ConnectionConfig,
    /// 最后一次活动时间，用于空闲超时断开
    pub last_activity: std::time::Instant,
}

impl ActiveConnection {
    /// 先关闭 SSH 隧道，再关闭连接池。
    pub(crate) async fn disconnect(self) -> Result<(), String> {
        if let Some(tunnel) = self.ssh_tunnel {
            tunnel.close();
        }
        let adapter = self.database.into_adapter();
        adapter.close().await
    }
}

/// 共享管理器的关闭方式；空闲判断和移除必须在同一把锁内完成。
#[derive(Clone, Copy)]
pub(crate) enum DisconnectMode {
    Normal,
    Force,
    Idle(u64),
}

const FORCE_CONNECTION_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

async fn close_database<F>(close: F, mode: DisconnectMode) -> Result<(), String>
where
    F: std::future::Future<Output = Result<(), String>>,
{
    match mode {
        DisconnectMode::Force => {
            // 沿用强制关闭的等待上限和忽略错误语义。MySQL 的 recycler 会继续
            // 清理归还的连接；结束等待不代表在途查询已取消，不发送取消 SQL。
            let _ = tokio::time::timeout(FORCE_CONNECTION_CLOSE_TIMEOUT, close).await;
            Ok(())
        }
        // 普通/空闲关闭保持原有语义，允许已借出的连接归还后再完成。
        DisconnectMode::Normal | DisconnectMode::Idle(_) => close.await,
    }
}

async fn disconnect_managed_with<F, Fut>(
    manager: &tokio::sync::Mutex<ConnectionManager>,
    conn_id: &str,
    mode: DisconnectMode,
    close: F,
) -> Result<bool, String>
where
    F: FnOnce(ActiveConnection) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let active = {
        let mut guard = manager.lock().await;
        guard.take_for_disconnect(conn_id, mode)
    };
    let Some(active) = active else {
        return Ok(false);
    };
    close_database(close(active), mode).await.map(|()| true)
}

/// 连接管理器，管理所有活跃的 MySQL 连接
pub struct ConnectionManager {
    connections: HashMap<String, ActiveConnection>,
}

impl ConnectionManager {
    pub fn new() -> Self {
        Self {
            connections: HashMap::new(),
        }
    }

    /// 建立 MySQL 连接（兼容入口）。内部委托给 `prepare_connection` + `register`。
    ///
    /// 注意：该方法持有 `&mut self`，调用方若在持有全局锁时调用，会把慢速网络 I/O 也纳入锁内。
    /// 命令层应改用 `prepare_connection`（锁外）+ `register`（短暂持锁）以避免序列化所有连接的操作。
    pub async fn connect(&mut self, config: ConnectionConfig) -> Result<String, String> {
        let (conn_id, active) = Self::prepare_connection(config).await?;
        self.register(conn_id.clone(), active);
        Ok(conn_id)
    }

    /// 执行建立连接的慢速 I/O（SSH 隧道、建池、测试连接），不接触管理器内部状态，因此可在锁外调用。
    /// 返回新连接 ID 与待注册的 `ActiveConnection`，由调用方在短暂持锁时通过 `register` 写入。
    ///
    /// 如果配置了 SSH 隧道，先建立隧道再通过本地端口连接 MySQL。
    pub async fn prepare_connection(
        config: ConnectionConfig,
    ) -> Result<(String, ActiveConnection), String> {
        let (database, ssh_tunnel) = match config.database_type {
            DatabaseType::MySql => Self::open_mysql(&config).await?,
            DatabaseType::Postgres => Self::open_postgres(&config).await?,
            DatabaseType::Sqlite => (Self::open_sqlite(&config).await?, None),
            DatabaseType::SqlServer => Self::open_sqlserver(&config).await?,
            DatabaseType::ClickHouse => Self::open_clickhouse(&config).await?,
        };
        let active = ActiveConnection {
            database,
            ssh_tunnel,
            config,
            last_activity: Instant::now(),
        };
        Ok((uuid::Uuid::new_v4().to_string(), active))
    }

    async fn open_mysql(
        config: &ConnectionConfig,
    ) -> Result<(DatabasePoolHandle, Option<SshTunnel>), String> {
        let endpoint = DbEndpoint::open(config).await?;

        let pool_opts = PoolOpts::default()
            .with_constraints(PoolConstraints::new(0, 5).unwrap())
            .with_inactive_connection_ttl(Duration::from_secs(30))
            .with_ttl_check_interval(Duration::from_secs(15))
            .with_abs_conn_ttl(Some(Duration::from_secs(4 * 3600)));
        let opts = build_opts(&endpoint.host, endpoint.port, config, Some(pool_opts))?;
        let pool = Pool::new(opts);

        // 测试连接是否可用
        let conn = pool
            .get_conn()
            .await
            .map_err(|e| format!("连接 MySQL 失败: {}", describe_mysql_connect_error(&e)))?;
        drop(conn);

        Ok((DatabasePoolHandle::MySql(pool), endpoint.tunnel))
    }

    async fn open_postgres(
        config: &ConnectionConfig,
    ) -> Result<(DatabasePoolHandle, Option<SshTunnel>), String> {
        let endpoint = DbEndpoint::open(config).await?;
        let handle = postgres::build_postgres_pool(&endpoint.host, endpoint.port, config)?;
        if let Err(e) = postgres::test_pool(&handle.pool).await {
            handle.pool.close();
            return Err(format!("连接 PostgreSQL 失败: {}", e));
        }
        Ok((DatabasePoolHandle::Postgres(handle), endpoint.tunnel))
    }

    async fn open_sqlite(config: &ConnectionConfig) -> Result<DatabasePoolHandle, String> {
        if config.ssh.is_some() {
            return Err("SQLite 连接不支持 SSH 隧道".to_string());
        }

        let handle = sqlite::build_sqlite_pool(config)?;
        if let Err(e) = sqlite::test_pool(&handle.pool).await {
            // 保留建连失败的原因，关闭结果不覆盖它。
            let _ = sqlite::close_pool(&handle.pool).await;
            return Err(format!("连接 SQLite 失败: {}", e));
        }
        Ok(DatabasePoolHandle::Sqlite(handle))
    }

    async fn open_sqlserver(
        config: &ConnectionConfig,
    ) -> Result<(DatabasePoolHandle, Option<SshTunnel>), String> {
        let endpoint = DbEndpoint::open(config).await?;
        let handle = sqlserver::build_sqlserver_pool(&endpoint.host, endpoint.port, config)?;
        sqlserver::test_pool(&handle.pool)
            .await
            .map_err(|e| format!("连接 SQL Server 失败: {}", e))?;
        Ok((DatabasePoolHandle::SqlServer(handle), endpoint.tunnel))
    }

    async fn open_clickhouse(
        config: &ConnectionConfig,
    ) -> Result<(DatabasePoolHandle, Option<SshTunnel>), String> {
        let endpoint = DbEndpoint::open(config).await?;
        let handle = clickhouse::build_clickhouse_client(&endpoint.host, endpoint.port, config)?;
        clickhouse::test_pool(&handle.client)
            .await
            .map_err(|e| format!("连接 ClickHouse 失败: {}", e))?;
        Ok((DatabasePoolHandle::ClickHouse(handle), endpoint.tunnel))
    }

    /// 注册一个已建立好的连接（仅写入 HashMap，调用方只需短暂持锁）。
    pub fn register(&mut self, conn_id: String, active: ActiveConnection) {
        crate::db_ws::db::table_pagination::activate_table_metadata_connection(&conn_id);
        self.connections.insert(conn_id, active);
    }

    /// 用新连接换下同一 ID 的现有连接，返回需要关闭的一方。
    /// 原连接已断开时不注册新连接，避免留下前端不知道的后端连接。
    fn swap(
        &mut self,
        conn_id: &str,
        active: ActiveConnection,
    ) -> (ActiveConnection, Result<(), String>) {
        use crate::db_ws::db::table_pagination::{
            activate_table_metadata_connection, close_table_metadata_connection,
        };
        let Some(current) = self.connections.get_mut(conn_id) else {
            return (active, Err("原连接已断开，请重新连接".to_string()));
        };
        // 先关后开以更换连接代次，旧连接上在途的元数据读取不会写入新连接的缓存。
        close_table_metadata_connection(conn_id);
        activate_table_metadata_connection(conn_id);
        (std::mem::replace(current, active), Ok(()))
    }

    /// 以新配置重建连接并保留连接 ID；建连失败时原连接不受影响。
    pub(crate) async fn reconnect_managed(
        manager: &tokio::sync::Mutex<Self>,
        conn_id: &str,
        config: ConnectionConfig,
    ) -> Result<(), String> {
        let (_, active) = Self::prepare_connection(config).await?;
        let (retired, result) = manager.lock().await.swap(conn_id, active);
        // 关闭会等待在途查询归还连接；切换已经完成，不让调用方等待。
        tokio::spawn(async move {
            if let Err(error) = retired.disconnect().await {
                log::warn!("关闭被替换的数据库连接失败: {error}");
            }
        });
        result
    }

    fn take_for_disconnect(
        &mut self,
        conn_id: &str,
        mode: DisconnectMode,
    ) -> Option<ActiveConnection> {
        if let DisconnectMode::Idle(idle_secs) = mode {
            let active = self.connections.get(conn_id)?;
            if active.last_activity.elapsed().as_secs() < idle_secs {
                return None;
            }
        }
        let active = self.connections.remove(conn_id);
        if active.is_some() {
            crate::db_ws::db::table_pagination::close_table_metadata_connection(conn_id);
        }
        active
    }

    /// 锁内原子取走连接，锁外等待资源关闭；返回是否移除了连接。
    pub(crate) async fn disconnect_managed(
        manager: &tokio::sync::Mutex<Self>,
        conn_id: &str,
        mode: DisconnectMode,
    ) -> Result<bool, String> {
        disconnect_managed_with(manager, conn_id, mode, ActiveConnection::disconnect).await
    }

    /// 非共享管理器的兼容入口；持有全局锁的调用方须使用 `disconnect_managed`。
    /// 若连接已被移除（如空闲超时断开），则静默返回 Ok，保持幂等性。
    pub async fn disconnect(&mut self, conn_id: &str) -> Result<(), String> {
        if let Some(conn) = self.take_for_disconnect(conn_id, DisconnectMode::Normal) {
            conn.disconnect().await?;
        }
        Ok(())
    }

    /// 非共享管理器的兼容入口，尽力关闭连接且忽略关闭错误。
    /// 持有全局锁的调用方须使用 `disconnect_managed`。
    pub async fn force_remove(&mut self, conn_id: &str) -> Result<(), String> {
        if let Some(conn) = self.take_for_disconnect(conn_id, DisconnectMode::Force) {
            close_database(conn.disconnect(), DisconnectMode::Force).await?;
        }
        Ok(())
    }

    /// 探测连接是否仍然可用：尝试获取一个连接并执行 `SELECT 1`。
    ///
    /// - 连接不存在：返回 false（视为不可用）。
    /// - 连接获取或查询失败：返回 false。
    /// - 超时（默认 3 秒）：返回 false。
    ///
    /// 不会自动断开/清理连接，由调用方决定是否后续 `force_remove`。
    pub async fn ping(&self, conn_id: &str) -> bool {
        match self.adapter_for_ping(conn_id) {
            Some(adapter) => adapter.ping().await,
            None => false,
        }
    }

    /// 克隆指定连接的连接池引用（不更新活动时间），供命令层在锁外执行探测。
    /// 连接不存在时返回 None。
    pub fn pool_for_ping(&self, conn_id: &str) -> Option<DatabasePoolHandle> {
        self.connections.get(conn_id).map(|c| c.database.clone())
    }

    /// 同 `pool_for_ping`，返回引擎适配器。
    pub fn adapter_for_ping(&self, conn_id: &str) -> Option<Box<dyn DatabaseAdapter>> {
        self.pool_for_ping(conn_id)
            .map(DatabasePoolHandle::into_adapter)
    }

    /// 活跃连接实际生效的配置。
    pub fn active_config(&self, conn_id: &str) -> Option<&ConnectionConfig> {
        self.connections.get(conn_id).map(|active| &active.config)
    }

    /// 当前是否存在指定 conn_id 的活跃连接
    pub fn has_connection(&self, conn_id: &str) -> bool {
        self.connections.contains_key(conn_id)
    }

    /// 获取引擎适配器并更新最后活动时间。
    pub fn get_adapter_and_touch(
        &mut self,
        conn_id: &str,
    ) -> Result<Box<dyn DatabaseAdapter>, String> {
        let conn = self
            .connections
            .get_mut(conn_id)
            .ok_or_else(|| "连接不存在".to_string())?;
        conn.last_activity = Instant::now();
        Ok(conn.database.clone().into_adapter())
    }

    /// 更新最后活动时间，使执行中的长脚本不被判为空闲；连接已断开时返回 `false`。
    pub fn touch(&mut self, conn_id: &str) -> bool {
        let conn = self.connections.get_mut(conn_id);
        conn.map(|conn| conn.last_activity = Instant::now())
            .is_some()
    }

    /// 同 `get_adapter_and_touch`；若为只读连接则拒绝写类操作，且不更新活动时间。
    pub fn get_adapter_for_write(
        &mut self,
        conn_id: &str,
    ) -> Result<Box<dyn DatabaseAdapter>, String> {
        let conn = self
            .connections
            .get_mut(conn_id)
            .ok_or_else(|| "连接不存在".to_string())?;
        if conn.config.read_only.unwrap_or(false) {
            return Err("当前连接为只读模式，不允许执行写操作".to_string());
        }
        conn.last_activity = Instant::now();
        Ok(conn.database.clone().into_adapter())
    }

    /// 同 `get_adapter_and_touch`，并返回该连接是否启用客户端只读模式；两者取自同一次查找。
    /// 只读连接不会被拒绝，由引擎按语句判断能否执行。
    pub fn get_adapter_touch_and_read_only(
        &mut self,
        conn_id: &str,
    ) -> Result<(Box<dyn DatabaseAdapter>, bool), String> {
        let conn = self
            .connections
            .get_mut(conn_id)
            .ok_or_else(|| "连接不存在".to_string())?;
        conn.last_activity = Instant::now();
        let read_only = conn.config.read_only.unwrap_or(false);
        Ok((conn.database.clone().into_adapter(), read_only))
    }

    /// 非共享管理器的空闲关闭兼容入口；共享调用方须使用 `disconnect_managed`。
    /// 若连接空闲超过 idle_secs 秒则断开，返回 true；否则返回 false
    pub async fn check_idle_and_disconnect(
        &mut self,
        conn_id: &str,
        idle_secs: u64,
    ) -> Result<bool, String> {
        match self.take_for_disconnect(conn_id, DisconnectMode::Idle(idle_secs)) {
            Some(conn) => {
                conn.disconnect().await?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// 测试连接配置是否可用
    pub async fn test_connection(config: &ConnectionConfig) -> Result<u64, String> {
        match config.database_type {
            DatabaseType::MySql => Self::test_mysql_connection(config).await,
            DatabaseType::Postgres => Self::test_postgres_connection(config).await,
            DatabaseType::Sqlite => Self::test_sqlite_connection(config).await,
            DatabaseType::SqlServer => Self::test_sqlserver_connection(config).await,
            DatabaseType::ClickHouse => Self::test_clickhouse_connection(config).await,
        }
    }

    async fn test_mysql_connection(config: &ConnectionConfig) -> Result<u64, String> {
        let start = Instant::now();

        let endpoint = DbEndpoint::open(config).await?;

        let opts = build_opts(&endpoint.host, endpoint.port, config, None)?;
        let pool = Pool::new(opts);

        let mut conn = pool
            .get_conn()
            .await
            .map_err(|e| describe_mysql_connect_error(&e))?;

        // 执行一个简单的查询验证连接
        let _: Vec<String> = conn
            .query("SELECT 1")
            .await
            .map_err(|e| format!("查询测试失败: {}", e))?;

        drop(conn);
        pool.disconnect()
            .await
            .map_err(|e| format!("断开测试连接失败: {}", e))?;

        let latency = start.elapsed().as_millis() as u64;
        Ok(latency)
    }

    async fn test_postgres_connection(config: &ConnectionConfig) -> Result<u64, String> {
        let start = Instant::now();

        let endpoint = DbEndpoint::open(config).await?;
        let handle = postgres::build_postgres_pool(&endpoint.host, endpoint.port, config)?;

        let result = postgres::test_pool(&handle.pool).await;
        handle.pool.close();
        result?;

        Ok(start.elapsed().as_millis() as u64)
    }

    async fn test_sqlite_connection(config: &ConnectionConfig) -> Result<u64, String> {
        if config.ssh.is_some() {
            return Err("SQLite 连接不支持 SSH 隧道".to_string());
        }

        let start = Instant::now();
        let handle = sqlite::build_sqlite_pool(config)?;
        let result = sqlite::test_pool(&handle.pool).await;
        let closed = sqlite::close_pool(&handle.pool).await;
        result?;
        closed?;
        Ok(start.elapsed().as_millis() as u64)
    }

    async fn test_sqlserver_connection(config: &ConnectionConfig) -> Result<u64, String> {
        let start = Instant::now();

        let endpoint = DbEndpoint::open(config).await?;
        let handle = sqlserver::build_sqlserver_pool(&endpoint.host, endpoint.port, config)?;
        sqlserver::test_pool(&handle.pool).await?;

        Ok(start.elapsed().as_millis() as u64)
    }

    async fn test_clickhouse_connection(config: &ConnectionConfig) -> Result<u64, String> {
        let start = Instant::now();

        let endpoint = DbEndpoint::open(config).await?;
        let handle = clickhouse::build_clickhouse_client(&endpoint.host, endpoint.port, config)?;
        clickhouse::test_pool(&handle.client).await?;

        Ok(start.elapsed().as_millis() as u64)
    }

    /// 保存配置可对应多个运行时连接；这里只扫描内存，不发起数据库 I/O。
    pub fn connection_ids_for_saved(&self, saved_id: &str) -> Vec<String> {
        self.connections
            .iter()
            .filter(|(_, connection)| connection.config.id.as_deref() == Some(saved_id))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// 获取所有活跃连接的 ID 列表
    pub fn active_connection_ids(&self) -> Vec<String> {
        self.connections.keys().cloned().collect()
    }
}

/// 从连接池获取连接，遇到 I/O 错误（过期连接）时自动重试一次
pub async fn get_conn_with_retry(pool: &Pool) -> Result<Conn, String> {
    match pool.get_conn().await {
        Ok(conn) => Ok(conn),
        Err(first_err) => {
            let msg = first_err.to_string();
            if msg.contains("connection closed")
                || msg.contains("Input/output error")
                || msg.contains("Broken pipe")
            {
                pool.get_conn()
                    .await
                    .map_err(|e| format!("获取连接失败: {}", e))
            } else {
                Err(format!("获取连接失败: {}", first_err))
            }
        }
    }
}

impl Default for ConnectionManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_ws::models::types::{ConnectionConfig, DatabaseType};

    fn lazy_active(last_activity: Instant) -> ActiveConnection {
        let config = sample_config();
        ActiveConnection {
            // 惰性池不发起网络连接；仅替换关闭边界来确定性模拟慢资源。
            database: DatabasePoolHandle::MySql(Pool::new(Opts::default())),
            ssh_tunnel: None,
            config,
            last_activity,
        }
    }

    #[tokio::test]
    async fn adapter_for_write_respects_read_only_connections() {
        let mut manager = ConnectionManager::new();
        let mut read_only = lazy_active(Instant::now());
        read_only.config.read_only = Some(true);
        manager.register("read-only".into(), read_only);
        manager.register("writable".into(), lazy_active(Instant::now()));

        assert_eq!(
            manager.get_adapter_for_write("read-only").err().as_deref(),
            Some("当前连接为只读模式，不允许执行写操作")
        );
        assert!(manager.get_adapter_and_touch("read-only").is_ok());
        assert!(manager.get_adapter_for_write("writable").is_ok());
        assert_eq!(
            manager.get_adapter_for_write("missing").err().as_deref(),
            Some("连接不存在")
        );
    }

    fn sqlite_config(path: &std::path::Path, read_only: bool) -> ConnectionConfig {
        ConnectionConfig {
            database_type: DatabaseType::Sqlite,
            sqlite_path: Some(path.to_string_lossy().into_owned()),
            read_only: Some(read_only),
            ..sample_config()
        }
    }

    #[tokio::test]
    async fn reconnect_replaces_config_in_place_and_keeps_the_old_connection_on_failure() {
        let path = std::env::temp_dir().join(format!("reconnect-{}.db", uuid::Uuid::new_v4()));
        std::fs::File::create(&path).unwrap();
        let manager = tokio::sync::Mutex::new(ConnectionManager::new());
        let (conn_id, active) = ConnectionManager::prepare_connection(sqlite_config(&path, false))
            .await
            .unwrap();
        manager.lock().await.register(conn_id.clone(), active);

        let invalid = ConnectionConfig {
            ssh: Some(crate::db_ws::models::types::SshConfig {
                host: "jump".into(),
                port: 22,
                username: "u".into(),
                password: None,
                private_key_path: None,
                terminal_ssh_connection_id: None,
            }),
            ..sqlite_config(&path, true)
        };
        assert!(
            ConnectionManager::reconnect_managed(&manager, &conn_id, invalid)
                .await
                .is_err()
        );
        assert!(manager.lock().await.get_adapter_for_write(&conn_id).is_ok());
        assert!(manager.lock().await.ping(&conn_id).await);

        ConnectionManager::reconnect_managed(&manager, &conn_id, sqlite_config(&path, true))
            .await
            .unwrap();
        let mut guard = manager.lock().await;
        assert_eq!(guard.active_connection_ids(), vec![conn_id.clone()]);
        assert_eq!(
            guard.get_adapter_for_write(&conn_id).err().as_deref(),
            Some("当前连接为只读模式，不允许执行写操作")
        );
        assert!(guard.ping(&conn_id).await);
        guard.disconnect(&conn_id).await.unwrap();
        drop(guard);
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn reconnect_does_not_revive_a_connection_closed_meanwhile() {
        let mut manager = ConnectionManager::new();
        let (unused, result) = manager.swap("closed", lazy_active(Instant::now()));
        assert!(result.is_err());
        assert!(!manager.has_connection("closed"));
        unused.disconnect().await.unwrap();
    }

    #[tokio::test]
    async fn metadata_cache_disconnect_invalidates_before_close_without_holding_manager() {
        use crate::db_ws::db::table_pagination::{
            cached_table_metadata, remember_metadata, Engine, PageContext, TableMetadata,
        };
        let ctx = PageContext {
            engine: Engine::MySql,
            connection: uuid::Uuid::new_v4().to_string(),
            database: "app".into(),
            table: "items".into(),
            filter: String::new(),
            sort: vec![],
            page_size: 2,
        };
        let manager = tokio::sync::Mutex::new(ConnectionManager::new());
        manager
            .lock()
            .await
            .register(ctx.connection.clone(), lazy_active(Instant::now()));
        remember_metadata(&ctx, TableMetadata::new(vec![], false));
        let removed = disconnect_managed_with(
            &manager,
            &ctx.connection,
            DisconnectMode::Idle(30),
            |_| async { panic!("尚未空闲不能关闭") },
        )
        .await
        .unwrap();
        assert!(!removed);
        assert!(cached_table_metadata(&ctx).is_some());
        disconnect_managed_with(
            &manager,
            &ctx.connection,
            DisconnectMode::Normal,
            |active| async {
                assert!(manager.try_lock().is_ok());
                assert!(cached_table_metadata(&ctx).is_none());
                active.disconnect().await
            },
        )
        .await
        .unwrap();
    }

    #[test]
    fn metadata_cache_saved_connection_mapping_does_not_include_other_connections() {
        let mut manager = ConnectionManager::new();
        let mut first = lazy_active(Instant::now());
        first.config.id = Some("saved-target".into());
        let mut second = lazy_active(Instant::now());
        second.config.id = Some("saved-source".into());
        manager.register("target-runtime".into(), first);
        manager.register("source-runtime".into(), second);
        assert_eq!(
            manager.connection_ids_for_saved("saved-target"),
            vec!["target-runtime"]
        );
    }

    async fn assert_slow_close_releases_manager(mode: DisconnectMode) {
        let manager = tokio::sync::Mutex::new(ConnectionManager::new());
        manager.lock().await.register(
            "closing".into(),
            lazy_active(Instant::now() - Duration::from_secs(60)),
        );
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
        let close = disconnect_managed_with(&manager, "closing", mode, |active| async move {
            started_tx.send(()).unwrap();
            finish_rx.await.unwrap();
            active.disconnect().await
        });
        let concurrent_access = async {
            started_rx.await.unwrap();
            let access = manager.try_lock();
            assert!(access.is_ok(), "慢关闭期间仍持有全局连接锁");
            let mut guard = access.unwrap();
            assert!(!guard.has_connection("closing"));
            guard.register("other".into(), lazy_active(Instant::now()));
            assert!(guard.get_adapter_and_touch("other").is_ok());
            // 同一 ID 可重新注册；旧资源关闭结束不能删掉新连接。
            guard.register("closing".into(), lazy_active(Instant::now()));
            drop(guard);
            finish_tx.send(()).unwrap();
        };
        let (closed, ()) = tokio::join!(close, concurrent_access);
        assert_eq!(closed, Ok(true));
        assert!(manager.lock().await.has_connection("closing"));
    }

    #[tokio::test]
    async fn normal_slow_close_does_not_block_manager() {
        assert_slow_close_releases_manager(DisconnectMode::Normal).await;
    }

    #[tokio::test]
    async fn force_slow_close_does_not_block_manager() {
        assert_slow_close_releases_manager(DisconnectMode::Force).await;
    }

    #[tokio::test]
    async fn idle_slow_close_does_not_block_manager() {
        assert_slow_close_releases_manager(DisconnectMode::Idle(30)).await;
    }

    #[tokio::test]
    async fn idle_close_rechecks_activity_when_it_acquires_manager() {
        let manager = tokio::sync::Mutex::new(ConnectionManager::new());
        let mut guard = manager.lock().await;
        guard.register(
            "active".into(),
            lazy_active(Instant::now() - Duration::from_secs(60)),
        );
        let close =
            disconnect_managed_with(&manager, "active", DisconnectMode::Idle(30), |_| async {
                panic!("活动连接不应执行关闭")
            });
        tokio::pin!(close);
        assert!(futures_util::poll!(close.as_mut()).is_pending());
        assert!(guard.get_adapter_and_touch("active").is_ok());
        drop(guard);
        assert_eq!(close.await, Ok(false));
        assert!(manager.lock().await.has_connection("active"));
    }

    #[tokio::test]
    async fn managed_close_is_idempotent_for_every_mode() {
        let manager = tokio::sync::Mutex::new(ConnectionManager::new());
        for mode in [
            DisconnectMode::Normal,
            DisconnectMode::Force,
            DisconnectMode::Idle(0),
        ] {
            assert_eq!(
                disconnect_managed_with(&manager, "missing", mode, |_| async {
                    panic!("不存在的连接不应执行关闭")
                })
                .await,
                Ok(false),
            );
        }
    }

    #[tokio::test]
    async fn normal_and_idle_close_wait_for_in_flight_cleanup() {
        async fn close_after_query_finishes(mode: DisconnectMode) {
            let manager = tokio::sync::Mutex::new(ConnectionManager::new());
            manager
                .lock()
                .await
                .register("slow".into(), lazy_active(Instant::now()));
            let result = disconnect_managed_with(&manager, "slow", mode, |active| async move {
                // 超过强制清理的 2 秒上限后归还连接，普通和空闲关闭仍应等待成功。
                tokio::time::sleep(Duration::from_millis(2100)).await;
                active.disconnect().await
            })
            .await;
            assert_eq!(result, Ok(true));
            assert!(!manager.lock().await.has_connection("slow"));
        }
        tokio::join!(
            close_after_query_finishes(DisconnectMode::Normal),
            close_after_query_finishes(DisconnectMode::Idle(0)),
        );
    }

    #[tokio::test]
    async fn sqlite_disconnect_waits_until_every_idle_connection_is_closed() {
        /// 随连接一起销毁：物理关闭开始时发出通知，并停住直到测试放行。
        struct CloseGate {
            closing: tokio::sync::mpsc::UnboundedSender<()>,
            release: std::sync::mpsc::Receiver<()>,
        }
        impl Drop for CloseGate {
            fn drop(&mut self) {
                let _ = self.closing.send(());
                let _ = self.release.recv();
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        drop(rusqlite::Connection::open(&path).unwrap());
        let mut config = sample_config();
        config.database_type = DatabaseType::Sqlite;
        config.sqlite_path = Some(path.to_string_lossy().into_owned());
        let (_, active) = ConnectionManager::prepare_connection(config).await.unwrap();
        let DatabasePoolHandle::Sqlite(handle) = active.database.clone() else {
            panic!("应创建 SQLite 连接池");
        };

        let (closing, mut closing_started) = tokio::sync::mpsc::unbounded_channel();
        let mut releases = Vec::new();
        let borrowed = [
            handle.pool.get().await.unwrap(),
            handle.pool.get().await.unwrap(),
        ];
        for connection in &borrowed {
            let (release, gate) = std::sync::mpsc::channel();
            releases.push(release);
            let gate = CloseGate {
                closing: closing.clone(),
                release: gate,
            };
            connection
                .interact(move |connection| {
                    // SQLite 关闭连接时才销毁自定义函数及其捕获的闸门。
                    connection.create_scalar_function(
                        "close_gate",
                        0,
                        rusqlite::functions::FunctionFlags::SQLITE_UTF8,
                        move |_| {
                            let _ = &gate;
                            Ok(0)
                        },
                    )
                })
                .await
                .unwrap()
                .unwrap();
        }
        drop(borrowed);

        let mut disconnect = std::pin::pin!(active.disconnect());
        for release in releases {
            tokio::select! {
                biased;
                _ = &mut disconnect => panic!("仍有连接未关闭时不能报告断开完成"),
                _ = closing_started.recv() => {}
            }
            release.send(()).unwrap();
        }
        disconnect.await.unwrap();
        // Windows 不允许删除仍被打开的文件。
        std::fs::remove_file(&path).unwrap();
    }

    #[tokio::test]
    async fn managed_force_close_ignores_timeout() {
        let manager = tokio::sync::Mutex::new(ConnectionManager::new());
        manager
            .lock()
            .await
            .register("slow".into(), lazy_active(Instant::now()));
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            disconnect_managed_with(&manager, "slow", DisconnectMode::Force, |_| {
                std::future::pending::<Result<(), String>>()
            }),
        )
        .await;
        assert_eq!(result.unwrap(), Ok(true));
        assert!(!manager.lock().await.has_connection("slow"));
    }

    #[tokio::test]
    async fn managed_close_preserves_normal_and_idle_errors_but_ignores_force_errors() {
        let manager = tokio::sync::Mutex::new(ConnectionManager::new());
        for (mode, expected) in [
            (DisconnectMode::Normal, Err("关闭失败".to_string())),
            (DisconnectMode::Idle(0), Err("关闭失败".to_string())),
            (DisconnectMode::Force, Ok(true)),
        ] {
            manager
                .lock()
                .await
                .register("error".into(), lazy_active(Instant::now()));
            assert_eq!(
                disconnect_managed_with(&manager, "error", mode, |_| async {
                    Err("关闭失败".to_string())
                })
                .await,
                expected
            );
            assert!(!manager.lock().await.has_connection("error"));
        }
    }

    #[tokio::test]
    async fn managed_close_shuts_down_the_detached_pool() {
        let manager = tokio::sync::Mutex::new(ConnectionManager::new());
        for mode in [
            DisconnectMode::Normal,
            DisconnectMode::Force,
            DisconnectMode::Idle(0),
        ] {
            let active = lazy_active(Instant::now());
            let DatabasePoolHandle::MySql(pool) = active.database.clone() else {
                panic!("应为 MySQL 连接");
            };
            manager.lock().await.register("close".into(), active);
            assert_eq!(
                ConnectionManager::disconnect_managed(&manager, "close", mode).await,
                Ok(true)
            );
            // 已关闭的惰性池直接拒绝借用，不会尝试连接服务器。
            assert!(pool.get_conn().await.is_err());
            assert!(!manager.lock().await.has_connection("close"));
        }
    }

    #[tokio::test]
    async fn disconnect_closes_the_tunnel_and_the_pool() {
        let mut active = lazy_active(Instant::now());
        let pool = active.database.clone().into_adapter();
        let tunnel = SshTunnel::listening_only().await;
        let address = ("127.0.0.1", tunnel.local_port());
        assert!(tokio::net::TcpStream::connect(address).await.is_ok());
        active.ssh_tunnel = Some(tunnel);

        active.disconnect().await.unwrap();

        // 监听任务被中止后由运行时异步释放端口。
        let refused = async {
            while tokio::net::TcpStream::connect(address).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), refused)
            .await
            .expect("断开后隧道端口应关闭");
        assert!(!pool.ping().await);
    }

    #[tokio::test]
    async fn direct_endpoint_uses_the_configured_address() {
        let endpoint = DbEndpoint::open(&sample_config()).await.unwrap();
        assert_eq!((endpoint.host.as_str(), endpoint.port), ("h", 3306));
        assert!(endpoint.tunnel.is_none());
    }

    #[tokio::test]
    async fn every_engine_opens_the_tunnel_first_and_sqlite_rejects_it() {
        // 缺少认证方式的 SSH 配置在联网前就会失败，错误原样返回，不带数据库前缀。
        const NO_CREDENTIAL: &str = "未提供 SSH 认证方式 (密码或私钥)";
        for (database_type, expected) in [
            (DatabaseType::MySql, NO_CREDENTIAL),
            (DatabaseType::Postgres, NO_CREDENTIAL),
            (DatabaseType::Sqlite, "SQLite 连接不支持 SSH 隧道"),
            (DatabaseType::SqlServer, NO_CREDENTIAL),
            (DatabaseType::ClickHouse, NO_CREDENTIAL),
        ] {
            let mut config = sample_config();
            config.database_type = database_type;
            config.ssh = Some(crate::db_ws::models::types::SshConfig {
                host: "ssh.example".into(),
                port: 22,
                username: "ops".into(),
                password: None,
                private_key_path: None,
                terminal_ssh_connection_id: None,
            });
            assert_eq!(
                ConnectionManager::test_connection(&config).await,
                Err(expected.to_string())
            );
            assert_eq!(
                ConnectionManager::prepare_connection(config).await.err(),
                Some(expected.to_string())
            );
        }
    }

    #[tokio::test]
    async fn failed_connections_keep_engine_specific_error_prefixes() {
        async fn assert_prefix(database_type: DatabaseType, prefix: &str) {
            let mut config = sample_config();
            config.database_type = database_type;
            // 端口 1 无人监听。
            config.host = "127.0.0.1".into();
            config.port = 1;
            let (tested, prepared) = tokio::join!(
                ConnectionManager::test_connection(&config),
                ConnectionManager::prepare_connection(config.clone()),
            );
            let (tested, prepared) = (tested.unwrap_err(), prepared.err().unwrap());
            assert!(!tested.starts_with(prefix), "{tested}");
            assert!(prepared.starts_with(prefix), "{prepared}");
        }
        tokio::join!(
            assert_prefix(DatabaseType::MySql, "连接 MySQL 失败: "),
            assert_prefix(DatabaseType::Postgres, "连接 PostgreSQL 失败: "),
            assert_prefix(DatabaseType::SqlServer, "连接 SQL Server 失败: "),
            assert_prefix(DatabaseType::ClickHouse, "连接 ClickHouse 失败: "),
        );
    }

    #[test]
    fn test_connection_manager_new() {
        let manager = ConnectionManager::new();
        assert!(manager.active_connection_ids().is_empty());
    }

    #[test]
    fn test_get_adapter_and_touch_not_found() {
        let mut manager = ConnectionManager::new();
        let result = manager.get_adapter_and_touch("nonexistent");
        assert_eq!(result.err().as_deref(), Some("连接不存在"));
    }

    #[tokio::test]
    async fn test_check_idle_disconnect_nonexistent_returns_false() {
        let mut manager = ConnectionManager::new();
        let result = manager
            .check_idle_and_disconnect("nonexistent", 900)
            .await
            .unwrap();
        assert!(!result);
    }

    #[tokio::test]
    async fn test_disconnect_idempotent_when_not_found() {
        let mut manager = ConnectionManager::new();
        // 连接不存在时断开应静默成功（幂等）
        let result = manager.disconnect("nonexistent").await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_force_remove_idempotent_when_not_found() {
        let mut manager = ConnectionManager::new();
        // 不存在的连接强制清理应无副作用地成功，方便前端在错误恢复时无脑调用
        let result = manager.force_remove("nonexistent").await;
        assert!(result.is_ok());
        assert!(!manager.has_connection("nonexistent"));
    }

    #[tokio::test]
    async fn test_ping_nonexistent_returns_false() {
        let manager = ConnectionManager::new();
        // 不存在的连接探测应返回 false（视为不可用），不应 panic
        assert!(!manager.ping("nonexistent").await);
    }

    #[test]
    fn test_has_connection_for_unknown_id() {
        let manager = ConnectionManager::new();
        assert!(!manager.has_connection("nonexistent"));
    }

    fn sample_config() -> ConnectionConfig {
        ConnectionConfig {
            id: None,
            database_type: DatabaseType::MySql,
            name: "t".into(),
            host: "h".into(),
            port: 3306,
            username: "u".into(),
            password: None,
            database: None,
            sqlite_path: None,
            ssh: None,
            ssl_mode: None,
            ssl_ca_path: None,
            ssl_pkcs12_path: None,
            ssl_pkcs12_password: None,
            ssl_tls_hostname: None,
            client_charset: None,
            session_init_commands: None,
            read_only: None,
            skip_dangerous_sql_confirm: None,
            group_id: None,
        }
    }

    #[test]
    fn session_init_default_set_names_utf8mb4() {
        let c = sample_config();
        let v = session_init_from_config(&c);
        assert_eq!(v.first().map(String::as_str), Some("SET NAMES utf8mb4"));
    }

    #[test]
    fn session_init_custom_charset_and_commands() {
        let mut c = sample_config();
        c.client_charset = Some("latin1".into());
        c.session_init_commands = Some(vec!["SET SESSION sql_mode = 'STRICT_TRANS_TABLES'".into()]);
        let v = session_init_from_config(&c);
        assert_eq!(v[0], "SET NAMES latin1");
        assert!(v[1].contains("sql_mode"));
    }

    #[test]
    fn session_init_invalid_charset_falls_back_utf8mb4() {
        let mut c = sample_config();
        c.client_charset = Some("utf8mb4; DROP".into());
        let v = session_init_from_config(&c);
        assert_eq!(v[0], "SET NAMES utf8mb4");
    }

    #[tokio::test]
    #[ignore = "需要 DB_CONNECT_TEST_MYSQL_URL 指向隔离测试数据库"]
    async fn mysql_live_session_init_survives_connection_reuse() {
        let url = std::env::var("DB_CONNECT_TEST_MYSQL_URL").expect("isolated MySQL URL");
        let target = Opts::from_url(&url).unwrap();
        let mut config = sample_config();
        config.username = target.user().unwrap().into();
        config.password = target.pass().map(Into::into);
        config.database = target.db_name().map(Into::into);
        config.session_init_commands = Some(vec![
            "SET SESSION sql_mode = 'ANSI_QUOTES'".into(),
            "SET SESSION collation_connection = 'utf8mb4_bin'".into(),
        ]);
        // 池中始终只保留一条连接，第二次取到的必然是归还后重置过的同一连接。
        let one = PoolOpts::default().with_constraints(PoolConstraints::new(1, 1).unwrap());
        let host = target.ip_or_hostname();
        let pool = Pool::new(build_opts(host, target.tcp_port(), &config, Some(one)).unwrap());

        let mut thread_ids = Vec::new();
        let mut sessions = Vec::new();
        for _ in ["新建", "复用"] {
            let mut conn = pool.get_conn().await.unwrap();
            thread_ids.push(conn.id());
            let session: Option<(String, String, String, String, String, u8)> = conn
                .query_first(
                    "SELECT @@character_set_client, @@character_set_connection, \
                     @@character_set_results, @@collation_connection, @@sql_mode, \
                     CHAR_LENGTH('乙😀')",
                )
                .await
                .unwrap();
            sessions.push(format!("{:?}", session.unwrap()));
        }
        assert_eq!(thread_ids[0], thread_ids[1]);
        let expected = r#"("utf8mb4", "utf8mb4", "utf8mb4", "utf8mb4_bin", "ANSI_QUOTES", 2)"#;
        assert_eq!(sessions, [expected; 2]);
        pool.disconnect().await.unwrap();
    }

    #[test]
    fn ssl_opts_disabled_when_mode_missing() {
        let mut c = sample_config();
        c.ssl_mode = None;
        assert!(ssl_opts_from_config(&c).unwrap().is_none());
    }

    #[test]
    fn ssl_opts_required_returns_some() {
        let mut c = sample_config();
        c.ssl_mode = Some("required".into());
        assert!(ssl_opts_from_config(&c).unwrap().is_some());
    }

    #[test]
    fn ssl_opts_verify_ca_errors_without_ca_path() {
        let mut c = sample_config();
        c.ssl_mode = Some("verify_ca".into());
        c.ssl_ca_path = None;
        assert!(ssl_opts_from_config(&c).is_err());
    }

    #[test]
    fn ssl_opts_unknown_mode_errors() {
        let mut c = sample_config();
        c.ssl_mode = Some("nope".into());
        assert!(ssl_opts_from_config(&c).is_err());
    }
}
