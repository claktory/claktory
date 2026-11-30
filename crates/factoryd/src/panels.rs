//! Panels as windows: an extension's panel is a pane of its agent's layout
//! (the viewer's "extension" leaf), and its content goes to every device as
//! ExtensionView. Shown now: the panel panes of the selected agent's
//! layout, and each panel a device views as a page (ViewPanel), which
//! stays out of the layout and ends with its connection.
//!
//! What each shows is read again when it may have changed, with the
//! Factory's lock held, and sent only when it did.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use factory_protocol::v1::{self, server_message::Body};

use crate::extensions::viewer;
use crate::factory::{Factory, Inner, RequestError};

/// The panels shown now, as (agent, extension), each once: the selected
/// agent's panes in layout order, then the pages devices view. Only those
/// whose agent has the extension on.
fn shown(factory: &Factory, inner: &Inner) -> Vec<(String, String)> {
    let mut keys: Vec<(String, String)> = Vec::new();
    if let Some(agent) = inner.state.selected_agent.as_deref() {
        keys.extend(viewer::panels_of(factory, agent).into_iter().map(|key| (agent.to_owned(), key)));
    }
    for (_, agent, key) in &inner.viewing {
        let viewed = (agent.clone(), key.clone());
        if !keys.contains(&viewed) {
            keys.push(viewed);
        }
    }
    keys.retain(|(agent, key)| on(inner, agent, key));
    keys
}

/// Whether `agent` has extension `key` on.
fn on(inner: &Inner, agent: &str, key: &str) -> bool {
    inner.config.agent(agent).is_some_and(|config| crate::extensions::enabled(config, key))
}

/// Sends what the panels shown now show, where it changed: those `again`
/// picks (by agent and extension) are read afresh, the others kept as
/// last sent unless they're new.
pub(crate) fn refresh(factory: &Factory, inner: &mut Inner, again: &dyn Fn(&str, &str) -> bool) {
    let views: Vec<v1::ExtensionView> = shown(factory, inner)
        .iter()
        .filter_map(|(agent, key)| {
            let kept = inner.views.iter().find(|view| view.agent_id == *agent && view.extension_id == *key);
            match kept {
                Some(kept) if !again(agent, key) => Some(kept.clone()),
                _ => crate::extensions::view(factory, inner, agent, key),
            }
        })
        .collect();
    let ids = |views: &[v1::ExtensionView]| views.iter().map(|view| (view.agent_id.clone(), view.extension_id.clone())).collect::<Vec<_>>();
    if ids(&views) != ids(&inner.views) {
        // Another panel: what follows it wakes (the Tasks panel's output).
        factory.wake_loops();
    }
    for view in &views {
        if !inner.views.contains(view) {
            factory.send(Body::ExtensionView(view.clone()));
        }
    }
    inner.views = views;
}

/// Reads every panel shown again.
pub(crate) fn refresh_all(factory: &Factory, inner: &mut Inner) {
    refresh(factory, inner, &|_, _| true);
}

/// Whether a panel of extension `key` is shown now, for any agent.
pub(crate) fn shows(inner: &Inner, key: &str) -> bool {
    inner.views.iter().any(|view| view.extension_id == key)
}

/// The extension of `agent`'s first panel pane it has on, as older apps
/// read its one open panel (Agent.open_panel, Workspace.open_panel).
pub(crate) fn first(factory: &Factory, inner: &Inner, agent: &str) -> String {
    viewer::panels_of(factory, agent).into_iter().find(|key| on(inner, agent, key)).unwrap_or_default()
}

/// OpenPanel, from an app before panels as windows: opens extension
/// `key`'s panel as a pane of `agent`'s layout (empty: the selected
/// agent's), in place of its first panel pane, as that app had one; an
/// empty `key` closes its first.
pub(crate) fn open_for_older_app(factory: &Factory, agent: &str, key: &str) -> Result<(), RequestError> {
    let unit = match key {
        "" => None,
        key => Some(crate::extensions::unit(key).ok_or_else(|| RequestError::UnknownExtension(key.to_owned()))?),
    };
    let agent = {
        let inner = factory.lock();
        let agent = match agent {
            "" => inner.state.selected_agent.clone().ok_or(RequestError::Empty("agent_id"))?,
            agent => agent.to_owned(),
        };
        if inner.config.agent(&agent).is_none() {
            return Err(RequestError::UnknownAgent(agent));
        }
        if let Some(unit) = unit
            && !on(&inner, &agent, key)
        {
            return Err(RequestError::Layout(format!("{} is off for this agent, so its panel can't open.", unit.name())));
        }
        agent
    };
    match key {
        "" => {
            if let Some(first) = viewer::panels_of(factory, &agent).first() {
                viewer::close_panel(factory, &agent, first)?;
            }
            Ok(())
        }
        key => viewer::open_panel(factory, &agent, key),
    }
}

/// Before panels as windows, each agent kept one open panel (factory.db's
/// open_panels): each becomes a pane of its layout, right of its
/// conversation with a third of the room, once, and the rows go. One for
/// an agent or extension that's gone, or turned off, is dropped.
pub(crate) fn migrate(factory: &Factory) {
    let open = {
        let mut inner = factory.lock();
        if inner.state.open_panels.is_empty() {
            return;
        }
        let open = std::mem::take(&mut inner.state.open_panels);
        open.into_iter().filter(|(agent, key)| crate::extensions::unit(key).is_some() && on(&inner, agent, key)).collect::<Vec<_>>()
    };
    for (agent, key) in open {
        if let Err(error) = viewer::open_panel(factory, &agent, &key) {
            tracing::error!(%agent, %key, %error, "could not make an open panel a pane of its agent's layout");
        }
    }
    let inner = factory.lock();
    if let Err(error) = factory.store.save_state(&inner.state) {
        tracing::error!(%error, "could not forget the open panels made panes");
    }
}

/// The next ViewPanel registration's number.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// A connection's page of a panel (ViewPanel): at most one, which ends
/// when it's replaced, emptied or dropped with its connection.
pub(crate) struct Viewing {
    factory: Weak<Factory>,
    id: u64,
}

impl Viewing {
    pub(crate) fn new(factory: &Arc<Factory>) -> Viewing {
        Viewing { factory: Arc::downgrade(factory), id: NEXT.fetch_add(1, Ordering::Relaxed) }
    }

    /// Views extension `key`'s panel of `agent` as a page from now on,
    /// instead of the one before; an empty `key` views none.
    pub(crate) fn set(&self, factory: &Factory, agent: &str, key: &str) -> Result<(), RequestError> {
        let mut inner = factory.lock();
        if !key.is_empty() {
            let unit = crate::extensions::unit(key).ok_or_else(|| RequestError::UnknownExtension(key.to_owned()))?;
            if inner.config.agent(agent).is_none() {
                return Err(RequestError::UnknownAgent(agent.to_owned()));
            }
            if !on(&inner, agent, key) {
                return Err(RequestError::Layout(format!("{} is off for this agent, so its panel can't open.", unit.name())));
            }
        }
        inner.viewing.retain(|(id, _, _)| *id != self.id);
        if !key.is_empty() {
            inner.viewing.push((self.id, agent.to_owned(), key.to_owned()));
        }
        refresh(factory, &mut inner, &|_, _| false);
        Ok(())
    }
}

impl Drop for Viewing {
    fn drop(&mut self) {
        let Some(factory) = self.factory.upgrade() else { return };
        let mut inner = factory.lock();
        let before = inner.viewing.len();
        inner.viewing.retain(|(id, _, _)| *id != self.id);
        if inner.viewing.len() != before {
            refresh(&factory, &mut inner, &|_, _| false);
        }
    }
}
