use std::{
    collections::BTreeMap,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};

use crate::{
    master_key::{KeyDomain, MasterKeyError, MasterKeyProvider, KEYRING_SERVICE},
    redis_ws::error::AppError,
};

use super::{
    private_file::{lock_private_file, read_private_file, write_private_file},
    ConnectionSecrets, SecretStore,
};

const VAULT_VERSION_V1: u32 = 1;
const VAULT_AAD_V1: &[u8] = b"redix.connection-secrets.v1";
const VAULT_VERSION_V2: u32 = 2;
const VAULT_AAD_V2: &[u8] = b"connect-studio.redis-secrets.v2";
const KEY_BYTES: usize = 32;
const LEGACY_REDIS_KEY_ACCOUNT: &str = "redis-vault-master-key-v1";

// None is a durable deletion marker: old keychain entries must never resurrect.
type Secrets = BTreeMap<String, Option<ConnectionSecrets>>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EncryptedDocument {
    version: u32,
    nonce: String,
    ciphertext: String,
}

pub trait VaultKeyStore: Send + Sync {
    fn read_key(&self) -> Result<Option<Vec<u8>>, AppError>;
    fn write_key(&self, key: &[u8]) -> Result<(), AppError>;

    fn load_or_create_key(&self, allow_create: bool) -> Result<Vec<u8>, AppError> {
        match self.read_key()? {
            Some(bytes) => Ok(bytes),
            None if allow_create => {
                let mut bytes = vec![0; KEY_BYTES];
                SystemRandom::new()
                    .fill(&mut bytes)
                    .map_err(|_| AppError::PersistenceFailed)?;
                // Persist the key before any ciphertext. Failed unlocks are retryable.
                self.write_key(&bytes)?;
                Ok(bytes)
            }
            None => Err(AppError::PersistenceFailed),
        }
    }
}

pub struct NoopSecretStore;

impl SecretStore for NoopSecretStore {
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

/// 旧版 Redis 钥匙串条目，仅在启动迁移时读取。
pub struct SystemVaultKeyStore;

impl SystemVaultKeyStore {
    fn entry(&self) -> Result<keyring::Entry, AppError> {
        // Isolated under Connect Studio's keychain service so standalone Redix is unaffected.
        keyring::Entry::new(KEYRING_SERVICE, LEGACY_REDIS_KEY_ACCOUNT)
            .map_err(|_| AppError::PersistenceFailed)
    }
}

impl VaultKeyStore for SystemVaultKeyStore {
    fn read_key(&self) -> Result<Option<Vec<u8>>, AppError> {
        match self.entry()?.get_secret() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(AppError::PersistenceFailed),
        }
    }

    fn write_key(&self, _key: &[u8]) -> Result<(), AppError> {
        Err(AppError::PersistenceFailed)
    }
}

/// Shared Connect Studio master key adapter deriving an isolated Redis vault subkey.
pub struct SharedMasterVaultKeyStore {
    master_key: Arc<MasterKeyProvider>,
}

impl SharedMasterVaultKeyStore {
    pub fn new(master_key: Arc<MasterKeyProvider>) -> Self {
        Self { master_key }
    }
}

impl VaultKeyStore for SharedMasterVaultKeyStore {
    fn read_key(&self) -> Result<Option<Vec<u8>>, AppError> {
        match self.master_key.derive_key(KeyDomain::RedisVault, false) {
            Ok(key) => Ok(Some(key.to_vec())),
            Err(MasterKeyError::MissingKey) => Ok(None),
            Err(_) => Err(AppError::PersistenceFailed),
        }
    }

    fn write_key(&self, _key: &[u8]) -> Result<(), AppError> {
        Err(AppError::PersistenceFailed)
    }

    fn load_or_create_key(&self, allow_create: bool) -> Result<Vec<u8>, AppError> {
        self.master_key
            .derive_key(KeyDomain::RedisVault, allow_create)
            .map(|key| key.to_vec())
            .map_err(|_| AppError::PersistenceFailed)
    }
}

pub struct CredentialVault {
    path: PathBuf,
    keys: Arc<dyn VaultKeyStore>,
    legacy: Arc<dyn SecretStore>,
    // Shared by every connection for this process, never sent to the frontend.
    key: Mutex<Option<LessSafeKey>>,
}

impl CredentialVault {
    pub fn new(path: PathBuf, keys: Arc<dyn VaultKeyStore>, legacy: Arc<dyn SecretStore>) -> Self {
        Self {
            path,
            keys,
            legacy,
            key: Mutex::new(None),
        }
    }

    pub(crate) fn requires_existing_key(path: &Path) -> Result<bool, AppError> {
        match Self::read_document(path)?.map(|document| document.version) {
            Some(VAULT_VERSION_V2) => Ok(true),
            Some(VAULT_VERSION_V1) | None => Ok(false),
            Some(_) => Err(AppError::PersistenceFailed),
        }
    }

    pub(crate) fn initialize(&self, legacy_keys: &dyn VaultKeyStore) -> Result<(), AppError> {
        let mut cached = self.key.lock().map_err(|_| AppError::PersistenceFailed)?;
        let _file_lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::PersistenceFailed)?;
        let Some(document) = Self::read_document(&self.path)? else {
            // 首次保存连接凭据时才写入金库文件。
            if cached.is_none() {
                *cached = self.keys.read_key()?.map(Self::make_key).transpose()?;
            }
            return Ok(());
        };

        let key = Self::make_key(self.keys.load_or_create_key(false)?)?;
        match document.version {
            VAULT_VERSION_V2 => {
                Self::decrypt(document, VAULT_AAD_V2, &key)?;
            }
            VAULT_VERSION_V1 => {
                let legacy_bytes = legacy_keys.read_key()?.ok_or(AppError::PersistenceFailed)?;
                let legacy_key = Self::make_key(legacy_bytes)?;
                let secrets = Self::decrypt(document, VAULT_AAD_V1, &legacy_key)?;
                // 原子替换成功后才缓存新密钥，旧条目留在钥匙串中以免触发删除授权。
                self.save(&secrets, &key)?;
            }
            _ => return Err(AppError::PersistenceFailed),
        }
        *cached = Some(key);
        Ok(())
    }

    fn make_key(bytes: Vec<u8>) -> Result<LessSafeKey, AppError> {
        UnboundKey::new(&aead::AES_256_GCM, &bytes)
            .map(LessSafeKey::new)
            .map_err(|_| AppError::PersistenceFailed)
    }

    fn unlock<'a>(
        &self,
        cached: &'a mut Option<LessSafeKey>,
        allow_create: bool,
    ) -> Result<&'a LessSafeKey, AppError> {
        if cached.is_none() {
            *cached = Some(Self::make_key(self.keys.load_or_create_key(allow_create)?)?);
        }
        cached.as_ref().ok_or(AppError::PersistenceFailed)
    }

    fn read_document(path: &Path) -> Result<Option<EncryptedDocument>, AppError> {
        match read_private_file(path) {
            Ok(raw) => serde_json::from_str(&raw)
                .map(Some)
                .map_err(|_| AppError::PersistenceFailed),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(_) => Err(AppError::PersistenceFailed),
        }
    }

    fn decrypt(
        document: EncryptedDocument,
        aad: &[u8],
        key: &LessSafeKey,
    ) -> Result<Secrets, AppError> {
        let nonce: [u8; aead::NONCE_LEN] = STANDARD
            .decode(document.nonce)
            .map_err(|_| AppError::PersistenceFailed)?
            .try_into()
            .map_err(|_| AppError::PersistenceFailed)?;
        let mut ciphertext = STANDARD
            .decode(document.ciphertext)
            .map_err(|_| AppError::PersistenceFailed)?;
        let plaintext = key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut ciphertext,
            )
            .map_err(|_| AppError::PersistenceFailed)?;
        serde_json::from_slice(plaintext).map_err(|_| AppError::PersistenceFailed)
    }

    fn load(&self, key: &mut Option<LessSafeKey>) -> Result<Secrets, AppError> {
        let Some(document) = Self::read_document(&self.path)? else {
            return Ok(Secrets::new());
        };
        if document.version != VAULT_VERSION_V2 {
            return Err(AppError::PersistenceFailed);
        }
        // 已有密文时，只有读取并验证原密钥成功才能继续读写。
        Self::decrypt(document, VAULT_AAD_V2, self.unlock(key, false)?)
    }

    fn save(&self, secrets: &Secrets, key: &LessSafeKey) -> Result<(), AppError> {
        let mut ciphertext =
            serde_json::to_vec(secrets).map_err(|_| AppError::PersistenceFailed)?;
        let mut nonce = [0; aead::NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| AppError::PersistenceFailed)?;
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(VAULT_AAD_V2),
            &mut ciphertext,
        )
        .map_err(|_| AppError::PersistenceFailed)?;
        let document = EncryptedDocument {
            version: VAULT_VERSION_V2,
            nonce: STANDARD.encode(nonce),
            ciphertext: STANDARD.encode(ciphertext),
        };
        let encoded = serde_json::to_vec(&document).map_err(|_| AppError::PersistenceFailed)?;
        write_private_file(&self.path, &encoded).map_err(|_| AppError::PersistenceFailed)
    }
}

impl SecretStore for CredentialVault {
    fn backup_snapshot(
        &self,
        ids: &[String],
        include_unassigned: bool,
    ) -> Result<BTreeMap<String, ConnectionSecrets>, AppError> {
        let mut key = self.key.lock().map_err(|_| AppError::PersistenceFailed)?;
        let _file_lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::PersistenceFailed)?;
        let stored = self.load(&mut key)?;
        let mut snapshot = BTreeMap::new();
        if include_unassigned {
            snapshot.extend(
                stored.iter().filter_map(|(id, value)| {
                    value.as_ref().map(|value| (id.clone(), value.clone()))
                }),
            );
        }
        for id in ids {
            let value = match stored.get(id) {
                Some(value) => value.clone(),
                None => self.legacy.read(id)?,
            };
            if let Some(value) = value {
                snapshot.insert(id.clone(), value);
            }
        }
        Ok(snapshot)
    }

    fn apply_backup(
        &self,
        clear: &[String],
        entries: &BTreeMap<String, ConnectionSecrets>,
        replace: bool,
    ) -> Result<(), AppError> {
        let mut key = self.key.lock().map_err(|_| AppError::PersistenceFailed)?;
        let _file_lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::PersistenceFailed)?;
        let mut stored = self.load(&mut key)?;
        if replace {
            // Preserve tombstones so entries from a legacy keychain cannot reappear.
            for value in stored.values_mut() {
                *value = None;
            }
        }
        stored.extend(clear.iter().map(|id| (id.clone(), None)));
        stored.extend(
            entries
                .iter()
                .map(|(id, secrets)| (id.clone(), Some(secrets.clone()))),
        );
        self.save(&stored, self.unlock(&mut key, true)?)
    }

    fn read(&self, connection_id: &str) -> Result<Option<ConnectionSecrets>, AppError> {
        let mut key = self.key.lock().map_err(|_| AppError::PersistenceFailed)?;
        let _file_lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::PersistenceFailed)?;
        let mut secrets = self.load(&mut key)?;
        if let Some(value) = secrets.get(connection_id) {
            return Ok(value.clone());
        }
        let legacy = self.legacy.read(connection_id)?;
        if let Some(value) = legacy.as_ref() {
            secrets.insert(connection_id.to_owned(), Some(value.clone()));
            // Copy first. Retain the old entry for compatibility until explicit deletion;
            // deleting a macOS keychain entry can itself prompt for authorization again.
            self.save(&secrets, self.unlock(&mut key, true)?)?;
        }
        Ok(legacy)
    }

    fn write(&self, connection_id: &str, secrets: &ConnectionSecrets) -> Result<(), AppError> {
        if secrets.is_empty() {
            return self.delete(connection_id);
        }
        let mut key = self.key.lock().map_err(|_| AppError::PersistenceFailed)?;
        let _file_lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::PersistenceFailed)?;
        // Reload under the process-shared file lock; only the master key is cached.
        let mut stored = self.load(&mut key)?;
        stored.insert(connection_id.to_owned(), Some(secrets.clone()));
        self.save(&stored, self.unlock(&mut key, true)?)
    }

    fn delete(&self, connection_id: &str) -> Result<(), AppError> {
        let mut key = self.key.lock().map_err(|_| AppError::PersistenceFailed)?;
        let _file_lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::PersistenceFailed)?;
        let mut stored = self.load(&mut key)?;
        stored.insert(connection_id.to_owned(), None);
        // Commit the tombstone before cleanup, so interruption cannot revive old secrets.
        self.save(&stored, self.unlock(&mut key, true)?)?;
        self.legacy.delete(connection_id)
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(crate) struct MemoryKeys {
        key: Vec<u8>,
        pub(crate) reads: AtomicUsize,
    }

    impl MemoryKeys {
        pub(crate) fn new(byte: u8) -> Self {
            Self {
                key: vec![byte; 32],
                reads: AtomicUsize::new(0),
            }
        }
    }

    impl VaultKeyStore for MemoryKeys {
        fn read_key(&self) -> Result<Option<Vec<u8>>, AppError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(Some(self.key.clone()))
        }
        fn write_key(&self, _: &[u8]) -> Result<(), AppError> {
            panic!("测试金库使用预置密钥");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{test_support::MemoryKeys, *};
    use crate::master_key::test_support::MemoryMasterKeyStore;
    use std::sync::atomic::Ordering;

    struct EmptyLegacy;
    impl SecretStore for EmptyLegacy {
        fn read(&self, _: &str) -> Result<Option<ConnectionSecrets>, AppError> {
            Ok(None)
        }
        fn write(&self, _: &str, _: &ConnectionSecrets) -> Result<(), AppError> {
            Ok(())
        }
        fn delete(&self, _: &str) -> Result<(), AppError> {
            Ok(())
        }
    }

    fn write_v1_vault(path: &std::path::Path, legacy_key: &[u8; 32], secrets: &Secrets) {
        let unbound = UnboundKey::new(&aead::AES_256_GCM, legacy_key).unwrap();
        let key = LessSafeKey::new(unbound);
        let mut ciphertext = serde_json::to_vec(secrets).unwrap();
        let nonce = [7u8; aead::NONCE_LEN];
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(VAULT_AAD_V1),
            &mut ciphertext,
        )
        .unwrap();
        let doc = EncryptedDocument {
            version: VAULT_VERSION_V1,
            nonce: STANDARD.encode(nonce),
            ciphertext: STANDARD.encode(ciphertext),
        };
        write_private_file(path, &serde_json::to_vec(&doc).unwrap()).unwrap();
    }

    #[test]
    fn saved_connections_share_an_encrypted_file_without_plaintext_secrets() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connection-secrets.json");
        let vault = CredentialVault::new(
            path.clone(),
            Arc::new(MemoryKeys::new(42)),
            Arc::new(EmptyLegacy),
        );
        for (id, password) in [
            ("a", "first-private-password"),
            ("b", "second-private-password"),
        ] {
            vault
                .write(
                    id,
                    &ConnectionSecrets {
                        password: Some(password.into()),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        let encoded = std::fs::read_to_string(path)
            .expect("credentials must be persisted in the encrypted vault");
        assert!(!encoded.contains("first-private-password"));
        assert!(!encoded.contains("second-private-password"));
        assert_eq!(
            vault.read("a").unwrap().unwrap().password.as_deref(),
            Some("first-private-password")
        );
        assert_eq!(
            vault.read("b").unwrap().unwrap().password.as_deref(),
            Some("second-private-password")
        );
    }

    fn shared_vault(path: PathBuf, provider: &Arc<MasterKeyProvider>) -> CredentialVault {
        CredentialVault::new(
            path,
            Arc::new(SharedMasterVaultKeyStore::new(provider.clone())),
            Arc::new(NoopSecretStore),
        )
    }

    fn password(value: &str) -> ConnectionSecrets {
        ConnectionSecrets {
            password: Some(value.into()),
            ..Default::default()
        }
    }

    #[test]
    fn initializes_missing_vault_without_creating_file_or_reading_keychain_again() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory
            .path()
            .join("redis")
            .join("connection-secrets.json");
        let master_store = Arc::new(MemoryMasterKeyStore::with_key(vec![5u8; 32]));
        let provider = Arc::new(MasterKeyProvider::new(master_store.clone()));
        crate::redis_ws::require_existing_master_key(directory.path(), &provider).unwrap();
        assert_eq!(master_store.get_calls.load(Ordering::SeqCst), 0);
        provider
            .derive_key(KeyDomain::TerminalDatabase, false)
            .unwrap();
        let legacy_keys = MemoryKeys::new(88);
        let vault = shared_vault(path.clone(), &provider);

        vault.initialize(&legacy_keys).unwrap();
        assert!(vault.key.lock().unwrap().is_some());
        assert!(!path.exists());
        assert_eq!(vault.read("redis-1").unwrap(), None);
        assert!(!path.exists());

        let secrets = password("redis-secret");
        vault.write("redis-1", &secrets).unwrap();
        assert_eq!(vault.read("redis-1").unwrap(), Some(secrets));
        vault.delete("redis-1").unwrap();
        assert_eq!(vault.read("redis-1").unwrap(), None);
        assert_eq!(legacy_keys.reads.load(Ordering::SeqCst), 0);
        assert_eq!(master_store.get_calls.load(Ordering::SeqCst), 1);
        assert_eq!(master_store.set_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn initializes_missing_vault_without_creating_missing_master_key() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connection-secrets.json");
        let master_store = Arc::new(MemoryMasterKeyStore::default());
        let provider = Arc::new(MasterKeyProvider::new(master_store.clone()));
        let legacy_keys = MemoryKeys::new(88);
        let vault = shared_vault(path.clone(), &provider);

        vault.initialize(&legacy_keys).unwrap();
        assert!(vault.key.lock().unwrap().is_none());
        assert!(!path.exists());
        assert_eq!(legacy_keys.reads.load(Ordering::SeqCst), 0);
        assert_eq!(master_store.set_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn migrates_v1_vault_during_initialization_only_and_reopens_as_v2() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory
            .path()
            .join("redis")
            .join("connection-secrets.json");
        let secrets = password("old-redis-pass");
        let initial = Secrets::from([
            ("legacy-redis".into(), Some(secrets.clone())),
            ("deleted-redis".into(), None),
        ]);
        write_v1_vault(&path, &[77u8; 32], &initial);

        let master_store = Arc::new(MemoryMasterKeyStore::with_key(vec![9u8; 32]));
        let provider = Arc::new(MasterKeyProvider::new(master_store.clone()));
        crate::redis_ws::require_existing_master_key(directory.path(), &provider).unwrap();
        assert_eq!(master_store.get_calls.load(Ordering::SeqCst), 0);
        provider
            .derive_key(KeyDomain::TerminalDatabase, false)
            .unwrap();
        let legacy_keys = MemoryKeys::new(77);
        let vault = shared_vault(path.clone(), &provider);

        vault.initialize(&legacy_keys).unwrap();
        assert!(vault.key.lock().unwrap().is_some());
        let doc: EncryptedDocument =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(doc.version, VAULT_VERSION_V2);
        assert_eq!(legacy_keys.reads.load(Ordering::SeqCst), 1);
        assert_eq!(master_store.get_calls.load(Ordering::SeqCst), 1);

        assert_eq!(vault.read("legacy-redis").unwrap(), Some(secrets.clone()));
        assert_eq!(vault.read("deleted-redis").unwrap(), None);
        vault.write("another", &password("another-pass")).unwrap();
        vault.delete("another").unwrap();
        assert_eq!(master_store.get_calls.load(Ordering::SeqCst), 1);
        assert_eq!(legacy_keys.reads.load(Ordering::SeqCst), 1);

        let reopened_provider = Arc::new(MasterKeyProvider::new(master_store.clone()));
        reopened_provider
            .derive_key(KeyDomain::TerminalDatabase, false)
            .unwrap();
        let reopened = shared_vault(path.clone(), &reopened_provider);
        let legacy_after_restart = MemoryKeys::new(0);
        reopened.initialize(&legacy_after_restart).unwrap();
        assert_eq!(reopened.read("legacy-redis").unwrap(), Some(secrets));
        assert_eq!(legacy_after_restart.reads.load(Ordering::SeqCst), 0);
        assert_eq!(master_store.get_calls.load(Ordering::SeqCst), 2);
        assert_eq!(master_store.set_calls.load(Ordering::SeqCst), 0);

        // 运行中的进程遇到被换回的 v1 文件时拒绝读写，旧钥匙串只在启动阶段使用。
        write_v1_vault(&path, &[77u8; 32], &initial);
        let before = std::fs::read(&path).unwrap();
        assert!(reopened.read("legacy-redis").is_err());
        assert!(reopened
            .write("another", &password("another-pass"))
            .is_err());
        assert!(reopened.delete("legacy-redis").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(legacy_after_restart.reads.load(Ordering::SeqCst), 0);
        assert_eq!(master_store.get_calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn failed_v1_initialization_preserves_file_for_next_launch() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connection-secrets.json");
        let secrets = password("old-redis-pass");
        let initial = Secrets::from([("r1".into(), Some(secrets.clone()))]);
        write_v1_vault(&path, &[77u8; 32], &initial);
        let before = std::fs::read(&path).unwrap();

        let master_store = Arc::new(MemoryMasterKeyStore::with_key(vec![9u8; 32]));
        let provider = Arc::new(MasterKeyProvider::new(master_store.clone()));
        let vault = shared_vault(path.clone(), &provider);
        let wrong_legacy_key = MemoryKeys::new(55);
        assert!(vault.initialize(&wrong_legacy_key).is_err());
        assert_eq!(wrong_legacy_key.reads.load(Ordering::SeqCst), 1);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(vault.key.lock().unwrap().is_none());

        let reopened = shared_vault(path, &provider);
        reopened.initialize(&MemoryKeys::new(77)).unwrap();
        assert_eq!(reopened.read("r1").unwrap(), Some(secrets));
        assert_eq!(master_store.get_calls.load(Ordering::SeqCst), 1);
        assert_eq!(master_store.set_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn missing_or_wrong_master_key_on_v2_vault_fails_without_replacing_key_or_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory
            .path()
            .join("redis")
            .join("connection-secrets.json");
        let master_store = Arc::new(MemoryMasterKeyStore::with_key(vec![3u8; 32]));
        let provider = Arc::new(MasterKeyProvider::new(master_store));
        let vault = shared_vault(path.clone(), &provider);
        let secrets = password("keep-me");
        vault.write("r1", &secrets).unwrap();
        let before = std::fs::read(&path).unwrap();

        for stored_key in [None, Some(vec![7u8; 32])] {
            let store = Arc::new(match &stored_key {
                Some(key) => MemoryMasterKeyStore::with_key(key.clone()),
                None => MemoryMasterKeyStore::default(),
            });
            let provider = Arc::new(MasterKeyProvider::new(store.clone()));
            let preflight =
                crate::redis_ws::require_existing_master_key(directory.path(), &provider);
            if stored_key.is_none() {
                assert!(matches!(
                    preflight.unwrap_err().downcast_ref::<MasterKeyError>(),
                    Some(MasterKeyError::MissingKey)
                ));
                assert_eq!(store.get_calls.load(Ordering::SeqCst), 1);
                assert_eq!(store.set_calls.load(Ordering::SeqCst), 0);
            } else {
                preflight.unwrap();
            }
            let reopened = shared_vault(path.clone(), &provider);
            let legacy_keys = MemoryKeys::new(77);
            assert!(reopened.initialize(&legacy_keys).is_err());
            assert!(reopened.key.lock().unwrap().is_none());
            assert!(reopened.read("r1").is_err());
            assert!(reopened.write("r1", &secrets).is_err());
            assert!(reopened.delete("r1").is_err());
            assert_eq!(legacy_keys.reads.load(Ordering::SeqCst), 0);
            assert_eq!(store.stored_key(), stored_key);
            assert_eq!(store.set_calls.load(Ordering::SeqCst), 0);
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
    }
}
