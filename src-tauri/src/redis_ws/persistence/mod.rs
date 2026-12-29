pub mod analysis_history;
mod credential_vault;
mod document_store;
#[cfg(target_os = "macos")]
mod macos_permissions;
pub(crate) mod private_file;
mod profile_store;
mod secret_store;
mod ssh_host_keys;
#[cfg(windows)]
mod windows_permissions;

#[cfg(test)]
pub(crate) use credential_vault::test_support::MemoryKeys;
pub use credential_vault::{
    CredentialVault, NoopSecretStore, SharedMasterVaultKeyStore, SystemVaultKeyStore, VaultKeyStore,
};
pub use document_store::{JsonDocumentStore, VersionedJsonDocument};
pub use private_file::prepare_sensitive_storage;
pub use profile_store::{migrate_legacy_ssh_paths, JsonProfileRepository, ProfileRepository};
pub use secret_store::{decode_stored_secret, ConnectionSecrets, SecretStore, SystemKeyring};
pub use ssh_host_keys::{HostKeySource, SshHostKeyChallenge, SshHostKeyStore};
