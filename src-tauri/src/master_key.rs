use parking_lot::Mutex;
use std::sync::Arc;

use ring::{
    hkdf,
    rand::{SecureRandom, SystemRandom},
};
use thiserror::Error;

pub const KEYRING_SERVICE: &str = "com.connectstudio.desktop";
pub const MASTER_KEY_ACCOUNT: &str = "master-key-v1";
pub const KEY_BYTES: usize = 32;
const HKDF_SALT: &[u8] = b"connect-studio.master-key.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyDomain {
    TerminalDatabase,
    DbVault,
    RedisVault,
    EsVault,
    ApiVault,
}

impl KeyDomain {
    fn info(self) -> &'static [u8] {
        match self {
            Self::TerminalDatabase => b"terminal-database-v2",
            Self::DbVault => b"db-vault-v1",
            Self::RedisVault => b"redis-vault-v2",
            Self::ApiVault => b"api-vault-v1",
            Self::EsVault => b"es-secrets-vault-v1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MasterKeyError {
    #[error("无法访问系统凭据库，请解锁系统钥匙串/凭据库后重新启动；不会回退到明文存储")]
    StoreUnavailable,
    #[error("系统凭据库中的 Connect Studio 主密钥丢失，无法读取现有加密数据；请恢复系统凭据库，或在新安装中导入备份")]
    MissingKey,
    #[error("系统凭据库中的 Connect Studio 主密钥无效")]
    InvalidKey,
    #[error("生成 Connect Studio 主密钥失败")]
    KeyGenerationFailed,
}

pub trait MasterKeyStore: Send + Sync {
    fn get(&self) -> Result<Option<Vec<u8>>, MasterKeyError>;
    fn set(&self, key: &[u8]) -> Result<(), MasterKeyError>;
}

pub struct SystemMasterKeyStore {
    service: String,
    account: String,
}

impl SystemMasterKeyStore {
    pub fn connect_studio() -> Self {
        Self {
            service: KEYRING_SERVICE.to_owned(),
            account: MASTER_KEY_ACCOUNT.to_owned(),
        }
    }

    fn entry(&self) -> Result<keyring::Entry, MasterKeyError> {
        keyring::Entry::new(&self.service, &self.account)
            .map_err(|_| MasterKeyError::StoreUnavailable)
    }
}

impl MasterKeyStore for SystemMasterKeyStore {
    fn get(&self) -> Result<Option<Vec<u8>>, MasterKeyError> {
        match self.entry()?.get_secret() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(MasterKeyError::StoreUnavailable),
        }
    }

    fn set(&self, key: &[u8]) -> Result<(), MasterKeyError> {
        self.entry()?
            .set_secret(key)
            .map_err(|_| MasterKeyError::StoreUnavailable)
    }
}

struct KeyLen32;

impl hkdf::KeyType for KeyLen32 {
    fn len(&self) -> usize {
        KEY_BYTES
    }
}

pub fn derive_subkey(master_key: &[u8; KEY_BYTES], domain: KeyDomain) -> [u8; KEY_BYTES] {
    let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, HKDF_SALT);
    let prk = salt.extract(master_key);
    let info = [domain.info()];
    let okm = prk
        .expand(&info, KeyLen32)
        .expect("HKDF-SHA256 expand for 32 bytes cannot fail");
    let mut derived = [0u8; KEY_BYTES];
    okm.fill(&mut derived)
        .expect("HKDF-SHA256 fill for 32 bytes cannot fail");
    derived
}

/// 进程级共享主密钥提供器：整个 Connect Studio 仅访问单个系统钥匙串条目一次，
/// 并在进程内存中缓存，供各工作台派生独立子密钥。
pub struct MasterKeyProvider {
    store: Arc<dyn MasterKeyStore>,
    /// 成功读取的主密钥，或启动阶段固定下来的失败原因。
    cached: Mutex<Option<Result<[u8; KEY_BYTES], MasterKeyError>>>,
}

impl MasterKeyProvider {
    pub fn system() -> Self {
        Self::new(Arc::new(SystemMasterKeyStore::connect_studio()))
    }

    pub fn new(store: Arc<dyn MasterKeyStore>) -> Self {
        Self {
            store,
            cached: Mutex::new(None),
        }
    }

    pub fn load_master_key(&self, allow_create: bool) -> Result<[u8; KEY_BYTES], MasterKeyError> {
        let mut cached = self.cached.lock();
        if let Some(result) = *cached {
            return result;
        }
        if let Some(bytes) = self.store.get()? {
            let key: [u8; KEY_BYTES] = bytes.try_into().map_err(|_| MasterKeyError::InvalidKey)?;
            *cached = Some(Ok(key));
            return Ok(key);
        }
        if !allow_create {
            return Err(MasterKeyError::MissingKey);
        }
        let mut key = [0u8; KEY_BYTES];
        SystemRandom::new()
            .fill(&mut key)
            .map_err(|_| MasterKeyError::KeyGenerationFailed)?;
        self.store.set(&key)?;
        // 确认系统凭据库确实保存了主密钥，再允许写入密文。
        if self.store.get()?.as_deref() != Some(key.as_slice()) {
            return Err(MasterKeyError::StoreUnavailable);
        }
        *cached = Some(Ok(key));
        Ok(key)
    }

    /// 启动阶段未能取得主密钥时调用：本次运行内固定返回该错误，
    /// 不再访问系统凭据库，也不再创建新主密钥。
    pub fn disable(&self, error: MasterKeyError) {
        *self.cached.lock() = Some(Err(error));
    }

    pub fn derive_key(
        &self,
        domain: KeyDomain,
        allow_create: bool,
    ) -> Result<[u8; KEY_BYTES], MasterKeyError> {
        let master = self.load_master_key(allow_create)?;
        Ok(derive_subkey(&master, domain))
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    pub struct MemoryMasterKeyStore {
        key: Mutex<Option<Vec<u8>>>,
        pub get_calls: AtomicUsize,
        pub set_calls: AtomicUsize,
        pub fail_get: bool,
        pub fail_set: bool,
        pub drop_writes: bool,
    }

    impl MemoryMasterKeyStore {
        pub fn with_key(key: Vec<u8>) -> Self {
            Self {
                key: Mutex::new(Some(key)),
                ..Self::default()
            }
        }

        pub fn dropping_writes() -> Self {
            Self {
                drop_writes: true,
                ..Self::default()
            }
        }

        pub fn stored_key(&self) -> Option<Vec<u8>> {
            self.key.lock().clone()
        }
    }

    impl MasterKeyStore for MemoryMasterKeyStore {
        fn get(&self) -> Result<Option<Vec<u8>>, MasterKeyError> {
            self.get_calls.fetch_add(1, Ordering::SeqCst);
            if self.fail_get {
                return Err(MasterKeyError::StoreUnavailable);
            }
            Ok(self.key.lock().clone())
        }

        fn set(&self, key: &[u8]) -> Result<(), MasterKeyError> {
            self.set_calls.fetch_add(1, Ordering::SeqCst);
            if self.fail_set {
                return Err(MasterKeyError::StoreUnavailable);
            }
            if !self.drop_writes {
                *self.key.lock() = Some(key.to_vec());
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{test_support::MemoryMasterKeyStore, *};
    use std::sync::atomic::Ordering;

    #[test]
    fn existing_master_key_is_read_once_and_cached_across_all_domains() {
        let store = Arc::new(MemoryMasterKeyStore::with_key(vec![9u8; KEY_BYTES]));
        let provider = MasterKeyProvider::new(store.clone());

        let terminal_key = provider
            .derive_key(KeyDomain::TerminalDatabase, false)
            .unwrap();
        let db_key = provider.derive_key(KeyDomain::DbVault, false).unwrap();
        let redis_key = provider.derive_key(KeyDomain::RedisVault, false).unwrap();
        let es_key = provider.derive_key(KeyDomain::EsVault, false).unwrap();
        let api_key = provider.derive_key(KeyDomain::ApiVault, false).unwrap();
        assert!(![terminal_key, db_key, redis_key, es_key].contains(&api_key));
        let terminal_key_again = provider
            .derive_key(KeyDomain::TerminalDatabase, false)
            .unwrap();

        assert_eq!(store.get_calls.load(Ordering::SeqCst), 1);
        assert_eq!(store.set_calls.load(Ordering::SeqCst), 0);
        assert_eq!(terminal_key, terminal_key_again);
        assert_ne!(terminal_key, db_key);
        assert_ne!(db_key, redis_key);
        assert_ne!(db_key, es_key);
        assert_ne!(terminal_key, redis_key);
        assert_ne!(terminal_key, es_key);
        assert_ne!(redis_key, es_key);
        assert_ne!(terminal_key, [9u8; KEY_BYTES]);
    }

    #[test]
    fn missing_key_with_allow_create_false_does_not_generate_replacement() {
        let store = Arc::new(MemoryMasterKeyStore::default());
        let provider = MasterKeyProvider::new(store.clone());

        assert_eq!(
            provider.derive_key(KeyDomain::TerminalDatabase, false),
            Err(MasterKeyError::MissingKey)
        );
        assert!(store.stored_key().is_none());
        assert_eq!(store.set_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn invalid_key_length_fails_without_caching_or_overwriting() {
        let store = Arc::new(MemoryMasterKeyStore::with_key(vec![7u8; 31]));
        let provider = MasterKeyProvider::new(store.clone());

        assert_eq!(
            provider.derive_key(KeyDomain::EsVault, true),
            Err(MasterKeyError::InvalidKey)
        );
        assert_eq!(store.stored_key(), Some(vec![7u8; 31]));
        assert_eq!(store.set_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn failed_persistence_readback_returns_store_unavailable() {
        let store = Arc::new(MemoryMasterKeyStore::dropping_writes());
        let provider = MasterKeyProvider::new(store.clone());

        assert_eq!(
            provider.derive_key(KeyDomain::RedisVault, true),
            Err(MasterKeyError::StoreUnavailable)
        );
        assert!(store.stored_key().is_none());
    }
}
