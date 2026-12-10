use std::{
    collections::BTreeMap,
    io::ErrorKind,
    path::PathBuf,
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

/// Legacy v1 Redis keychain store (kept only for one-time v1 -> v2 migration).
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

    fn write_key(&self, key: &[u8]) -> Result<(), AppError> {
        self.entry()?
            .set_secret(key)
            .map_err(|_| AppError::PersistenceFailed)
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
    legacy_keys: Option<Arc<dyn VaultKeyStore>>,
    legacy: Arc<dyn SecretStore>,
    // Shared by every connection for this process, never sent to the frontend.
    key: Mutex<Option<LessSafeKey>>,
}

impl CredentialVault {
    pub fn new(path: PathBuf, keys: Arc<dyn VaultKeyStore>, legacy: Arc<dyn SecretStore>) -> Self {
        Self {
            path,
            keys,
            legacy_keys: None,
            legacy,
            key: Mutex::new(None),
        }
    }

    pub fn with_legacy_keys(
        path: PathBuf,
        keys: Arc<dyn VaultKeyStore>,
        legacy_keys: Arc<dyn VaultKeyStore>,
        legacy: Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            path,
            keys,
            legacy_keys: Some(legacy_keys),
            legacy,
            key: Mutex::new(None),
        }
    }

    fn unlock<'a>(
        &self,
        cached: &'a mut Option<LessSafeKey>,
        allow_create: bool,
    ) -> Result<&'a LessSafeKey, AppError> {
        if cached.is_none() {
            let bytes = self.keys.load_or_create_key(allow_create)?;
            let key = UnboundKey::new(&aead::AES_256_GCM, &bytes)
                .map_err(|_| AppError::PersistenceFailed)?;
            *cached = Some(LessSafeKey::new(key));
        }
        cached.as_ref().ok_or(AppError::PersistenceFailed)
    }

    fn load(&self, key: &mut Option<LessSafeKey>) -> Result<(Secrets, bool), AppError> {
        let raw = match read_private_file(&self.path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok((Secrets::new(), false)),
            Err(_) => return Err(AppError::PersistenceFailed),
        };
        let document: EncryptedDocument =
            serde_json::from_str(&raw).map_err(|_| AppError::PersistenceFailed)?;
        let nonce: [u8; aead::NONCE_LEN] = STANDARD
            .decode(document.nonce)
            .map_err(|_| AppError::PersistenceFailed)?
            .try_into()
            .map_err(|_| AppError::PersistenceFailed)?;
        let mut ciphertext = STANDARD
            .decode(document.ciphertext)
            .map_err(|_| AppError::PersistenceFailed)?;

        match document.version {
            VAULT_VERSION_V2 => {
                // An existing vault with a missing key is an error, never a new empty vault.
                let plaintext = self.unlock(key, false)?.open_in_place(
                    Nonce::assume_unique_for_key(nonce),
                    Aad::from(VAULT_AAD_V2),
                    &mut ciphertext,
                );
                match plaintext {
                    Ok(plaintext) => {
                        let secrets = serde_json::from_slice(plaintext)
                            .map_err(|_| AppError::PersistenceFailed)?;
                        Ok((secrets, false))
                    }
                    Err(_) => {
                        *key = None;
                        Err(AppError::PersistenceFailed)
                    }
                }
            }
            VAULT_VERSION_V1 => {
                if let Some(legacy_keys) = self.legacy_keys.as_ref() {
                    let legacy_bytes = legacy_keys
                        .read_key()?
                        .ok_or(AppError::PersistenceFailed)?;
                    let legacy_unbound = UnboundKey::new(&aead::AES_256_GCM, &legacy_bytes)
                        .map_err(|_| AppError::PersistenceFailed)?;
                    let legacy_key = LessSafeKey::new(legacy_unbound);
                    let plaintext = legacy_key
                        .open_in_place(
                            Nonce::assume_unique_for_key(nonce),
                            Aad::from(VAULT_AAD_V1),
                            &mut ciphertext,
                        )
                        .map_err(|_| AppError::PersistenceFailed)?;
                    let secrets = serde_json::from_slice(plaintext)
                        .map_err(|_| AppError::PersistenceFailed)?;
                    Ok((secrets, true))
                } else {
                    let plaintext = self.unlock(key, false)?.open_in_place(
                        Nonce::assume_unique_for_key(nonce),
                        Aad::from(VAULT_AAD_V1),
                        &mut ciphertext,
                    );
                    match plaintext {
                        Ok(plaintext) => {
                            let secrets = serde_json::from_slice(plaintext)
                                .map_err(|_| AppError::PersistenceFailed)?;
                            Ok((secrets, false))
                        }
                        Err(_) => {
                            *key = None;
                            Err(AppError::PersistenceFailed)
                        }
                    }
                }
            }
            _ => Err(AppError::PersistenceFailed),
        }
    }

    fn save(&self, secrets: &Secrets, key: &mut Option<LessSafeKey>) -> Result<(), AppError> {
        let key = self.unlock(key, true)?;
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
    fn read(&self, connection_id: &str) -> Result<Option<ConnectionSecrets>, AppError> {
        let mut key = self.key.lock().map_err(|_| AppError::PersistenceFailed)?;
        let _file_lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::PersistenceFailed)?;
        let (mut secrets, needs_v2_upgrade) = self.load(&mut key)?;
        if needs_v2_upgrade {
            // Re-encrypt v1 vault immediately onto the unified master key so future launches
            // never prompt for the legacy Redis keychain entry again.
            self.save(&secrets, &mut key)?;
        }
        if let Some(value) = secrets.get(connection_id) {
            return Ok(value.clone());
        }
        let legacy = self.legacy.read(connection_id)?;
        if let Some(value) = legacy.as_ref() {
            secrets.insert(connection_id.to_owned(), Some(value.clone()));
            // Copy first. Retain the old entry for compatibility until explicit deletion;
            // deleting a macOS keychain entry can itself prompt for authorization again.
            self.save(&secrets, &mut key)?;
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
        let (mut stored, _) = self.load(&mut key)?;
        stored.insert(connection_id.to_owned(), Some(secrets.clone()));
        self.save(&stored, &mut key)
    }

    fn delete(&self, connection_id: &str) -> Result<(), AppError> {
        let mut key = self.key.lock().map_err(|_| AppError::PersistenceFailed)?;
        let _file_lock = lock_private_file(&self.path.with_extension("lock"))
            .map_err(|_| AppError::PersistenceFailed)?;
        let (mut stored, _) = self.load(&mut key)?;
        stored.insert(connection_id.to_owned(), None);
        // Commit the tombstone before cleanup, so interruption cannot revive old secrets.
        self.save(&stored, &mut key)?;
        self.legacy.delete(connection_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::master_key::test_support::MemoryMasterKeyStore;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MemoryKeys {
        key: Vec<u8>,
        reads: AtomicUsize,
    }

    impl MemoryKeys {
        fn new(byte: u8) -> Self {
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
            Ok(())
        }
    }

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

    fn write_v1_vault(path: &PathBuf, legacy_key: &[u8; 32], secrets: &Secrets) {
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

    #[test]
    fn fresh_vault_with_shared_master_key_never_reads_legacy_redis_key() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connection-secrets.json");
        let master_store = Arc::new(MemoryMasterKeyStore::with_key(vec![5u8; 32]));
        let master_provider = Arc::new(MasterKeyProvider::new(master_store.clone()));
        let legacy_keys = Arc::new(MemoryKeys::new(88));
        let vault = CredentialVault::with_legacy_keys(
            path.clone(),
            Arc::new(SharedMasterVaultKeyStore::new(master_provider)),
            legacy_keys.clone(),
            Arc::new(EmptyLegacy),
        );

        vault
            .write(
                "redis-1",
                &ConnectionSecrets {
                    password: Some("redis-secret".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(legacy_keys.reads.load(Ordering::SeqCst), 0);
        assert_eq!(master_store.get_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            vault.read("redis-1").unwrap().unwrap().password.as_deref(),
            Some("redis-secret")
        );
        assert_eq!(legacy_keys.reads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn migrates_v1_vault_to_v2_on_first_read_and_never_reads_legacy_key_again() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connection-secrets.json");
        let mut initial = Secrets::new();
        initial.insert(
            "legacy-redis".into(),
            Some(ConnectionSecrets {
                password: Some("old-redis-pass".into()),
                ..Default::default()
            }),
        );
        write_v1_vault(&path, &[77u8; 32], &initial);

        let master_store = Arc::new(MemoryMasterKeyStore::with_key(vec![9u8; 32]));
        let master_provider = Arc::new(MasterKeyProvider::new(master_store.clone()));
        let legacy_keys = Arc::new(MemoryKeys::new(77));
        let vault = CredentialVault::with_legacy_keys(
            path.clone(),
            Arc::new(SharedMasterVaultKeyStore::new(master_provider)),
            legacy_keys.clone(),
            Arc::new(EmptyLegacy),
        );

        assert_eq!(
            vault
                .read("legacy-redis")
                .unwrap()
                .unwrap()
                .password
                .as_deref(),
            Some("old-redis-pass")
        );
        assert_eq!(legacy_keys.reads.load(Ordering::SeqCst), 1);

        let doc: EncryptedDocument =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(doc.version, VAULT_VERSION_V2);

        // Reopen in a fresh vault instance: legacy key must never be read again.
        let legacy_keys_after = Arc::new(MemoryKeys::new(77));
        let reopened_provider = Arc::new(MasterKeyProvider::new(master_store));
        let reopened = CredentialVault::with_legacy_keys(
            path,
            Arc::new(SharedMasterVaultKeyStore::new(reopened_provider)),
            legacy_keys_after.clone(),
            Arc::new(EmptyLegacy),
        );
        assert_eq!(
            reopened
                .read("legacy-redis")
                .unwrap()
                .unwrap()
                .password
                .as_deref(),
            Some("old-redis-pass")
        );
        assert_eq!(legacy_keys_after.reads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn missing_master_key_on_v2_vault_fails_without_replacing_key_or_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connection-secrets.json");
        let master_store = Arc::new(MemoryMasterKeyStore::with_key(vec![3u8; 32]));
        let vault = CredentialVault::with_legacy_keys(
            path.clone(),
            Arc::new(SharedMasterVaultKeyStore::new(Arc::new(
                MasterKeyProvider::new(master_store),
            ))),
            Arc::new(MemoryKeys::new(77)),
            Arc::new(EmptyLegacy),
        );
        vault
            .write(
                "r1",
                &ConnectionSecrets {
                    password: Some("keep-me".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let before = std::fs::read_to_string(&path).unwrap();

        let missing_store = Arc::new(MemoryMasterKeyStore::default());
        let reopened = CredentialVault::with_legacy_keys(
            path.clone(),
            Arc::new(SharedMasterVaultKeyStore::new(Arc::new(
                MasterKeyProvider::new(missing_store.clone()),
            ))),
            Arc::new(MemoryKeys::new(77)),
            Arc::new(EmptyLegacy),
        );
        assert!(reopened.read("r1").is_err());
        assert!(missing_store.stored_key().is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }
}
