//! The seal on a use of secrets the person allowed once
//! (`pipes::agents`): a MAC over the row with a key derived from the
//! vault's, as grants have, so a row written into factory.db outside
//! Claktory allows nothing while the vault's key is out of a command's reach.

use super::crypto::{self, Key};
use super::{Inner, Vault, VaultError};

impl Vault {
    /// The seal on an allowed use, `fields` being the row as it's kept; None
    /// while the vault is locked.
    pub(crate) fn seal_use(&self, fields: &[&str]) -> Option<Vec<u8>> {
        let inner = self.lock();
        let key = Self::use_key(&inner).ok()?;
        Some(crypto::mac(&key, &message(&inner.vault_id, fields)))
    }

    /// Whether `seal` is the one `seal_use` made for these fields; false
    /// while the vault is locked.
    pub(crate) fn sealed_use(&self, fields: &[&str], seal: &[u8]) -> bool {
        let inner = self.lock();
        Self::use_key(&inner).is_ok_and(|key| crypto::mac_matches(&key, &message(&inner.vault_id, fields), seal))
    }

    fn use_key(inner: &Inner) -> Result<Key, VaultError> {
        let vmk = Self::open_vmk(inner)?;
        Ok(crypto::derive(vmk.as_slice(), inner.vault_id.as_bytes(), "claktory vault secret use approvals v1"))
    }
}

/// The fields as one JSON array, so no field's text can move into another.
fn message(vault_id: &str, fields: &[&str]) -> Vec<u8> {
    serde_json::to_vec(&("secret use", vault_id, fields)).unwrap_or_default()
}
