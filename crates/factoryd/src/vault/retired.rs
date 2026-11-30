//! Values the vault's secrets had before: replaced by an edit or a renewal,
//! or gone with a deleted secret or a disconnected service. An agent may
//! have read one and write it out later, so each stays hidden for
//! `RETIRED_MS`, kept sealed with the vault's key so a restart keeps it
//! hidden too.

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::{MIN_SHARED, Vault, VaultError, aad, connections, crypto};
use crate::transcript::now_ms;

/// Its name in `kept`.
const KEPT: &str = "retired";
/// How long a value a secret no longer has stays hidden.
pub(crate) const RETIRED_MS: i64 = 30 * 24 * 3600 * 1000;
/// The most kept, the newest: an export renewed each hour makes about 720
/// in that time.
const MOST: usize = 5000;

#[derive(Serialize, Deserialize)]
struct Retired {
    at: i64,
    secret: String,
    variable: String,
    value: String,
    file: bool,
    binary: bool,
}

impl Drop for Retired {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

impl Vault {
    /// Keeps `values`, ones a secret or connection no longer has, hidden
    /// for `RETIRED_MS`.
    pub(crate) fn retire(&self, values: Vec<factory_agent::SecretVariable>) -> Result<(), VaultError> {
        if values.is_empty() {
            return Ok(());
        }
        let inner = self.lock();
        let vmk = Self::open_vmk(&inner)?;
        add(Self::db(&inner)?, &inner.vault_id, vmk, values)
    }
}

/// The values retired within `RETIRED_MS`, to hide.
pub(super) fn hidden(db: &Connection, vault_id: &str, vmk: &[u8; 32]) -> Result<Vec<factory_agent::SecretVariable>, VaultError> {
    let now = now_ms();
    Ok(read(db, vault_id, vmk)?
        .into_iter()
        .filter(|retired| now - retired.at < RETIRED_MS)
        .map(|retired| factory_agent::SecretVariable {
            secret: retired.secret.clone(),
            variable: retired.variable.clone(),
            value: Zeroizing::new(retired.value.clone()),
            file: retired.file,
            public: false,
            binary: retired.binary,
        })
        .collect())
}

/// Retires the secret `id`'s values, as they're hidden now, before they're
/// replaced or deleted; nothing for one without values. A value that can't
/// be read can't have reached a command either.
pub(super) fn secret(db: &Connection, vault_id: &str, vmk: &[u8; 32], id: &str) {
    let retired = (|| -> Result<(), VaultError> {
        let has: bool = db.query_row("SELECT COUNT(*) > 0 FROM variables WHERE secret = ?1", [id], |row| row.get(0))?;
        let row = db
            .query_row("SELECT name, kind, meta, sites != '' FROM secrets WHERE id = ?1", [id], crate::store::row4::<String, String, String, bool>)
            .optional()?;
        let Some((name, kind, meta, sites)) = row.filter(|_| has) else { return Ok(()) };
        let public = connections::public_of(&kind, &meta, sites);
        let values = Vault::values_of(db, vault_id, vmk, id)?
            .into_iter()
            .filter(|value| !public.contains(&value.variable))
            .map(|value| factory_agent::SecretVariable {
                secret: name.clone(),
                variable: value.variable,
                value: value.value,
                file: value.file,
                public: false,
                binary: value.binary,
            })
            .collect();
        add(db, vault_id, vmk, values)
    })();
    if let Err(error) = retired {
        tracing::error!(%error, secret = %id, "could not keep a secret's old values hidden");
    }
}

fn read(db: &Connection, vault_id: &str, vmk: &[u8; 32]) -> Result<Vec<Retired>, VaultError> {
    let sealed: Option<Vec<u8>> = db.query_row("SELECT sealed FROM kept WHERE name = ?1", [KEPT], |row| row.get(0)).optional()?;
    let Some(sealed) = sealed else { return Ok(Vec::new()) };
    let bytes = crypto::open(vmk, &sealed, &aad(&["kept", vault_id, KEPT]))
        .ok_or_else(|| VaultError::Invalid("The values kept hidden after a change don't open.".to_owned()))?;
    serde_json::from_slice(&bytes).map_err(|error| VaultError::Invalid(format!("The values kept hidden after a change can't be read: {error}")))
}

fn add(db: &Connection, vault_id: &str, vmk: &[u8; 32], values: Vec<factory_agent::SecretVariable>) -> Result<(), VaultError> {
    // A short one (a word saved by mistake, then deleted to stop hiding it)
    // goes at once: keys and tokens are longer.
    let values: Vec<_> =
        values.into_iter().filter(|value| !value.public && value.value.as_bytes().trim_ascii().len() >= MIN_SHARED).collect();
    if values.is_empty() {
        return Ok(());
    }
    let now = now_ms();
    // One that can't be read is started again: what it held is lost, and
    // the values retired now are kept.
    let mut kept = read(db, vault_id, vmk).unwrap_or_else(|error| {
        tracing::error!(%error, "the values kept hidden after a change were lost");
        Vec::new()
    });
    kept.retain(|retired| now - retired.at < RETIRED_MS && !values.iter().any(|value| *value.value == retired.value));
    kept.extend(values.into_iter().map(|value| Retired {
        at: now,
        secret: value.secret,
        variable: value.variable,
        value: value.value.to_string(),
        file: value.file,
        binary: value.binary,
    }));
    if kept.len() > MOST {
        kept.drain(..kept.len() - MOST);
    }
    let bytes = Zeroizing::new(serde_json::to_vec(&kept).map_err(|error| VaultError::Invalid(error.to_string()))?);
    Vault::keep(db, vault_id, vmk, KEPT, &bytes)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{temp, value, vault};

    fn hides(vault: &super::Vault, value: &str) -> bool {
        vault.every_variable().expect("read").iter().any(|variable| variable.value.as_str() == value)
    }

    /// Edited or deleted, a value stays hidden, when the vault opens again
    /// too; a short one goes at once.
    #[test]
    fn a_value_a_secret_no_longer_has_stays_hidden_unless_its_short() {
        let dir = temp();
        let vault = vault(&dir);
        vault.create(None, false).expect("create");
        let first = "wJalrXUtnFEMI-K7MDENG";
        let id = vault.create_secret("AWS", "", &[value("KEY", first), value("PIN", "4711")], "").expect("made");
        vault.update_secret(&id, "AWS", "", Some(&[value("KEY", "second-AKIAIOSFODNN7")])).expect("edited");
        assert!(hides(&vault, first) && hides(&vault, "second-AKIAIOSFODNN7"));
        assert!(!hides(&vault, "4711"), "a short value goes at once");
        vault.delete_secret(&id).expect("deleted");
        let vault = super::super::tests::vault(&dir);
        assert!(vault.is_open());
        assert!(hides(&vault, first) && hides(&vault, "second-AKIAIOSFODNN7"), "kept hidden when it opens again");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
