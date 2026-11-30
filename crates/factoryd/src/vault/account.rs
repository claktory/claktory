//! The vault's account protector (#116): once this Claktory signs in at
//! claktory.com, its vault's key is sealed under a key made from a share
//! kept on disk (L) and one the service releases only to this Claktory (S):
//! `KEK = HKDF(L ‖ S, salt = vault_id, info = "claktory vault account v1")`.
//! The key on disk (`auto.key`) goes, and a recovery key is made and kept,
//! sealed with the vault's key, to show the person, until the account's
//! own recovery key covers the vault (`account_recovery`, #239). After a
//! restart the account module fetches S and opens the vault with
//! `open_with_account`.
//!
//! One protector, two sources: on a member of an organization, S is its org
//! Claktory's (`vault.share`, `org_share`) instead of claktory.com's, and the
//! protector is the organization's (`organization:<its key>`). Never both: a
//! vault the organization protects can't be put under an account, and no
//! recovery key is made or shown on it, since the organization keeps the
//! recovery (its org Claktory's own recovery key restores the share).

use rusqlite::{Connection, OptionalExtension, params};
use zeroize::Zeroizing;

use super::{Inner, Protector, Vault, VaultError, aad, crypto};

/// The protector kinds that are accounts start with this.
const PREFIX: &str = "account:";
/// The organization's protector's kind starts with this, then its key.
const ORGANIZATION: &str = "organization:";

/// The account protector's kind and params, if the vault has one.
pub(super) fn protector(inner: &Inner) -> Option<(String, String)> {
    inner
        .db
        .as_ref()?
        .query_row("SELECT kind, params FROM protectors WHERE kind LIKE 'account:%' LIMIT 1", [], crate::store::row2)
        .optional()
        .ok()?
}

fn kek(vault_id: &str, shares: &[u8]) -> super::Key {
    crypto::derive(shares, vault_id.as_bytes(), "claktory vault account v1")
}

/// Whether the organization protects the vault.
pub(super) fn organizations(db: &Connection) -> Result<bool, VaultError> {
    Ok(db.query_row("SELECT COUNT(*) > 0 FROM protectors WHERE kind LIKE 'organization:%'", [], |row| row.get(0))?)
}

/// Why nothing about a recovery key or an account is done on a vault the
/// organization protects.
pub(super) fn organizations_own() -> VaultError {
    VaultError::Invalid(
        "This Claktory's secrets open with its organization, which keeps their recovery key: ask your organization's admin.".to_owned(),
    )
}

impl Vault {
    /// Seals `value` with the vault's key, to show the person later.
    pub(super) fn keep(db: &Connection, vault_id: &str, vmk: &[u8; 32], name: &str, value: &[u8]) -> Result<(), VaultError> {
        let sealed = crypto::seal(vmk, value, &aad(&["kept", vault_id, name]));
        db.execute("INSERT OR REPLACE INTO kept (name, sealed) VALUES (?1, ?2)", params![name, sealed])?;
        Ok(())
    }

    /// Protects the open vault with the account `account_id`: `shares` is
    /// L ‖ S, `params` what the account module needs to fetch S again (kept
    /// as is). Replaces any account protector before it, makes a recovery
    /// key if none is kept, and removes the key on disk.
    pub(crate) fn protect_with_account(&self, account_id: &str, params: &str, shares: &[u8]) -> Result<(), VaultError> {
        let mut inner = self.lock();
        let vmk = Zeroizing::new(*Self::open_vmk(&inner)?);
        if organizations(Self::db(&inner)?)? {
            return Err(organizations_own());
        }
        let vault_id = inner.vault_id.clone();
        let kind = format!("{PREFIX}{account_id}");
        let sealed_vmk = crypto::seal(&kek(&vault_id, shares), vmk.as_slice(), &aad(&["vmk", &vault_id, &kind]));
        let protector = Protector { kind: kind.clone(), params: params.to_owned(), salt: Vec::new(), sealed_vmk };
        let Some(db) = inner.db.as_mut() else { return Err(VaultError::NoVault) };
        let transaction = db.transaction()?;
        transaction.execute("DELETE FROM protectors WHERE kind LIKE 'account:%' AND kind != ?1", [&kind])?;
        Self::save_protector(&transaction, &protector)?;
        let kept: bool = transaction.query_row("SELECT COUNT(*) > 0 FROM kept WHERE name = 'recovery'", [], |row| row.get(0))?;
        // Covered by the account's recovery key, it needs none of its own.
        if !kept && !Self::account_covered(&transaction)? {
            let (text, recovery) = Self::recovery_protector(&vault_id, &vmk);
            Self::save_protector(&transaction, &recovery)?;
            Self::keep(&transaction, &vault_id, &vmk, "recovery", text.as_bytes())?;
        }
        transaction.execute("DELETE FROM protectors WHERE kind = 'auto'", [])?;
        transaction.execute("UPDATE vault SET locked_mode = 0", [])?;
        transaction.commit()?;
        match std::fs::remove_file(self.auto_path()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        inner.locked_mode = false;
        inner.state = None;
        Ok(())
    }

    /// After signing out: an open vault opens by itself again, with a key on
    /// disk, instead of with the account. A locked one keeps its account
    /// protector (its recovery key opens it). Whether it changed.
    pub(crate) fn drop_account(&self) -> Result<bool, VaultError> {
        let mut inner = self.lock();
        if inner.vmk.is_none() || protector(&inner).is_none() {
            return Ok(false);
        }
        let vmk = Zeroizing::new(*Self::open_vmk(&inner)?);
        let vault_id = inner.vault_id.clone();
        let auto = self.auto_protector(&vault_id, &vmk)?;
        let Some(db) = inner.db.as_mut() else { return Err(VaultError::NoVault) };
        let transaction = db.transaction()?;
        Self::save_protector(&transaction, &auto)?;
        transaction.execute("DELETE FROM protectors WHERE kind LIKE 'account:%'", [])?;
        transaction.commit()?;
        inner.state = None;
        Ok(true)
    }

    /// The account protector's params (as given to `protect_with_account`),
    /// if the vault has one.
    pub(crate) fn account_params(&self) -> Option<String> {
        protector(&self.lock()).map(|(_, params)| params)
    }

    /// Opens a locked vault with the account's shares, L ‖ S. Whether it's
    /// open now; false when they don't open it (another epoch's S, say).
    pub(crate) fn open_with_account(&self, shares: &[u8]) -> Result<bool, VaultError> {
        self.open_with_shares(PREFIX, shares)
    }

    /// `open_with_account`, with the protector whose kind starts with
    /// `prefix`.
    fn open_with_shares(&self, prefix: &str, shares: &[u8]) -> Result<bool, VaultError> {
        let mut inner = self.lock();
        if inner.vmk.is_some() {
            return Ok(true);
        }
        // Locked mode means only the person opens it, with their passphrase
        // or recovery key: never the account, whose protector stays for when
        // locked mode is turned off.
        if inner.locked_mode {
            return Err(VaultError::Invalid("Locked mode is on: open your secrets with your passphrase or recovery key.".to_owned()));
        }
        let db = Self::db(&inner)?;
        let found: Option<(String, Vec<u8>)> = db
            .query_row("SELECT kind, sealed_vmk FROM protectors WHERE kind LIKE ?1 || '%' LIMIT 1", [prefix], crate::store::row2)
            .optional()?;
        let Some((kind, sealed)) = found else { return Ok(false) };
        let Some(vmk) = crypto::open_key(&kek(&inner.vault_id, shares), &sealed, &aad(&["vmk", &inner.vault_id, &kind])) else {
            return Ok(false);
        };
        Self::set_open(&mut inner, &vmk);
        Ok(inner.vmk.is_some())
    }

    /// Protects the open vault with the organization `org` (its key): its
    /// shares are L ‖ the org Claktory's S, `params` what fetching S again
    /// needs. It replaces every other way the vault opens by itself: an
    /// account's protector, another organization's and the key on disk; and
    /// the recovery key this Claktory kept, which the organization holds
    /// instead.
    pub(crate) fn protect_with_organization(&self, org: &str, params: &str, shares: &[u8]) -> Result<(), VaultError> {
        let mut inner = self.lock();
        let vmk = Zeroizing::new(*Self::open_vmk(&inner)?);
        let vault_id = inner.vault_id.clone();
        let kind = format!("{ORGANIZATION}{org}");
        let sealed_vmk = crypto::seal(&kek(&vault_id, shares), vmk.as_slice(), &aad(&["vmk", &vault_id, &kind]));
        let protector = Protector { kind: kind.clone(), params: params.to_owned(), salt: Vec::new(), sealed_vmk };
        let Some(db) = inner.db.as_mut() else { return Err(VaultError::NoVault) };
        let transaction = db.transaction()?;
        transaction.execute(
            "DELETE FROM protectors WHERE kind LIKE 'account:%' OR (kind LIKE 'organization:%' AND kind != ?1) OR kind IN ('auto', 'recovery', ?2)",
            params![kind, super::account_recovery::KIND],
        )?;
        transaction.execute("DELETE FROM kept WHERE name = 'recovery'", [])?;
        Self::save_protector(&transaction, &protector)?;
        transaction.execute("UPDATE vault SET locked_mode = 0", [])?;
        transaction.commit()?;
        match std::fs::remove_file(self.auto_path()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        inner.locked_mode = false;
        inner.state = None;
        Ok(())
    }

    /// The organization's protector's params (as given to
    /// `protect_with_organization`), if the organization protects the
    /// vault.
    pub(crate) fn organization_params(&self) -> Option<String> {
        let inner = self.lock();
        inner
            .db
            .as_ref()?
            .query_row("SELECT params FROM protectors WHERE kind LIKE 'organization:%' LIMIT 1", [], |row| row.get(0))
            .optional()
            .ok()?
    }

    /// Opens a locked vault the organization protects with its shares,
    /// L ‖ S: whether it's open now.
    pub(crate) fn open_with_organization(&self, shares: &[u8]) -> Result<bool, VaultError> {
        self.open_with_shares(ORGANIZATION, shares)
    }

    /// The recovery key, to show the person (logged): this Claktory's own
    /// while it's shown (`own_showable`), made and kept if there's none and
    /// the account's key doesn't cover the vault (#239). Covered by it,
    /// there's nothing to show: no Claktory keeps the account's key.
    pub(crate) fn recovery_key(&self, device: &str) -> Result<String, VaultError> {
        let kept = {
            let inner = self.lock();
            Self::open_vmk(&inner)?;
            if organizations(Self::db(&inner)?)? {
                return Err(organizations_own());
            }
            let text = if Self::own_showable(&inner)? {
                Self::kept_recovery(&inner)?
            } else if Self::account_covered(Self::db(&inner)?)? {
                return Err(VaultError::Invalid("This Claktory uses your account's recovery key. Claktory doesn't keep a copy, so it can't show it here.".to_owned()));
            } else {
                Self::kept_recovery(&inner)?
            };
            if text.is_some() {
                Self::log(Self::db(&inner)?, "", "", "recovery", "", "", device)?;
            }
            text.map(|text| text.to_string())
        };
        match kept {
            Some(text) => Ok(text),
            None => {
                let text = self.new_recovery_key()?;
                let inner = self.lock();
                Self::log(Self::db(&inner)?, "", "", "recovery", "", "", device)?;
                Ok(text)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_protects_the_vault_instead_of_the_key_on_disk() {
        let dir = std::env::temp_dir().join(format!("vault-account-{}", crypto::hex(&crypto::random::<8>())));
        let vault = Vault::open_or_make(dir.join("vault"));
        assert!(dir.join("vault/auto.key").exists());
        let id = vault
            .create_secret(
                "AWS",
                "",
                &[super::super::Value::from_entry(&factory_protocol::v1::SecretEntry {
                    variable: "KEY".into(),
                    value: "wJalrXUtnFEMI-account".into(),
                    file: false,
                })],
                "",
            )
            .expect("secret");
        let shares = [7u8; 64];
        vault.protect_with_account("acct1", r#"{"epoch":1}"#, &shares).expect("protect");
        assert!(!dir.join("vault/auto.key").exists(), "the key on disk goes");
        assert_eq!(vault.account_params().as_deref(), Some(r#"{"epoch":1}"#));
        let recovery = vault.recovery_key("Mac").expect("recovery");
        assert_eq!(vault.recovery_key("Mac").expect("again"), recovery, "the same one, kept");
        drop(vault);

        // After a restart it's locked until the account's shares open it.
        let vault = Vault::open_or_make(dir.join("vault"));
        assert!(vault.exists() && !vault.is_open());
        assert!(!vault.open_with_account(&[8u8; 64]).expect("wrong shares"));
        assert!(vault.open_with_account(&shares).expect("shares"));
        assert!(vault.reveal(&id, "Mac").is_ok());
        drop(vault);

        // The recovery key opens it too.
        let vault = Vault::open_or_make(dir.join("vault"));
        let (vault_id, protectors) = vault.protectors().expect("protectors");
        let vmk = Vault::check(&vault_id, &protectors, &recovery).expect("the recovery key opens it");
        vault.unlock(vmk);
        assert!(vault.is_open());
        let kinds: Vec<String> = vault.uses("", 0).expect("uses").into_iter().map(|used| used.kind).collect();
        assert_eq!(kinds, ["reveal", "recovery", "recovery"]);

        // Locked mode turned on after signing in: the account's shares no
        // longer open it, only the recovery key (or a passphrase) does.
        vault.set_locked_mode(true).expect("locked mode");
        drop(vault);
        let vault = Vault::open_or_make(dir.join("vault"));
        assert!(!vault.is_open());
        assert!(vault.open_with_account(&shares).is_err(), "refused in locked mode");
        assert!(!vault.is_open());
        let (vault_id, protectors) = vault.protectors().expect("protectors");
        vault.unlock(Vault::check(&vault_id, &protectors, &recovery).expect("the recovery key still opens it"));
        // Locked mode off again: the account opens it after a restart.
        vault.set_locked_mode(false).expect("off");
        let _ = std::fs::remove_file(dir.join("vault/auto.key"));
        drop(vault);
        let vault = Vault::open_or_make(dir.join("vault"));
        assert!(vault.open_with_account(&shares).expect("shares"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_organization_protects_the_vault_alone_and_keeps_its_recovery() {
        let dir = std::env::temp_dir().join(format!("vault-organization-{}", crypto::hex(&crypto::random::<8>())));
        let vault = Vault::open_or_make(dir.join("vault"));
        let entry = factory_protocol::v1::SecretEntry { variable: "KEY".into(), value: "wJalrXUtnFEMI-org".into(), file: false };
        let id = vault.create_secret("AWS", "", &[super::super::Value::from_entry(&entry)], "").expect("secret");
        let account = [7u8; 64];
        vault.protect_with_account("acct1", r#"{"epoch":1}"#, &account).expect("an account first");
        vault.recovery_key("Mac").expect("a recovery key, shown before it joined");

        let shares = [9u8; 64];
        vault.protect_with_organization("orgkey", r#"{"org":"orgkey","epoch":1}"#, &shares).expect("protect");
        assert_eq!(vault.organization_params().as_deref(), Some(r#"{"org":"orgkey","epoch":1}"#));
        assert_eq!(vault.account_params(), None, "the account's protector goes");
        assert!(vault.protect_with_account("acct1", r#"{"epoch":2}"#, &account).is_err(), "never both");
        assert!(vault.recovery_key("Mac").is_err() && vault.new_recovery_key().is_err(), "the organization keeps the recovery key");
        assert!(!vault.drop_account().expect("sign out"), "signing out of an account leaves it");
        drop(vault);
        let db = Connection::open(dir.join("vault/vault.db")).expect("vault.db");
        let kinds: Vec<String> = db
            .prepare("SELECT kind FROM protectors")
            .and_then(|mut statement| statement.query_map([], |row| row.get(0))?.collect())
            .expect("protectors");
        assert_eq!(kinds, ["organization:orgkey"], "nothing else opens it by itself, and no recovery key");
        assert!(!dir.join("vault/auto.key").exists());

        let vault = Vault::open_or_make(dir.join("vault"));
        assert!(vault.exists() && !vault.is_open(), "locked after a restart: the disk alone opens nothing");
        assert!(!vault.open_with_account(&account).expect("the account's shares"));
        assert!(!vault.open_with_organization(&[8u8; 64]).expect("wrong shares"));
        assert!(vault.open_with_organization(&shares).expect("shares"));
        assert!(vault.reveal(&id, "Mac").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
