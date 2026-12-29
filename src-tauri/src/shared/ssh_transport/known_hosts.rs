//! OpenSSH 格式 known_hosts 的唯一解析、校验、追加与清除实现。
//!
//! 四个工作台复用终端主机时都经过这里，保证同一台主机得到相同的信任判断。
//! 任何一行无法解析都会拒绝连接，撤销记录、证书授权记录与模式冲突同样拒绝，
//! 而不是悄悄忽略。
//!
//! 写入由模块内的锁串行化，调用方无需加锁。查询不加锁：追加只有一次写入，
//! 清除以重命名替换文件，读到的总是完整记录；写入前会在锁内重新判断。
//! 除 [`with_external_writer`] 外都是阻塞操作，异步代码须放进阻塞线程调用。

use base64::Engine;
use hmac::{Hmac, Mac};
use russh::keys::ssh_key::known_hosts::{Entry, HostPatterns, Marker};
use russh::keys::ssh_key::public::KeyData;
use russh::keys::{Algorithm, HashAlg, PublicKey};
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};

/// 保护所有 known_hosts 文件的写入。用异步锁是因为 macOS 由系统 OpenSSH 写入，
/// 需要跨 await 持有；不得跨用户确认持有。
static WRITE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum KnownHostsError {
    #[error("SSH 主机密钥与 known_hosts 中的记录不符，已在发送凭据前拒绝连接。请先向服务器管理员核实密钥变更，程序不会覆盖已有记录。")]
    Changed,
    #[error(
        "SSH 主机密钥已在 known_hosts 中撤销，已在发送凭据前拒绝连接。请联系服务器管理员独立核验。"
    )]
    Revoked,
    #[error("known_hosts 第 {line} 行格式错误，已拒绝连接。请用文本编辑器打开 {}，修正或删除该行后重试。", path.display())]
    Malformed { path: PathBuf, line: usize },
    #[error("SSH 主机名无效或端口无效，无法安全操作主机密钥缓存。")]
    InvalidTarget,
    #[error("匹配的主机密钥记录包含通配符，可能同时用于其他服务器。请手动编辑 {}；未修改缓存。", .0.display())]
    SharedPattern(PathBuf),
    /// 文件无法读取、写入，或不是普通文件。
    #[error("{0}")]
    Storage(String),
}

impl From<KnownHostsError> for String {
    fn from(error: KnownHostsError) -> Self {
        error.to_string()
    }
}

fn storage(action: &str, error: impl std::fmt::Display) -> KnownHostsError {
    KnownHostsError::Storage(format!("{action}：{error}"))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HostKeyStatus {
    Trusted,
    Unknown,
}

/// 某台主机在读取时刻的信任记录。
#[derive(Debug, Clone)]
pub(crate) struct KnownHost {
    /// 匹配该主机的全部记录，包含带标记的记录。
    entries: Vec<Entry>,
    /// 撤销按公钥全局生效，不限于记录中的主机名。
    revoked: Vec<KeyData>,
}

impl KnownHost {
    /// 读取并校验整个文件；文件不存在等同于没有记录。
    pub fn load(path: &Path, host: &str, port: u16) -> Result<Self, KnownHostsError> {
        let canonical_target = host_key_target(host, port)?;
        // 兼容此前按原始大小写保存的散列记录。
        let raw_target = target_name(host, port);
        let mut entries = Vec::new();
        let mut revoked = Vec::new();
        for entry in read_entries(path)? {
            if entry.marker() == Some(&Marker::Revoked) {
                revoked.push(entry.public_key().key_data().clone());
            }
            if host_patterns_match(entry.host_patterns(), &canonical_target)
                || host_patterns_match(entry.host_patterns(), &raw_target)
            {
                entries.push(entry);
            }
        }
        Ok(Self { entries, revoked })
    }

    /// 判断服务器出示的密钥。只有完全没有记录的主机才是 `Unknown`；
    /// 已有其他密钥或受限记录的主机视为换钥。
    pub fn classify(&self, key: &PublicKey) -> Result<HostKeyStatus, KnownHostsError> {
        if self.revoked.contains(key.key_data()) {
            return Err(KnownHostsError::Revoked);
        }
        if self.entries.is_empty() {
            return Ok(HostKeyStatus::Unknown);
        }
        let mut same_algorithm = self
            .entries
            .iter()
            .filter(|entry| entry.marker().is_none())
            .map(Entry::public_key)
            .filter(|known| known.algorithm() == key.algorithm())
            .peekable();
        if same_algorithm.peek().is_some()
            && same_algorithm.all(|known| known.key_data() == key.key_data())
        {
            Ok(HostKeyStatus::Trusted)
        } else {
            Err(KnownHostsError::Changed)
        }
    }

    fn trusted_keys(&self) -> impl Iterator<Item = &PublicKey> {
        self.entries
            .iter()
            .filter(|entry| entry.marker().is_none())
            .map(Entry::public_key)
            .filter(|key| !self.revoked.contains(key.key_data()))
    }

    /// 已信任密钥的算法，握手时应优先协商；否则有多把密钥的主机可能出示未记录的那把。
    pub fn trusted_algorithms(&self) -> Vec<Algorithm> {
        self.trusted_keys().map(PublicKey::algorithm).collect()
    }

    /// 已信任密钥的指纹；清除、撤销或更换密钥后随之变化。
    pub fn trusted_fingerprints(&self) -> Vec<String> {
        self.trusted_keys()
            .map(|key| key.fingerprint(HashAlg::Sha256).to_string())
            .collect()
    }
}

/// 读取当前记录并判断服务器出示的密钥。
pub(crate) fn classify_server_key(
    host: &str,
    port: u16,
    key: &PublicKey,
    path: &Path,
) -> Result<HostKeyStatus, KnownHostsError> {
    KnownHost::load(path, host, port)?.classify(key)
}

fn read_entries(path: &Path) -> Result<Vec<Entry>, KnownHostsError> {
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // 悬空符号链接不是一个尚未创建的信任文件。
            check_cache_file(path)?;
            return Ok(Vec::new());
        }
        Err(error) => return Err(storage("无法读取 known_hosts，已拒绝连接", error)),
    };
    let mut entries = Vec::new();
    for (index, line) in contents.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        entries.push(parse_entry(line).ok_or_else(|| KnownHostsError::Malformed {
            path: path.to_path_buf(),
            line: index + 1,
        })?);
    }
    Ok(entries)
}

fn parse_entry(line: &str) -> Option<Entry> {
    let normalized = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let entry: Entry = normalized.parse().ok()?;
    let valid = match entry.host_patterns() {
        HostPatterns::Patterns(patterns) => {
            !patterns.is_empty()
                && !patterns
                    .iter()
                    .any(|pattern| pattern.is_empty() || pattern == "!" || pattern.contains('|'))
        }
        HostPatterns::HashedName { salt, .. } => {
            let host_field = normalized
                .split_whitespace()
                .nth(usize::from(entry.marker().is_some()))
                .unwrap_or_default();
            !salt.is_empty() && entry.host_patterns().to_string() == host_field
        }
    };
    valid.then_some(entry)
}

fn host_patterns_match(patterns: &HostPatterns, host: &str) -> bool {
    match patterns {
        HostPatterns::HashedName { salt, hash } => Hmac::<sha1::Sha1>::new_from_slice(salt)
            .map(|mac| mac.chain_update(host.as_bytes()).verify_slice(hash).is_ok())
            .unwrap_or(false),
        HostPatterns::Patterns(patterns) => {
            let mut matched = false;
            for pattern in patterns {
                if let Some(negated) = pattern.strip_prefix('!') {
                    if glob_matches(negated, host) {
                        return false;
                    }
                } else if glob_matches(pattern, host) {
                    matched = true;
                }
            }
            matched
        }
    }
}

/// OpenSSH 主机模式只使用 * 与 ?；中括号是端口分隔文本，不是字符类。
fn glob_matches(pattern: &str, host: &str) -> bool {
    let pattern = pattern.as_bytes();
    let host = host.as_bytes();
    let (mut p, mut h, mut star, mut retry) = (0, 0, None, 0);
    while h < host.len() {
        if p < pattern.len() && (pattern[p] == b'?' || pattern[p].eq_ignore_ascii_case(&host[h])) {
            p += 1;
            h += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            p += 1;
            retry = h;
        } else if let Some(position) = star {
            retry += 1;
            h = retry;
            p = position + 1;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

/// 追加一条 `host[:port] key` 记录。判断与写入在同一把锁内完成：等待期间其他连接
/// 保存了相同密钥则直接复用，冲突、撤销或格式错误一律拒绝。
pub(crate) fn save_confirmed_key(
    host: &str,
    port: u16,
    key: &PublicKey,
    path: &Path,
) -> Result<(), KnownHostsError> {
    let target = host_key_target(host, port)?;
    let _guard = WRITE_LOCK.blocking_lock();
    // 用户确认期间缓存路径可能被替换，落盘前仍须拒绝符号链接和目录。
    ensure_known_hosts_file(path)?;
    if classify_server_key(host, port, key, path)? == HostKeyStatus::Trusted {
        return Ok(());
    }
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(|error| storage("写入主机密钥缓存失败", error))?;
    let encoded = key
        .to_openssh()
        .map_err(|error| storage("无法编码 SSH 主机公钥", error))?;
    // 以换行开头：手动编辑过的文件末行可能没有换行。
    file.write_all(format!("\n{target} {encoded}\n").as_bytes())
        .map_err(|error| storage("写入主机密钥缓存失败", error))?;
    file.sync_data()
        .map_err(|error| storage("同步主机密钥缓存失败", error))?;
    match classify_server_key(host, port, key, path)? {
        HostKeyStatus::Trusted => Ok(()),
        HostKeyStatus::Unknown => Err(KnownHostsError::Storage(
            "主机密钥未能写入缓存，已拒绝连接。".into(),
        )),
    }
}

/// 执行由外部程序（系统 OpenSSH）写入 known_hosts 的操作，期间阻止本模块的其他写入。
///
/// `operation` 内不得调用本模块的写入函数，否则会互相等待。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) async fn with_external_writer<T>(
    path: &Path,
    operation: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let _guard = WRITE_LOCK.lock().await;
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || ensure_known_hosts_file(&path))
        .await
        .map_err(|error| format!("准备 SSH 主机密钥缓存失败：{error}"))??;
    operation.await
}

fn target_name(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

pub(crate) fn host_key_target(host: &str, port: u16) -> Result<String, KnownHostsError> {
    if host.is_empty()
        || port == 0
        || host
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || "*,?!|[]#\\/".contains(ch))
    {
        return Err(KnownHostsError::InvalidTarget);
    }
    Ok(target_name(&host.to_ascii_lowercase(), port))
}

fn check_cache_file(path: &Path) -> Result<(), KnownHostsError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_file() => Err(KnownHostsError::Storage(
            "SSH 主机密钥缓存必须为普通文件，不能使用符号链接或目录。".into(),
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(storage("无法读取 SSH 主机密钥缓存", error)),
    }
}

pub(crate) fn ensure_known_hosts_file(path: &Path) -> Result<(), KnownHostsError> {
    check_cache_file(path)?;
    if let Some(parent) = path.parent() {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(parent)
            .map_err(|error| storage("创建 SSH 主机密钥缓存目录失败", error))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .map_err(|error| storage("创建 SSH 主机密钥缓存失败", error))?;
    Ok(())
}

pub(crate) fn matches_target(pattern: &str, target: &str) -> bool {
    if !pattern.starts_with('|') {
        return pattern.eq_ignore_ascii_case(target);
    }
    let Some((salt, hash)) = pattern
        .strip_prefix("|1|")
        .and_then(|rest| rest.split_once('|'))
    else {
        return false;
    };
    let decode = |value: &str| base64::engine::general_purpose::STANDARD.decode(value);
    let (Ok(salt), Ok(hash)) = (decode(salt), decode(hash)) else {
        return false;
    };
    !salt.is_empty()
        && Hmac::<sha1::Sha1>::new_from_slice(&salt)
            .map(|mac| {
                mac.chain_update(target.as_bytes())
                    .verify_slice(&hash)
                    .is_ok()
            })
            .unwrap_or(false)
}

/// 清除该主机的记录，返回清除的条数。保留其他主机及端口，也不要求其余行格式正确，
/// 以便用户清除有问题的记录。
///
/// 清除后仍有通配符记录信任该主机时返回错误且不修改文件，避免误报“已清除”。
pub(crate) fn clear_host_keys(
    path: &Path,
    host: &str,
    port: u16,
) -> Result<usize, KnownHostsError> {
    let target = host_key_target(host, port)?;
    let raw_target = target_name(host, port);
    let _guard = WRITE_LOCK.blocking_lock();
    check_cache_file(path)?;
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(storage("读取 SSH 主机密钥缓存失败", error)),
    };
    let mut retained = String::with_capacity(contents.len());
    let mut removed = 0;
    for line in contents.split_inclusive('\n') {
        let mut rest = line.trim_start();
        if rest.starts_with('@') {
            rest = rest
                .split_once(char::is_whitespace)
                .map(|(_, value)| value.trim_start())
                .unwrap_or("");
        }
        let field = rest.split_whitespace().next().unwrap_or("");
        if field.is_empty() || field.starts_with('#') {
            retained.push_str(line);
            continue;
        }
        let names: Vec<_> = field.split(',').collect();
        let remaining: Vec<_> = names
            .iter()
            .copied()
            .filter(|name| !matches_target(name, &target) && !matches_target(name, &raw_target))
            .collect();
        if names.len() == remaining.len() {
            retained.push_str(line);
        } else {
            removed += 1;
            if !remaining.is_empty() {
                let start = line.len() - rest.len();
                retained.push_str(&line[..start]);
                retained.push_str(&remaining.join(","));
                retained.push_str(&rest[field.len()..]);
            }
        }
    }
    let still_trusted = retained
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .filter_map(parse_entry)
        .any(|entry| {
            entry.marker().is_none() && host_patterns_match(entry.host_patterns(), &target)
        });
    if still_trusted {
        return Err(KnownHostsError::SharedPattern(path.to_path_buf()));
    }
    if removed == 0 {
        return Ok(0);
    }
    // 同目录临时文件 + rename，写入失败不会截断旧缓存。
    let temporary = path.with_file_name(format!(".known_hosts-{}", uuid::Uuid::new_v4()));
    let result = (|| -> Result<(), std::io::Error> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(retained.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temporary);
        return Err(storage("清除 SSH 主机密钥缓存失败", error));
    }
    Ok(removed)
}

/// 四个工作台共用的信任判断测试数据。
#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Verdict {
        Trusted,
        Unknown,
        Changed,
        Revoked,
        Malformed,
    }

    impl Verdict {
        pub fn of(result: Result<HostKeyStatus, KnownHostsError>) -> Self {
            match result {
                Ok(HostKeyStatus::Trusted) => Self::Trusted,
                Ok(HostKeyStatus::Unknown) => Self::Unknown,
                Err(KnownHostsError::Changed) => Self::Changed,
                Err(KnownHostsError::Revoked) => Self::Revoked,
                Err(KnownHostsError::Malformed { .. }) => Self::Malformed,
                Err(error) => panic!("意外的错误：{error}"),
            }
        }
    }

    pub(crate) struct Case {
        pub name: &'static str,
        pub contents: String,
        pub expected: Verdict,
    }

    pub(crate) fn hashed(target: &str) -> String {
        let base64 = base64::engine::general_purpose::STANDARD;
        let salt = [5_u8; 20];
        let hash = Hmac::<sha1::Sha1>::new_from_slice(&salt)
            .unwrap()
            .chain_update(target.as_bytes())
            .finalize()
            .into_bytes();
        format!("|1|{}|{}", base64.encode(salt), base64.encode(hash))
    }

    /// `key` 是监听 `127.0.0.1:port` 的服务器出示的密钥。
    pub(crate) fn cases(port: u16, key: &PublicKey) -> Vec<Case> {
        use crate::shared::ssh_transport::test_server::{random_ecdsa_key, random_key};
        let target = format!("[127.0.0.1]:{port}");
        let wildcard = format!("[127.0.0.*]:{port}");
        let hashed = hashed(&target);
        let key = key.to_openssh().unwrap();
        let other = random_key().public_key().to_openssh().unwrap();
        let ecdsa = random_ecdsa_key().public_key().to_openssh().unwrap();
        let case = |name, contents: String, expected| Case {
            name,
            contents,
            expected,
        };
        vec![
            case("已信任", format!("{target} {key}\n"), Verdict::Trusted),
            case("没有记录", String::new(), Verdict::Unknown),
            case(
                "只有其他端口的记录",
                format!("127.0.0.1 {key}\n"),
                Verdict::Unknown,
            ),
            case("换钥", format!("{target} {other}\n"), Verdict::Changed),
            case(
                "只有其他算法的密钥",
                format!("{target} {ecdsa}\n"),
                Verdict::Changed,
            ),
            case(
                "已撤销",
                format!("{target} {key}\n@revoked {target} {key}\n"),
                Verdict::Revoked,
            ),
            case(
                "通配符撤销",
                format!("{target} {key}\n@revoked * {key}\n"),
                Verdict::Revoked,
            ),
            case(
                "通配符信任",
                format!("{wildcard} {key}\n"),
                Verdict::Trusted,
            ),
            case(
                "通配符排除",
                format!("{wildcard},!{target} {key}\n"),
                Verdict::Unknown,
            ),
            case("散列主机名", format!("{hashed} {key}\n"), Verdict::Trusted),
            case(
                "散列主机名换钥",
                format!("{hashed} {other}\n"),
                Verdict::Changed,
            ),
            case(
                "格式错误",
                format!("{target} {key}\nother.example ssh-ed25519 broken\n"),
                Verdict::Malformed,
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new(contents: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("sshx-cache-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&dir).unwrap();
            let path = dir.join("known_hosts");
            std::fs::write(&path, contents).unwrap();
            Self(path)
        }
        fn read(&self) -> String {
            std::fs::read_to_string(&self.0).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    #[test]
    fn clearing_only_removes_the_selected_host_and_port() {
        let fixture = Fixture::new("# keep comment\nserver.example ssh-ed25519 key1\n[server.example]:2222 ssh-rsa key2\nother.example ssh-ed25519 key3\nserver.example ssh-rsa key4\n");
        assert_eq!(
            clear_host_keys(&fixture.0, "SERVER.EXAMPLE", 22).unwrap(),
            2
        );
        assert_eq!(
            fixture.read(),
            "# keep comment\n[server.example]:2222 ssh-rsa key2\nother.example ssh-ed25519 key3\n"
        );
        assert_eq!(
            clear_host_keys(&fixture.0, "server.example", 22).unwrap(),
            0
        );
    }

    #[test]
    fn clearing_retains_other_names_on_a_shared_record_and_ipv6_ports() {
        let fixture = Fixture::new("server.example,other.example ssh-ed25519 key comment\n[2001:db8::1]:2222 ssh-ed25519 key\n2001:db8::1 ssh-ed25519 key\n");
        assert_eq!(
            clear_host_keys(&fixture.0, "server.example", 22).unwrap(),
            1
        );
        assert_eq!(clear_host_keys(&fixture.0, "2001:db8::1", 2222).unwrap(), 1);
        assert_eq!(
            fixture.read(),
            "other.example ssh-ed25519 key comment\n2001:db8::1 ssh-ed25519 key\n"
        );
    }

    #[test]
    fn clearing_matches_hashed_names_and_marker_records() {
        let fixture = Fixture::new("|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak= ssh-ed25519 key\n@revoked example.com ssh-ed25519 key\nuntouched.example ssh-ed25519 other\n");
        assert_eq!(clear_host_keys(&fixture.0, "EXAMPLE.COM", 22).unwrap(), 2);
        assert_eq!(fixture.read(), "untouched.example ssh-ed25519 other\n");
    }

    #[test]
    fn missing_cache_is_a_noop_but_unreadable_cache_is_an_error() {
        let fixture = Fixture::new("");
        std::fs::remove_file(&fixture.0).unwrap();
        assert_eq!(
            clear_host_keys(&fixture.0, "server.example", 22).unwrap(),
            0
        );
        assert!(!fixture.0.exists());
        std::fs::create_dir(&fixture.0).unwrap();
        assert!(clear_host_keys(&fixture.0, "server.example", 22).is_err());
    }

    #[test]
    fn invalid_targets_do_not_modify_the_cache() {
        let fixture = Fixture::new("server.example ssh-ed25519 key\n");
        for host in [
            "",
            "host name",
            "*.example",
            "a,b",
            "a\nb",
            "[::1]",
            "../known_hosts",
        ] {
            assert!(clear_host_keys(&fixture.0, host, 22).is_err(), "{host:?}");
        }
        assert!(clear_host_keys(&fixture.0, "server.example", 0).is_err());
        assert_eq!(fixture.read(), "server.example ssh-ed25519 key\n");
    }

    #[cfg(unix)]
    #[test]
    fn cache_creation_is_private_and_symlinks_cannot_touch_system_files() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let fixture = Fixture::new("server.example ssh-ed25519 key\n");
        let app_path = fixture.0.parent().unwrap().join("app").join("known_hosts");
        ensure_known_hosts_file(&app_path).unwrap();
        assert_eq!(
            std::fs::metadata(&app_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::remove_file(&app_path).unwrap();
        symlink(&fixture.0, &app_path).unwrap();
        assert!(ensure_known_hosts_file(&app_path).is_err());
        assert!(clear_host_keys(&app_path, "server.example", 22).is_err());
        assert_eq!(fixture.read(), "server.example ssh-ed25519 key\n");
    }
}

#[cfg(test)]
mod classify_tests {
    use super::*;

    const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    const OTHER_KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAILIG2T/B0l0gaqj3puu510tu9N1OkQ4znY3LYuEm5zCF";

    struct KnownHostsFixture(std::path::PathBuf);

    impl KnownHostsFixture {
        fn new(contents: &str) -> Self {
            let directory =
                std::env::temp_dir().join(format!("sshx-known-hosts-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&directory).unwrap();
            let path = directory.join("known_hosts");
            std::fs::write(&path, contents).unwrap();
            Self(path)
        }

        /// 只接受已信任的密钥，未知主机也视为拒绝。
        fn verify(&self, host: &str, port: u16, key: &str) -> Result<bool, String> {
            let key = russh::keys::parse_public_key_base64(key).unwrap();
            match classify_server_key(host, port, &key, &self.0)? {
                HostKeyStatus::Trusted => Ok(true),
                HostKeyStatus::Unknown => Err("未受信任".into()),
            }
        }
    }

    impl Drop for KnownHostsFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    #[test]
    fn rejects_unknown_and_changed_host_keys_without_learning() {
        let fixture = KnownHostsFixture::new(&format!("known.example ssh-ed25519 {KEY}\n"));
        let original = std::fs::read(&fixture.0).unwrap();
        assert!(fixture.verify("known.example", 22, KEY).unwrap());
        assert!(fixture.verify("unknown.example", 22, KEY).is_err());
        assert!(fixture.verify("known.example", 22, OTHER_KEY).is_err());
        assert_eq!(std::fs::read(&fixture.0).unwrap(), original);
    }

    #[test]
    fn verifies_port_and_hashed_host_records() {
        let fixture = KnownHostsFixture::new(&format!(
            "[known.example]:2222 ssh-ed25519 {KEY}\n|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak= ssh-ed25519 {OTHER_KEY}\n"
        ));
        assert!(fixture.verify("known.example", 2222, KEY).unwrap());
        assert!(fixture.verify("known.example", 22, KEY).is_err());
        assert!(fixture.verify("example.com", 22, OTHER_KEY).unwrap());
    }

    #[test]
    fn revoked_keys_override_ordinary_trust_records() {
        let fixture = KnownHostsFixture::new(&format!(
            "known.example ssh-ed25519 {KEY}\n@revoked known.example ssh-ed25519 {KEY} revoked-key\n"
        ));
        let error = fixture
            .verify("known.example", 22, KEY)
            .unwrap_err()
            .to_string();
        assert!(error.contains("撤销"));
    }

    #[test]
    fn revocation_fails_closed_for_patterns_and_malformed_records() {
        for record in [
            format!("@revoked *.example ssh-ed25519 {KEY}"),
            format!("@revoked |1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak= ssh-ed25519 {KEY}"),
            "@revoked known.example ssh-ed25519 invalid".to_string(),
        ] {
            let fixture = KnownHostsFixture::new(&format!("known.example ssh-ed25519 {KEY}\n{record}\n"));
            assert!(fixture.verify("known.example", 22, KEY).is_err());
        }
        let fixture = KnownHostsFixture::new(&format!(
            "known.example ssh-ed25519 {KEY}\n@revoked other.example ssh-ed25519 {OTHER_KEY}\n"
        ));
        assert!(fixture.verify("known.example", 22, KEY).unwrap());
    }

    #[test]
    fn certificate_authority_record_does_not_trust_a_raw_host_key() {
        let fixture = KnownHostsFixture::new(&format!(
            "@cert-authority known.example ssh-ed25519 {KEY}\n"
        ));
        assert!(fixture.verify("known.example", 22, KEY).is_err());
    }

    #[test]
    fn additional_host_key_algorithm_does_not_reject_a_matching_key() {
        let ecdsa = "AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBHwf2HMM5TRXvo2SQJjsNkiDD5KqiiNjrGVv3UUh+mMT5RHxiRtOnlqvjhQtBq0VpmpCV/PwUdhOig4vkbqAcEc=";
        let fixture = KnownHostsFixture::new(&format!(
            "known.example ecdsa-sha2-nistp256 {ecdsa}\nknown.example ssh-ed25519 {KEY}\n"
        ));
        assert!(fixture.verify("known.example", 22, KEY).unwrap());
        assert!(fixture.verify("known.example", 22, ecdsa).unwrap());
    }

    #[test]
    fn missing_known_hosts_fails_closed() {
        let fixture = KnownHostsFixture::new("");
        std::fs::remove_file(&fixture.0).unwrap();
        assert!(fixture.verify("unknown.example", 22, KEY).is_err());
        assert!(!fixture.0.exists());
    }

    #[test]
    fn first_use_is_unknown_but_read_and_parse_errors_are_not() {
        let fixture = KnownHostsFixture::new("");
        let key = russh::keys::parse_public_key_base64(KEY).unwrap();
        assert_eq!(
            classify_server_key("new.example", 22, &key, &fixture.0).unwrap(),
            HostKeyStatus::Unknown
        );
        std::fs::remove_file(&fixture.0).unwrap();
        assert_eq!(
            classify_server_key("new.example", 22, &key, &fixture.0).unwrap(),
            HostKeyStatus::Unknown
        );
        assert!(!fixture.0.exists());
        std::fs::create_dir(&fixture.0).unwrap();
        assert!(classify_server_key("new.example", 22, &key, &fixture.0).is_err());
        std::fs::remove_dir(&fixture.0).unwrap();
        std::fs::write(&fixture.0, "broken known hosts record").unwrap();
        assert!(classify_server_key("new.example", 22, &key, &fixture.0).is_err());
    }

    #[test]
    fn existing_target_with_another_algorithm_is_not_first_use() {
        let ecdsa = "AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBHwf2HMM5TRXvo2SQJjsNkiDD5KqiiNjrGVv3UUh+mMT5RHxiRtOnlqvjhQtBq0VpmpCV/PwUdhOig4vkbqAcEc=";
        let fixture =
            KnownHostsFixture::new(&format!("known.example ecdsa-sha2-nistp256 {ecdsa}\n"));
        let key = russh::keys::parse_public_key_base64(KEY).unwrap();
        assert!(classify_server_key("known.example", 22, &key, &fixture.0).is_err());
        assert_eq!(
            classify_server_key("new.example", 22, &key, &fixture.0).unwrap(),
            HostKeyStatus::Unknown
        );
    }

    #[test]
    fn confirmed_key_is_saved_for_exact_host_and_port_then_verified() {
        let fixture = KnownHostsFixture::new("");
        std::fs::remove_file(&fixture.0).unwrap();
        let key = russh::keys::parse_public_key_base64(KEY).unwrap();
        save_confirmed_key("new.example", 2222, &key, &fixture.0).unwrap();
        assert!(fixture.verify("new.example", 2222, KEY).unwrap());
        assert!(fixture.verify("new.example", 22, KEY).is_err());
        assert!(fixture.verify("new.example", 2222, OTHER_KEY).is_err());
        assert_eq!(
            std::fs::read_to_string(&fixture.0).unwrap().trim(),
            format!("[new.example]:2222 ssh-ed25519 {KEY}")
        );
    }

    #[test]
    fn app_cache_save_and_clear_preserve_other_targets_and_separate_files() {
        let original = format!(
            "# existing app cache\nnew.example ssh-ed25519 {OTHER_KEY}\nother.example ssh-ed25519 {OTHER_KEY}\n"
        );
        let fixture = KnownHostsFixture::new(&original);
        let separate = KnownHostsFixture::new(&format!("new.example ssh-ed25519 {KEY}\n"));
        let separate_original = std::fs::read(&separate.0).unwrap();
        let key = russh::keys::parse_public_key_base64(KEY).unwrap();

        save_confirmed_key("new.example", 2222, &key, &fixture.0).unwrap();
        assert!(fixture.verify("new.example", 2222, KEY).unwrap());
        assert!(fixture.verify("new.example", 22, OTHER_KEY).unwrap());
        assert!(fixture.verify("other.example", 22, OTHER_KEY).unwrap());
        assert!(std::fs::read_to_string(&fixture.0)
            .unwrap()
            .starts_with(&original));
        assert_eq!(std::fs::read(&separate.0).unwrap(), separate_original);

        assert_eq!(clear_host_keys(&fixture.0, "new.example", 2222).unwrap(), 1);
        assert_eq!(
            classify_server_key("new.example", 2222, &key, &fixture.0).unwrap(),
            HostKeyStatus::Unknown
        );
        assert!(fixture.verify("new.example", 2222, KEY).is_err());
        assert!(fixture.verify("new.example", 22, OTHER_KEY).unwrap());
        assert!(fixture.verify("other.example", 22, OTHER_KEY).unwrap());
        assert_eq!(std::fs::read(&separate.0).unwrap(), separate_original);
    }

    #[test]
    fn zero_port_is_rejected_before_classification_or_saving() {
        let original = format!("[known.example]:0 ssh-ed25519 {KEY}\n");
        let fixture = KnownHostsFixture::new(&original);
        let key = russh::keys::parse_public_key_base64(KEY).unwrap();
        assert!(classify_server_key("known.example", 0, &key, &fixture.0).is_err());
        assert!(save_confirmed_key("new.example", 0, &key, &fixture.0).is_err());
        assert_eq!(std::fs::read_to_string(&fixture.0).unwrap(), original);
    }

    #[cfg(unix)]
    #[test]
    fn confirmation_rejects_cache_symlinks_without_trusting_or_modifying_the_target() {
        for host in ["new.example", "known.example"] {
            let original = format!("known.example ssh-ed25519 {KEY}\n");
            let fixture = KnownHostsFixture::new(&original);
            let app_path = fixture.0.parent().unwrap().join("app_known_hosts");
            std::os::unix::fs::symlink(&fixture.0, &app_path).unwrap();
            let key = russh::keys::parse_public_key_base64(KEY).unwrap();

            assert!(save_confirmed_key(host, 22, &key, &app_path).is_err());
            assert_eq!(std::fs::read_to_string(&fixture.0).unwrap(), original);
            assert!(std::fs::symlink_metadata(&app_path)
                .unwrap()
                .file_type()
                .is_symlink());
        }
    }

    #[test]
    fn concurrent_confirmations_cannot_persist_conflicting_keys() {
        let fixture = KnownHostsFixture::new("");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let tasks: Vec<_> = [KEY, OTHER_KEY]
            .into_iter()
            .map(|encoded| {
                let path = fixture.0.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let key = russh::keys::parse_public_key_base64(encoded).unwrap();
                    assert_eq!(
                        classify_server_key("new.example", 22, &key, &path).unwrap(),
                        HostKeyStatus::Unknown
                    );
                    barrier.wait();
                    save_confirmed_key("new.example", 22, &key, &path).is_ok()
                })
            })
            .collect();
        let successes = tasks
            .into_iter()
            .filter_map(|task| task.join().ok())
            .filter(|ok| *ok)
            .count();
        assert_eq!(successes, 1);
        assert_eq!(
            std::fs::read_to_string(&fixture.0)
                .unwrap()
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count(),
            1
        );
    }

    #[test]
    fn revoked_or_changed_during_confirmation_is_never_saved() {
        for record in [
            format!("@revoked * ssh-ed25519 {KEY}\n"),
            format!("new.example ssh-ed25519 {OTHER_KEY}\n"),
            "invalid-record\n".to_string(),
        ] {
            let fixture = KnownHostsFixture::new(&record);
            let key = russh::keys::parse_public_key_base64(KEY).unwrap();
            assert!(save_confirmed_key("new.example", 22, &key, &fixture.0).is_err());
            assert_eq!(std::fs::read_to_string(&fixture.0).unwrap(), record);
        }
    }

    #[test]
    fn patterns_negation_and_whitespace_preserve_known_target_detection() {
        let fixture = KnownHostsFixture::new(&format!(
            "  *.example,!excluded.example\tssh-ed25519\t{KEY}\n"
        ));
        let key = russh::keys::parse_public_key_base64(KEY).unwrap();
        let other = russh::keys::parse_public_key_base64(OTHER_KEY).unwrap();
        assert_eq!(
            classify_server_key("known.example", 22, &key, &fixture.0).unwrap(),
            HostKeyStatus::Trusted
        );
        assert!(classify_server_key("known.example", 22, &other, &fixture.0).is_err());
        assert_eq!(
            classify_server_key("excluded.example", 22, &key, &fixture.0).unwrap(),
            HostKeyStatus::Unknown
        );
    }

    #[test]
    fn confirmed_host_cannot_inject_known_hosts_records() {
        let fixture = KnownHostsFixture::new("");
        let key = russh::keys::parse_public_key_base64(KEY).unwrap();
        for host in [
            "*.example",
            "one,two",
            "host\nother",
            "!negated",
            "|1|invalid|invalid",
            "[host]:2222",
            "host name",
            "",
        ] {
            assert!(
                save_confirmed_key(host, 22, &key, &fixture.0).is_err(),
                "host={host:?}"
            );
        }
        assert_eq!(std::fs::read_to_string(&fixture.0).unwrap(), "");
    }
    #[test]
    fn hashed_hosts_detect_changed_keys_across_hostname_case_and_ports() {
        use base64::Engine;
        let key = russh::keys::parse_public_key_base64(KEY).unwrap();
        let changed = russh::keys::parse_public_key_base64(OTHER_KEY).unwrap();
        for port in [22, 2222] {
            let target = if port == 22 {
                "example.com".to_string()
            } else {
                "[example.com]:2222".to_string()
            };
            let salt = b"fixed-test-salt";
            let mac = Hmac::<sha1::Sha1>::new_from_slice(salt)
                .unwrap()
                .chain_update(target.as_bytes())
                .finalize()
                .into_bytes();
            let base64 = base64::engine::general_purpose::STANDARD;
            let record = format!(
                "|1|{}|{} ssh-ed25519 {KEY}\n",
                base64.encode(salt),
                base64.encode(mac)
            );
            let fixture = KnownHostsFixture::new(&record);
            assert_eq!(
                classify_server_key("EXAMPLE.COM", port, &key, &fixture.0).unwrap(),
                HostKeyStatus::Trusted
            );
            assert!(classify_server_key("EXAMPLE.COM", port, &changed, &fixture.0).is_err());
            assert!(save_confirmed_key("EXAMPLE.COM", port, &changed, &fixture.0).is_err());
            assert_eq!(std::fs::read_to_string(&fixture.0).unwrap(), record);
        }
    }

    #[test]
    fn persisted_hostname_is_canonical_and_unknown_hash_versions_are_rejected() {
        let fixture = KnownHostsFixture::new("");
        let key = russh::keys::parse_public_key_base64(KEY).unwrap();
        save_confirmed_key("EXAMPLE.COM", 2222, &key, &fixture.0).unwrap();
        assert_eq!(
            std::fs::read_to_string(&fixture.0).unwrap().trim(),
            format!("[example.com]:2222 ssh-ed25519 {KEY}")
        );
        for host_pattern in [
            "|2|invalid|invalid",
            "!|1|invalid|invalid",
            "host.example,|1|invalid|invalid",
        ] {
            std::fs::write(&fixture.0, format!("{host_pattern} ssh-ed25519 {KEY}\n")).unwrap();
            assert!(classify_server_key("new.example", 22, &key, &fixture.0).is_err());
        }
    }

    #[test]
    fn shared_cases_have_the_expected_verdicts() {
        let key = russh::keys::parse_public_key_base64(KEY).unwrap();
        for case in fixtures::cases(2222, &key) {
            let fixture = KnownHostsFixture::new(&case.contents);
            let verdict = classify_server_key("127.0.0.1", 2222, &key, &fixture.0);
            assert_eq!(
                fixtures::Verdict::of(verdict),
                case.expected,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn malformed_records_report_where_to_fix_them() {
        let fixture = KnownHostsFixture::new(&format!(
            "# note\nknown.example ssh-ed25519 {KEY}\nbroken\n"
        ));
        let error = KnownHost::load(&fixture.0, "known.example", 22).unwrap_err();
        assert_eq!(
            error,
            KnownHostsError::Malformed {
                path: fixture.0.clone(),
                line: 3
            }
        );
        let message = error.to_string();
        assert!(message.contains("第 3 行"), "{message}");
        assert!(message.contains(fixture.0.to_str().unwrap()), "{message}");
    }

    #[test]
    fn trusted_algorithms_and_fingerprints_follow_matching_unrevoked_records() {
        let ecdsa = "AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBHwf2HMM5TRXvo2SQJjsNkiDD5KqiiNjrGVv3UUh+mMT5RHxiRtOnlqvjhQtBq0VpmpCV/PwUdhOig4vkbqAcEc=";
        let trusted = format!("*.example ecdsa-sha2-nistp256 {ecdsa}\nknown.example ssh-ed25519 {KEY}\nother.invalid ssh-ed25519 {OTHER_KEY}\n");
        let fixture = KnownHostsFixture::new(&trusted);
        let load = |host| KnownHost::load(&fixture.0, host, 22).unwrap();
        let ecdsa_key = russh::keys::parse_public_key_base64(ecdsa).unwrap();
        assert_eq!(
            load("known.example").trusted_algorithms(),
            [ecdsa_key.algorithm(), Algorithm::Ed25519]
        );
        assert_eq!(load("known.example").trusted_fingerprints().len(), 2);
        assert!(load("unknown.invalid").trusted_algorithms().is_empty());

        // 撤销记录即使写在其他主机名下，也不再视为已信任。
        std::fs::write(
            &fixture.0,
            format!("{trusted}@revoked elsewhere ssh-ed25519 {KEY}\n"),
        )
        .unwrap();
        assert_eq!(
            load("known.example").trusted_algorithms(),
            [ecdsa_key.algorithm()]
        );
        clear_host_keys(&fixture.0, "other.invalid", 22).unwrap();
        assert!(load("other.invalid").trusted_fingerprints().is_empty());
    }

    #[test]
    fn concurrent_saves_and_clears_keep_every_other_record() {
        const HOSTS: usize = 24;
        let fixture = KnownHostsFixture::new("");
        let key = russh::keys::parse_public_key_base64(KEY).unwrap();
        for index in 0..HOSTS {
            save_confirmed_key(&format!("old-{index}.example"), 22, &key, &fixture.0).unwrap();
        }
        let barrier = std::sync::Barrier::new(HOSTS * 2);
        std::thread::scope(|scope| {
            for index in 0..HOSTS {
                let (path, key, barrier) = (&fixture.0, &key, &barrier);
                scope.spawn(move || {
                    barrier.wait();
                    save_confirmed_key(&format!("new-{index}.example"), 22, key, path).unwrap();
                });
                scope.spawn(move || {
                    barrier.wait();
                    let removed =
                        clear_host_keys(path, &format!("old-{index}.example"), 22).unwrap();
                    assert_eq!(removed, 1);
                });
            }
        });
        let status = |host: String| classify_server_key(&host, 22, &key, &fixture.0).unwrap();
        for index in 0..HOSTS {
            assert_eq!(
                status(format!("new-{index}.example")),
                HostKeyStatus::Trusted
            );
            assert_eq!(
                status(format!("old-{index}.example")),
                HostKeyStatus::Unknown
            );
        }
    }

    #[tokio::test]
    async fn external_writer_excludes_other_writes_until_it_finishes() {
        let fixture = KnownHostsFixture::new(&format!("old.example ssh-ed25519 {KEY}\n"));
        let path = fixture.0.clone();
        let clear = with_external_writer(&fixture.0, async {
            let clearing = path.clone();
            let mut clear =
                tokio::task::spawn_blocking(move || clear_host_keys(&clearing, "old.example", 22));
            let blocked =
                tokio::time::timeout(std::time::Duration::from_millis(50), &mut clear).await;
            assert!(blocked.is_err());
            let mut contents = std::fs::read_to_string(&path).unwrap();
            contents.push_str(&format!("native.example ssh-ed25519 {KEY}\n"));
            std::fs::write(&path, contents).unwrap();
            Ok(clear)
        })
        .await
        .unwrap();
        assert_eq!(clear.await.unwrap().unwrap(), 1);
        assert_eq!(
            std::fs::read_to_string(&fixture.0).unwrap(),
            format!("native.example ssh-ed25519 {KEY}\n")
        );
    }

    #[test]
    fn clearing_never_reports_success_while_a_pattern_still_trusts_the_host() {
        let pattern = format!("*.example ssh-ed25519 {KEY}\n");
        for contents in [
            pattern.clone(),
            format!("db.example ssh-ed25519 {KEY}\n{pattern}"),
        ] {
            let fixture = KnownHostsFixture::new(&contents);
            assert_eq!(
                clear_host_keys(&fixture.0, "db.example", 22),
                Err(KnownHostsError::SharedPattern(fixture.0.clone()))
            );
            assert_eq!(std::fs::read_to_string(&fixture.0).unwrap(), contents);
        }
        // 通配符撤销和排除该主机的模式都不表示信任。
        let fixture = KnownHostsFixture::new(&format!(
            "db.example ssh-ed25519 {KEY}\n@revoked * ssh-ed25519 {OTHER_KEY}\n*.example,!db.example ssh-ed25519 {KEY}\n"
        ));
        assert_eq!(clear_host_keys(&fixture.0, "db.example", 22), Ok(1));
        // 清除一台主机不要求其他行格式正确。
        let fixture = KnownHostsFixture::new(&format!("broken\ndb.example ssh-ed25519 {KEY}\n"));
        assert_eq!(clear_host_keys(&fixture.0, "db.example", 22), Ok(1));
        assert_eq!(std::fs::read_to_string(&fixture.0).unwrap(), "broken\n");
    }

    #[test]
    fn clearing_removes_hashes_saved_with_the_original_host_name_case() {
        let fixture = KnownHostsFixture::new(&format!(
            "{} ssh-ed25519 {KEY}\n",
            fixtures::hashed("DB.Example")
        ));
        assert!(fixture.verify("DB.Example", 22, KEY).unwrap());
        assert_eq!(clear_host_keys(&fixture.0, "DB.Example", 22), Ok(1));
        assert!(fixture.verify("DB.Example", 22, KEY).is_err());
    }
}
