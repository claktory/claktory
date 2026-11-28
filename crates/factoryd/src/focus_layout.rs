//! How Needs you's focus mode is laid out on each device (the list, and
//! the agent's conversation beside requests and beside reviews), so each
//! device opens it as it left it. Kept in factory.db as focus mode is
//! (`crate::focus_mode`), shown in Settings.focus_layouts; each device sets
//! only its own (SetFocusLayout, the connection's own device), and a
//! removed device leaves it.

use std::collections::BTreeMap;
use std::sync::Mutex;

use factory_protocol::v1;
use rusqlite::params;

use crate::factory::{Factory, RequestError};

pub(crate) const SCHEMA: &str = "
-- How focus mode is laid out on each device that changed it
-- (focus_layout.rs), by id as Welcome.device_id gives it ('local' for this
-- computer's app). 1: shown.
CREATE TABLE focus_layouts (
    device TEXT PRIMARY KEY,
    list INTEGER NOT NULL,
    conversation INTEGER NOT NULL,
    review_conversation INTEGER NOT NULL
);
";

/// One device's layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    list: bool,
    conversation: bool,
    review_conversation: bool,
}

/// A device that never changed it: the list shown, and the conversation
/// beside requests but not beside reviews, which get the room.
const DEFAULT: Layout = Layout { list: true, conversation: true, review_conversation: false };

/// What factory.db has, read once.
#[derive(Default)]
pub(crate) struct FocusLayouts {
    devices: Mutex<Option<BTreeMap<String, Layout>>>,
}

impl FocusLayouts {
    fn with<R>(&self, factory: &Factory, act: impl FnOnce(&mut BTreeMap<String, Layout>) -> R) -> R {
        let mut devices = self.devices.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let devices = devices.get_or_insert_with(|| read(factory));
        act(devices)
    }

    /// Settings.focus_layouts.
    pub(crate) fn settings(&self, factory: &Factory) -> Vec<v1::FocusLayout> {
        self.with(factory, |devices| {
            devices
                .iter()
                .map(|(device, layout)| v1::FocusLayout {
                    device: device.clone(),
                    show_list: layout.list,
                    show_conversation: layout.conversation,
                    show_review_conversation: layout.review_conversation,
                })
                .collect()
        })
    }
}

fn read(factory: &Factory) -> BTreeMap<String, Layout> {
    let db = factory.store.db();
    let devices = crate::store::query(&db, "SELECT device, list, conversation, review_conversation FROM focus_layouts", [], |row| {
        Ok((row.get(0)?, Layout { list: row.get(1)?, conversation: row.get(2)?, review_conversation: row.get(3)? }))
    });
    devices.map(|devices| devices.into_iter().collect()).unwrap_or_else(|error| {
        tracing::error!(%error, "could not read how focus mode is laid out");
        BTreeMap::new()
    })
}

/// SetFocusLayout: `device` (the connection's own) changes what the request
/// sets, and keeps the rest.
pub(crate) fn set(factory: &Factory, device: &str, request: &v1::SetFocusLayout) -> Result<(), RequestError> {
    let changed = factory.focus_layout.with(factory, |devices| {
        let was = devices.get(device).copied().unwrap_or(DEFAULT);
        let now = Layout {
            list: request.show_list.unwrap_or(was.list),
            conversation: request.show_conversation.unwrap_or(was.conversation),
            review_conversation: request.show_review_conversation.unwrap_or(was.review_conversation),
        };
        if devices.get(device) == Some(&now) || (now == DEFAULT && !devices.contains_key(device)) {
            return Ok(false);
        }
        let db = factory.store.db();
        if now == DEFAULT {
            db.execute("DELETE FROM focus_layouts WHERE device = ?1", [device])?;
            devices.remove(device);
        } else {
            db.execute(
                "INSERT INTO focus_layouts (device, list, conversation, review_conversation) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (device) DO UPDATE SET list = ?2, conversation = ?3, review_conversation = ?4",
                params![device, now.list, now.conversation, now.review_conversation],
            )?;
            devices.insert(device.to_owned(), now);
        }
        Ok::<_, rusqlite::Error>(true)
    })?;
    if changed {
        factory.broadcast_workspace(&factory.lock());
    }
    Ok(())
}

/// Devices removed: their layouts go.
pub(crate) fn forget(factory: &Factory, removed: &[String]) {
    let changed = factory.focus_layout.with(factory, |devices| {
        let mut changed = false;
        for device in removed {
            if devices.remove(device).is_some() {
                changed = true;
                if let Err(error) = factory.store.db().execute("DELETE FROM focus_layouts WHERE device = ?1", [device]) {
                    tracing::warn!(%error, %device, "could not forget a removed device's focus mode layout");
                }
            }
        }
        changed
    });
    if changed {
        factory.broadcast_workspace(&factory.lock());
    }
}
