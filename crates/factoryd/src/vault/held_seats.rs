//! Provider seats an organization moves between its Claktories
//! (interface 12 §3, `crate::seats`), kept sealed with the vault's key in
//! `kept`, as `seat:<id>`, bound to the vault and the seat: never in the
//! sign-ins' document (so never in this Claktory's models, `auth.json` or
//! its copy), never a secret (no agent can resolve, be granted or list
//! one), and never in a backup or a move's bundle, which leave them out
//! (`leave_out`).

use std::path::Path;

use rusqlite::{OptionalExtension, params};
use zeroize::Zeroizing;

use super::{Vault, VaultError, aad, crypto};

/// What `kept` names a seat's.
fn name(id: &str) -> String {
    format!("{PREFIX}{id}")
}

const PREFIX: &str = "seat:";

impl Vault {
    /// Seals `plain` (`crate::seats`' record of seat `id`), replacing any
    /// it held.
    pub(crate) fn hold_seat(&self, id: &str, plain: &[u8]) -> Result<(), VaultError> {
        let name = name(id);
        self.with_unlocked_transaction(|db, vault_id, vmk| {
            let sealed = crypto::seal(vmk, plain, &aad(&["kept", vault_id, &name]));
            db.execute("INSERT OR REPLACE INTO kept (name, sealed) VALUES (?1, ?2)", params![name, sealed])?;
            Ok(())
        })
    }

    /// Seat `id`'s record, if it holds one: Ok(None) when it doesn't, locked
    /// or not; Err when it does but is locked.
    pub(crate) fn held_seat(&self, id: &str) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        let name = name(id);
        let inner = self.lock();
        let sealed: Option<Vec<u8>> =
            Self::db(&inner)?.query_row("SELECT sealed FROM kept WHERE name = ?1", [&name], |row| row.get(0)).optional()?;
        let Some(sealed) = sealed else { return Ok(None) };
        let vmk = Self::open_vmk(&inner)?;
        crypto::open(vmk, &sealed, &aad(&["kept", &inner.vault_id, &name]))
            .map(Some)
            .ok_or_else(|| VaultError::Invalid("A seat kept in the vault doesn't open.".to_owned()))
    }

    /// Shows in the vault's History what happened to a seat (`detail`).
    /// Nothing without a vault.
    pub(crate) fn note_seat(&self, detail: &str) {
        let inner = self.lock();
        let noted = Self::db(&inner).and_then(|db| Self::log(db, "", "", "seat", "", "", detail));
        if let Err(error) = noted {
            tracing::info!(%error, "couldn't show a seat in the vault's History");
        }
    }

    /// Forgets seat `id`. Whether it held it.
    pub(crate) fn drop_seat(&self, id: &str) -> Result<bool, VaultError> {
        let inner = self.lock();
        Ok(Self::db(&inner)?.execute("DELETE FROM kept WHERE name = ?1", [name(id)])? > 0)
    }
}

/// Leaves the seats out of `copy`, a copy of the vault's database made for
/// a backup or a move: a seat never leaves its Claktory but by handing it
/// back (Fugo 6, M12-5), so the copy holds none, nor anything of them in
/// its free pages.
pub(crate) fn leave_out(copy: &Path) -> Result<(), String> {
    let failed = |error: rusqlite::Error| format!("The seats can't be left out of the vault's copy: {error}.");
    let db = rusqlite::Connection::open(copy).map_err(failed)?;
    let removed = db.execute("DELETE FROM kept WHERE name LIKE 'seat:%'", []).map_err(failed)?;
    if removed > 0 {
        db.execute_batch("VACUUM").map_err(failed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_copy_of_the_vault_leaves_the_seats_out_and_keeps_the_rest() {
        let dir = std::env::temp_dir().join(format!("vault-seats-{}", super::crypto::hex(&super::crypto::random::<8>())));
        std::fs::create_dir_all(&dir).expect("dir");
        let copy = dir.join("vault.db");
        let db = rusqlite::Connection::open(&copy).expect("db");
        db.execute_batch("CREATE TABLE kept (name TEXT PRIMARY KEY, sealed BLOB NOT NULL)").expect("table");
        for name in ["seat:abc", "seat:def", "sign-ins", "recovery-codes:seat:x"] {
            db.execute("INSERT INTO kept (name, sealed) VALUES (?1, x'00')", [name]).expect("kept");
        }
        drop(db);
        super::leave_out(&copy).expect("left out");
        let db = rusqlite::Connection::open(&copy).expect("db");
        let mut statement = db.prepare("SELECT name FROM kept ORDER BY name").expect("select");
        let names: Vec<String> = statement.query_map([], |row| row.get(0)).expect("rows").map(Result::unwrap).collect();
        assert_eq!(names, ["recovery-codes:seat:x", "sign-ins"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
