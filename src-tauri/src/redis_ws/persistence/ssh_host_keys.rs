use parking_lot::Mutex;
use std::{
    collections::HashMap,
    io::{ErrorKind, Read},
    path::PathBuf,
    time::{Duration, Instant},
};

use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
    Engine,
};
use ring::digest::{digest, SHA256};
use uuid::Uuid;

use super::private_file::{lock_private_file, open_private_file, write_private_file};
use crate::redis_ws::error::AppError;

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

struct PendingHostKey {
    challenge: SshHostKeyChallenge,
    key: Vec<u8>,
    created: Instant,
    reset_epoch: Option<Uuid>,
}

pub struct SshHostKeyStore {
    path: PathBuf,
    shared_known_hosts: Option<PathBuf>,
    pending: Mutex<HashMap<Uuid, PendingHostKey>>,
}

impl SshHostKeyStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            shared_known_hosts: None,
            pending: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_shared_known_hosts(path: PathBuf, shared_known_hosts: PathBuf) -> Self {
        Self {
            path,
            shared_known_hosts: Some(shared_known_hosts),
            pending: Mutex::new(HashMap::new()),
        }
    }

    /// `key` 为主机公钥的 SSH 线格式编码。
    pub fn verify(&self, host: &str, port: u16, key: &[u8]) -> Result<(), AppError> {
        let algorithm = key_algorithm(key)?;
        if !valid_host(host) || port == 0 || !valid_key(key, algorithm) {
            return Err(AppError::SshTunnelFailed);
        }
        let (known_hosts, raw) = self.load()?;
        let reset_epoch = reset_epoch(&raw)?;
        match check_port(&known_hosts, host, port, key) {
            CheckResult::Match => Ok(()),
            CheckResult::Mismatch => Err(AppError::SshHostKeyChanged),
            CheckResult::NotFound => {
                if let Some(shared_path) = self.shared_known_hosts.as_ref() {
                    let _shared_guard =
                        crate::terminal::ssh::known_hosts::KNOWN_HOSTS_LOCK.blocking_lock();
                    if let Ok(pins) =
                        crate::es::terminal_ssh::read_known_host_pins(shared_path, host, port)
                    {
                        let key_digest = digest(&SHA256, key);
                        if pins
                            .revoked_sha256
                            .iter()
                            .any(|pin| fingerprint_pin_matches(pin, key_digest.as_ref()))
                        {
                            return Err(AppError::SshHostKeyChanged);
                        }
                        if pins
                            .trusted_sha256
                            .iter()
                            .any(|pin| fingerprint_pin_matches(pin, key_digest.as_ref()))
                        {
                            return Ok(());
                        }
                        if !pins.trusted_sha256.is_empty() {
                            return Err(AppError::SshHostKeyChanged);
                        }
                    }
                }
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
                            algorithm: algorithm.to_owned(),
                            fingerprint: format!(
                                "SHA256:{}",
                                STANDARD_NO_PAD.encode(digest(&SHA256, key).as_ref())
                            ),
                        },
                        key: key.to_vec(),
                        created: now,
                        reset_epoch,
                    },
                );
                Err(AppError::SshHostKeyUnknown(id))
            }
        }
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
        let _lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::SshHostKeyStoreFailed)?;
        if value.created.elapsed() >= CHALLENGE_TTL {
            return Err(AppError::SshHostKeyChallengeExpired);
        }
        let (known_hosts, mut raw) = self.load()?;
        // A reset in this or another application instance invalidates older dialogs,
        // including a trust operation that was already waiting for the file lock.
        if reset_epoch(&raw)? != value.reset_epoch {
            return Err(AppError::SshHostKeyChallengeExpired);
        }
        match check_port(
            &known_hosts,
            &value.challenge.host,
            value.challenge.port,
            &value.key,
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
            STANDARD.encode(&value.key)
        ));
        if raw.len() as u64 > MAX_STORE_BYTES {
            return Err(AppError::SshHostKeyStoreFailed);
        }
        write_private_file(&self.path, raw.as_bytes())
            .map_err(|_| AppError::SshHostKeyStoreFailed)?;
        if let Some(shared_path) = self.shared_known_hosts.as_ref() {
            let _shared_guard = crate::terminal::ssh::known_hosts::KNOWN_HOSTS_LOCK.blocking_lock();
            let _ = crate::es::terminal_ssh::append_trusted_host_key(
                shared_path,
                &value.challenge.host,
                value.challenge.port,
                &value.challenge.algorithm,
                &value.key,
            );
        }
        Ok(())
    }

    pub fn clear(&self) -> Result<(), AppError> {
        let _lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::SshHostKeyStoreFailed)?;
        let mut pending = self.pending.lock();
        // Keep a reset generation in an OpenSSH-compatible comment so outstanding
        // challenges in other instances cannot restore trust after clearing.
        let empty_store = format!("{RESET_MARKER}{}\n", Uuid::new_v4());
        write_private_file(&self.path, empty_store.as_bytes())
            .map_err(|_| AppError::SshHostKeyStoreFailed)?;
        pending.clear();
        Ok(())
    }

    pub fn discard(&self, id: Uuid) -> Result<(), AppError> {
        self.pending.lock().remove(&id);
        Ok(())
    }

    pub fn preferred_host_key_algorithms(&self, host: &str, port: u16) -> Option<String> {
        if !valid_host(host) || port == 0 {
            return None;
        }
        let mut algorithms: Vec<String> = Vec::new();
        if let Ok(target) = crate::terminal::ssh::known_hosts::host_key_target(host, port) {
            let bracketed_target = format!("[{}]:{}", host.to_ascii_lowercase(), port);
            if let Ok((_, raw)) = self.load() {
                for line in raw
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty() && !line.starts_with('#'))
                {
                    let mut fields = line.split_whitespace();
                    let Some(host_field) = fields.next() else {
                        continue;
                    };
                    let Some(algorithm) = fields.next() else {
                        continue;
                    };
                    let matched = host_field.split(',').any(|pattern| {
                        crate::terminal::ssh::known_hosts::matches_target(pattern, &target)
                            || pattern.eq_ignore_ascii_case(&bracketed_target)
                    });
                    if matched && !algorithms.iter().any(|existing| existing == algorithm) {
                        algorithms.push(algorithm.to_owned());
                    }
                }
            }
        }
        if let Some(shared_path) = self.shared_known_hosts.as_ref() {
            let _shared_guard = crate::terminal::ssh::known_hosts::KNOWN_HOSTS_LOCK.blocking_lock();
            if let Ok(pins) = crate::es::terminal_ssh::read_known_host_pins(shared_path, host, port)
            {
                for algorithm in pins.trusted_algorithms {
                    if !algorithms.contains(&algorithm) {
                        algorithms.push(algorithm);
                    }
                }
            }
        }
        crate::es::terminal_ssh::build_host_key_method_pref(&algorithms)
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
                key,
            });
        }
        Ok((known_hosts, raw))
    }
}

struct KnownHostEntry {
    host_field: String,
    key: Vec<u8>,
}

enum CheckResult {
    Match,
    Mismatch,
    NotFound,
}

/// Same lookup as the libssh2 store this replaces: `[host]:port` first, then the bare
/// host name; any recorded key for a matching name that differs is a mismatch, whatever
/// its algorithm (the connection prefers recorded algorithms to avoid false mismatches).
fn check_port(entries: &[KnownHostEntry], host: &str, port: u16, key: &[u8]) -> CheckResult {
    let bracketed = format!("[{host}]:{port}");
    let mut mismatch = false;
    for name in [bracketed.as_str(), host] {
        for entry in entries {
            let matched = entry
                .host_field
                .split(',')
                .any(|pattern| crate::ssh_transport::known_hosts::matches_target(pattern, name));
            if !matched {
                continue;
            }
            if entry.key == key {
                return CheckResult::Match;
            }
            mismatch = true;
        }
    }
    if mismatch {
        CheckResult::Mismatch
    } else {
        CheckResult::NotFound
    }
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

fn fingerprint_pin_matches(pin: &str, sha256_digest: &[u8]) -> bool {
    let trimmed = pin.trim();
    let expected = STANDARD_NO_PAD.encode(sha256_digest);
    trimmed
        .get(.."SHA256:".len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("SHA256:"))
        && trimmed["SHA256:".len()..].trim_end_matches('=') == expected
}

fn key_algorithm(key: &[u8]) -> Result<&'static str, AppError> {
    let mut remaining = key;
    let name = take_key_field(&mut remaining).ok_or(AppError::SshTunnelFailed)?;
    [
        "ssh-rsa",
        "ssh-dss",
        "ecdsa-sha2-nistp256",
        "ecdsa-sha2-nistp384",
        "ecdsa-sha2-nistp521",
        "ssh-ed25519",
    ]
    .into_iter()
    .find(|algorithm| algorithm.as_bytes() == name)
    .ok_or(AppError::SshTunnelFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> Vec<u8> {
        key_with_byte(7)
    }

    fn key_with_byte(byte: u8) -> Vec<u8> {
        let mut key = Vec::new();
        key.extend_from_slice(&11_u32.to_be_bytes());
        key.extend_from_slice(b"ssh-ed25519");
        key.extend_from_slice(&32_u32.to_be_bytes());
        key.extend_from_slice(&[byte; 32]);
        key
    }

    fn challenge_id(store: &SshHostKeyStore, host: &str) -> Uuid {
        match store.verify(host, 22, &key()) {
            Err(AppError::SshHostKeyUnknown(id)) => id,
            result => panic!("expected challenge, got {result:?}"),
        }
    }

    #[test]
    fn expired_challenges_cannot_be_displayed_or_confirmed() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("known_hosts");
        let store = SshHostKeyStore::new(path.clone());
        let id = challenge_id(&store, "example.com");
        store.pending.lock().get_mut(&id).unwrap().created = Instant::now() - CHALLENGE_TTL;
        assert_eq!(
            store.get_challenge(id),
            Err(AppError::SshHostKeyChallengeExpired)
        );
        assert_eq!(store.trust(id), Err(AppError::SshHostKeyChallengeExpired));
        assert!(!path.exists());
    }

    #[test]
    fn too_many_pending_challenges_expire_the_oldest_without_trusting_it() {
        let directory = tempfile::tempdir().unwrap();
        let store = SshHostKeyStore::new(directory.path().join("known_hosts"));
        let oldest = challenge_id(&store, "oldest.example");
        for index in 0..MAX_PENDING_CHALLENGES {
            challenge_id(&store, &format!("host-{index}.example"));
        }
        assert_eq!(
            store.trust(oldest),
            Err(AppError::SshHostKeyChallengeExpired)
        );
        assert_eq!(store.pending.lock().len(), MAX_PENDING_CHALLENGES);
    }

    #[test]
    fn shared_known_hosts_matches_trusted_key_and_rejects_mismatched_or_revoked() {
        let directory = tempfile::tempdir().unwrap();
        let redis_known_hosts = directory.path().join("redis_known_hosts");
        let shared_known_hosts = directory.path().join("shared_known_hosts");
        let trusted = key_with_byte(7);
        let other = key_with_byte(9);

        crate::es::terminal_ssh::append_trusted_host_key(
            &shared_known_hosts,
            "106.14.192.55",
            10022,
            "ssh-ed25519",
            &trusted,
        )
        .unwrap();

        let store =
            SshHostKeyStore::with_shared_known_hosts(redis_known_hosts, shared_known_hosts.clone());

        assert_eq!(store.verify("106.14.192.55", 10022, &trusted), Ok(()));
        assert_eq!(
            store.verify("106.14.192.55", 10022, &other),
            Err(AppError::SshHostKeyChanged)
        );

        let revoked_line = format!(
            "@revoked [106.14.192.55]:10022 ssh-ed25519 {}\n",
            STANDARD.encode(&trusted)
        );
        std::fs::write(&shared_known_hosts, revoked_line).unwrap();
        assert_eq!(
            store.verify("106.14.192.55", 10022, &trusted),
            Err(AppError::SshHostKeyChanged)
        );
    }

    #[test]
    fn preferred_host_key_algorithms_prioritizes_shared_known_hosts_algorithm() {
        let directory = tempfile::tempdir().unwrap();
        let redis_known_hosts = directory.path().join("redis_known_hosts");
        let shared_known_hosts = directory.path().join("shared_known_hosts");

        let mut rsa_key = Vec::new();
        rsa_key.extend_from_slice(&7_u32.to_be_bytes());
        rsa_key.extend_from_slice(b"ssh-rsa");
        rsa_key.extend_from_slice(&3_u32.to_be_bytes());
        rsa_key.extend_from_slice(&[1, 0, 1]);
        rsa_key.extend_from_slice(&4_u32.to_be_bytes());
        rsa_key.extend_from_slice(&[9, 9, 9, 9]);

        crate::es::terminal_ssh::append_trusted_host_key(
            &shared_known_hosts,
            "106.14.192.55",
            10022,
            "ssh-rsa",
            &rsa_key,
        )
        .unwrap();

        let store = SshHostKeyStore::with_shared_known_hosts(redis_known_hosts, shared_known_hosts);
        let prefs = store
            .preferred_host_key_algorithms("106.14.192.55", 10022)
            .unwrap();
        assert!(
            prefs.starts_with("rsa-sha2-512,rsa-sha2-256,ssh-rsa,"),
            "unexpected prefs: {prefs}"
        );
    }

    fn entry(host_field: &str, key: Vec<u8>) -> KnownHostEntry {
        KnownHostEntry {
            host_field: host_field.to_owned(),
            key,
        }
    }

    fn hashed(target: &str) -> String {
        use hmac::{Hmac, Mac};
        let salt = [5_u8; 20];
        let hash = Hmac::<sha1::Sha1>::new_from_slice(&salt)
            .unwrap()
            .chain_update(target.as_bytes())
            .finalize()
            .into_bytes();
        format!("|1|{}|{}", STANDARD.encode(salt), STANDARD.encode(hash))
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
        let hashed_entry = [entry(&hashed("[db.example]:2222"), trusted.clone())];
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
