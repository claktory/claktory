//! Claktory's member app: on every Claktory in an organization, what the
//! organization set there (who's in it, its pipes, providers, updates and
//! what it shares), for the people who use it. Read-only: only the
//! organization's admins change these, in the org app.
//!
//! Each frame is read as the person it's drawn for, and nothing read is
//! kept in the app's store.

#[cfg(test)]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// The catalog its view is made of.
pub const CATALOG: &str = "https://claktory.com/a2ui/catalog/v1";
pub const MAIN: &str = "main";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Membership {
    pub org: String,
    pub here: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrgError {
    NotGranted(String),
    NoDriver,
    NotHere,
    Failed(String),
}

/// What the app can ask of Claktory.
pub trait Host {
    fn push_view(&mut self, surface: &str, message: &Value) -> Result<(), String>;
    fn log(&mut self, level: Level, message: &str);
    /// None outside an organization.
    fn membership(&mut self) -> Option<Membership>;
    /// Who drives this call: "person:…".
    fn driver(&mut self) -> Option<String>;
    /// The body of the latest `topic` for `scope`, if there's one.
    fn read(&mut self, topic: &str, scope: &str) -> Result<Option<Value>, OrgError>;
}

/// The app: the views open on it.
#[derive(Debug, Default)]
pub struct App {
    views: BTreeMap<String, Shown>,
}

/// What a surface shows now.
#[derive(Debug, Default)]
struct Shown {
    components: BTreeMap<String, Value>,
}

impl App {
    pub fn view_open(&mut self, host: &mut impl Host, view: &str, surface: &str) -> Result<(), String> {
        if !view.is_empty() && view != MAIN {
            return Err(format!("The member app has no view \"{view}\"."));
        }
        let components = scene(host);
        host.push_view(surface, &json!({"version": "1.0", "createSurface": {"surfaceId": surface, "catalogId": CATALOG, "components": components}}))?;
        self.views.insert(surface.to_owned(), Shown { components: by_id(components) });
        Ok(())
    }

    pub fn view_closed(&mut self, surface: &str) {
        self.views.remove(surface);
    }

    /// A document changed: `surface` reads again, as its person.
    pub fn on_document(&mut self, host: &mut impl Host, surface: &str) {
        let Some(shown) = self.views.get_mut(surface) else { return };
        let components = scene(host);
        let changed: Vec<Value> = components.iter().filter(|component| shown.components.get(id_of(component)) != Some(*component)).cloned().collect();
        if changed.is_empty() {
            return;
        }
        match host.push_view(surface, &json!({"version": "1.0", "updateComponents": {"surfaceId": surface, "components": changed}})) {
            Ok(()) => shown.components = by_id(components),
            Err(why) => {
                host.log(Level::Warn, &format!("Couldn't update {surface}: {why}"));
                self.views.remove(surface);
            }
        }
    }
}

fn id_of(component: &Value) -> &str {
    component["id"].as_str().unwrap_or_default()
}

fn by_id(components: Vec<Value>) -> BTreeMap<String, Value> {
    components.into_iter().map(|component| (id_of(&component).to_owned(), component)).collect()
}

fn read(host: &mut impl Host, topic: &str, scope: &str) -> Option<Value> {
    match host.read(topic, scope) {
        Ok(body) => body,
        Err(OrgError::NotGranted(_)) => None,
        Err(error) => {
            host.log(Level::Warn, &format!("Couldn't read {topic}: {error:?}"));
            None
        }
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

fn join(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The provider kinds, by the ids this release knows them by.
const PROVIDERS: &[(&str, &str)] = &[("anthropic", "Anthropic"), ("openai-codex", "OpenAI"), ("openrouter", "OpenRouter"), ("grok", "Grok")];

/// Every line, as the person it's drawn for may see it.
fn scene(host: &mut impl Host) -> Vec<Value> {
    let Some(membership) = host.membership() else {
        return vec![
            json!({"id": "root", "component": "Column", "children": ["none"]}),
            json!({"id": "none", "component": "EmptyState", "title": "This Claktory isn't in an organization", "icon": "network"}),
        ];
    };
    let place = format!("claktory:{}", membership.here);
    let directory = read(host, "directory", "*").unwrap_or(Value::Null);
    let org = directory.get("name").and_then(Value::as_str).filter(|name| !name.is_empty()).unwrap_or("Your organization").to_owned();
    let here = directory
        .get("places")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(membership.here.as_str()))
        .and_then(|entry| entry.get("name").and_then(Value::as_str))
        .unwrap_or("This Claktory")
        .to_owned();
    let people = read(host, "people", "*").unwrap_or(Value::Null);
    let names: BTreeMap<String, String> = people
        .get("people")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|person| {
            let email = person.get("email")?.as_str()?;
            Some((email.to_owned(), person.get("name").and_then(Value::as_str).unwrap_or(email).to_owned()))
        })
        .collect();
    let driver = host.driver().unwrap_or_default();
    let unset = format!("{org} hasn't set this");
    let mut lines: Vec<(String, String)> = vec![("part".into(), format!("{here} is part of {org}."))];

    // Who's in it.
    match read(host, "grants", &place) {
        Some(grants) => {
            let records: Vec<&Value> = grants.get("grants").and_then(Value::as_array).into_iter().flatten().filter(|record| record.get("place").and_then(Value::as_str) == Some(place.as_str())).collect();
            let named = |who: &str| -> String {
                let email = who.strip_prefix("person:").and_then(|rest| rest.rsplit_once('@')).map(|(email, _)| email).unwrap_or(who);
                let name = names.get(email).cloned().unwrap_or_else(|| email.to_owned());
                if who == driver { format!("{name} (you)") } else { name }
            };
            let holders = |bundle: &str| -> Vec<String> {
                records.iter().filter(|record| record.get("bundle").and_then(Value::as_str) == Some(bundle)).filter_map(|record| record.get("who").and_then(Value::as_str)).map(named).collect()
            };
            let owners = holders("owner");
            let messages_only = holders("message_app_only");
            let owner = owners.first().or(messages_only.first());
            lines.push(("owner".into(), format!("Owner: {}", owner.cloned().unwrap_or_else(|| "No owner".into()))));
            let visitors = holders("visitor");
            if !visitors.is_empty() {
                lines.push(("visitors".into(), format!("{}: {}", if visitors.len() == 1 { "Visitor" } else { "Visitors" }, join(&visitors))));
            }
            if owner.is_some() {
                lines.push(("can_use".into(), format!("Can use: {}", if messages_only.is_empty() { "Everything" } else { "Messages only" })));
            }
        }
        None => lines.push(("owner".into(), format!("Owner: {unset}"))),
    }

    // Settings.
    let settings = read(host, "settings", &place).unwrap_or(Value::Null);
    let pipes = match settings.get("pipes").and_then(Value::as_str) {
        Some("none") => "Off".to_owned(),
        Some("org") => format!("Only within {org}"),
        Some("outside") => {
            let outside = settings.get("outside").cloned().unwrap_or(Value::Null);
            let mut allowed: Vec<String> = strings(outside.get("domains")).into_iter().map(|domain| format!("anyone at {domain}")).collect();
            allowed.extend(strings(outside.get("emails")));
            if allowed.is_empty() { format!("Within {org} and outside") } else { format!("Within {org}, and outside to {}", join(&allowed)) }
        }
        _ => unset.clone(),
    };
    lines.push(("pipes".into(), format!("Pipes: {pipes}")));
    let providers = match settings.get("providers") {
        Some(providers) => {
            let kinds = strings(providers.get("kinds"));
            let mut words = if providers.get("kinds").is_none() {
                "Any".to_owned()
            } else {
                let shown: Vec<String> = kinds.iter().map(|kind| PROVIDERS.iter().find(|(id, _)| id == kind).map(|(_, label)| (*label).to_owned()).unwrap_or_else(|| kind.clone())).collect();
                if shown.is_empty() { "None".to_owned() } else { shown.join(", ") }
            };
            if providers.get("org_email_only").and_then(Value::as_bool) == Some(true) {
                words.push_str(&format!(" · only {org} accounts"));
            }
            words
        }
        None => unset.clone(),
    };
    lines.push(("providers".into(), format!("Providers: {providers}")));
    let update = read(host, "update", &place).unwrap_or(Value::Null);
    let updates = match update.get("version").and_then(Value::as_str) {
        Some(version) => format!("Updates: {org} updates this Claktory. Allowed now: {version}."),
        None => format!("Updates: {org} updates this Claktory."),
    };
    lines.push(("updates".into(), updates));
    let shared = match settings.get("up") {
        Some(up) => {
            let kinds = strings(Some(up));
            if kinds.iter().any(|kind| kind == "usage") { "Usage".to_owned() } else { "Nothing".to_owned() }
        }
        None => unset.clone(),
    };
    lines.push(("shared".into(), format!("Shared with {org}: {shared}")));

    let mut components = Vec::new();
    let mut children = Vec::new();
    for (id, words) in lines {
        components.push(json!({"id": id, "component": "Text", "text": words, "variant": if id == "part" { "heading" } else { "body" }}));
        children.push(id);
    }
    components.push(json!({"id": "lines", "component": "Column", "children": children}));
    components.push(json!({"id": "card", "component": "Card", "child": "lines"}));
    components.push(json!({"id": "only", "component": "Text", "variant": "caption",
        "text": format!("Only an admin at {org} can change these. Ask one if something should be different.")}));
    components.insert(0, json!({"id": "root", "component": "Column", "children": ["card", "only"]}));
    components
}
