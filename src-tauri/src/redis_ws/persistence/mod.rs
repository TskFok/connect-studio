pub mod analysis_history;
mod credential_vault;
mod document_store;
mod profile_store;
mod secret_store;
mod ssh_host_keys;

use std::path::Path;

use crate::{redis_ws::error::AppError, shared::private_files::prepare_private_dir_and_files};

#[cfg(test)]
pub(crate) use credential_vault::test_support::MemoryKeys;
pub use credential_vault::{
    CredentialVault, NoopSecretStore, SharedMasterVaultKeyStore, SystemVaultKeyStore, VaultKeyStore,
};
pub use document_store::{JsonDocumentStore, VersionedJsonDocument};
pub use profile_store::{migrate_legacy_ssh_paths, JsonProfileRepository, ProfileRepository};
pub use secret_store::{decode_stored_secret, ConnectionSecrets, SecretStore, SystemKeyring};
pub use ssh_host_keys::{HostKeySource, SshHostKeyChallenge, SshHostKeyStore};

/// Restrict only the application-owned directory, never an arbitrary store's parent.
pub fn prepare_sensitive_storage(data_dir: &Path) -> Result<(), AppError> {
    prepare_private_dir_and_files(
        data_dir,
        &[
            "workbench-history.json",
            "analysis-history.json",
            "connections.json",
            "connection-secrets.json",
            "connection-secrets.lock",
            "known_hosts",
            "known_hosts.lock",
            "query-library.json",
            "connection-tags.json",
            "settings.json",
        ],
    )
    .map_err(|_| AppError::PersistenceFailed)
}
