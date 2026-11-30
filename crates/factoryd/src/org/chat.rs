//! The organization's chat Claktory, on the org Claktory. Once its deploy
//! token lists it in the directory, its grants are built again so its
//! visitors are exactly the organization's admins: the org app's
//! `org_chat_visitors`, driven by whoever made the token. Until the org
//! app has done it, it's tried again, within a second at first and then
//! at most a minute apart, across restarts, so the admins aren't kept
//! out of the chat Claktory for long. It stops once the chat Claktory's
//! visitors are the admins whoever built them (every change of grants
//! builds them again), once no chat Claktory is listed, or once whoever
//! made the token is no longer an admin: what's left is an admin's to do.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use std::collections::BTreeSet;

use claktory_link::document::Scope;
use claktory_link::{Place, Principal};
use rusqlite::OptionalExtension;

use crate::factory::Factory;

pub(crate) const SCHEMA: &str = "
-- On the org Claktory: the chat Claktory's grants to build again for its
-- admins, by whom (a principal), until the org app has.
CREATE TABLE org_chat_due (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    by TEXT NOT NULL
);
";

const FIRST_TRY_AGAIN: Duration = Duration::from_secs(1);
const MOST_TRY_AGAIN: Duration = Duration::from_secs(60);

/// The chat Claktory was just listed, from a deploy token `by` made: its
/// grants are built again for its admins, now and until it's done.
pub(crate) fn visitors_due(factory: &Arc<Factory>, by: &Principal) {
    if let Err(error) = factory.store.db().execute("INSERT OR REPLACE INTO org_chat_due (one, by) VALUES (1, ?1)", [by.to_string()]) {
        tracing::error!(%error, "could not keep the chat Claktory's grants to build");
        return;
    }
    resume(factory);
}

/// Builds the chat Claktory's grants again if that's still due, as the
/// org Claktory starts serving.
pub(crate) fn resume(factory: &Arc<Factory>) {
    if due(factory).is_some() && !factory.org.chat_visitors.swap(true, Ordering::SeqCst) {
        tokio::spawn(keep(Arc::downgrade(factory)));
    }
}

fn due(factory: &Factory) -> Option<String> {
    factory.store.db().query_row("SELECT by FROM org_chat_due", [], |row| row.get(0)).optional().ok().flatten()
}

async fn keep(factory: Weak<Factory>) {
    let mut wait = FIRST_TRY_AGAIN;
    loop {
        let Some(strong) = factory.upgrade() else { return };
        let Some(by) = due(&strong) else {
            strong.org.chat_visitors.store(false, Ordering::SeqCst);
            // Due again since it was read: this one carries on.
            if due(&strong).is_some() && !strong.org.chat_visitors.swap(true, Ordering::SeqCst) {
                continue;
            }
            return;
        };
        let Ok(who) = by.parse::<Principal>() else {
            tracing::error!(by, "the chat Claktory's grants were due by no one Claktory knows");
            let _ = strong.store.db().execute("DELETE FROM org_chat_due WHERE by = ?1", [&by]);
            continue;
        };
        let now = standing(&strong, &by);
        if now != Standing::Due {
            match now {
                Standing::NotAdmin => {
                    tracing::warn!(by, "whoever made the chat Claktory's token is no longer an admin: its visitors are left to an admin")
                }
                _ => tracing::info!(?now, "the chat Claktory's grants are no longer due"),
            }
            let _ = strong.store.db().execute("DELETE FROM org_chat_due WHERE by = ?1", [&by]);
            continue;
        }
        match crate::apps::call_org_app(&strong, "org_chat_visitors", &serde_json::json!({}), who).await {
            Ok(said) => {
                tracing::info!(said, "the chat Claktory's visitors are its admins");
                let _ = strong.store.db().execute("DELETE FROM org_chat_due WHERE by = ?1", [&by]);
                wait = FIRST_TRY_AGAIN;
                continue;
            }
            Err(error) => tracing::warn!(%error, ?wait, "the chat Claktory's grants weren't built yet: trying again"),
        }
        drop(strong);
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(MOST_TRY_AGAIN);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Standing {
    Due,
    /// Its visitors are the admins already.
    Done,
    /// No chat Claktory is listed.
    Gone,
    /// Whoever made the token isn't an admin.
    NotAdmin,
}

/// Where the chat Claktory's grants stand, from the documents in force.
fn standing(factory: &Factory, by: &str) -> Standing {
    let Some(org_claktory) = crate::feed::membership(factory).map(|membership| membership.publisher) else { return Standing::Gone };
    let Some(chat) = crate::feed::chat_claktory(factory) else { return Standing::Gone };
    let documents = crate::feed::documents(factory);
    let holders = |at: &claktory_link::Key, bundle: &str| -> BTreeSet<String> {
        let place = format!("claktory:{}", at.hex());
        documents
            .iter()
            .filter(|document| document.topic == "grants" && document.scope == Scope::Place(Place::Claktory(*at)))
            .flat_map(|document| document.body["grants"].as_array().cloned().unwrap_or_default())
            .filter(|record| record["bundle"] == bundle && record["place"] == place.as_str())
            .filter_map(|record| record["who"].as_str().map(str::to_owned))
            .collect()
    };
    let admins = holders(&org_claktory, "admin");
    if holders(&chat, "visitor") == admins {
        Standing::Done
    } else if !admins.contains(by) {
        Standing::NotAdmin
    } else {
        Standing::Due
    }
}

/// Tests: whether the chat Claktory's grants are still to be built.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn visitors_due_for_tests(factory: &Factory) -> bool {
    due(factory).is_some()
}
