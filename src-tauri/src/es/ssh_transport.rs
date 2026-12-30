#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_lossy_utf8_obeys_output_byte_limit() {
        for (limit, bytes) in [(2, vec![0xff, 0xff]), (3, vec![0xff, 0xe4, 0xb8, 0xad])] {
            let mut output = Output::new(Some(limit));
            output.push(&bytes);
            output.push(b"\n__ESX_STATUS__:200\n");
            let response = output.finish().unwrap();
            assert!(response.body.len() <= limit);
            assert!(response.truncated);
        }
    }

    #[test]
    fn cancelled_checkout_does_not_read_private_key() {
        let config: SshTunnelConfig = serde_json::from_value(serde_json::json!({
            "host":"localhost", "port":22, "username":"test", "authMethod":"privateKey",
            "privateKeyPath":"/nonexistent/esx-private-key", "trustedHostKeySha256":"a"
        }))
        .unwrap();
        let error = SshSessionPool::default()
            .checkout(&config, None, &Arc::new(AtomicBool::new(true)))
            .err()
            .unwrap();
        assert!(error.contains("取消"), "{error}");
    }

    #[test]
    fn oversized_private_key_is_rejected_before_connector() {
        let path =
            std::env::temp_dir().join(format!("esx-review-large-key-{}", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(1024 * 1024 + 1).unwrap();
        let config: SshTunnelConfig = serde_json::from_value(serde_json::json!({
            "host":"localhost", "port":22, "username":"test", "authMethod":"privateKey",
            "privateKeyPath":path.to_str().unwrap(), "trustedHostKeySha256":"a"
        }))
        .unwrap();
        let calls = std::cell::Cell::new(0);
        let pool = SshSessionPool::default();
        let result = pool.checkout_with(
            &config,
            None,
            &Arc::new(AtomicBool::new(false)),
            Instant::now() + TOTAL_TIMEOUT,
            |_| {
                calls.set(calls.get() + 1);
                Ok(Connection::fixture())
            },
            |_| Ok(()),
        );
        std::fs::remove_file(path).unwrap();
        assert!(result.is_err());
        assert_eq!(calls.get(), 0);
    }
    #[test]
    fn preview_preserves_status_and_excludes_trailer() {
        let mut output = Output::new(Some(4));
        for chunk in b"abcdefgh\n__ESX_STATUS__:201\n".chunks(3) {
            output.push(chunk);
        }
        let result = output.finish().unwrap();
        assert_eq!(
            (
                result.status,
                result.total_bytes,
                result.body.as_str(),
                result.truncated
            ),
            (201, 8, "abcd", true)
        );
    }
    #[test]
    fn invalid_trailer_is_rejected() {
        let mut output = Output::new(Some(4));
        output.push(b"abcdef");
        assert!(output.finish().is_err());
    }
}

#[cfg(test)]
use super::SshTunnelConfig;
use super::{SshAuthMethod, SshTarget};
use crate::shared::ssh_transport::{ConnectOptions, Handshake, SshClient};
use parking_lot::Mutex;
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use russh::keys::PublicKey;
use std::{
    collections::HashMap,
    io::Read,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock,
    },
    time::{Duration, Instant},
};
pub type CancellationToken = Arc<AtomicBool>;
pub const TOTAL_TIMEOUT: Duration = Duration::from_secs(75);
const POLL: Duration = Duration::from_millis(20);
const MAX_STDERR_BYTES: usize = 16384;
#[derive(Default)]
struct Requests {
    active: HashMap<String, CancellationToken>,
    early: HashMap<String, Instant>,
}
static REQUESTS: LazyLock<Mutex<Requests>> = LazyLock::new(Default::default);
/// SSH 会话的后台任务与 DNS 解析都运行在此运行时；调用方位于阻塞线程，以 `block_on` 驱动。
pub(crate) static SSH_RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("es-ssh")
        .enable_all()
        .build()
        .expect("无法初始化 SSH 运行时")
});
static DNS_SLOTS: LazyLock<Arc<tokio::sync::Semaphore>> =
    LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(4)));
async fn wait_dns<T>(
    cancel: &CancellationToken,
    deadline: Instant,
    future: impl std::future::Future<Output = T>,
) -> Result<T, String> {
    tokio::pin!(future);
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err("SSH 请求已取消。".into());
        }
        if Instant::now() >= deadline {
            return Err("SSH DNS 解析超时。".into());
        }
        tokio::select! {
            result = &mut future => return Ok(result),
            _ = tokio::time::sleep(POLL.min(deadline.saturating_duration_since(Instant::now()))) => {}
        }
    }
}
async fn resolve_with<T: Send + 'static>(
    slots: Arc<tokio::sync::Semaphore>,
    cancel: &CancellationToken,
    deadline: Instant,
    work: impl std::future::Future<Output = Result<T, String>> + Send + 'static,
) -> Result<T, String> {
    let permit = wait_dns(cancel, deadline, slots.acquire_owned())
        .await?
        .map_err(|e| e.to_string())?;
    check(cancel, deadline)?;
    // 调用者超时只分离等待，许可由实际解析任务持有到 lookup_host 完成。
    let task = tokio::spawn(async move {
        let _permit = permit;
        work.await
    });
    wait_dns(cancel, deadline, task)
        .await?
        .map_err(|e| e.to_string())?
}
static WORK_SLOTS: LazyLock<Arc<tokio::sync::Semaphore>> =
    LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(4)));
pub async fn admit(
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<tokio::sync::OwnedSemaphorePermit, String> {
    admit_with(WORK_SLOTS.clone(), cancel, deadline).await
}
pub async fn await_work<T, E: std::fmt::Display>(
    cancel: &CancellationToken,
    deadline: Instant,
    work: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, String> {
    match tokio::time::timeout(deadline.saturating_duration_since(Instant::now()), work).await {
        Ok(result) => result.map_err(|e| e.to_string()),
        Err(_) => {
            cancel.store(true, Ordering::Release);
            Err("SSH 请求超过总时间限制。".into())
        }
    }
}
async fn admit_with(
    slots: Arc<tokio::sync::Semaphore>,
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<tokio::sync::OwnedSemaphorePermit, String> {
    let wait_until = stage_deadline(Instant::now(), deadline, Duration::from_secs(2));
    let acquire = slots.acquire_owned();
    tokio::pin!(acquire);
    loop {
        check(cancel, wait_until)?;
        tokio::select! {
            permit = &mut acquire => return permit.map_err(|e| e.to_string()),
            _ = tokio::time::sleep(POLL.min(wait_until.saturating_duration_since(Instant::now()))) => {}
        }
    }
}
pub(super) fn stage_deadline(now: Instant, total_deadline: Instant, limit: Duration) -> Instant {
    total_deadline.min(now + limit)
}
fn blocking_timeout(now: Instant, total_deadline: Instant) -> Duration {
    stage_deadline(now, total_deadline, Duration::from_secs(15))
        .saturating_duration_since(now)
        .max(Duration::from_millis(1))
}
pub struct Registration {
    id: Option<String>,
    pub cancel: CancellationToken,
}
impl Registration {
    pub fn new(id: Option<String>) -> Result<Self, String> {
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(id) = &id {
            let mut requests = REQUESTS.lock();
            if requests.active.contains_key(id) {
                return Err("重复的 SSH 请求标识。".into());
            }
            requests
                .early
                .retain(|_, time| time.elapsed() < Duration::from_secs(60));
            if requests.early.remove(id).is_some() {
                cancel.store(true, Ordering::Release);
            }
            requests.active.insert(id.clone(), cancel.clone());
        }
        Ok(Self { id, cancel })
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(id) = &self.id {
            REQUESTS.lock().active.remove(id);
        }
    }
}
pub fn cancel(id: &str) {
    let mut requests = REQUESTS.lock();
    if let Some(token) = requests.active.get(id) {
        token.store(true, Ordering::Release);
    } else {
        requests
            .early
            .retain(|_, time| time.elapsed() < Duration::from_secs(60));
        if requests.early.len() >= 256 {
            if let Some(oldest) = requests
                .early
                .iter()
                .min_by_key(|(_, time)| **time)
                .map(|(id, _)| id.clone())
            {
                requests.early.remove(&oldest);
            }
        }
        requests.early.insert(id.to_string(), Instant::now());
    }
}

fn check(cancel: &CancellationToken, deadline: Instant) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("SSH 请求已取消。".into());
    }
    if Instant::now() >= deadline {
        return Err("SSH 请求超过总时间限制。".into());
    }
    Ok(())
}
/// 在取消或截止时放弃等待；被放弃的 future 随之释放（关闭对应的通道或连接）。
pub(crate) async fn guard<T>(
    cancel: &CancellationToken,
    deadline: Instant,
    future: impl std::future::Future<Output = T>,
) -> Result<T, String> {
    tokio::pin!(future);
    loop {
        check(cancel, deadline)?;
        tokio::select! {
            result = &mut future => return Ok(result),
            _ = tokio::time::sleep(POLL.min(deadline.saturating_duration_since(Instant::now()))) => {}
        }
    }
}
const MAX_PRIVATE_KEY_BYTES: u64 = 1024 * 1024;
/// 手动配置的私钥路径；终端主机的私钥已解析，不再读取文件。
fn manual_key_path(target: SshTarget<'_>) -> Option<&str> {
    match target {
        SshTarget::Manual { config, .. }
            if matches!(config.auth_method, SshAuthMethod::PrivateKey) =>
        {
            Some(config.private_key_path.trim())
        }
        _ => None,
    }
}
fn read_private_key(
    target: SshTarget<'_>,
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<Option<Vec<u8>>, String> {
    check(cancel, deadline)?;
    let Some(path) = manual_key_path(target) else {
        return Ok(None);
    };
    let validate = |metadata: &std::fs::Metadata| {
        if !metadata.is_file() {
            return Err("SSH 私钥必须为普通文件。".to_string());
        }
        if metadata.len() > MAX_PRIVATE_KEY_BYTES {
            return Err("SSH 私钥文件超过 1 MiB 限制。".to_string());
        }
        Ok(())
    };
    validate(&std::fs::metadata(path).map_err(|e| e.to_string())?)?;
    check(cancel, deadline)?;
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    validate(&file.metadata().map_err(|e| e.to_string())?)?;
    let mut bytes = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        check(cancel, deadline)?;
        let size = file.read(&mut chunk).map_err(|e| e.to_string())?;
        if size == 0 {
            break;
        }
        if bytes.len() as u64 + size as u64 > MAX_PRIVATE_KEY_BYTES {
            return Err("SSH 私钥文件超过 1 MiB 限制。".into());
        }
        bytes.extend_from_slice(&chunk[..size]);
    }
    Ok(Some(bytes))
}
/// 已认证的 SSH 会话。认证始终使用 `checkout` 读取的私钥字节快照，
/// 因此按凭据标签复用会话不会跨越私钥轮换。
pub struct Connection {
    client: Option<SshClient>,
    host_key: PublicKey,
}
impl Connection {
    pub(super) fn client(&self) -> Result<&SshClient, String> {
        self.client
            .as_ref()
            .ok_or_else(|| "SSH 会话不可用。".to_string())
    }
    pub fn host_key(&self) -> &PublicKey {
        &self.host_key
    }
    pub fn disconnect(&self) {
        if let Some(client) = self.client.clone() {
            SSH_RUNTIME.block_on(client.disconnect());
        }
    }
    #[cfg(test)]
    fn fixture() -> Self {
        Self {
            client: None,
            host_key: crate::shared::ssh_transport::test_server::random_key()
                .public_key()
                .clone(),
        }
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        // 不能在可能位于运行时内的析构中阻塞；交给后台任务发送 SSH 断开。
        if let Some(client) = self.client.take() {
            SSH_RUNTIME.spawn(async move { client.disconnect().await });
        }
    }
}
fn connect_with_key(
    target: SshTarget<'_>,
    cancel: &CancellationToken,
    deadline: Instant,
    validation: bool,
    private_key: Option<&[u8]>,
) -> Result<Connection, String> {
    target.require_trusted_key(validation)?;
    check(cancel, deadline)?;
    let (host, port) = target.address();
    let host = host.to_owned();
    let addresses = SSH_RUNTIME.block_on(resolve_with(
        DNS_SLOTS.clone(),
        cancel,
        stage_deadline(Instant::now(), deadline, Duration::from_secs(5)),
        async move {
            tokio::net::lookup_host((host.as_str(), port))
                .await
                .map(|addresses| addresses.collect::<Vec<_>>())
                .map_err(|e| e.to_string())
        },
    ))?;
    SSH_RUNTIME.block_on(async {
        let options = ConnectOptions {
            timeout: stage_deadline(Instant::now(), deadline, Duration::from_secs(25))
                .saturating_duration_since(Instant::now()),
            trusted_host_key_algorithms: target.trusted_algorithms(),
            ..ConnectOptions::default()
        };
        let handshake = guard(
            cancel,
            deadline,
            Handshake::connect_addresses(addresses, &options),
        )
        .await?
        .map_err(|error| error.to_string())?;
        let host_key = handshake.server_key().clone();
        let credentials = target
            .verify_host_key(&host_key, validation)
            .and_then(|_| target.credentials(private_key));
        let credentials = match credentials {
            Ok(credentials) => credentials,
            Err(error) => {
                handshake.close().await;
                return Err(error);
            }
        };
        let client = guard(
            cancel,
            deadline,
            handshake.authenticate(
                target.username(),
                &credentials,
                blocking_timeout(Instant::now(), deadline),
            ),
        )
        .await?
        .map_err(|error| error.to_string())?;
        Ok(Connection {
            client: Some(client),
            host_key,
        })
    })
}
struct Idle {
    session: Connection,
    key: String,
    tag: Vec<u8>,
    since: Instant,
}
#[derive(Default)]
struct PoolState {
    total: usize,
    idle: Vec<Idle>,
}
pub struct SshSessionPool {
    state: Mutex<PoolState>,
    hmac_key: hmac::Key,
}
impl Default for SshSessionPool {
    fn default() -> Self {
        let mut secret = [0; 32];
        SystemRandom::new()
            .fill(&mut secret)
            .expect("无法初始化 SSH 会话凭据校验");
        Self {
            state: Mutex::new(PoolState::default()),
            hmac_key: hmac::Key::new(hmac::HMAC_SHA256, &secret),
        }
    }
}
pub static POOL: LazyLock<SshSessionPool> = LazyLock::new(SshSessionPool::default);
/// 使用 `POOL` 的测试依次运行：池容量有限，并行时会挤掉其他测试等待复用的会话。
#[cfg(test)]
pub(super) static POOL_TESTS: parking_lot::ReentrantMutex<()> =
    parking_lot::ReentrantMutex::new(());
/// 会话所属的主机与信任记录。凭据本身由 `tag_for_key` 区分，不写入此处。
fn pool_key(target: SshTarget<'_>) -> Result<String, String> {
    let config = match target {
        SshTarget::Manual { config, .. } => config,
        SshTarget::Terminal { host, known_host } => {
            return Ok(format!(
                "terminal:{:?}",
                (
                    &host.host,
                    host.port,
                    &host.username,
                    known_host.trusted_fingerprints()
                )
            ))
        }
    };
    let version = if let Some(path) = manual_key_path(target) {
        let metadata =
            std::fs::metadata(path).map_err(|e| format!("读取 SSH 私钥版本失败：{e}"))?;
        format!(
            "{}:{:?}",
            metadata.len(),
            metadata.modified().map_err(|e| e.to_string())?
        )
    } else {
        String::new()
    };
    Ok(format!("{config:?}:{version}"))
}
#[cfg(test)]
fn manual_pool_key(config: &SshTunnelConfig) -> String {
    pool_key(SshTarget::Manual {
        config,
        secret: None,
    })
    .unwrap()
}
pub struct SshLease<'a> {
    pool: &'a SshSessionPool,
    session: Option<Connection>,
    key: String,
    tag: Vec<u8>,
    reusable: bool,
}
impl SshLease<'_> {
    pub fn session(&self) -> &Connection {
        self.session.as_ref().unwrap()
    }
    pub fn reuse(&mut self) {
        self.reusable = true;
    }
}
impl Drop for SshLease<'_> {
    fn drop(&mut self) {
        if self.reusable {
            let mut state = self.pool.state.lock();
            state.idle.push(Idle {
                session: self.session.take().unwrap(),
                key: self.key.clone(),
                tag: self.tag.clone(),
                since: Instant::now(),
            });
        } else {
            // 先在锁外释放真实连接，容量不能早于资源归还。
            drop(self.session.take());
            self.pool.state.lock().total -= 1;
        }
    }
}
impl SshSessionPool {
    #[cfg(test)]
    fn credential_tag(
        &self,
        config: &SshTunnelConfig,
        secret: Option<&str>,
    ) -> Result<Vec<u8>, String> {
        let target = SshTarget::Manual { config, secret };
        let private_key = read_private_key(
            target,
            &Arc::new(AtomicBool::new(false)),
            Instant::now() + TOTAL_TIMEOUT,
        )?;
        Ok(self.tag_for_key(target, private_key.as_deref()))
    }
    /// 覆盖全部凭据：任何一项变化后都不会复用以旧凭据认证的会话。
    fn tag_for_key(&self, target: SshTarget<'_>, private_key: Option<&[u8]>) -> Vec<u8> {
        let mut context = hmac::Context::with_key(&self.hmac_key);
        let mut update = |bytes: &[u8]| {
            context.update(&(bytes.len() as u64).to_be_bytes());
            context.update(bytes);
        };
        match target {
            SshTarget::Manual { secret, .. } => {
                update(secret.unwrap_or("").as_bytes());
                update(private_key.unwrap_or_default());
            }
            SshTarget::Terminal { host, .. } => {
                for credential in &host.credentials {
                    update(&credential.identity());
                }
            }
        }
        context.sign().as_ref().to_vec()
    }
    #[cfg(test)]
    pub fn checkout(
        &self,
        config: &SshTunnelConfig,
        secret: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<SshLease<'_>, String> {
        self.checkout_until(
            SshTarget::Manual { config, secret },
            cancel,
            Instant::now() + TOTAL_TIMEOUT,
        )
    }
    pub(super) fn checkout_until(
        &self,
        target: SshTarget<'_>,
        cancel: &CancellationToken,
        deadline: Instant,
    ) -> Result<SshLease<'_>, String> {
        self.checkout_with_policy(
            false,
            target,
            cancel,
            deadline,
            |private_key| connect_with_key(target, cancel, deadline, false, private_key),
            |session| target.verify_host_key(session.host_key(), false),
        )
    }
    pub(super) fn validation_until(
        &self,
        target: SshTarget<'_>,
        cancel: &CancellationToken,
        deadline: Instant,
    ) -> Result<SshLease<'_>, String> {
        self.checkout_with_policy(
            true,
            target,
            cancel,
            deadline,
            |private_key| connect_with_key(target, cancel, deadline, true, private_key),
            |session| target.verify_host_key(session.host_key(), true),
        )
    }
    #[cfg(test)]
    fn checkout_with(
        &self,
        config: &SshTunnelConfig,
        secret: Option<&str>,
        cancel: &CancellationToken,
        deadline: Instant,
        connector: impl FnMut(Option<&[u8]>) -> Result<Connection, String>,
        verifier: impl Fn(&Connection) -> Result<(), String>,
    ) -> Result<SshLease<'_>, String> {
        self.checkout_with_policy(
            false,
            SshTarget::Manual { config, secret },
            cancel,
            deadline,
            connector,
            verifier,
        )
    }
    fn checkout_with_policy(
        &self,
        allow_first_use: bool,
        target: SshTarget<'_>,
        cancel: &CancellationToken,
        deadline: Instant,
        mut connector: impl FnMut(Option<&[u8]>) -> Result<Connection, String>,
        verifier: impl Fn(&Connection) -> Result<(), String>,
    ) -> Result<SshLease<'_>, String> {
        target.require_trusted_key(allow_first_use)?;
        check(cancel, deadline)?;
        let private_key = read_private_key(target, cancel, deadline)?;
        let key = pool_key(target)?;
        let tag = self.tag_for_key(target, private_key.as_deref());
        let wait_until = stage_deadline(Instant::now(), deadline, Duration::from_secs(2));
        loop {
            check(cancel, wait_until)?;
            let mut state = self.state.lock();
            let mut expired = Vec::new();
            let mut index = 0;
            while index < state.idle.len() {
                if state.idle[index].since.elapsed() >= Duration::from_secs(60) {
                    expired.push(state.idle.swap_remove(index));
                } else {
                    index += 1;
                }
            }
            if !expired.is_empty() {
                let count = expired.len();
                drop(state);
                drop(expired);
                self.state.lock().total -= count;
                continue;
            }
            if let Some(index) = state
                .idle
                .iter()
                .position(|entry| entry.key == key && entry.tag == tag)
            {
                let idle = state.idle.swap_remove(index);
                drop(state);
                let lease = SshLease {
                    pool: self,
                    session: Some(idle.session),
                    key,
                    tag,
                    reusable: false,
                };
                verifier(lease.session())?;
                return Ok(lease);
            }
            if state.total == 4 && !state.idle.is_empty() {
                let evicted = state.idle.pop();
                drop(state);
                drop(evicted);
                self.state.lock().total -= 1;
                continue;
            }
            if state.total < 4 {
                state.total += 1;
                drop(state);
                let mut lease = SshLease {
                    pool: self,
                    session: None,
                    key,
                    tag,
                    reusable: false,
                };
                lease.session = Some(connector(private_key.as_deref())?);
                return Ok(lease);
            }
            drop(state);
            std::thread::sleep(POLL);
        }
    }
}
#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub body: String,
    pub total_bytes: u64,
    pub truncated: bool,
    pub stderr: String,
}
#[derive(Debug)]
struct Output {
    prefix: Vec<u8>,
    tail: Vec<u8>,
    total: u64,
    limit: Option<usize>,
}
impl Output {
    fn new(limit: Option<usize>) -> Self {
        Self {
            prefix: Vec::new(),
            tail: Vec::new(),
            total: 0,
            limit,
        }
    }
    fn push(&mut self, bytes: &[u8]) {
        self.total = self.total.saturating_add(bytes.len() as u64);
        let retain = self
            .limit
            .map(|max| max.saturating_sub(self.prefix.len()).min(bytes.len()))
            .unwrap_or(bytes.len());
        self.prefix.extend_from_slice(&bytes[..retain]);
        if bytes.len() >= 64 {
            self.tail.clear();
            self.tail.extend_from_slice(&bytes[bytes.len() - 64..]);
        } else {
            self.tail.extend_from_slice(bytes);
            if self.tail.len() > 64 {
                self.tail.drain(..self.tail.len() - 64);
            }
        }
    }
    fn finish(mut self) -> Result<Response, String> {
        let marker = b"\n__ESX_STATUS__:";
        let offset = self
            .tail
            .windows(marker.len())
            .rposition(|window| window == marker)
            .ok_or_else(|| "远程 curl 缺少 HTTP 状态尾标记。".to_string())?;
        let suffix = &self.tail[offset + marker.len()..];
        if suffix.len() != 4 || suffix[3] != b'\n' {
            return Err("远程 curl 状态尾标记无效。".into());
        }
        let status = std::str::from_utf8(&suffix[..3])
            .map_err(|e| e.to_string())?
            .parse::<u16>()
            .map_err(|e| e.to_string())?;
        if !(100..=599).contains(&status) {
            return Err("远程 curl 未返回有效 HTTP 状态。".into());
        }
        let total_bytes = self.total - (self.tail.len() - offset) as u64;
        if total_bytes > 9_007_199_254_740_991 {
            return Err("SSH 响应字节数超过 JavaScript 安全整数范围。".into());
        }
        self.prefix
            .truncate(total_bytes.min(self.prefix.len() as u64) as usize);
        let mut truncated = (self.prefix.len() as u64) < total_bytes;
        if truncated {
            let mut offset = 0;
            while let Err(error) = std::str::from_utf8(&self.prefix[offset..]) {
                offset += error.valid_up_to();
                match error.error_len() {
                    Some(length) => offset += length,
                    None => {
                        self.prefix.truncate(offset);
                        break;
                    }
                }
            }
        }
        let mut body = String::from_utf8_lossy(&self.prefix).into_owned();
        if let Some(limit) = self.limit {
            if body.len() > limit {
                let mut end = limit;
                while !body.is_char_boundary(end) {
                    end -= 1;
                }
                body.truncate(end);
                truncated = true;
            }
        }
        Ok(Response {
            status,
            body,
            total_bytes,
            truncated,
            stderr: String::new(),
        })
    }
}
/// 远程命令的输出事件。
enum ExecEvent {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Exit(u32),
    /// 服务端拒绝执行命令。
    Rejected,
}

/// exec 通道的最小抽象，便于在测试中模拟失败与取消。
trait ExecChannel {
    async fn exec(&mut self, command: &str) -> Result<(), String>;
    async fn write_input(&mut self, bytes: &[u8]) -> Result<(), String>;
    async fn send_eof(&mut self) -> Result<(), String>;
    /// `None` 表示通道已关闭。
    async fn next_event(&mut self) -> Option<ExecEvent>;
}

struct RusshExec(russh::Channel<russh::client::Msg>);

impl ExecChannel for RusshExec {
    async fn exec(&mut self, command: &str) -> Result<(), String> {
        self.0.exec(true, command).await.map_err(|e| e.to_string())
    }
    async fn write_input(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.0.data(bytes).await.map_err(|e| e.to_string())
    }
    async fn send_eof(&mut self) -> Result<(), String> {
        self.0.eof().await.map_err(|e| e.to_string())
    }
    async fn next_event(&mut self) -> Option<ExecEvent> {
        loop {
            match self.0.wait().await? {
                russh::ChannelMsg::Data { data } => return Some(ExecEvent::Stdout(data.to_vec())),
                russh::ChannelMsg::ExtendedData { data, ext: 1 } => {
                    return Some(ExecEvent::Stderr(data.to_vec()))
                }
                russh::ChannelMsg::ExitStatus { exit_status } => {
                    return Some(ExecEvent::Exit(exit_status))
                }
                russh::ChannelMsg::Failure => return Some(ExecEvent::Rejected),
                russh::ChannelMsg::Close => return None,
                _ => {}
            }
        }
    }
}

pub fn execute(
    session: &Connection,
    command: &str,
    script: &str,
    limit: Option<usize>,
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<Response, String> {
    let client = session.client()?.clone();
    // 失败的会话不会被 lease 回收，随 Connection 释放而断开。
    SSH_RUNTIME.block_on(async {
        let channel = guard(cancel, deadline, client.open_session())
            .await?
            .map_err(|e| e.to_string())?;
        execute_channel(
            &mut RusshExec(channel),
            command,
            script,
            limit,
            cancel,
            deadline,
        )
        .await
    })
}

/// 每个请求只执行一次远程命令：任何失败或取消都直接返回错误，绝不重放写请求。
async fn execute_channel(
    channel: &mut impl ExecChannel,
    command: &str,
    script: &str,
    limit: Option<usize>,
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<Response, String> {
    guard(cancel, deadline, channel.exec(command)).await??;
    guard(cancel, deadline, channel.write_input(script.as_bytes())).await??;
    guard(cancel, deadline, channel.send_eof()).await??;
    let mut output = Output::new(limit);
    let mut stderr = Vec::new();
    let mut exit_status = None;
    while let Some(event) = guard(cancel, deadline, channel.next_event()).await? {
        match event {
            ExecEvent::Stdout(bytes) => output.push(&bytes),
            ExecEvent::Stderr(bytes) => {
                let retain = MAX_STDERR_BYTES
                    .saturating_sub(stderr.len())
                    .min(bytes.len());
                stderr.extend_from_slice(&bytes[..retain]);
            }
            ExecEvent::Exit(status) => exit_status = Some(status),
            ExecEvent::Rejected => return Err("SSH 服务端拒绝执行远程命令。".into()),
        }
    }
    let stderr = String::from_utf8_lossy(&stderr).into_owned();
    // 未收到退出状态时由状态尾标记判断请求是否完整，与此前 libssh2 的默认值一致。
    if exit_status.is_some_and(|status| status != 0) {
        return Err(format!("远程 curl 执行失败：{stderr}"));
    }
    let mut response = output.finish()?;
    response.stderr = stderr;
    Ok(response)
}

#[cfg(test)]
mod pool_tests {
    use super::*;
    fn config() -> SshTunnelConfig {
        serde_json::from_value(serde_json::json!({"host":"127.0.0.1", "port":1, "username":"test", "authMethod":"password", "privateKeyPath":"", "hostKeyPolicy":"strict", "trustedHostKeySha256":"test"})).unwrap()
    }
    #[test]
    fn full_pool_wait_is_cancellable_without_creating_connection() {
        let pool = Arc::new(SshSessionPool::default());
        pool.state.lock().total = 4;
        let token = Arc::new(AtomicBool::new(false));
        let token2 = token.clone();
        let pool2 = pool.clone();
        let worker = std::thread::spawn(move || {
            pool2
                .checkout(&config(), Some("secret"), &token2)
                .err()
                .unwrap()
        });
        std::thread::sleep(Duration::from_millis(30));
        token.store(true, Ordering::Release);
        let started = Instant::now();
        assert!(worker.join().unwrap().contains("取消"));
        assert!(started.elapsed() < Duration::from_millis(250));
        assert_eq!(pool.state.lock().total, 4);
    }
    #[test]
    fn failed_connection_releases_reservation() {
        let pool = SshSessionPool::default();
        let token = Arc::new(AtomicBool::new(false));
        assert!(pool.checkout(&config(), Some("secret"), &token).is_err());
        assert_eq!(pool.state.lock().total, 0);
    }
    #[test]
    fn expired_idle_session_is_discarded_before_connection() {
        let pool = SshSessionPool::default();
        let config = config();
        {
            let mut state = pool.state.lock();
            state.total = 1;
            state.idle.push(Idle {
                session: Connection::fixture(),
                key: manual_pool_key(&config),
                tag: hmac::sign(&pool.hmac_key, b"secret").as_ref().to_vec(),
                since: Instant::now() - Duration::from_secs(61),
            });
        }
        assert!(pool
            .checkout(&config, Some("secret"), &Arc::new(AtomicBool::new(false)))
            .is_err());
        assert_eq!(pool.state.lock().total, 0);
    }
    #[test]
    fn process_keys_produce_different_credential_tags() {
        let a = SshSessionPool::default();
        let b = SshSessionPool::default();
        assert_ne!(
            hmac::sign(&a.hmac_key, b"secret").as_ref(),
            hmac::sign(&b.hmac_key, b"secret").as_ref()
        );
        assert_ne!(
            hmac::sign(&a.hmac_key, b"secret").as_ref(),
            hmac::sign(&a.hmac_key, b"other").as_ref()
        );
    }
}

#[cfg(test)]
mod isolation_tests {
    use super::*;
    #[test]
    fn config_pin_and_private_key_version_change_identity() {
        let path = std::env::temp_dir().join(format!("esx-key-version-{}", std::process::id()));
        std::fs::write(&path, b"placeholder").unwrap();
        let mut config: SshTunnelConfig = serde_json::from_value(serde_json::json!({"host":"localhost", "port":22, "username":"test", "authMethod":"privateKey", "privateKeyPath":path.to_str().unwrap(), "hostKeyPolicy":"strict", "trustedHostKeySha256":"a"})).unwrap();
        let first = manual_pool_key(&config);
        config.trusted_host_key_sha256 = Some("b".into());
        assert_ne!(first, manual_pool_key(&config));
        config.trusted_host_key_sha256 = Some("a".into());
        config.port = 2222;
        assert_ne!(first, manual_pool_key(&config));
        config.port = 22;
        std::fs::write(&path, b"new-placeholder-key").unwrap();
        assert_ne!(first, manual_pool_key(&config));
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn full_pool_expires_wait_after_two_seconds() {
        let pool = SshSessionPool::default();
        pool.state.lock().total = 4;
        let config: SshTunnelConfig=serde_json::from_value(serde_json::json!({"host":"localhost", "port":22,"username":"test","authMethod":"password","privateKeyPath":"","hostKeyPolicy":"strict","trustedHostKeySha256":"a"})).unwrap();
        let started = Instant::now();
        assert!(pool
            .checkout(&config, None, &Arc::new(AtomicBool::new(false)))
            .is_err());
        assert!(started.elapsed() >= Duration::from_secs(2));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(pool.state.lock().total, 4);
    }
}

#[cfg(test)]
mod race_tests {
    use super::*;
    #[test]
    fn cancel_before_registration_still_cancels_operation() {
        cancel("ssh-early-cancel-test");
        let request = Registration::new(Some("ssh-early-cancel-test".into())).unwrap();
        assert!(check(&request.cancel, Instant::now() + TOTAL_TIMEOUT).is_err());
    }
    #[test]
    fn dns_timeout_does_not_wait_for_blocking_resolver_drop() {
        let started = Instant::now();
        let result = SSH_RUNTIME.block_on(async {
            tokio::time::timeout(
                Duration::from_millis(10),
                tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(300))),
            )
            .await
        });
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_millis(200));
    }
    #[test]
    fn oversized_byte_count_is_rejected() {
        let mut output = Output::new(Some(0));
        output.push(b"\n__ESX_STATUS__:200\n");
        output.total += 9_007_199_254_740_992;
        assert!(output.finish().is_err());
    }
}

#[cfg(test)]
mod reuse_tests {
    use super::*;
    use std::cell::Cell;
    #[test]
    fn pool_reuses_session_and_isolates_credentials_and_configuration() {
        let pool = SshSessionPool::default();
        let connections = Cell::new(0);
        let verifications = Cell::new(0);
        let token = Arc::new(AtomicBool::new(false));
        let mut config: SshTunnelConfig=serde_json::from_value(serde_json::json!({"host":"localhost","port":22,"username":"test","authMethod":"password","privateKeyPath":"","hostKeyPolicy":"strict","trustedHostKeySha256":"a"})).unwrap();
        let connector = |_: Option<&[u8]>| {
            connections.set(connections.get() + 1);
            Ok(Connection::fixture())
        };
        let verify = |_: &Connection| {
            verifications.set(verifications.get() + 1);
            Ok(())
        };
        for _ in 0..3 {
            let mut lease = pool
                .checkout_with(
                    &config,
                    Some("one"),
                    &token,
                    Instant::now() + TOTAL_TIMEOUT,
                    &connector,
                    verify,
                )
                .unwrap();
            lease.reuse();
        }
        assert_eq!(connections.get(), 1);
        assert_eq!(verifications.get(), 2);
        {
            let mut lease = pool
                .checkout_with(
                    &config,
                    Some("two"),
                    &token,
                    Instant::now() + TOTAL_TIMEOUT,
                    &connector,
                    verify,
                )
                .unwrap();
            lease.reuse();
        }
        assert_eq!(connections.get(), 2);
        config.trusted_host_key_sha256 = Some("b".into());
        {
            let mut lease = pool
                .checkout_with(
                    &config,
                    Some("two"),
                    &token,
                    Instant::now() + TOTAL_TIMEOUT,
                    &connector,
                    verify,
                )
                .unwrap();
            lease.reuse();
        }
        assert_eq!(connections.get(), 3);
        config.port = 2222;
        {
            let mut lease = pool
                .checkout_with(
                    &config,
                    Some("two"),
                    &token,
                    Instant::now() + TOTAL_TIMEOUT,
                    &connector,
                    verify,
                )
                .unwrap();
            lease.reuse();
        }
        assert_eq!(connections.get(), 4);
        assert_eq!(pool.state.lock().total, 4);
    }
    #[test]
    fn changed_private_key_contents_change_tag_even_at_same_size() {
        let pool = SshSessionPool::default();
        let path = std::env::temp_dir().join(format!("esx-key-tag-{}", std::process::id()));
        let config: SshTunnelConfig=serde_json::from_value(serde_json::json!({"host":"localhost","port":22,"username":"test","authMethod":"privateKey","privateKeyPath":path.to_str().unwrap(),"hostKeyPolicy":"strict","trustedHostKeySha256":"a"})).unwrap();
        std::fs::write(&path, b"fixture-a").unwrap();
        let first = pool.credential_tag(&config, None).unwrap();
        std::fs::write(&path, b"fixture-b").unwrap();
        assert_ne!(first, pool.credential_tag(&config, None).unwrap());
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn reused_session_verification_failure_discards_without_reconnect() {
        let pool = SshSessionPool::default();
        let token = Arc::new(AtomicBool::new(false));
        let calls = Cell::new(0);
        let config: SshTunnelConfig=serde_json::from_value(serde_json::json!({"host":"localhost","port":22,"username":"test","authMethod":"password","privateKeyPath":"","hostKeyPolicy":"strict","trustedHostKeySha256":"a"})).unwrap();
        let connector = |_: Option<&[u8]>| {
            calls.set(calls.get() + 1);
            Ok(Connection::fixture())
        };
        {
            let mut lease = pool
                .checkout_with(
                    &config,
                    None,
                    &token,
                    Instant::now() + TOTAL_TIMEOUT,
                    &connector,
                    |_| Ok(()),
                )
                .unwrap();
            lease.reuse();
        }
        assert!(pool
            .checkout_with(
                &config,
                None,
                &token,
                Instant::now() + TOTAL_TIMEOUT,
                &connector,
                |_| Err("changed key".into())
            )
            .is_err());
        assert_eq!(calls.get(), 1);
        assert_eq!(pool.state.lock().total, 0);
    }
}

#[cfg(test)]
mod resource_review_tests {
    use super::*;
    #[test]
    fn total_deadline_includes_queued_blocking_work() {
        SSH_RUNTIME.block_on(async {
            let cancel = Arc::new(AtomicBool::new(false));
            let started = Instant::now();
            let result = await_work(
                &cancel,
                started + Duration::from_millis(25),
                std::future::pending::<Result<(), String>>(),
            )
            .await;
            assert!(result.unwrap_err().contains("总时间"));
            assert!(cancel.load(Ordering::Acquire));
            assert!(started.elapsed() < Duration::from_millis(250));
        });
    }
    #[test]
    fn stage_budgets_shrink_with_total_deadline() {
        let start = Instant::now();
        let total = start + Duration::from_secs(75);
        for (elapsed, expected) in [(0, [5, 10, 15]), (68, [5, 7, 7]), (73, [2, 2, 2])] {
            let now = start + Duration::from_secs(elapsed);
            for (index, limit) in [5, 10, 15].into_iter().enumerate() {
                assert_eq!(
                    stage_deadline(now, total, Duration::from_secs(limit)).duration_since(now),
                    Duration::from_secs(expected[index])
                );
            }
            assert_eq!(
                blocking_timeout(now, total),
                Duration::from_secs(expected[2])
            );
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        assert!(check(&cancelled, start - Duration::from_secs(1)).is_err());
    }

    #[test]
    fn admission_wait_is_bounded_and_cancel_does_not_release_active_work() {
        SSH_RUNTIME.block_on(async {
            let slots = Arc::new(tokio::sync::Semaphore::new(4));
            let token = Arc::new(AtomicBool::new(false));
            let mut permits = Vec::new();
            for _ in 0..4 {
                permits.push(
                    admit_with(slots.clone(), &token, Instant::now() + TOTAL_TIMEOUT)
                        .await
                        .unwrap(),
                );
            }
            let started = Instant::now();
            assert!(admit_with(
                slots.clone(),
                &token,
                Instant::now() + Duration::from_millis(30)
            )
            .await
            .is_err());
            assert!(started.elapsed() < Duration::from_millis(250));
            let abort = token.clone();
            let cancel = async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                abort.store(true, Ordering::Release);
            };
            let wait = admit_with(slots.clone(), &token, Instant::now() + TOTAL_TIMEOUT);
            let (result, _) = tokio::join!(wait, cancel);
            assert!(result.unwrap_err().contains("取消"));
            assert_eq!(slots.available_permits(), 0);
            drop(permits);
            assert_eq!(slots.available_permits(), 4);
        });
    }

    #[test]
    fn validation_obeys_same_four_session_capacity() {
        let pool = SshSessionPool::default();
        pool.state.lock().total = 4;
        let config: SshTunnelConfig = serde_json::from_value(serde_json::json!({
            "host":"localhost", "port":22, "username":"test", "authMethod":"password",
            "privateKeyPath":"", "hostKeyPolicy":"trustOnFirstUse"
        }))
        .unwrap();
        let calls = std::cell::Cell::new(0);
        let result = pool.checkout_with_policy(
            true,
            SshTarget::Manual {
                config: &config,
                secret: None,
            },
            &Arc::new(AtomicBool::new(false)),
            Instant::now() + Duration::from_millis(25),
            |_| {
                calls.set(calls.get() + 1);
                Ok(Connection::fixture())
            },
            |_| Ok(()),
        );
        assert!(result.is_err());
        assert_eq!(calls.get(), 0);
        assert_eq!(pool.state.lock().total, 4);
    }
    #[test]
    fn dns_timeout_keeps_capacity_until_real_lookup_finishes() {
        SSH_RUNTIME.block_on(async {
            let slots = Arc::new(tokio::sync::Semaphore::new(4));
            let release = Arc::new(tokio::sync::Notify::new());
            let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let token = Arc::new(AtomicBool::new(false));
            for _ in 0..4 {
                let release = release.clone();
                let started = started.clone();
                let result = resolve_with(
                    slots.clone(),
                    &token,
                    Instant::now() + Duration::from_millis(25),
                    async move {
                        started.fetch_add(1, Ordering::SeqCst);
                        release.notified().await;
                        Ok(())
                    },
                )
                .await;
                assert!(result.is_err());
            }
            assert_eq!(started.load(Ordering::SeqCst), 4);
            let extra = started.clone();
            let result = resolve_with(
                slots.clone(),
                &token,
                Instant::now() + Duration::from_millis(25),
                async move {
                    extra.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                },
            )
            .await;
            release.notify_waiters();
            assert!(result.is_err(), "第五个实际 DNS 工作不能启动");
            assert_eq!(started.load(Ordering::SeqCst), 4);
            tokio::time::timeout(Duration::from_secs(1), async {
                loop {
                    if slots.available_permits() == 4 {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        });
    }
    #[test]
    fn dns_cancellation_releases_caller_without_releasing_real_work_slot() {
        SSH_RUNTIME.block_on(async {
            let slots = Arc::new(tokio::sync::Semaphore::new(4));
            let token = Arc::new(AtomicBool::new(false));
            let trigger = token.clone();
            let release = Arc::new(tokio::sync::Notify::new());
            let release_work = release.clone();
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let caller = resolve_with(
                slots.clone(),
                &token,
                Instant::now() + Duration::from_secs(1),
                async move {
                    let _ = started_tx.send(());
                    release_work.notified().await;
                    Ok(())
                },
            );
            tokio::pin!(caller);
            let abort = async {
                started_rx.await.unwrap();
                trigger.store(true, Ordering::Release);
            };
            let started = Instant::now();
            let (result, _) = tokio::join!(caller, abort);
            let available = slots.available_permits();
            release.notify_waiters();
            assert!(result.unwrap_err().contains("取消"));
            assert!(started.elapsed() < Duration::from_millis(250));
            assert_eq!(available, 3);
        });
    }
    #[cfg(unix)]
    #[test]
    fn special_private_key_is_rejected() {
        let config: SshTunnelConfig = serde_json::from_value(serde_json::json!({
            "host":"localhost", "port":22, "username":"test", "authMethod":"privateKey",
            "privateKeyPath":"/dev/zero", "trustedHostKeySha256":"a"
        }))
        .unwrap();
        let result = read_private_key(
            SshTarget::Manual {
                config: &config,
                secret: None,
            },
            &Arc::new(AtomicBool::new(false)),
            Instant::now() + TOTAL_TIMEOUT,
        );
        assert!(result.unwrap_err().contains("普通文件"));
    }
}

#[cfg(test)]
mod execution_review_tests {
    use super::*;
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Failure {
        Rejected,
        Disconnected,
        Cancelled,
        None,
    }
    struct ScriptChannel {
        failure: Failure,
        cancel: CancellationToken,
        exec_calls: usize,
        input: Vec<u8>,
        events: std::collections::VecDeque<ExecEvent>,
    }
    impl ScriptChannel {
        fn new(failure: Failure, cancel: CancellationToken, events: Vec<ExecEvent>) -> Self {
            Self {
                failure,
                cancel,
                exec_calls: 0,
                input: vec![],
                events: events.into(),
            }
        }
    }
    impl ExecChannel for ScriptChannel {
        async fn exec(&mut self, command: &str) -> Result<(), String> {
            assert_eq!(command, "sh -s");
            self.exec_calls += 1;
            Ok(())
        }
        async fn write_input(&mut self, bytes: &[u8]) -> Result<(), String> {
            self.input.extend_from_slice(bytes);
            Ok(())
        }
        async fn send_eof(&mut self) -> Result<(), String> {
            Ok(())
        }
        async fn next_event(&mut self) -> Option<ExecEvent> {
            match self.failure {
                Failure::Rejected => Some(ExecEvent::Rejected),
                Failure::Disconnected => None,
                Failure::Cancelled => {
                    self.cancel.store(true, Ordering::Release);
                    std::future::pending().await
                }
                Failure::None => self.events.pop_front(),
            }
        }
    }
    fn script(method: &str) -> String {
        let payload: crate::es::ManualSshRequest = serde_json::from_value(serde_json::json!({
            "baseUrl":"https://example.invalid", "url":"https://example.invalid/index/_doc/1",
            "method":method, "username":"fixture", "password":"", "bodyText":"{}", "insecureTls":false,
            "sshTunnel":{"host":"localhost","port":22,"username":"fixture","authMethod":"password","privateKeyPath":""}
        })).unwrap();
        crate::es::build_remote_curl_script(&payload.request)
    }
    fn run(channel: &mut ScriptChannel, method: &str) -> Result<Response, String> {
        let cancel = channel.cancel.clone();
        SSH_RUNTIME.block_on(execute_channel(
            channel,
            "sh -s",
            &script(method),
            Some(32),
            &cancel,
            Instant::now() + TOTAL_TIMEOUT,
        ))
    }
    #[test]
    fn write_requests_never_replay_after_channel_failure_or_cancellation() {
        for method in ["POST", "PUT", "PATCH", "DELETE"] {
            for failure in [Failure::Rejected, Failure::Disconnected, Failure::Cancelled] {
                let mut channel =
                    ScriptChannel::new(failure, Arc::new(AtomicBool::new(false)), vec![]);
                let result = run(&mut channel, method);
                assert!(result.is_err(), "{method} {failure:?}");
                assert_eq!(channel.exec_calls, 1, "{method} {failure:?}");
                let input = std::str::from_utf8(&channel.input).unwrap();
                assert!(input.contains(&format!("request = \"{method}\"")));
                assert!(input.ends_with("curl --config \"$config_file\"\n"));
            }
        }
    }
    #[test]
    fn successful_request_runs_once_and_collects_interleaved_output() {
        let mut events = vec![ExecEvent::Stdout(b"ok".to_vec())];
        events.extend((0..8).map(|_| ExecEvent::Stderr(vec![b'x'; 8192])));
        events.push(ExecEvent::Stdout(b"\n__ESX_STATUS__:200\n".to_vec()));
        events.push(ExecEvent::Exit(0));
        let mut channel =
            ScriptChannel::new(Failure::None, Arc::new(AtomicBool::new(false)), events);
        let response = run(&mut channel, "POST").unwrap();
        assert_eq!(response.body, "ok");
        assert_eq!(response.status, 200);
        assert_eq!(response.stderr.len(), MAX_STDERR_BYTES);
        assert_eq!(channel.exec_calls, 1);
        assert_eq!(channel.input, script("POST").as_bytes());
    }
    #[test]
    fn non_zero_exit_status_reports_remote_stderr() {
        let events = vec![
            ExecEvent::Stderr(b"curl: (7) Failed to connect".to_vec()),
            ExecEvent::Exit(7),
        ];
        let mut channel =
            ScriptChannel::new(Failure::None, Arc::new(AtomicBool::new(false)), events);
        let error = run(&mut channel, "GET").unwrap_err();
        assert!(error.contains("Failed to connect"), "{error}");
    }
    #[test]
    fn cancellation_stops_waiting_for_remote_output() {
        let mut channel =
            ScriptChannel::new(Failure::Cancelled, Arc::new(AtomicBool::new(false)), vec![]);
        let started = Instant::now();
        let error = run(&mut channel, "GET").unwrap_err();
        assert!(error.contains("取消"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(1));
    }
    #[test]
    fn deadline_prevents_remote_operation() {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut channel = ScriptChannel::new(Failure::None, cancel.clone(), vec![]);
        let result = SSH_RUNTIME.block_on(execute_channel(
            &mut channel,
            "sh -s",
            "",
            None,
            &cancel,
            Instant::now(),
        ));
        assert!(result.is_err());
        assert_eq!(channel.exec_calls, 0);
    }
}
