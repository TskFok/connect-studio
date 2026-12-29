use parking_lot::Mutex;
use std::{
    collections::HashMap,
    io::{ErrorKind, Read},
    path::PathBuf,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use russh::keys::{Algorithm, HashAlg, PublicKey};
use uuid::Uuid;

use crate::redis_ws::error::AppError;
use crate::shared::private_files::{lock_private_file, open_private_file, write_private_file};
use crate::shared::ssh_transport::known_hosts::{
    matches_target, save_confirmed_key, HostKeyStatus, KnownHost,
};

const CHALLENGE_TTL: Duration = Duration::from_secs(5 * 60);
const MAX_PENDING_CHALLENGES: usize = 128;
const MAX_STORE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_KEY_BYTES: usize = 64 * 1024;
const RESET_MARKER: &str = "# redix-known-hosts-reset: ";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
pub struct SshHostKeyChallenge {
    pub challenge_id: String,
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
}

/// SSH 主机来自哪里，决定信任记录存放的位置；两处记录互不通用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeySource {
    /// Redis 连接中手动填写的主机，使用 Redis 自己的记录。
    Manual,
    /// 终端工作台的主机，使用终端与各工作台共用的 known_hosts。
    Terminal,
}

struct PendingHostKey {
    challenge: SshHostKeyChallenge,
    key: PublicKey,
    created: Instant,
    origin: ChallengeOrigin,
}

/// 确认后写入哪份记录。
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChallengeOrigin {
    /// 附带发起时的重置标记；此后清除过记录则确认作废。
    Manual {
        reset_epoch: Option<Uuid>,
    },
    Terminal,
}

pub struct SshHostKeyStore {
    /// 手动主机的私有记录。
    path: PathBuf,
    terminal_known_hosts: PathBuf,
    pending: Mutex<HashMap<Uuid, PendingHostKey>>,
}

/// 除查询与丢弃确认请求外都是阻塞操作，异步代码须放进阻塞线程调用。
impl SshHostKeyStore {
    pub fn new(path: PathBuf, terminal_known_hosts: PathBuf) -> Self {
        Self {
            path,
            terminal_known_hosts,
            pending: Mutex::new(HashMap::new()),
        }
    }

    /// 已信任密钥的算法，握手时应优先协商。记录无法读取时在连接前就失败。
    pub fn trusted_algorithms(
        &self,
        source: HostKeySource,
        host: &str,
        port: u16,
    ) -> Result<Vec<Algorithm>, AppError> {
        match source {
            HostKeySource::Manual => {
                let (known_hosts, _) = self.load()?;
                Ok(matching_entries(&known_hosts, host, port)
                    .filter_map(|entry| Algorithm::new(&entry.algorithm).ok())
                    .collect())
            }
            HostKeySource::Terminal => {
                Ok(KnownHost::load(&self.terminal_known_hosts, host, port)?.trusted_algorithms())
            }
        }
    }

    pub fn verify(
        &self,
        source: HostKeySource,
        host: &str,
        port: u16,
        key: &PublicKey,
    ) -> Result<(), AppError> {
        let origin = match source {
            HostKeySource::Manual => {
                if !valid_host(host) || port == 0 || !supported_algorithm(key.algorithm().as_str())
                {
                    return Err(AppError::SshTunnelFailed);
                }
                let (known_hosts, raw) = self.load()?;
                match check_port(&known_hosts, host, port, &encode_key(key)?) {
                    CheckResult::Match => return Ok(()),
                    CheckResult::Mismatch => return Err(AppError::SshHostKeyChanged),
                    CheckResult::NotFound => ChallengeOrigin::Manual {
                        reset_epoch: reset_epoch(&raw)?,
                    },
                }
            }
            HostKeySource::Terminal => {
                let known_host = KnownHost::load(&self.terminal_known_hosts, host, port)?;
                match known_host.classify(key)? {
                    HostKeyStatus::Trusted => return Ok(()),
                    HostKeyStatus::Unknown => ChallengeOrigin::Terminal,
                }
            }
        };
        Err(AppError::SshHostKeyUnknown(
            self.add_challenge(host, port, key, origin),
        ))
    }

    fn add_challenge(
        &self,
        host: &str,
        port: u16,
        key: &PublicKey,
        origin: ChallengeOrigin,
    ) -> Uuid {
        let now = Instant::now();
        let mut pending = self.pending.lock();
        pending.retain(|_, value| now.duration_since(value.created) < CHALLENGE_TTL);
        if pending.len() >= MAX_PENDING_CHALLENGES {
            if let Some(oldest) = pending
                .iter()
                .min_by_key(|(_, value)| value.created)
                .map(|(id, _)| *id)
            {
                pending.remove(&oldest);
            }
        }
        let id = Uuid::new_v4();
        pending.insert(
            id,
            PendingHostKey {
                challenge: SshHostKeyChallenge {
                    challenge_id: id.to_string(),
                    host: host.to_owned(),
                    port,
                    algorithm: key.algorithm().to_string(),
                    fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
                },
                key: key.clone(),
                created: now,
                origin,
            },
        );
        id
    }

    pub fn get_challenge(&self, id: Uuid) -> Result<SshHostKeyChallenge, AppError> {
        let mut pending = self.pending.lock();
        pending.retain(|_, value| value.created.elapsed() < CHALLENGE_TTL);
        pending
            .get(&id)
            .map(|value| value.challenge.clone())
            .ok_or(AppError::SshHostKeyChallengeExpired)
    }

    pub fn trust(&self, id: Uuid) -> Result<(), AppError> {
        // Consume once before I/O so a replay cannot approve another key or retry a failed write.
        let value = self
            .pending
            .lock()
            .remove(&id)
            .filter(|value| value.created.elapsed() < CHALLENGE_TTL)
            .ok_or(AppError::SshHostKeyChallengeExpired)?;
        match value.origin {
            ChallengeOrigin::Manual { reset_epoch } => self.trust_manual(&value, reset_epoch),
            ChallengeOrigin::Terminal => Ok(save_confirmed_key(
                &value.challenge.host,
                value.challenge.port,
                &value.key,
                &self.terminal_known_hosts,
            )?),
        }
    }

    fn trust_manual(
        &self,
        value: &PendingHostKey,
        expected_epoch: Option<Uuid>,
    ) -> Result<(), AppError> {
        let key = encode_key(&value.key)?;
        let _lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::SshHostKeyStoreFailed)?;
        if value.created.elapsed() >= CHALLENGE_TTL {
            return Err(AppError::SshHostKeyChallengeExpired);
        }
        let (known_hosts, mut raw) = self.load()?;
        // A reset in this or another application instance invalidates older dialogs,
        // including a trust operation that was already waiting for the file lock.
        if reset_epoch(&raw)? != expected_epoch {
            return Err(AppError::SshHostKeyChallengeExpired);
        }
        match check_port(
            &known_hosts,
            &value.challenge.host,
            value.challenge.port,
            &key,
        ) {
            CheckResult::Match => return Ok(()),
            CheckResult::Mismatch => return Err(AppError::SshHostKeyChanged),
            CheckResult::NotFound => (),
        }
        if !raw.is_empty() && !raw.ends_with('\n') {
            raw.push('\n');
        }
        raw.push_str(&format!(
            "[{}]:{} {} {}\n",
            value.challenge.host,
            value.challenge.port,
            value.challenge.algorithm,
            STANDARD.encode(&key)
        ));
        if raw.len() as u64 > MAX_STORE_BYTES {
            return Err(AppError::SshHostKeyStoreFailed);
        }
        write_private_file(&self.path, raw.as_bytes()).map_err(|_| AppError::SshHostKeyStoreFailed)
    }

    /// 只清除手动主机的记录；终端主机的记录由终端工作台管理，其确认请求也不受影响。
    pub fn clear(&self) -> Result<(), AppError> {
        let _lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::SshHostKeyStoreFailed)?;
        let mut pending = self.pending.lock();
        // Keep a reset generation in an OpenSSH-compatible comment so outstanding
        // challenges in other instances cannot restore trust after clearing.
        let empty_store = format!("{RESET_MARKER}{}\n", Uuid::new_v4());
        write_private_file(&self.path, empty_store.as_bytes())
            .map_err(|_| AppError::SshHostKeyStoreFailed)?;
        pending.retain(|_, value| value.origin == ChallengeOrigin::Terminal);
        Ok(())
    }

    pub fn discard(&self, id: Uuid) -> Result<(), AppError> {
        self.pending.lock().remove(&id);
        Ok(())
    }

    fn load(&self) -> Result<(Vec<KnownHostEntry>, String), AppError> {
        let mut raw = String::new();
        match open_private_file(&self.path) {
            Ok(file) => {
                file.take(MAX_STORE_BYTES + 1)
                    .read_to_string(&mut raw)
                    .map_err(|_| AppError::SshHostKeyStoreFailed)?;
                if raw.len() as u64 > MAX_STORE_BYTES {
                    return Err(AppError::SshHostKeyStoreFailed);
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(_) => return Err(AppError::SshHostKeyStoreFailed),
        }
        let mut known_hosts = Vec::new();
        for line in raw
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            // Reject malformed lines instead of silently ignoring them.
            let mut fields = line.split_whitespace();
            let host = fields.next().ok_or(AppError::SshHostKeyStoreFailed)?;
            let algorithm = fields.next().ok_or(AppError::SshHostKeyStoreFailed)?;
            let encoded_key = fields.next().ok_or(AppError::SshHostKeyStoreFailed)?;
            let key = STANDARD
                .decode(encoded_key)
                .map_err(|_| AppError::SshHostKeyStoreFailed)?;
            if !valid_host_field(host)
                || !supported_algorithm(algorithm)
                || !valid_key(&key, algorithm)
            {
                return Err(AppError::SshHostKeyStoreFailed);
            }
            known_hosts.push(KnownHostEntry {
                host_field: host.to_owned(),
                algorithm: algorithm.to_owned(),
                key,
            });
        }
        Ok((known_hosts, raw))
    }
}

struct KnownHostEntry {
    host_field: String,
    algorithm: String,
    key: Vec<u8>,
}

enum CheckResult {
    Match,
    Mismatch,
    NotFound,
}

/// Same lookup as the libssh2 store this replaces: `[host]:port` or the bare host name,
/// which applies to every port.
fn matching_entries<'a>(
    entries: &'a [KnownHostEntry],
    host: &'a str,
    port: u16,
) -> impl Iterator<Item = &'a KnownHostEntry> {
    let bracketed = format!("[{host}]:{port}");
    entries.iter().filter(move |entry| {
        entry
            .host_field
            .split(',')
            .any(|pattern| matches_target(pattern, &bracketed) || matches_target(pattern, host))
    })
}

/// Any recorded key for a matching name that differs is a mismatch, whatever its
/// algorithm (the connection prefers recorded algorithms to avoid false mismatches).
fn check_port(entries: &[KnownHostEntry], host: &str, port: u16, key: &[u8]) -> CheckResult {
    let mut result = CheckResult::NotFound;
    for entry in matching_entries(entries, host, port) {
        if entry.key == key {
            return CheckResult::Match;
        }
        result = CheckResult::Mismatch;
    }
    result
}

fn encode_key(key: &PublicKey) -> Result<Vec<u8>, AppError> {
    key.to_bytes().map_err(|_| AppError::SshTunnelFailed)
}

fn reset_epoch(raw: &str) -> Result<Option<Uuid>, AppError> {
    let mut epoch = None;
    for line in raw.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix(RESET_MARKER) {
            if epoch.is_some() {
                return Err(AppError::SshHostKeyStoreFailed);
            }
            epoch = Some(Uuid::parse_str(value).map_err(|_| AppError::SshHostKeyStoreFailed)?);
        }
    }
    Ok(epoch)
}

fn valid_host(host: &str) -> bool {
    host.len() <= 256
        && (host.parse::<std::net::Ipv6Addr>().is_ok()
            || (!host.is_empty()
                && !host.starts_with('-')
                && host.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_')
                })))
}

fn valid_key(key: &[u8], algorithm: &str) -> bool {
    if key.len() > MAX_KEY_BYTES {
        return false;
    }
    let mut remaining = key;
    if take_key_field(&mut remaining) != Some(algorithm.as_bytes()) {
        return false;
    }
    let valid =
        match algorithm {
            "ssh-ed25519" => take_key_field(&mut remaining).is_some_and(|value| value.len() == 32),
            "ssh-rsa" => (0..2)
                .all(|_| take_key_field(&mut remaining).is_some_and(|value| !value.is_empty())),
            "ssh-dss" => (0..4)
                .all(|_| take_key_field(&mut remaining).is_some_and(|value| !value.is_empty())),
            "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521" => {
                take_key_field(&mut remaining) == Some(&algorithm.as_bytes()[11..])
                    && take_key_field(&mut remaining).is_some_and(|value| !value.is_empty())
            }
            _ => false,
        };
    valid && remaining.is_empty()
}

fn take_key_field<'a>(remaining: &mut &'a [u8]) -> Option<&'a [u8]> {
    let length = u32::from_be_bytes(remaining.get(..4)?.try_into().ok()?) as usize;
    let bytes = remaining.get(4..)?;
    let value = bytes.get(..length)?;
    *remaining = bytes.get(length..)?;
    Some(value)
}

fn valid_host_field(field: &str) -> bool {
    if field.starts_with('|') {
        let parts = field.split('|').collect::<Vec<_>>();
        return parts.len() == 4
            && parts[0].is_empty()
            && parts[1] == "1"
            && parts[2..]
                .iter()
                .all(|value| STANDARD.decode(value).is_ok_and(|bytes| bytes.len() == 20));
    }
    field.split(',').all(|host| {
        if let Some(bracketed) = host.strip_prefix('[') {
            bracketed.rsplit_once("]:").is_some_and(|(host, port)| {
                valid_host(host) && port.parse::<u16>().is_ok_and(|port| port != 0)
            })
        } else {
            valid_host(host)
        }
    })
}

fn supported_algorithm(algorithm: &str) -> bool {
    matches!(
        algorithm,
        "ssh-rsa"
            | "ssh-dss"
            | "ecdsa-sha2-nistp256"
            | "ecdsa-sha2-nistp384"
            | "ecdsa-sha2-nistp521"
            | "ssh-ed25519"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::shared::ssh_transport::known_hosts::{clear_host_keys, fixtures, fixtures::Verdict};
    use crate::shared::ssh_transport::test_server::{random_ecdsa_key, random_key};
    use HostKeySource::{Manual, Terminal};

    struct Fixture {
        store: SshHostKeyStore,
        private: PathBuf,
        terminal: PathBuf,
        // 随夹具存活，否则目录会被提前删除。
        _directory: tempfile::TempDir,
    }

    fn fixture() -> Fixture {
        let directory = tempfile::tempdir().unwrap();
        let private = directory.path().join("redis_known_hosts");
        let terminal = directory.path().join("known_hosts");
        Fixture {
            store: SshHostKeyStore::new(private.clone(), terminal.clone()),
            private,
            terminal,
            _directory: directory,
        }
    }

    fn random_public_key() -> PublicKey {
        random_key().public_key().clone()
    }

    fn challenge(result: Result<(), AppError>) -> Uuid {
        match result {
            Err(AppError::SshHostKeyUnknown(id)) => id,
            result => panic!("expected challenge, got {result:?}"),
        }
    }

    fn key_with_byte(byte: u8) -> Vec<u8> {
        let mut key = Vec::new();
        key.extend_from_slice(&11_u32.to_be_bytes());
        key.extend_from_slice(b"ssh-ed25519");
        key.extend_from_slice(&32_u32.to_be_bytes());
        key.extend_from_slice(&[byte; 32]);
        key
    }

    fn record(target: &str, key: &PublicKey) -> String {
        format!("{target} {}\n", key.to_openssh().unwrap())
    }

    #[test]
    fn terminal_hosts_follow_the_shared_trust_cases() {
        let fixture = fixture();
        let Fixture {
            store, terminal, ..
        } = &fixture;
        let key = random_public_key();
        for case in fixtures::cases(2222, &key) {
            std::fs::write(terminal, &case.contents).unwrap();
            let actual = match store.verify(Terminal, "127.0.0.1", 2222, &key) {
                Ok(()) => Verdict::Trusted,
                Err(AppError::SshHostKeyUnknown(_)) => Verdict::Unknown,
                Err(AppError::SshHostKeyChanged) => Verdict::Changed,
                Err(AppError::SshHostKeyRevoked) => Verdict::Revoked,
                Err(error @ AppError::SshKnownHostsMalformed(_)) => {
                    assert!(error.diagnostics().unwrap().contains("修正或删除该行"));
                    Verdict::Malformed
                }
                Err(error) => panic!("{}：{error}", case.name),
            };
            assert_eq!(actual, case.expected, "{}", case.name);
        }
    }

    #[test]
    fn each_source_reads_and_writes_only_its_own_records() {
        let fixture = fixture();
        let Fixture {
            store,
            private,
            terminal,
            ..
        } = &fixture;
        let key = random_public_key();

        let manual = challenge(store.verify(Manual, "db.example", 2222, &key));
        store.trust(manual).unwrap();
        assert!(!terminal.exists());
        assert_eq!(store.verify(Manual, "db.example", 2222, &key), Ok(()));

        // 手动主机的信任不适用于终端主机，反之亦然。
        let shared = challenge(store.verify(Terminal, "db.example", 2222, &key));
        let private_records = std::fs::read(private).unwrap();
        store.trust(shared).unwrap();
        assert_eq!(std::fs::read(private).unwrap(), private_records);
        assert_eq!(store.verify(Terminal, "db.example", 2222, &key), Ok(()));
        std::fs::remove_file(private).unwrap();
        challenge(store.verify(Manual, "db.example", 2222, &key));

        // 终端清除或撤销后，下一次连接不再放行。
        clear_host_keys(terminal, "db.example", 2222).unwrap();
        challenge(store.verify(Terminal, "db.example", 2222, &key));
        std::fs::write(terminal, record("@revoked *", &key)).unwrap();
        assert_eq!(
            store.verify(Terminal, "db.example", 2222, &key),
            Err(AppError::SshHostKeyRevoked)
        );
        // 终端文件损坏不影响手动主机。
        std::fs::write(terminal, "broken\n").unwrap();
        challenge(store.verify(Manual, "db.example", 2222, &key));
    }

    #[test]
    fn existing_private_records_stay_trusted_without_confirmation() {
        let fixture = fixture();
        let Fixture { store, private, .. } = &fixture;
        let key = random_public_key();
        for target in [
            "[db.example]:2222",
            "DB.example",
            "other.example,db.example",
        ] {
            std::fs::write(private, record(target, &key)).unwrap();
            assert_eq!(
                store.verify(Manual, "db.example", 2222, &key),
                Ok(()),
                "{target}"
            );
            assert_eq!(
                store.verify(Manual, "db.example", 2222, &random_public_key()),
                Err(AppError::SshHostKeyChanged)
            );
        }
    }

    #[test]
    fn failing_to_save_is_reported_for_both_sources() {
        for source in [Manual, Terminal] {
            let fixture = fixture();
            let Fixture {
                store,
                private,
                terminal,
                ..
            } = &fixture;
            let id = challenge(store.verify(source, "db.example", 22, &random_public_key()));
            let path = if source == Manual { private } else { terminal };
            std::fs::create_dir(path).unwrap();
            assert_eq!(store.trust(id), Err(AppError::SshHostKeyStoreFailed));
        }
    }

    #[test]
    fn confirming_rechecks_records_added_while_the_dialog_was_open() {
        let fixture = fixture();
        let Fixture {
            store, terminal, ..
        } = &fixture;
        let key = random_public_key();
        let id = challenge(store.verify(Terminal, "db.example", 22, &key));
        std::fs::write(terminal, record("@revoked *", &key)).unwrap();
        assert_eq!(store.trust(id), Err(AppError::SshHostKeyRevoked));

        std::fs::write(terminal, "").unwrap();
        let id = challenge(store.verify(Terminal, "db.example", 22, &key));
        let other = record("db.example", &random_public_key());
        std::fs::write(terminal, &other).unwrap();
        assert_eq!(store.trust(id), Err(AppError::SshHostKeyChanged));
        assert_eq!(std::fs::read_to_string(terminal).unwrap(), other);
    }

    #[test]
    fn clearing_resets_only_manual_hosts() {
        let fixture = fixture();
        let Fixture {
            store,
            private,
            terminal,
            ..
        } = &fixture;
        let key = random_public_key();
        for source in [Manual, Terminal] {
            store
                .trust(challenge(store.verify(source, "db.example", 22, &key)))
                .unwrap();
        }
        let manual = challenge(store.verify(Manual, "new.example", 22, &key));
        let shared = challenge(store.verify(Terminal, "new.example", 22, &key));
        // 另一个应用实例的确认请求凭重置标记失效。
        let other_instance = SshHostKeyStore::new(private.clone(), terminal.clone());
        let elsewhere = challenge(other_instance.verify(Manual, "new.example", 22, &key));

        store.clear().unwrap();
        challenge(store.verify(Manual, "db.example", 22, &key));
        assert_eq!(store.verify(Terminal, "db.example", 22, &key), Ok(()));
        assert_eq!(
            store.trust(manual),
            Err(AppError::SshHostKeyChallengeExpired)
        );
        assert_eq!(
            other_instance.trust(elsewhere),
            Err(AppError::SshHostKeyChallengeExpired)
        );
        store.trust(shared).unwrap();
        assert_eq!(store.verify(Terminal, "new.example", 22, &key), Ok(()));
    }

    #[test]
    fn trusted_algorithms_come_from_the_records_of_the_source() {
        let fixture = fixture();
        let Fixture {
            store,
            private,
            terminal,
            ..
        } = &fixture;
        let ed25519 = random_public_key();
        let ecdsa = random_ecdsa_key().public_key().clone();
        std::fs::write(private, record("db.example", &ecdsa)).unwrap();
        std::fs::write(terminal, record("[db.example]:2222", &ed25519)).unwrap();
        let algorithms = |source| {
            store
                .trusted_algorithms(source, "db.example", 2222)
                .unwrap()
        };
        assert_eq!(algorithms(Manual), [ecdsa.algorithm()]);
        assert_eq!(algorithms(Terminal), [ed25519.algorithm()]);
        assert!(store
            .trusted_algorithms(Terminal, "elsewhere", 22)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn expired_challenges_cannot_be_displayed_or_confirmed() {
        let fixture = fixture();
        let Fixture { store, private, .. } = &fixture;
        let id = challenge(store.verify(Manual, "example.com", 22, &random_public_key()));
        store.pending.lock().get_mut(&id).unwrap().created = Instant::now() - CHALLENGE_TTL;
        assert_eq!(
            store.get_challenge(id),
            Err(AppError::SshHostKeyChallengeExpired)
        );
        assert_eq!(store.trust(id), Err(AppError::SshHostKeyChallengeExpired));
        assert!(!private.exists());
    }

    #[test]
    fn too_many_pending_challenges_expire_the_oldest_without_trusting_it() {
        let fixture = fixture();
        let Fixture { store, .. } = &fixture;
        let key = random_public_key();
        let add = |host: &str| challenge(store.verify(Manual, host, 22, &key));
        let oldest = add("oldest.example");
        for index in 0..MAX_PENDING_CHALLENGES {
            add(&format!("host-{index}.example"));
        }
        assert_eq!(
            store.trust(oldest),
            Err(AppError::SshHostKeyChallengeExpired)
        );
        assert_eq!(store.pending.lock().len(), MAX_PENDING_CHALLENGES);
    }

    fn entry(host_field: &str, key: Vec<u8>) -> KnownHostEntry {
        KnownHostEntry {
            host_field: host_field.to_owned(),
            algorithm: "ssh-ed25519".to_owned(),
            key,
        }
    }

    #[test]
    fn check_port_matches_bracketed_bare_and_hashed_names() {
        let trusted = key_with_byte(7);
        let bracketed = [entry("[db.example]:2222", trusted.clone())];
        assert!(matches!(
            check_port(&bracketed, "db.example", 2222, &trusted),
            CheckResult::Match
        ));
        // Bare host entries apply to every port, as libssh2 matched them.
        let bare = [entry("other.example,DB.example", trusted.clone())];
        assert!(matches!(
            check_port(&bare, "db.example", 2222, &trusted),
            CheckResult::Match
        ));
        let hashed_entry = [entry(
            &fixtures::hashed("[db.example]:2222"),
            trusted.clone(),
        )];
        assert!(matches!(
            check_port(&hashed_entry, "db.example", 2222, &trusted),
            CheckResult::Match
        ));
        assert!(matches!(
            check_port(&hashed_entry, "db.example", 22, &trusted),
            CheckResult::NotFound
        ));
    }

    #[test]
    fn check_port_reports_mismatch_for_any_differing_key_of_a_matching_name() {
        let trusted = key_with_byte(7);
        let mut rsa = Vec::new();
        rsa.extend_from_slice(&7_u32.to_be_bytes());
        rsa.extend_from_slice(b"ssh-rsa");
        let entries = [entry("db.example", rsa)];
        assert!(matches!(
            check_port(&entries, "db.example", 22, &trusted),
            CheckResult::Mismatch
        ));
        // A matching key anywhere wins over a differing one.
        let entries = [
            entry("db.example", key_with_byte(9)),
            entry("[db.example]:22", trusted.clone()),
        ];
        assert!(matches!(
            check_port(&entries, "db.example", 22, &trusted),
            CheckResult::Match
        ));
        assert!(matches!(
            check_port(
                &[entry("elsewhere", trusted.clone())],
                "db.example",
                22,
                &trusted
            ),
            CheckResult::NotFound
        ));
    }
}
