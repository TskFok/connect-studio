use parking_lot::Mutex;
use std::{
    collections::HashMap,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
};

use base64::{engine::general_purpose::STANDARD, Engine};
use keyring::{Entry, Error as KeyringError};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};

use crate::shared::{
    master_key::{KeyDomain, MasterKeyProvider, KEYRING_SERVICE},
    private_files::{
        lock_private_file, prepare_private_dir_and_files, read_private_file, write_private_file,
    },
};

use super::{
    ai_api_key_for_url, ai_api_key_vault_key, bind_legacy_ai_api_key_origin, password_vault_key,
    secret_vault_key, SecretsMigrationHint, SecretsVault, SecretsVaultStatus, AI_API_KEY_ACCOUNT,
    AI_CONFIG_SCOPE, SSH_AUTH_SECRET_KEY, VAULT_VERSION,
};

const LEGACY_VAULT_ACCOUNT: &str = "es-secrets-vault";
const FILE_VERSION: u32 = 1;
const FILE_AAD: &[u8] = b"connect-studio.es-secrets-vault.v1";
const VAULT_FILE_NAME: &str = "secrets-vault.json";
const VAULT_LOCK_NAME: &str = "secrets-vault.lock";

#[derive(Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
struct EncryptedEsVaultDocument {
    version: u32,
    nonce: String,
    ciphertext: String,
}

pub(super) trait LegacyEsKeychain: Send + Sync {
    fn read_unified_vault(&self) -> Result<Option<SecretsVault>, String>;
    fn read_scoped_secret(&self, scope: &str, account: &str) -> Result<Option<String>, String>;
}

struct SystemLegacyEsKeychain;

impl SystemLegacyEsKeychain {
    fn legacy_service_name_for(scope: &str) -> String {
        format!("{KEYRING_SERVICE}.es.{scope}")
    }
}

impl LegacyEsKeychain for SystemLegacyEsKeychain {
    fn read_unified_vault(&self) -> Result<Option<SecretsVault>, String> {
        let entry =
            Entry::new(KEYRING_SERVICE, LEGACY_VAULT_ACCOUNT).map_err(|error| error.to_string())?;
        match entry.get_password() {
            Ok(json) => serde_json::from_str(&json)
                .map(Some)
                .map_err(|error| error.to_string()),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn read_scoped_secret(&self, scope: &str, account: &str) -> Result<Option<String>, String> {
        let entry = Entry::new(&Self::legacy_service_name_for(scope), account)
            .map_err(|error| error.to_string())?;
        match entry.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }
}

struct VaultCache {
    loaded: bool,
    migrated_from_keychain: bool,
    vault: SecretsVault,
}

impl Default for VaultCache {
    fn default() -> Self {
        Self {
            loaded: false,
            migrated_from_keychain: false,
            vault: SecretsVault {
                version: VAULT_VERSION,
                values: HashMap::new(),
            },
        }
    }
}

/// ES 凭据金库：使用 Connect Studio 统一主密钥派生子密钥加密保存于应用私有文件
/// `app_data_dir/es/secrets-vault.json`，避免重复读写系统钥匙串触发多次密码弹窗。
pub struct EsSecretsVault {
    path: PathBuf,
    master_key: Arc<MasterKeyProvider>,
    legacy: Arc<dyn LegacyEsKeychain>,
    cache: Mutex<VaultCache>,
}

impl EsSecretsVault {
    pub fn open_in_dir(
        es_data_dir: &Path,
        master_key: Arc<MasterKeyProvider>,
    ) -> Result<Self, String> {
        prepare_private_dir_and_files(es_data_dir, &[VAULT_FILE_NAME, VAULT_LOCK_NAME])
            .map_err(|error| format!("初始化 ES 私密存储目录失败: {error}"))?;
        Ok(Self::with_legacy(
            es_data_dir.join(VAULT_FILE_NAME),
            master_key,
            Arc::new(SystemLegacyEsKeychain),
        ))
    }

    pub(super) fn with_legacy(
        path: PathBuf,
        master_key: Arc<MasterKeyProvider>,
        legacy: Arc<dyn LegacyEsKeychain>,
    ) -> Self {
        Self {
            path,
            master_key,
            legacy,
            cache: Mutex::new(VaultCache::default()),
        }
    }

    /// 供整体备份的还原测试使用，不读取系统钥匙串。
    #[cfg(all(test, unix))]
    pub(crate) fn without_legacy_keychain(
        path: PathBuf,
        master_key: Arc<MasterKeyProvider>,
    ) -> Self {
        struct Empty;
        impl LegacyEsKeychain for Empty {
            fn read_unified_vault(&self) -> Result<Option<SecretsVault>, String> {
                Ok(None)
            }
            fn read_scoped_secret(&self, _: &str, _: &str) -> Result<Option<String>, String> {
                Ok(None)
            }
        }
        Self::with_legacy(path, master_key, Arc::new(Empty))
    }

    fn lock_path(&self) -> PathBuf {
        self.path.with_extension("lock")
    }

    fn read_encrypted_file(&self) -> Result<Option<SecretsVault>, String> {
        let raw = match read_private_file(&self.path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("读取 ES 凭据金库文件失败: {error}")),
        };
        let document: EncryptedEsVaultDocument =
            serde_json::from_str(&raw).map_err(|error| format!("解析 ES 凭据金库失败: {error}"))?;
        if document.version != FILE_VERSION {
            return Err(format!("不支持的 ES 凭据金库版本: {}", document.version));
        }
        let nonce: [u8; aead::NONCE_LEN] = STANDARD
            .decode(document.nonce)
            .map_err(|_| "ES 凭据金库 nonce 无效".to_string())?
            .try_into()
            .map_err(|_| "ES 凭据金库 nonce 长度无效".to_string())?;
        let mut ciphertext = STANDARD
            .decode(document.ciphertext)
            .map_err(|_| "ES 凭据金库密文编码无效".to_string())?;

        // 已存在加密金库文件时，绝不自动生成新主密钥覆盖。
        let derived = self
            .master_key
            .derive_key(KeyDomain::EsVault, false)
            .map_err(|error| error.to_string())?;
        let unbound = UnboundKey::new(&aead::AES_256_GCM, &derived)
            .map_err(|_| "初始化 ES 加密密钥失败".to_string())?;
        let key = LessSafeKey::new(unbound);
        let plaintext = key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(FILE_AAD),
                &mut ciphertext,
            )
            .map_err(|_| "ES 凭据金库解密失败：密钥不匹配或文件已损坏".to_string())?;
        serde_json::from_slice(plaintext)
            .map(Some)
            .map_err(|error| format!("反序列化 ES 凭据金库失败: {error}"))
    }

    fn write_encrypted_file(&self, vault: &SecretsVault) -> Result<(), String> {
        let derived = self
            .master_key
            .derive_key(KeyDomain::EsVault, true)
            .map_err(|error| error.to_string())?;
        let unbound = UnboundKey::new(&aead::AES_256_GCM, &derived)
            .map_err(|_| "初始化 ES 加密密钥失败".to_string())?;
        let key = LessSafeKey::new(unbound);
        let mut ciphertext = serde_json::to_vec(vault)
            .map_err(|error| format!("序列化 ES 凭据金库失败: {error}"))?;
        let mut nonce = [0u8; aead::NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "生成 ES 凭据金库随机数失败".to_string())?;
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(FILE_AAD),
            &mut ciphertext,
        )
        .map_err(|_| "加密 ES 凭据金库失败".to_string())?;
        let document = EncryptedEsVaultDocument {
            version: FILE_VERSION,
            nonce: STANDARD.encode(nonce),
            ciphertext: STANDARD.encode(ciphertext),
        };
        let encoded = serde_json::to_vec(&document)
            .map_err(|error| format!("编码 ES 凭据金库失败: {error}"))?;
        write_private_file(&self.path, &encoded)
            .map_err(|error| format!("写入 ES 凭据金库文件失败: {error}"))
    }

    fn migrate_legacy_scoped_entries(
        &self,
        vault: &mut SecretsVault,
        hint: &SecretsMigrationHint,
    ) -> Result<u32, String> {
        let mut migrated = 0_u32;
        let ai_key = ai_api_key_vault_key();

        if let std::collections::hash_map::Entry::Vacant(e) = vault.values.entry(ai_key) {
            if let Some(value) = self
                .legacy
                .read_scoped_secret(AI_CONFIG_SCOPE, AI_API_KEY_ACCOUNT)?
            {
                e.insert(value);
                migrated += 1;
            }
        }

        for connection in &hint.connections {
            let key = password_vault_key(&connection.connection_id, &connection.username);
            if vault.values.contains_key(&key) {
                continue;
            }
            if let Some(value) = self
                .legacy
                .read_scoped_secret(&connection.connection_id, &connection.username)?
            {
                vault.values.insert(key, value);
                migrated += 1;
            }
        }

        for profile_id in &hint.ssh_profile_ids {
            let key = secret_vault_key(profile_id, SSH_AUTH_SECRET_KEY);
            if vault.values.contains_key(&key) {
                continue;
            }
            if let Some(value) = self
                .legacy
                .read_scoped_secret(profile_id, SSH_AUTH_SECRET_KEY)?
            {
                vault.values.insert(key, value);
                migrated += 1;
            }
        }

        Ok(migrated)
    }

    fn ensure_loaded_locked(&self, cache: &mut VaultCache) -> Result<(), String> {
        if cache.loaded {
            return Ok(());
        }
        let _file_lock = lock_private_file(&self.lock_path())
            .map_err(|error| format!("锁定 ES 凭据金库失败: {error}"))?;
        if let Some(vault) = self.read_encrypted_file()? {
            cache.vault = vault;
            cache.loaded = true;
            cache.migrated_from_keychain = true;
            return Ok(());
        }
        let legacy_vault = self.legacy.read_unified_vault()?;
        cache.vault = legacy_vault.unwrap_or(SecretsVault {
            version: VAULT_VERSION,
            values: HashMap::new(),
        });
        cache.loaded = true;
        cache.migrated_from_keychain = false;
        Ok(())
    }

    pub(super) fn load_vault(
        &self,
        hint: &SecretsMigrationHint,
    ) -> Result<SecretsVaultStatus, String> {
        let mut cache = self.cache.lock();
        let _file_lock = lock_private_file(&self.lock_path())
            .map_err(|error| format!("锁定 ES 凭据金库失败: {error}"))?;

        let mut migrated_legacy_entries = 0_u32;
        if !cache.loaded {
            if let Some(mut vault) = self.read_encrypted_file()? {
                let bound_ai_origin =
                    bind_legacy_ai_api_key_origin(&mut vault, hint.ai_base_url.as_deref());
                if bound_ai_origin {
                    self.write_encrypted_file(&vault)?;
                }
                cache.vault = vault;
                cache.loaded = true;
                cache.migrated_from_keychain = true;
            } else {
                let mut draft = self.legacy.read_unified_vault()?.unwrap_or(SecretsVault {
                    version: VAULT_VERSION,
                    values: HashMap::new(),
                });
                migrated_legacy_entries = self.migrate_legacy_scoped_entries(&mut draft, hint)?;
                bind_legacy_ai_api_key_origin(&mut draft, hint.ai_base_url.as_deref());
                // 首次迁移后（即便为空）即落盘加密文件，后续启动不再访问旧钥匙串条目。
                self.write_encrypted_file(&draft)?;
                cache.vault = draft;
                cache.loaded = true;
                cache.migrated_from_keychain = true;
            }
        } else if !cache.migrated_from_keychain {
            let mut draft = cache.vault.clone();
            migrated_legacy_entries = self.migrate_legacy_scoped_entries(&mut draft, hint)?;
            bind_legacy_ai_api_key_origin(&mut draft, hint.ai_base_url.as_deref());
            self.write_encrypted_file(&draft)?;
            cache.vault = draft;
            cache.migrated_from_keychain = true;
        } else {
            let mut draft = cache.vault.clone();
            if bind_legacy_ai_api_key_origin(&mut draft, hint.ai_base_url.as_deref()) {
                self.write_encrypted_file(&draft)?;
                cache.vault = draft;
            }
        }

        let ai_api_key_configured = hint
            .ai_base_url
            .as_deref()
            .and_then(|url| ai_api_key_for_url(&cache.vault, url).ok().flatten())
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);

        Ok(SecretsVaultStatus {
            ai_api_key_configured,
            migrated_legacy_entries,
        })
    }

    pub(super) fn backup_values(
        &self,
    ) -> Result<std::collections::BTreeMap<String, String>, String> {
        self.with_read(|vault| {
            vault
                .values
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
    }

    pub(super) fn restore_backup_values(
        &self,
        values: &std::collections::BTreeMap<String, String>,
    ) -> Result<(), String> {
        self.with_mut(|vault| {
            vault.values = values
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            Ok(())
        })
    }

    pub(super) fn with_read<F, R>(&self, operation: F) -> Result<R, String>
    where
        F: FnOnce(&SecretsVault) -> R,
    {
        let mut cache = self.cache.lock();
        self.ensure_loaded_locked(&mut cache)?;
        Ok(operation(&cache.vault))
    }

    pub(super) fn with_mut<F>(&self, operation: F) -> Result<(), String>
    where
        F: FnOnce(&mut SecretsVault) -> Result<(), String>,
    {
        let mut cache = self.cache.lock();
        self.ensure_loaded_locked(&mut cache)?;
        let _file_lock = lock_private_file(&self.lock_path())
            .map_err(|error| format!("锁定 ES 凭据金库失败: {error}"))?;
        let mut draft = cache.vault.clone();
        operation(&mut draft)?;
        self.write_encrypted_file(&draft)?;
        cache.vault = draft;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        es::ConnectionPasswordHint,
        redis_ws::persistence::{
            ConnectionSecrets, CredentialVault, MemoryKeys, NoopSecretStore, SecretStore,
            SharedMasterVaultKeyStore,
        },
        shared::master_key::test_support::MemoryMasterKeyStore,
        terminal::db::{connection, migration},
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MemoryLegacyEsKeychain {
        unified: Option<SecretsVault>,
        scoped: HashMap<(String, String), String>,
        fail_unified: bool,
        unified_reads: AtomicUsize,
        scoped_reads: AtomicUsize,
    }

    impl Default for MemoryLegacyEsKeychain {
        fn default() -> Self {
            Self {
                unified: None,
                scoped: HashMap::new(),
                fail_unified: false,
                unified_reads: AtomicUsize::new(0),
                scoped_reads: AtomicUsize::new(0),
            }
        }
    }

    impl LegacyEsKeychain for MemoryLegacyEsKeychain {
        fn read_unified_vault(&self) -> Result<Option<SecretsVault>, String> {
            self.unified_reads.fetch_add(1, Ordering::SeqCst);
            if self.fail_unified {
                return Err("keychain locked".into());
            }
            Ok(self.unified.clone())
        }

        fn read_scoped_secret(&self, scope: &str, account: &str) -> Result<Option<String>, String> {
            self.scoped_reads.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .scoped
                .get(&(scope.to_string(), account.to_string()))
                .cloned())
        }
    }

    fn empty_hint() -> SecretsMigrationHint {
        SecretsMigrationHint {
            connections: vec![],
            ssh_profile_ids: vec![],
            ai_base_url: None,
        }
    }

    #[test]
    fn migrates_legacy_keychain_vault_to_encrypted_file_and_stops_touching_legacy_keychain() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(VAULT_FILE_NAME);
        let master_store = Arc::new(MemoryMasterKeyStore::with_key(vec![31u8; 32]));
        let master_provider = Arc::new(MasterKeyProvider::new(master_store.clone()));

        let mut legacy_unified = SecretsVault {
            version: VAULT_VERSION,
            values: HashMap::new(),
        };
        legacy_unified.values.insert(
            password_vault_key("es-1", "elastic"),
            "super-secret-es-password".into(),
        );
        let mut scoped = HashMap::new();
        scoped.insert(
            ("ssh-1".to_string(), SSH_AUTH_SECRET_KEY.to_string()),
            "legacy-ssh-passphrase".into(),
        );
        let legacy = Arc::new(MemoryLegacyEsKeychain {
            unified: Some(legacy_unified),
            scoped,
            ..Default::default()
        });

        let vault = EsSecretsVault::with_legacy(path.clone(), master_provider, legacy.clone());
        let status = vault
            .load_vault(&SecretsMigrationHint {
                connections: vec![ConnectionPasswordHint {
                    connection_id: "es-1".into(),
                    username: "elastic".into(),
                }],
                ssh_profile_ids: vec!["ssh-1".into()],
                ai_base_url: None,
            })
            .unwrap();
        assert_eq!(status.migrated_legacy_entries, 1);
        assert_eq!(legacy.unified_reads.load(Ordering::SeqCst), 1);
        assert_eq!(legacy.scoped_reads.load(Ordering::SeqCst), 2); // ai key + ssh-1 (es-1 already in unified)

        let raw_file = std::fs::read_to_string(&path).unwrap();
        assert!(!raw_file.contains("super-secret-es-password"));
        assert!(!raw_file.contains("legacy-ssh-passphrase"));

        // Reopen in a fresh process: zero legacy keychain reads!
        let legacy_after = Arc::new(MemoryLegacyEsKeychain::default());
        let reopened = EsSecretsVault::with_legacy(
            path,
            Arc::new(MasterKeyProvider::new(master_store)),
            legacy_after.clone(),
        );
        reopened.load_vault(&empty_hint()).unwrap();
        assert_eq!(legacy_after.unified_reads.load(Ordering::SeqCst), 0);
        assert_eq!(legacy_after.scoped_reads.load(Ordering::SeqCst), 0);
        assert_eq!(
            reopened
                .with_read(|v| v
                    .values
                    .get(&password_vault_key("es-1", "elastic"))
                    .cloned())
                .unwrap()
                .as_deref(),
            Some("super-secret-es-password")
        );
        assert_eq!(
            reopened
                .with_read(|v| v
                    .values
                    .get(&secret_vault_key("ssh-1", SSH_AUTH_SECRET_KEY))
                    .cloned())
                .unwrap()
                .as_deref(),
            Some("legacy-ssh-passphrase")
        );
    }

    #[test]
    fn failed_legacy_keychain_read_does_not_create_empty_encrypted_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(VAULT_FILE_NAME);
        let master_store = Arc::new(MemoryMasterKeyStore::with_key(vec![41u8; 32]));
        let legacy = Arc::new(MemoryLegacyEsKeychain {
            fail_unified: true,
            ..Default::default()
        });
        let vault = EsSecretsVault::with_legacy(
            path.clone(),
            Arc::new(MasterKeyProvider::new(master_store)),
            legacy,
        );
        assert!(vault.load_vault(&empty_hint()).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn missing_master_key_on_existing_file_fails_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(VAULT_FILE_NAME);
        let master_store = Arc::new(MemoryMasterKeyStore::with_key(vec![51u8; 32]));
        let vault = EsSecretsVault::with_legacy(
            path.clone(),
            Arc::new(MasterKeyProvider::new(master_store)),
            Arc::new(MemoryLegacyEsKeychain::default()),
        );
        vault.load_vault(&empty_hint()).unwrap();
        vault
            .with_mut(|v| {
                v.values
                    .insert(password_vault_key("es-1", "admin"), "keep-secret".into());
                Ok(())
            })
            .unwrap();
        let before = std::fs::read_to_string(&path).unwrap();

        let missing_store = Arc::new(MemoryMasterKeyStore::default());
        let reopened = EsSecretsVault::with_legacy(
            path.clone(),
            Arc::new(MasterKeyProvider::new(missing_store.clone())),
            Arc::new(MemoryLegacyEsKeychain::default()),
        );
        assert!(reopened.load_vault(&empty_hint()).is_err());
        assert!(missing_store.stored_key().is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn terminal_redis_and_es_share_one_master_key_read_per_launch() {
        let dir = tempfile::tempdir().unwrap();
        let redis_path = dir.path().join("redis").join("connection-secrets.json");
        let master_store = Arc::new(MemoryMasterKeyStore::with_key(vec![61u8; 32]));
        let legacy_redis_keys = MemoryKeys::new(91);

        // First launch: initialize Terminal DB, ES vault, and Redis vault.
        {
            let provider = Arc::new(MasterKeyProvider::new(master_store.clone()));

            let db_path = dir.path().join("terminal.db");
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            migration::run_migrations(&conn).unwrap();
            crate::terminal::db::credentials::initialize(&conn, &provider).unwrap();
            connection::create(
                &conn,
                &crate::terminal::models::CreateConnectionRequest {
                    name: "prod".into(),
                    host: "10.0.0.1".into(),
                    port: 22,
                    username: "root".into(),
                    auth_type: crate::terminal::models::AuthType::Password,
                    password: Some("term-pass".into()),
                    private_key: None,
                    private_key_passphrase: None,
                    group_id: None,
                    keepalive_interval_secs: 30,
                    keepalive_max: 3,
                    is_important: false,
                },
            )
            .unwrap();

            let es_vault = EsSecretsVault::with_legacy(
                dir.path().join("es-secrets.json"),
                provider.clone(),
                Arc::new(MemoryLegacyEsKeychain::default()),
            );
            es_vault.load_vault(&empty_hint()).unwrap();
            es_vault
                .with_mut(|v| {
                    v.values
                        .insert(password_vault_key("es-1", "elastic"), "es-pass".into());
                    Ok(())
                })
                .unwrap();

            let redis_vault = CredentialVault::new(
                redis_path.clone(),
                Arc::new(SharedMasterVaultKeyStore::new(provider.clone())),
                Arc::new(NoopSecretStore),
            );
            redis_vault.initialize(&legacy_redis_keys).unwrap();
            redis_vault
                .write(
                    "redis-1",
                    &ConnectionSecrets {
                        password: Some("redis-pass".into()),
                        ..Default::default()
                    },
                )
                .unwrap();

            assert_eq!(master_store.get_calls.load(Ordering::SeqCst), 1);
        }

        // Second launch (fresh MasterKeyProvider, simulating app restart):
        // Opening Terminal + ES + Redis must read the keychain EXACTLY ONCE total!
        master_store.get_calls.store(0, Ordering::SeqCst);
        {
            let provider = Arc::new(MasterKeyProvider::new(master_store.clone()));
            crate::redis_ws::require_existing_master_key(dir.path(), &provider).unwrap();

            let conn = rusqlite::Connection::open(dir.path().join("terminal.db")).unwrap();
            crate::terminal::db::credentials::initialize(&conn, &provider).unwrap();
            let hosts = connection::list_all(&conn).unwrap();
            assert_eq!(hosts[0].password.as_deref(), Some("term-pass"));

            let redis_vault = CredentialVault::new(
                redis_path,
                Arc::new(SharedMasterVaultKeyStore::new(provider.clone())),
                Arc::new(NoopSecretStore),
            );
            redis_vault.initialize(&legacy_redis_keys).unwrap();
            assert_eq!(master_store.get_calls.load(Ordering::SeqCst), 1);

            let es_vault = EsSecretsVault::with_legacy(
                dir.path().join("es-secrets.json"),
                provider.clone(),
                Arc::new(MemoryLegacyEsKeychain::default()),
            );
            es_vault.load_vault(&empty_hint()).unwrap();
            assert_eq!(
                es_vault
                    .with_read(|v| v
                        .values
                        .get(&password_vault_key("es-1", "elastic"))
                        .cloned())
                    .unwrap()
                    .as_deref(),
                Some("es-pass")
            );

            for id in ["redis-2", "redis-3"] {
                assert_eq!(
                    redis_vault
                        .read("redis-1")
                        .unwrap()
                        .unwrap()
                        .password
                        .as_deref(),
                    Some("redis-pass")
                );
                let secrets = ConnectionSecrets {
                    password: Some(id.into()),
                    ..Default::default()
                };
                redis_vault.write(id, &secrets).unwrap();
                assert_eq!(redis_vault.read(id).unwrap(), Some(secrets));
                redis_vault.delete(id).unwrap();
                assert_eq!(redis_vault.read(id).unwrap(), None);
            }

            assert_eq!(
                master_store.get_calls.load(Ordering::SeqCst),
                1,
                "重启后终端、ES、Redis 三个工作台合计只能访问系统钥匙串一次"
            );
            assert_eq!(master_store.set_calls.load(Ordering::SeqCst), 0);
            assert_eq!(legacy_redis_keys.reads.load(Ordering::SeqCst), 0);
        }
    }
}
