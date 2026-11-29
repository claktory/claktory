//! The organization's key, on its org Claktory: the Ed25519 key that is
//! the organization (it signs the feed's documents and devices' passes).
//! Its seed is kept sealed in `kept`, never a secret: it can't be listed,
//! granted, revealed or put in a command, and only the backend signs with
//! it.

use rusqlite::OptionalExtension;
use zeroize::Zeroizing;

use super::{Vault, VaultError, aad, crypto};

/// What `kept` names it.
const NAME: &str = "organization-key";
/// What `kept` names the door's claim.
const DOOR_CLAIM: &str = "door-claim";

impl Vault {
    /// The organization's signing key, made the first time it's asked
    /// for. Err while the vault is locked: publishing waits for it.
    pub(crate) fn organization_key(&self) -> Result<ed25519_dalek::SigningKey, VaultError> {
        let seed = self.with_unlocked_transaction(|db, vault_id, vmk| {
            let sealed: Option<Vec<u8>> = db.query_row("SELECT sealed FROM kept WHERE name = ?1", [NAME], |row| row.get(0)).optional()?;
            let kept = sealed
                .and_then(|sealed| crypto::open(vmk, &sealed, &aad(&["kept", vault_id, NAME])))
                .and_then(|seed| <[u8; 32]>::try_from(seed.as_slice()).ok());
            if let Some(seed) = kept {
                return Ok(Zeroizing::new(seed));
            }
            let seed = Zeroizing::new(crypto::random::<32>());
            Self::keep(db, vault_id, vmk, NAME, seed.as_slice())?;
            Ok(seed)
        })?;
        Ok(ed25519_dalek::SigningKey::from_bytes(&seed))
    }

    /// Keeps the door's `claim` (`org::door`) until the door has taken it:
    /// whoever holds it can pin their own key at the door, so it's sealed
    /// here and nowhere else.
    pub(crate) fn keep_door_claim(&self, claim: &str) -> Result<(), VaultError> {
        self.with_unlocked_transaction(|db, vault_id, vmk| Self::keep(db, vault_id, vmk, DOOR_CLAIM, claim.as_bytes()))
    }

    /// The door's claim while the door hasn't taken it: Ok(None) once it
    /// has (or there never was one); Err while the vault is locked.
    pub(crate) fn door_claim(&self) -> Result<Option<Zeroizing<String>>, VaultError> {
        let inner = self.lock();
        let sealed: Option<Vec<u8>> =
            Self::db(&inner)?.query_row("SELECT sealed FROM kept WHERE name = ?1", [DOOR_CLAIM], |row| row.get(0)).optional()?;
        let Some(sealed) = sealed else { return Ok(None) };
        let vmk = Self::open_vmk(&inner)?;
        let opened = crypto::open(vmk, &sealed, &aad(&["kept", &inner.vault_id, DOOR_CLAIM]))
            .ok_or_else(|| VaultError::Invalid("The door's claim doesn't open.".to_owned()))?;
        Ok(Some(Zeroizing::new(String::from_utf8_lossy(&opened).into_owned())))
    }

    /// Forgets the door's claim, once the door has taken it.
    pub(crate) fn forget_door_claim(&self) -> Result<(), VaultError> {
        let inner = self.lock();
        Self::db(&inner)?.execute("DELETE FROM kept WHERE name = ?1", [DOOR_CLAIM])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_organizations_key_is_made_once_kept_sealed_and_its_own() {
        let dir = std::env::temp_dir().join(format!("vault-org-key-{}", crypto::hex(&crypto::random::<8>())));
        let vault = Vault::open_or_make(dir.join("vault"));
        let first = vault.organization_key().expect("made");
        assert_eq!(vault.organization_key().expect("kept").to_bytes(), first.to_bytes());
        assert_ne!(vault.browser_runner_key().expect("made").to_bytes(), first.to_bytes(), "not another kept key");
        assert_eq!(vault.code_cards().expect("read"), Vec::<String>::new(), "never read as a card's recovery codes");
        let stored = std::fs::read(dir.join("vault/vault.db")).expect("db");
        assert!(!stored.windows(32).any(|window| window == first.to_bytes()), "never stored in the clear");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
