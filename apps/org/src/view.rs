//! The org app's one view: the organization, in four tabs (People,
//! Claktories, Devices, Usage). Every frame is read as the person it's
//! drawn for (factoryd drives view-open, view-action and on-document with
//! the surface's person), so a tab, a group or a control shows only where
//! that person's grants allow it. A control publishes when it's used; if
//! that fails, it goes back to what's in force with one line saying why.
//!
//! Lists are templates over the data model, so a surface holds the same
//! components however many people, devices or Claktories there are.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::doc::{self, Gives, Hold, Signed};
use crate::edit::{self, Failure};
use crate::tools::PIECES;
use crate::topics::{Access, Piece, Topic};
use crate::{CATALOG, DeployRole, DeployState, Host, Level, Membership, OrgError, Role};

pub const MAIN: &str = "main";

/// The tabs, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    People,
    Claktories,
    Devices,
    Usage,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::People, Tab::Claktories, Tab::Devices, Tab::Usage];

    fn name(self) -> &'static str {
        match self {
            Tab::People => "people",
            Tab::Claktories => "claktories",
            Tab::Devices => "devices",
            Tab::Usage => "usage",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Tab::People => "People",
            Tab::Claktories => "Claktories",
            Tab::Devices => "Devices",
            Tab::Usage => "Usage",
        }
    }
}

/// One open surface.
#[derive(Debug, Default)]
pub struct View {
    /// The tab it opened on; after that, the person's taps decide.
    pub tab: Tab,
    /// The Claktory whose page is open on the Claktories tab.
    pub page: Option<String>,
    /// The agent whose pieces are being edited.
    pub editing: Option<String>,
    /// The person, by email, whose pieces are being edited.
    pub editing_person: Option<String>,
    /// What went wrong with the last change, and where.
    pub note: Option<(String, String)>,
    /// The vault was locked at the last change.
    pub locked: bool,
    created: bool,
    components: BTreeMap<String, Value>,
    data: Value,
    /// The data goes again even unchanged: a control the person moved
    /// goes back to what's in force.
    resend: bool,
}

impl View {
    pub fn open(_host: &mut impl Host, params: &Value) -> View {
        let tab = params.get("tab").and_then(Value::as_str).and_then(|name| Tab::ALL.into_iter().find(|tab| tab.name() == name)).unwrap_or_default();
        let page = params.get("claktory").and_then(Value::as_str).map(str::to_owned);
        View { tab: if page.is_some() { Tab::Claktories } else { tab }, page, ..View::default() }
    }
}

fn message(kind: &str, surface: &str, body: Value) -> Value {
    let mut body = body;
    body["surfaceId"] = json!(surface);
    json!({"version": "1.0", kind: body})
}

/// Draws `open` on `surface`: everything on the first push, then only
/// what changed.
pub fn show(host: &mut impl Host, surface: &str, open: &mut View) -> Result<(), String> {
    let (components, data) = scene(host, open);
    if !open.created {
        host.push_view(surface, &message("createSurface", surface, json!({"catalogId": CATALOG, "components": components, "dataModel": data})))?;
        open.created = true;
    } else {
        let changed: Vec<Value> = components.iter().filter(|component| open.components.get(id_of(component)) != Some(*component)).cloned().collect();
        if !changed.is_empty() {
            host.push_view(surface, &message("updateComponents", surface, json!({"components": changed})))?;
        }
        if open.resend || open.data.get("org") != data.get("org") {
            host.push_view(surface, &message("updateDataModel", surface, json!({"path": "/org", "value": data["org"]})))?;
        }
        if open.data.get("form") != data.get("form") {
            host.push_view(surface, &message("updateDataModel", surface, json!({"path": "/form", "value": data["form"]})))?;
        }
    }
    open.resend = false;
    open.components = components.into_iter().map(|component| (id_of(&component).to_owned(), component)).collect();
    open.data = data;
    Ok(())
}

fn id_of(component: &Value) -> &str {
    component["id"].as_str().unwrap_or_default()
}

// ---- What the person may do ----

/// The person's access to each piece, as factoryd answers it.
#[derive(Debug, Clone, Default)]
struct Allowed {
    read: Vec<Piece>,
    write: Vec<Piece>,
}

impl Allowed {
    fn ask(host: &mut impl Host) -> Self {
        let mut access = Allowed::default();
        for piece in PIECES {
            if host.may(&piece.permission(Access::Write)) {
                access.write.push(piece);
            }
            if host.may(&piece.permission(Access::Read)) {
                access.read.push(piece);
            }
        }
        access
    }

    fn reads(&self, piece: Piece) -> bool {
        self.read.contains(&piece) || self.write.contains(&piece)
    }

    fn writes(&self, piece: Piece) -> bool {
        self.write.contains(&piece)
    }

    fn tabs(&self) -> Vec<Tab> {
        Tab::ALL
            .into_iter()
            .filter(|tab| match tab {
                Tab::People => self.reads(Piece::People) || self.reads(Piece::Admission) || self.reads(Piece::Grants),
                Tab::Claktories => self.reads(Piece::Deploy),
                Tab::Devices => self.reads(Piece::Devices),
                Tab::Usage => self.reads(Piece::Usage),
            })
            .collect()
    }
}

/// What a frame is drawn from: read once per frame, as its person.
struct Read {
    membership: Membership,
    access: Allowed,
    name: String,
    directory: Option<Value>,
    people: Option<Value>,
    admission: Option<Value>,
    /// The org Claktory's grants: admins and agents' pieces.
    org_grants: Option<Value>,
    agents: Vec<crate::Agent>,
    waiting: Option<Vec<crate::WaitingDevice>>,
    /// Each Claktory's grants, by its endpoint.
    place_grants: BTreeMap<String, Value>,
    /// The Claktories the latest people hasn't reached yet.
    people_behind: Vec<Value>,
    /// The Claktories deployed from here, newest first.
    deploys: Vec<crate::Deploying>,
}

fn body(host: &mut impl Host, topic: Topic, scope: &str) -> Option<Value> {
    match edit::read(host, topic, scope) {
        Ok(document) => Some(document.body),
        Err(OrgError::NotGranted(_)) => None,
        Err(error) => {
            host.log(Level::Warn, &format!("Couldn't read {} for {scope}: {error:?}", topic.name()));
            None
        }
    }
}

fn read_all(host: &mut impl Host, membership: Membership) -> Read {
    let access = Allowed::ask(host);
    let directory = if access.reads(Piece::Deploy) { body(host, Topic::Directory, "*") } else { None };
    let name = directory.as_ref().and_then(|directory| directory.get("name")).and_then(Value::as_str).filter(|name| !name.is_empty()).unwrap_or("Organization").to_owned();
    let people = if access.reads(Piece::People) { body(host, Topic::People, "*") } else { None };
    let org_place = edit::org_place(&membership);
    let admission = if access.reads(Piece::Admission) { body(host, Topic::Admission, &org_place) } else { None };
    let org_grants = if access.reads(Piece::Grants) { body(host, Topic::Grants, &org_place) } else { None };
    let agents = if access.reads(Piece::Grants) { host.agents().unwrap_or_default() } else { Vec::new() };
    let waiting = if access.reads(Piece::Devices) { host.waiting().ok() } else { None };
    let mut place_grants = BTreeMap::new();
    if access.reads(Piece::Grants) {
        for place in directory.as_ref().map(doc::places).unwrap_or_default() {
            let grants = if doc::place(&place.id) == org_place { org_grants.clone() } else { body(host, Topic::Grants, &doc::place(&place.id)) };
            if let Some(grants) = grants {
                place_grants.insert(place.id, grants);
            }
        }
    }
    let people_behind = if access.reads(Piece::People) && access.reads(Piece::Deploy) {
        not_reached(host, directory.as_ref(), Topic::People, "*", None)
    } else {
        Vec::new()
    };
    let deploys = if access.reads(Piece::Deploy) { host.deploys().unwrap_or_default() } else { Vec::new() };
    Read { membership, access, name, directory, people, admission, org_grants, agents, waiting, place_grants, people_behind, deploys }
}

/// The Claktories the latest `topic` for `scope` hasn't reached yet (only
/// `only`, if given), as rows of a not-reached list: each named as the
/// directory lists it, with when it last pulled. Empty when every one has
/// it, or the driver may not see where they stand.
fn not_reached(host: &mut impl Host, directory: Option<&Value>, topic: Topic, scope: &str, only: Option<&str>) -> Vec<Value> {
    let pulled = match host.pulled(topic.name(), scope) {
        Ok(Some(pulled)) => pulled,
        Ok(None) | Err(OrgError::NotGranted(_)) => return Vec::new(),
        Err(error) => {
            host.log(Level::Warn, &format!("Couldn't read where the Claktories stand with {} for {scope}: {error:?}", topic.name()));
            return Vec::new();
        }
    };
    let now = i64::try_from(host.now()).unwrap_or(i64::MAX);
    let places = directory.map(doc::places).unwrap_or_default();
    pulled
        .claktories
        .iter()
        .filter(|one| one.behind && only.is_none_or(|only| one.claktory == only))
        .filter_map(|one| {
            let name = &places.iter().find(|place| place.id == one.claktory)?.name;
            let when = match one.seen_at {
                Some(at) => format!("Last checked in {}", ago(now, at)),
                None => "Hasn't connected yet".to_owned(),
            };
            Some(json!({"line": format!("This change hasn't reached {name}"), "when": when}))
        })
        .collect()
}

/// How long ago `at` was, from `now` (unix seconds), as the app's own
/// ages read: "just now", "5 min ago", "3 h ago", "2 days ago".
pub(crate) fn ago(now: i64, at: i64) -> String {
    let seconds = now.saturating_sub(at).max(0);
    match seconds {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86_400 => format!("{} h ago", seconds / 3600),
        86_400..172_800 => "1 day ago".to_owned(),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

/// The not-reached list `rows` at /org/`key`, its components named from
/// `key`, at the end of `group`.
fn not_reached_list(scene: &mut Scene, key: &str, rows: Vec<Value>, group: &mut Vec<String>) {
    if rows.is_empty() {
        return;
    }
    scene.org.insert(key.into(), json!(rows));
    scene.add(text(&format!("{key}_line"), bound("line"), "body"));
    scene.add(text(&format!("{key}_when"), bound("when"), "caption"));
    scene.add(column(&format!("{key}_row"), vec![format!("{key}_line"), format!("{key}_when")]));
    scene.add(template(&format!("{key}_list"), &format!("{key}_row"), &format!("/org/{key}")));
    group.push(format!("{key}_list"));
}

// ---- Components ----

fn text(id: &str, words: impl Into<Value>, variant: &str) -> Value {
    json!({"id": id, "component": "Text", "text": words.into(), "variant": variant})
}

fn tag(id: &str, words: impl Into<Value>, tone: &str) -> Value {
    json!({"id": id, "component": "Text", "text": words.into(), "variant": "tag", "tone": tone})
}

fn column(id: &str, children: Vec<String>) -> Value {
    json!({"id": id, "component": "Column", "children": children})
}

fn row(id: &str, children: Vec<String>) -> Value {
    json!({"id": id, "component": "Row", "children": children, "align": "center"})
}

fn template(id: &str, component: &str, path: &str) -> Value {
    json!({"id": id, "component": "List", "children": {"componentId": component, "path": path}})
}

fn action(name: &str, context: Value) -> Value {
    json!({"event": {"name": name, "context": context}})
}

/// A Button with its words: the Button and its label.
fn button(id: &str, words: impl Into<Value>, variant: &str, act: Value) -> Vec<Value> {
    vec![
        json!({"id": id, "component": "Button", "child": format!("{id}_t"), "variant": variant, "action": act}),
        text(&format!("{id}_t"), words, "body"),
    ]
}

/// A danger Button: Claktory asks first, in its own words.
fn danger(id: &str, words: impl Into<Value>, confirm: Value, act: Value) -> Vec<Value> {
    vec![
        json!({"id": id, "component": "Button", "child": format!("{id}_t"), "variant": "danger", "confirm": confirm, "action": act}),
        text(&format!("{id}_t"), words, "body"),
    ]
}

fn confirm(title: impl Into<Value>, body: impl Into<Value>, label: &str) -> Value {
    json!({"title": title.into(), "body": body.into(), "label": label})
}

fn picker(id: &str, label: &str, options: Vec<(String, String)>, path: &str, act: Value) -> Value {
    picker_asking(id, label, options.into_iter().map(|(value, label)| (value, label, None)).collect(), path, act)
}

/// A picker whose options may each ask first, in Claktory's own dialog:
/// the value is written and the action sent only on yes.
fn picker_asking(id: &str, label: &str, options: Vec<(String, String, Option<Value>)>, path: &str, act: Value) -> Value {
    let options: Vec<Value> = options
        .into_iter()
        .map(|(value, label, ask)| {
            let mut option = json!({"label": label, "value": value});
            if let Some(ask) = ask {
                option["confirm"] = ask;
            }
            option
        })
        .collect();
    json!({"id": id, "component": "ChoicePicker", "label": label, "options": options, "value": {"@path": path},
        "variant": "mutuallyExclusive", "displayStyle": "chips", "action": act})
}

fn bound(path: &str) -> Value {
    json!({"@path": path})
}

/// The scene: every component and the data model.
struct Scene {
    components: Vec<Value>,
    org: serde_json::Map<String, Value>,
    form: serde_json::Map<String, Value>,
}

impl Scene {
    fn add(&mut self, component: Value) {
        self.components.push(component);
    }

    fn extend(&mut self, components: Vec<Value>) {
        self.components.extend(components);
    }

    /// The line under a group saying what went wrong, if it's that group.
    fn note(&mut self, open: &View, group: &str, children: &mut Vec<String>) {
        if let Some((at, words)) = &open.note
            && at == group
        {
            let id = format!("{group}_note");
            self.add(text(&id, words.as_str(), "caption"));
            children.push(id);
        }
    }
}

fn scene(host: &mut impl Host, open: &mut View) -> (Vec<Value>, Value) {
    let mut scene = Scene { components: Vec::new(), org: serde_json::Map::new(), form: serde_json::Map::new() };
    let membership = match host.membership() {
        Some(membership) if membership.role == Role::Org => membership,
        _ => {
            scene.add(column("root", vec!["away".into()]));
            scene.add(json!({"id": "away", "component": "EmptyState", "title": "This isn't an org Claktory",
                "body": "The organization is managed on its org Claktory.", "icon": "network"}));
            return (scene.components, json!({"org": {}, "form": {}}));
        }
    };
    let read = read_all(host, membership);
    let tabs = read.access.tabs();
    let mut root = Vec::new();
    if open.locked {
        scene.add(json!({"id": "locked", "component": "EmptyState", "title": format!("{}'s Claktory is locked", read.name),
            "body": "Unlock its secrets to make changes. Everything already set keeps working.", "icon": "key-round"}));
        root.push("locked".to_owned());
    }
    if tabs.is_empty() {
        scene.add(json!({"id": "nothing", "component": "EmptyState", "title": "Nothing to show you here",
            "body": format!("An admin at {} can give you access.", read.name), "icon": "network"}));
        root.push("nothing".into());
    } else {
        if !tabs.contains(&open.tab) {
            open.tab = tabs[0];
        }
        let mut entries = Vec::new();
        for tab in &tabs {
            let child = match tab {
                Tab::People => people_tab(&mut scene, open, &read),
                Tab::Claktories => claktories_tab(host, &mut scene, open, &read),
                Tab::Devices => devices_tab(&mut scene, open, &read),
                Tab::Usage => usage_tab(&mut scene, &read),
            };
            let title = match (tab, &read.waiting) {
                (Tab::Devices, Some(waiting)) if !waiting.is_empty() => format!("{} · {}", tab.title(), waiting.len()),
                _ => tab.title().to_owned(),
            };
            entries.push(json!({"title": title, "child": child}));
        }
        let selected = tabs.iter().position(|tab| *tab == open.tab).unwrap_or(0);
        scene.add(json!({"id": "tabs", "component": "Tabs", "tabs": entries, "selected": selected}));
        root.push("tabs".into());
    }
    scene.components.insert(0, column("root", root));
    (scene.components, json!({"org": Value::Object(scene.org), "form": Value::Object(scene.form)}))
}

/// "You can see this, but you can't change it.", at the top of a page.
fn read_only(scene: &mut Scene, id: &str, children: &mut Vec<String>) {
    scene.add(text(id, "You can see this, but you can't change it.", "caption"));
    children.push(id.into());
}

// ---- People ----

fn people_tab(scene: &mut Scene, open: &View, read: &Read) -> String {
    let access = &read.access;
    let org = read.name.as_str();
    let mut children = Vec::new();
    let writes = [Piece::People, Piece::Admission, Piece::Grants].iter().any(|piece| access.writes(*piece));
    if !writes {
        read_only(scene, "people_ro", &mut children);
    }

    // The link.
    if let Some(link) = read.directory.as_ref().and_then(|directory| directory.get("link")).and_then(Value::as_str) {
        let shown = link.trim_start_matches("https://").trim_end_matches('/');
        scene.add(json!({"id": "link", "component": "Text", "text": shown, "variant": "body", "copy": true}));
        scene.add(text("link_caption", "Share this link with the people who should join. They sign in with Google.", "caption"));
        scene.add(column("link_group", vec!["link".into(), "link_caption".into()]));
        scene.add(json!({"id": "link_card", "component": "Card", "child": "link_group"}));
        children.push("link_card".into());
    }

    // Who can join.
    if let Some(admission) = &read.admission {
        let mut group = vec!["join_h".to_owned()];
        scene.add(text("join_h", "Who can join", "heading"));
        let mut entries = Vec::new();
        for domain in admission.get("domains").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            entries.push(json!({"entry": domain, "label": format!("Anyone at {domain}"),
                "title": format!("Stop letting in anyone at {domain}?"),
                "body": format!("People already in {org} stay. New sign-ins from {domain} are turned away.")}));
        }
        for email in admission.get("emails").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            entries.push(json!({"entry": email, "label": email,
                "title": format!("Stop letting in {email}?"),
                "body": format!("If they're already in {org}, they stay. New sign-ins from {email} are turned away.")}));
        }
        scene.org.insert("join".into(), json!(entries));
        let mut row_children = vec!["join_label".to_owned()];
        scene.add(json!({"id": "join_label", "component": "Text", "text": bound("label"), "variant": "body", "weight": 1}));
        if access.writes(Piece::Admission) {
            scene.add(json!({"id": "join_menu", "component": "Button", "child": "join_menu_t", "variant": "borderless",
                "menu": {"options": [{"label": "Stop letting in…", "danger": true,
                    "confirm": confirm(bound("title"), bound("body"), "Stop"),
                    "action": action("stop_admitting", json!({"entry": bound("entry")}))}]}}));
            scene.add(json!({"id": "join_menu_t", "component": "Icon", "name": "ellipsis"}));
            row_children.push("join_menu".into());
        }
        scene.add(row("join_row", row_children));
        scene.add(template("join_list", "join_row", "/org/join"));
        group.push("join_list".into());
        if access.writes(Piece::Admission) {
            scene.form.insert("admit".into(), json!(""));
            scene.add(json!({"id": "admit_field", "component": "TextField", "label": "Add", "value": bound("/form/admit"),
                "placeholder": "Email or domain, such as acme.com", "weight": 1}));
            scene.extend(button("admit", "Add", "default", action("admit", json!({"entry": bound("/form/admit")}))));
            scene.add(row("admit_row", vec!["admit_field".into(), "admit".into()]));
            group.push("admit_row".into());
        }
        scene.note(open, "join", &mut group);
        card(scene, "join", group, &mut children);
    }

    // People.
    if let Some(people_doc) = &read.people {
        let people = doc::people(people_doc);
        let org_place = edit::org_place(&read.membership);
        let admins: Vec<String> = read
            .org_grants
            .as_ref()
            .map(|grants| doc::holders(grants, "admin", &org_place).iter().filter_map(|who| doc::email_of(who)).map(str::to_owned).collect())
            .unwrap_or_default();
        let uses = uses_by_email(read);
        let sole = people.iter().filter(|person| admins.contains(&person.email)).count() <= 1;
        let mut rows_admin = Vec::new();
        let mut rows_other = Vec::new();
        for person in &people {
            let admin = admins.contains(&person.email);
            let line = match uses.get(&person.email) {
                Some(names) => format!("{} · {}", person.email, names.join(", ")),
                None => person.email.clone(),
            };
            let row = json!({"email": person.email, "name": person.name, "line": line,
                "tag": if admin { "Admin" } else { "" },
                "make_admin": if admin { "" } else { "Make admin" },
                "unmake_admin": if admin && !sole { "Remove as admin" } else { "" },
                "remove_title": format!("Remove {} from {org}?", person.name),
                "remove_body": format!("{0} is signed out of {org} on every device and can't join again until you restore {0}'s access. The Claktories {0} owns stay as they are: give them a new owner in Claktories.", person.name)});
            if admin { rows_admin.push(row) } else { rows_other.push(row) }
        }
        rows_admin.extend(rows_other);
        scene.org.insert("people".into(), json!(rows_admin));
        let mut group = vec!["people_h".to_owned()];
        scene.add(text("people_h", format!("People · {}", people.len()), "heading"));
        let mut options = Vec::new();
        if access.writes(Piece::Grants) && read.org_grants.is_some() {
            options.push(json!({"label": bound("make_admin"), "action": action("admin", json!({"email": bound("email"), "admin": true}))}));
            options.push(json!({"label": bound("unmake_admin"), "action": action("admin", json!({"email": bound("email"), "admin": false}))}));
            options.push(json!({"label": "Edit access…", "action": action("edit_person", json!({"email": bound("email")}))}));
        }
        if access.writes(Piece::People) {
            options.push(json!({"label": format!("Remove from {org}…"), "danger": true,
                "confirm": confirm(bound("remove_title"), bound("remove_body"), "Remove"),
                "action": action("remove_person", json!({"email": bound("email")}))}));
        }
        scene.add(text("p_name", bound("name"), "body"));
        scene.add(tag("p_tag", bound("tag"), "muted"));
        scene.add(row("p_head", vec!["p_name".into(), "p_tag".into()]));
        scene.add(text("p_line", bound("line"), "caption"));
        scene.add(json!({"id": "p_who", "component": "Column", "weight": 1, "children": ["p_head", "p_line"]}));
        let mut cells = vec!["p_who".to_owned()];
        if !options.is_empty() {
            scene.add(json!({"id": "p_menu", "component": "Button", "child": "p_menu_t", "variant": "borderless", "menu": {"options": options}}));
            scene.add(json!({"id": "p_menu_t", "component": "Icon", "name": "ellipsis"}));
            cells.push("p_menu".into());
        }
        scene.add(row("p_row", cells));
        scene.add(template("p_list", "p_row", "/org/people"));
        group.push("p_list".into());
        if let (Some(grants), Some(editing)) = (&read.org_grants, open.editing_person.as_ref().and_then(|email| people.iter().find(|person| &person.email == email)))
            && access.writes(Piece::Grants)
        {
            person_pieces(scene, read, grants, editing, &mut group);
        }
        not_reached_list(scene, "people_behind", read.people_behind.clone(), &mut group);
        scene.note(open, "people", &mut group);
        card(scene, "people", group, &mut children);

        // Removed.
        let removed = doc::removed(people_doc);
        if !removed.is_empty() {
            scene.org.insert("removed".into(), json!(removed.iter().map(|email| json!({"email": email})).collect::<Vec<_>>()));
            let mut group = vec!["removed_h".to_owned(), "removed_list".to_owned()];
            scene.add(text("removed_h", format!("Removed · {}", removed.len()), "heading"));
            let mut cells = vec!["removed_email".to_owned()];
            scene.add(json!({"id": "removed_email", "component": "Text", "text": bound("email"), "variant": "body", "weight": 1}));
            if access.writes(Piece::People) {
                scene.extend(button("restore", "Restore", "borderless", action("restore_person", json!({"email": bound("email")}))));
                cells.push("restore".into());
            }
            scene.add(row("removed_row", cells));
            scene.add(template("removed_list", "removed_row", "/org/removed"));
            scene.note(open, "removed", &mut group);
            card(scene, "removed", group, &mut children);
        }
    }

    // Agents.
    if let Some(grants) = &read.org_grants {
        agents_group(scene, open, read, grants, &mut children);
    }

    scene.add(column("people_tab", children));
    "people_tab".into()
}

/// What one person holds of each piece by name, a picker each, apart from
/// what their bundles give.
fn person_pieces(scene: &mut Scene, read: &Read, grants: &Value, person: &doc::Person, group: &mut Vec<String>) {
    let place = edit::org_place(&read.membership);
    let Ok(who) = doc::person(&person.email, &read.membership.org) else { return };
    let name = if person.name.is_empty() { person.email.as_str() } else { person.name.as_str() };
    let mut children = vec!["pp_h".to_owned(), "pp_bundles".to_owned()];
    scene.add(text("pp_h", format!("{name}'s access"), "heading"));
    let bundles: Vec<&str> = doc::grants(grants)
        .into_iter()
        .filter(|grant| grant.who == who && grant.place == place)
        .filter_map(|grant| match grant.gives {
            Gives::Bundle(bundle) if bundle == "admin" => Some("Admin: can see and change everything"),
            Gives::Bundle(_) => Some("Other access through a bundle"),
            Gives::Permission(_) => None,
        })
        .collect();
    let bundles = if bundles.is_empty() { "No bundle".to_owned() } else { bundles.join(" · ") };
    scene.add(text("pp_bundles", bundles, "caption"));
    scene.add(text("pp_about", format!("Given to {name} by name, piece by piece. Being an admin gives all of these, except adding or removing servers: that needs Claktories set to Can change here."), "caption"));
    children.push("pp_about".into());
    let mut held = serde_json::Map::new();
    for piece in PIECES {
        let hold = doc::holds(grants, &who, piece, &place);
        held.insert(piece.name().to_owned(), json!([hold.name()]));
        let title = piece_title(piece);
        let ask = |to: Hold, verb: &str| {
            wider(hold, to).then(|| {
                confirm(format!("Let {name} {verb} {title}?"), format!("{name} can then do it from any of their devices. Your change shows in Settings → Device activity."), "Allow")
            })
        };
        let id = format!("pp_{}", piece.name());
        let path = format!("/org/person_holds/{}", piece.name());
        scene.add(picker_asking(
            &id,
            title,
            vec![
                ("off".into(), "No access".into(), None),
                ("read".into(), "Can see".into(), ask(Hold::Read, "see")),
                ("change".into(), "Can change".into(), ask(Hold::Change, "change")),
            ],
            &path,
            action("person_hold", json!({"email": person.email, "piece": piece.name(), "value": bound(&path)})),
        ));
        children.push(id);
    }
    scene.org.insert("person_holds".into(), Value::Object(held));
    scene.extend(button("pp_done", "Done", "borderless", action("edit_person", json!({"email": ""}))));
    children.push("pp_done".into());
    scene.add(column("person_pieces", children));
    group.push("person_pieces".into());
}

/// The names of the Claktories each person owns or visits, "(visitor)"
/// after those they visit.
fn uses_by_email(read: &Read) -> BTreeMap<String, Vec<String>> {
    let mut uses: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for place in read.directory.as_ref().map(doc::places).unwrap_or_default() {
        let Some(grants) = read.place_grants.get(&place.id) else { continue };
        let scope = doc::place(&place.id);
        for grant in doc::grants(grants) {
            let Gives::Bundle(bundle) = &grant.gives else { continue };
            let Some(email) = doc::email_of(&grant.who) else { continue };
            if grant.place != scope {
                continue;
            }
            let shown = match bundle.as_str() {
                "owner" | "message_app_only" => place.name.clone(),
                "visitor" => format!("{} (visitor)", place.name),
                _ => continue,
            };
            uses.entry(email.to_owned()).or_default().push(shown);
        }
    }
    uses
}

/// The agents' picker rows: one per tab, each setting its pieces.
pub const AGENT_GROUPS: [(&str, &[Piece]); 4] = [
    ("People", &[Piece::People, Piece::Admission]),
    ("Claktories", &[Piece::Deploy, Piece::Grants, Piece::Pipes, Piece::Providers, Piece::Updates]),
    ("Devices", &[Piece::Devices]),
    ("Usage", &[Piece::Usage]),
];

/// What `who` holds of a group: the least of its pieces.
fn group_hold(grants: &Value, who: &str, pieces: &[Piece], place: &str) -> Hold {
    let rank = |hold: Hold| match hold {
        Hold::Off => 0,
        Hold::Read => 1,
        Hold::Change => 2,
    };
    pieces.iter().map(|piece| doc::holds(grants, who, *piece, place)).min_by_key(|hold| rank(*hold)).unwrap_or(Hold::Off)
}

fn summary(holds: &[(&str, Hold)]) -> String {
    let names = |hold: Hold| -> Vec<String> { holds.iter().filter(|(_, held)| *held == hold).map(|(title, _)| (*title).to_owned()).collect() };
    let join = |names: Vec<String>| match names.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    let mut parts = Vec::new();
    let change = names(Hold::Change);
    if !change.is_empty() {
        parts.push(format!("Can change {}", join(change)));
    }
    let see = names(Hold::Read);
    if !see.is_empty() {
        parts.push(format!("Can see {}", join(see)));
    }
    if parts.is_empty() { "No access".into() } else { parts.join(" · ") }
}

pub fn piece_title(piece: Piece) -> &'static str {
    match piece {
        Piece::Admission => "Who can join",
        Piece::People => "People",
        Piece::Devices => "Devices",
        Piece::Grants => "Access",
        Piece::Deploy => "Claktories",
        Piece::Providers => "Providers",
        Piece::Pipes => "Pipes",
        Piece::Usage => "Usage",
        Piece::Updates => "Updates",
    }
}

fn agents_group(scene: &mut Scene, open: &View, read: &Read, grants: &Value, children: &mut Vec<String>) {
    let place = edit::org_place(&read.membership);
    let shown: Vec<&crate::Agent> = read
        .agents
        .iter()
        .filter(|agent| agent.id == "rivet" || PIECES.iter().any(|piece| doc::holds(grants, &agent.principal, *piece, &place) != Hold::Off))
        .collect();
    let mut group = vec!["agents_h".to_owned()];
    scene.add(text("agents_h", "Agents", "heading"));
    let writes = read.access.writes(Piece::Grants);
    let mut rows = Vec::new();
    for agent in &shown {
        let holds: Vec<(&str, Hold)> = AGENT_GROUPS.iter().map(|(title, pieces)| (*title, group_hold(grants, &agent.principal, pieces, &place))).collect();
        let editing = open.editing.as_deref() == Some(agent.id.as_str());
        rows.push(json!({"id": agent.id, "name": agent.name, "summary": summary(&holds),
            "edit": if editing { "Done" } else { "Edit…" }, "next": if editing { "" } else { agent.id.as_str() }}));
    }
    scene.org.insert("agents".into(), json!(rows));
    let mut cells = vec!["agent_who".to_owned()];
    scene.add(text("agent_name", bound("name"), "body"));
    scene.add(text("agent_summary", bound("summary"), "caption"));
    scene.add(json!({"id": "agent_who", "component": "Column", "weight": 1, "children": ["agent_name", "agent_summary"]}));
    if writes {
        scene.extend(button("agent_edit", bound("edit"), "default", action("edit_agent", json!({"agent": bound("next")}))));
        cells.push("agent_edit".into());
    }
    scene.add(row("agent_row", cells));
    scene.add(template("agent_list", "agent_row", "/org/agents"));
    group.push("agent_list".into());

    // The one being edited: a picker per tab.
    if let Some(editing) = open.editing.as_ref().and_then(|id| read.agents.iter().find(|agent| &agent.id == id))
        && writes
    {
        let mut pickers = vec!["agent_editing".to_owned()];
        scene.add(text("agent_editing", editing.name.as_str(), "body"));
        let mut held = serde_json::Map::new();
        for (index, (title, pieces)) in AGENT_GROUPS.iter().enumerate() {
            let hold = group_hold(grants, &editing.principal, pieces, &place);
            held.insert(index.to_string(), json!([hold.name()]));
            let id = format!("hold_{index}");
            let path = format!("/org/holds/{index}");
            let held_least = hold;
            let name = editing.name.as_str();
            let ask = |to: Hold, verb: &str| {
                wider(held_least, to).then(|| {
                    confirm(
                        format!("Let {name} {verb} {title}?"),
                        format!("{name} can then do it when you ask. Someone who messages {name} could try to get {name} to do it too. Every change shows in History."),
                        "Allow",
                    )
                })
            };
            scene.add(picker_asking(
                &id,
                title,
                vec![
                    ("off".into(), "No access".into(), None),
                    ("read".into(), "Can see".into(), ask(Hold::Read, "see")),
                    ("change".into(), "Can change".into(), ask(Hold::Change, "change")),
                ],
                &path,
                action("hold", json!({"agent": editing.id, "group": index, "value": bound(&path)})),
            ));
            pickers.push(id);
        }
        scene.org.insert("holds".into(), Value::Object(held));
        scene.add(column("agent_pieces", pickers));
        group.push("agent_pieces".into());
    }
    scene.note(open, "agents", &mut group);
    card(scene, "agents", group, children);
}

// ---- Claktories ----

fn claktories_tab(host: &mut impl Host, scene: &mut Scene, open: &mut View, read: &Read) -> String {
    let places = read.directory.as_ref().map(doc::places).unwrap_or_default();
    if let Some(page) = open.page.clone() {
        if let Some(place) = places.iter().find(|place| place.id == page) {
            return claktory_page(host, scene, open, read, place);
        }
        open.page = None;
    }
    let mut children = Vec::new();
    if ![Piece::Grants, Piece::Updates, Piece::Deploy].into_iter().any(|piece| read.access.writes(piece)) {
        read_only(scene, "claktories_ro", &mut children);
    }
    let (mut tagged, mut plain, mut archived) = (Vec::new(), Vec::new(), Vec::new());
    for place in &places {
        let (owner, visitors) = if read.access.reads(Piece::Grants) {
            let grants = body(host, Topic::Grants, &doc::place(&place.id));
            people_on(grants.as_ref(), &place.id, read)
        } else {
            (None, Vec::new())
        };
        let mut line = Vec::new();
        if place.role != "org" {
            line.push(owner.clone().unwrap_or_else(|| "No owner".into()));
        }
        match visitors.as_slice() {
            [] => {}
            [one] => line.push(format!("Visitor: {one}")),
            many => line.push(format!("Visitors: {}", many.join(", "))),
        }
        let tag = match (place.archived, place.role.as_str()) {
            (true, _) => "Archived",
            (false, "org") => "Organization",
            (false, "chat") => "Groups",
            (false, _) => "",
        };
        let entry = json!({"id": place.id, "name": place.name, "line": line.join(" · "), "tag": tag});
        if place.archived {
            archived.push(entry);
        } else if place.role == "org" || place.role == "chat" {
            tagged.push(entry);
        } else {
            plain.push(entry);
        }
    }
    tagged.extend(plain);
    scene.org.insert("places".into(), json!(tagged));
    scene.org.insert("archived".into(), json!(archived));
    scene.add(json!({"id": "c_name", "component": "Text", "text": bound("name"), "variant": "body"}));
    scene.add(tag("c_tag", bound("tag"), "muted"));
    scene.add(row("c_head", vec!["c_name".into(), "c_tag".into()]));
    scene.add(text("c_line", bound("line"), "caption"));
    scene.add(column("c_face", vec!["c_head".into(), "c_line".into()]));
    scene.add(json!({"id": "c_row", "component": "Button", "child": "c_face", "variant": "borderless",
        "action": action("open_claktory", json!({"id": bound("id")}))}));
    scene.add(template("c_list", "c_row", "/org/places"));
    children.push("c_list".into());
    if !archived.is_empty() {
        scene.add(text("archived_h", format!("Archived · {}", archived.len()), "heading"));
        scene.add(template("c_archived_list", "c_row", "/org/archived"));
        children.push("archived_h".into());
        children.push("c_archived_list".into());
    }
    if places.is_empty() {
        scene.add(json!({"id": "no_places", "component": "EmptyState", "title": "No Claktories yet", "icon": "server"}));
        children.push("no_places".into());
    }
    if read.access.writes(Piece::Deploy) {
        let has_chat = read.directory.as_ref().and_then(crate::chat::place_in).is_some();
        let mut group = vec!["add_h".to_owned(), "add_about".to_owned()];
        scene.add(text("add_h", "Add a Claktory", "heading"));
        scene.add(text("add_about", "Add a Claktory that's already running to this organization, by its name and key. Its key is in its Settings → Devices.", "caption"));
        scene.form.insert("new_name".into(), json!(""));
        scene.form.insert("new_key".into(), json!(""));
        scene.form.insert("new_chat".into(), json!(false));
        scene.add(json!({"id": "add_name", "component": "TextField", "label": "Name", "value": bound("/form/new_name"), "placeholder": "Sales"}));
        scene.add(json!({"id": "add_key", "component": "TextField", "label": "Key", "value": bound("/form/new_key"), "placeholder": "64 characters, 0–9 and a–f"}));
        group.extend(["add_name".to_owned(), "add_key".to_owned()]);
        if !has_chat {
            scene.add(json!({"id": "add_chat", "component": "CheckBox", "label": format!("Run {}'s groups on it", read.name),
                "value": bound("/form/new_chat")}));
            scene.add(text("add_chat_about", format!("{}'s admins can read every group in it.", read.name), "caption"));
            group.extend(["add_chat".to_owned(), "add_chat_about".to_owned()]);
        }
        scene.extend(button("add_claktory", "Add", "default", action("add_claktory", json!({"name": bound("/form/new_name"), "key": bound("/form/new_key"), "chat": bound("/form/new_chat")}))));
        group.push("add_claktory".to_owned());
        scene.note(open, "add", &mut group);
        card(scene, "add", group, &mut children);
        deploy_card(scene, open, read, has_chat, &mut children);
    }
    deploys_list(host, scene, read, &mut children);
    scene.add(column("claktories_tab", children));
    "claktories_tab".into()
}

/// Whether a chat Claktory is on its way from here.
fn chat_on_its_way(read: &Read) -> bool {
    read.deploys.iter().any(|one| one.role == DeployRole::Chat && matches!(one.state, DeployState::Asking | DeployState::Started))
}

/// The person starts a new Claktory on one of the organization's hosts.
fn deploy_card(scene: &mut Scene, open: &View, read: &Read, has_chat: bool, children: &mut Vec<String>) {
    let mut group = vec!["deploy_h".to_owned(), "deploy_about".to_owned()];
    scene.add(text("deploy_h", "Start a new Claktory", "heading"));
    scene.add(text("deploy_about", format!("Starts a new Claktory on one of {}'s hosts. It joins the organization once it's running.", read.name), "caption"));
    scene.form.insert("deploy_name".into(), json!(""));
    scene.form.insert("deploy_host".into(), json!(""));
    scene.form.insert("deploy_size".into(), json!(["standard"]));
    scene.form.insert("deploy_chat".into(), json!(false));
    scene.add(json!({"id": "deploy_name", "component": "TextField", "label": "Name", "value": bound("/form/deploy_name"), "placeholder": "Sales"}));
    scene.add(json!({"id": "deploy_host", "component": "TextField", "label": "Host", "value": bound("/form/deploy_host"), "placeholder": "Its name in Computers"}));
    let sizes = [("light", "Light"), ("standard", "Standard"), ("large", "Large")].map(|(value, label)| json!({"label": label, "value": value}));
    scene.add(json!({"id": "deploy_size", "component": "ChoicePicker", "label": "Size", "options": sizes, "value": bound("/form/deploy_size"),
        "variant": "mutuallyExclusive", "displayStyle": "chips"}));
    group.extend(["deploy_name".to_owned(), "deploy_host".to_owned(), "deploy_size".to_owned()]);
    if !has_chat && !chat_on_its_way(read) {
        scene.add(json!({"id": "deploy_chat", "component": "CheckBox", "label": format!("Run {}'s groups on it", read.name),
            "value": bound("/form/deploy_chat")}));
        scene.add(text("deploy_chat_about", format!("{}'s admins can read every group in it.", read.name), "caption"));
        group.extend(["deploy_chat".to_owned(), "deploy_chat_about".to_owned()]);
    }
    let context = json!({"name": bound("/form/deploy_name"), "host": bound("/form/deploy_host"), "size": bound("/form/deploy_size"), "chat": bound("/form/deploy_chat")});
    scene.extend(button("deploy_claktory", "Start", "default", action("deploy_claktory", context)));
    group.push("deploy_claktory".to_owned());
    scene.note(open, "deploy", &mut group);
    card(scene, "deploy", group, children);
}

/// The Claktories started from here, and where each is: the ones that
/// didn't start apart, tagged in red.
fn deploys_list(host: &mut impl Host, scene: &mut Scene, read: &Read, children: &mut Vec<String>) {
    if read.deploys.is_empty() {
        return;
    }
    let now = i64::try_from(host.now()).unwrap_or(i64::MAX);
    let (mut going, mut failed) = (Vec::new(), Vec::new());
    for one in &read.deploys {
        let state = match one.state {
            DeployState::Asking => "Asking its host",
            DeployState::Started => "Starting",
            DeployState::Joined => "Joined",
            DeployState::Failed => "Didn't start",
        };
        let mut line = vec![format!("On {}", one.host)];
        if one.role == DeployRole::Chat {
            line.push(format!("{}'s groups", read.name));
        }
        line.push(ago(now, one.at));
        if one.state == DeployState::Failed && !one.why.is_empty() {
            line.push(one.why.clone());
        }
        let entry = json!({"id": one.id, "name": one.name, "state": state, "line": line.join(" · ")});
        if one.state == DeployState::Failed { failed.push(entry) } else { going.push(entry) }
    }
    scene.add(text("deploys_h", "Started from here", "heading"));
    children.push("deploys_h".to_owned());
    for (list, tone, rows) in [("deploys", "muted", going), ("deploys_failed", "danger", failed)] {
        if rows.is_empty() {
            continue;
        }
        let row_id = format!("{list}_row");
        scene.add(text(&format!("{list}_name"), bound("name"), "body"));
        scene.add(tag(&format!("{list}_state"), bound("state"), tone));
        scene.add(row(&format!("{list}_head"), vec![format!("{list}_name"), format!("{list}_state")]));
        scene.add(text(&format!("{list}_line"), bound("line"), "caption"));
        scene.add(column(&row_id, vec![format!("{list}_head"), format!("{list}_line")]));
        scene.add(template(&format!("{list}_list"), &row_id, &format!("/org/{list}")));
        scene.org.insert(list.into(), json!(rows));
        children.push(format!("{list}_list"));
    }
}

/// The owner and visitors of a place, by name.
fn people_on(grants: Option<&Value>, place: &str, read: &Read) -> (Option<String>, Vec<String>) {
    let Some(grants) = grants else { return (None, Vec::new()) };
    let place = doc::place(place);
    let names = |who: &str| -> String {
        let email = doc::email_of(who).unwrap_or(who);
        read.people.as_ref().and_then(|people| doc::people(people).into_iter().find(|person| person.email == email).map(|person| person.name)).unwrap_or_else(|| email.to_owned())
    };
    let owner = doc::OWNER_BUNDLES.iter().find_map(|bundle| doc::holders(grants, bundle, &place).first().map(|who| names(who)));
    let visitors = doc::holders(grants, "visitor", &place).iter().map(|who| names(who)).collect();
    (owner, visitors)
}

fn claktory_page(host: &mut impl Host, scene: &mut Scene, open: &View, read: &Read, place: &doc::Place) -> String {
    let org = read.name.as_str();
    let scope = doc::place(&place.id);
    let access = &read.access;
    let mut children = Vec::new();
    scene.extend(button("back", "‹ Claktories", "borderless", action("open_claktory", json!({"id": ""}))));
    children.push("back".into());
    scene.add(text("page_title", place.name.as_str(), "heading"));
    children.push("page_title".into());
    let is_org = place.role == "org";
    let people = read.people.as_ref().map(doc::people).unwrap_or_default();
    let name_of = |email: &str| people.iter().find(|person| person.email == email).map(|person| person.name.clone()).unwrap_or_else(|| email.to_owned());

    // People.
    if access.reads(Piece::Grants) {
        let grants = body(host, Topic::Grants, &scope).unwrap_or_else(|| json!({}));
        let writes = access.writes(Piece::Grants);
        let mut group = vec!["page_people_h".to_owned()];
        scene.add(text("page_people_h", "People", "heading"));
        let owner = doc::OWNER_BUNDLES.iter().find_map(|bundle| doc::holders(&grants, bundle, &scope).first().map(|who| (who.clone(), *bundle)));
        let owner_email = owner.as_ref().and_then(|(who, _)| doc::email_of(who)).map(str::to_owned);
        if is_org {
            let admins: Vec<String> = doc::holders(&grants, "admin", &scope).iter().filter_map(|who| doc::email_of(who)).map(&name_of).collect();
            scene.add(text("page_admins", format!("Admins: {}", if admins.is_empty() { "none".into() } else { admins.join(", ") }), "body"));
            group.push("page_admins".into());
        }
        let losing = owner_email.as_deref().map(|old| {
            let old = name_of(old);
            format!("{old} can't use {0} anymore, and {old}'s sign-ins to AI providers there are signed out. Its agents, files and conversations stay.", place.name)
        });
        let mut options = vec![(
            String::new(),
            "No owner".to_owned(),
            losing.clone().map(|body| confirm(format!("Leave {} without an owner?", place.name), body, "Remove owner")),
        )];
        for person in &people {
            let ask = (Some(&person.email) != owner_email.as_ref()).then(|| {
                let body = losing.clone().unwrap_or_else(|| format!("{} can then use {}.", person.name, place.name));
                confirm(format!("Make {} the owner of {}?", person.name, place.name), body, "Make owner")
            });
            options.push((person.email.clone(), person.name.clone(), ask));
        }
        scene.org.insert("owner".into(), json!([owner_email.clone().unwrap_or_default()]));
        if writes {
            scene.add(picker_asking("owner", "Owner", options, "/org/owner", action("owner", json!({"value": bound("/org/owner")}))));
            group.push("owner".into());
        } else {
            scene.add(text("owner", format!("Owner: {}", owner_email.as_deref().map(name_of).unwrap_or_else(|| "No owner".into())), "body"));
            group.push("owner".into());
        }
        if !is_org {
            let can_use = match owner.as_ref().map(|(_, bundle)| *bundle) {
                Some("message_app_only") => "messages",
                _ => "everything",
            };
            scene.org.insert("can_use".into(), json!([can_use]));
            if writes && owner.is_some() {
                scene.add(picker(
                    "can_use",
                    "Can use",
                    vec![("everything".into(), "Everything".into()), ("messages".into(), "Messages only".into())],
                    "/org/can_use",
                    action("can_use", json!({"value": bound("/org/can_use")})),
                ));
                group.push("can_use".into());
            } else if owner.is_some() {
                scene.add(text("can_use", if can_use == "messages" { "Can use: Messages only" } else { "Can use: Everything" }, "body"));
                group.push("can_use".into());
            }
        }

        // Visitors.
        let visitors: Vec<Value> = doc::holders(&grants, "visitor", &scope)
            .iter()
            .filter_map(|who| doc::email_of(who))
            .map(|email| {
                let name = name_of(email);
                json!({"email": email, "name": name, "title": format!("Remove {name} from {}?", place.name), "body": format!("{name} can't use {} anymore.", place.name)})
            })
            .collect();
        scene.org.insert("visitors".into(), json!(visitors));
        if !visitors.is_empty() {
            scene.add(text("visitors_h", "Visitors", "body"));
            group.push("visitors_h".into());
            let mut cells = vec!["visitor_name".to_owned()];
            scene.add(json!({"id": "visitor_name", "component": "Text", "text": bound("name"), "variant": "body", "weight": 1}));
            if writes {
                scene.extend(danger("visitor_remove", "Remove…", confirm(bound("title"), bound("body"), "Remove"), action("visitor", json!({"email": bound("email"), "add": false}))));
                cells.push("visitor_remove".into());
            }
            scene.add(row("visitor_row", cells));
            scene.add(template("visitor_list", "visitor_row", "/org/visitors"));
            group.push("visitor_list".into());
        }
        if writes {
            let candidates: Vec<(String, String)> =
                people.iter().filter(|person| Some(&person.email) != owner_email.as_ref()).map(|person| (person.email.clone(), person.name.clone())).collect();
            if !candidates.is_empty() {
                scene.form.insert("visitor".into(), json!([]));
                scene.add(json!({"id": "visitor_pick", "component": "ChoicePicker", "label": "Add a visitor",
                    "options": candidates.iter().map(|(value, label)| json!({"label": label, "value": value})).collect::<Vec<_>>(),
                    "value": bound("/form/visitor"), "variant": "mutuallyExclusive", "displayStyle": "chips"}));
                scene.extend(button("visitor_add", "Add visitor", "default", action("visitor", json!({"pick": bound("/form/visitor"), "add": true}))));
                group.push("visitor_pick".into());
                group.push("visitor_add".into());
            }
        }
        if !is_org {
            let rows = not_reached(host, read.directory.as_ref(), Topic::Grants, &scope, Some(&place.id));
            not_reached_list(scene, "page_behind", rows, &mut group);
        }
        scene.note(open, "page_people", &mut group);
        card(scene, "page_people", group, &mut children);
    }

    // Settings: pipes, providers, sharing.
    let settings_read = [Piece::Pipes, Piece::Providers, Piece::Usage].iter().any(|piece| access.reads(*piece));
    if settings_read {
        let settings = body(host, Topic::Settings, &scope).unwrap_or_else(|| json!({}));
        if access.reads(Piece::Pipes) {
            let pipes = settings.get("pipes").and_then(Value::as_str).unwrap_or("");
            let mut group = vec!["pipes_h".to_owned()];
            scene.add(text("pipes_h", "Pipes", "heading"));
            scene.org.insert("pipes".into(), json!([pipes]));
            let options = vec![("none".into(), "Off".into()), ("org".into(), format!("Only within {org}")), ("outside".into(), format!("Within {org} and outside"))];
            if access.writes(Piece::Pipes) {
                scene.add(picker("pipes", "", options, "/org/pipes", action("pipes", json!({"value": bound("/org/pipes")}))));
            } else {
                let words = options.iter().find(|(value, _)| value == pipes).map(|(_, label)| label.clone()).unwrap_or_else(|| format!("{org} hasn't set this"));
                scene.add(text("pipes", words, "body"));
            }
            group.push("pipes".into());
            if pipes == "outside" {
                let outside = settings.get("outside").cloned().unwrap_or_else(|| json!({}));
                let entries: Vec<Value> = outside
                    .get("domains")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|domain| json!({"entry": domain, "label": format!("Anyone at {domain}")}))
                    .chain(outside.get("emails").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(|email| json!({"entry": email, "label": email})))
                    .collect();
                scene.org.insert("outside".into(), json!(entries));
                let mut cells = vec!["outside_label".to_owned()];
                scene.add(json!({"id": "outside_label", "component": "Text", "text": bound("label"), "variant": "body", "weight": 1}));
                if access.writes(Piece::Pipes) {
                    scene.extend(button("outside_remove", "Remove", "borderless", action("outside", json!({"remove": bound("entry")}))));
                    cells.push("outside_remove".into());
                }
                scene.add(row("outside_row", cells));
                scene.add(template("outside_list", "outside_row", "/org/outside"));
                group.push("outside_list".into());
                if access.writes(Piece::Pipes) {
                    scene.form.insert("outside".into(), json!(""));
                    scene.add(json!({"id": "outside_field", "component": "TextField", "label": "Add", "value": bound("/form/outside"),
                        "placeholder": "Email or domain, such as acme.com", "weight": 1}));
                    scene.extend(button("outside_add", "Add", "default", action("outside", json!({"add": bound("/form/outside")}))));
                    scene.add(row("outside_add_row", vec!["outside_field".into(), "outside_add".into()]));
                    group.push("outside_add_row".into());
                }
            }
            scene.note(open, "pipes", &mut group);
            card(scene, "pipes_card", group, &mut children);
        }
        if access.reads(Piece::Providers) {
            let providers = settings.get("providers").cloned().unwrap_or_else(|| json!({}));
            let kinds: Vec<String> = providers.get("kinds").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
            let org_email_only = providers.get("org_email_only").and_then(Value::as_bool).unwrap_or(false);
            let mut group = vec!["providers_h".to_owned()];
            scene.add(text("providers_h", "Providers", "heading"));
            let domain = org_domain(read);
            if access.writes(Piece::Providers) {
                let mut checks = serde_json::Map::new();
                for (kind, label) in PROVIDERS {
                    checks.insert((*kind).into(), json!(providers.get("kinds").is_none() || kinds.iter().any(|kept| kept == kind)));
                    let id = format!("provider_{}", kind.replace('-', "_"));
                    scene.add(json!({"id": id, "component": "CheckBox", "label": label, "value": bound(&format!("/org/providers/{kind}")),
                        "action": action("provider", json!({"kind": kind, "value": bound(&format!("/org/providers/{kind}"))}))}));
                    group.push(id);
                }
                checks.insert("org_email_only".into(), json!(org_email_only));
                scene.org.insert("providers".into(), Value::Object(checks));
                scene.add(json!({"id": "provider_only", "component": "CheckBox", "label": format!("Only {domain} accounts"), "value": bound("/org/providers/org_email_only"),
                    "action": action("provider", json!({"kind": "org_email_only", "value": bound("/org/providers/org_email_only")}))}));
                group.push("provider_only".into());
            } else {
                let words = if providers.get("kinds").is_none() {
                    format!("{org} hasn't set this")
                } else {
                    let names: Vec<&str> = PROVIDERS.iter().filter(|(kind, _)| kinds.iter().any(|kept| kept == kind)).map(|(_, label)| *label).collect();
                    let mut words = if names.is_empty() { "None".to_owned() } else { names.join(", ") };
                    if org_email_only {
                        words.push_str(&format!(" · only {domain} accounts"));
                    }
                    words
                };
                scene.add(text("providers", words, "body"));
                group.push("providers".into());
            }
            scene.note(open, "providers", &mut group);
            card(scene, "providers_card", group, &mut children);
        }
        if access.reads(Piece::Usage) {
            let shared = settings.get("up").and_then(Value::as_array).is_some_and(|up| up.iter().any(|kind| kind == "usage"));
            let mut group = vec!["shared_h".to_owned()];
            scene.add(text("shared_h", format!("Shared with {org}"), "heading"));
            scene.org.insert("usage".into(), json!(shared));
            if access.writes(Piece::Usage) {
                scene.add(json!({"id": "usage_check", "component": "CheckBox", "label": "Usage", "value": bound("/org/usage"),
                    "action": action("share_usage", json!({"value": bound("/org/usage")}))}));
            } else {
                scene.add(text("usage_check", if shared { "Usage" } else { "Nothing" }, "body"));
            }
            group.push("usage_check".into());
            scene.note(open, "shared", &mut group);
            card(scene, "shared_card", group, &mut children);
        }
    }

    // Updates.
    if access.reads(Piece::Updates) {
        let update = body(host, Topic::Update, &scope).unwrap_or_else(|| json!({}));
        let allowed = update.get("version").and_then(Value::as_str).map(str::to_owned);
        let mut group = vec!["updates_h".to_owned()];
        scene.add(text("updates_h", "Updates", "heading"));
        scene.add(text("updates_now", match &allowed { Some(version) => format!("Allowed: {version}"), None => format!("{org} hasn't set this") }, "body"));
        group.push("updates_now".into());
        if access.writes(Piece::Updates) {
            let newest = host.release().ok().flatten();
            match newest.filter(|newest| Some(newest) != allowed.as_ref()) {
                Some(newest) => {
                    scene.extend(button("update_to", format!("Update to {newest}"), "primary", action("update", json!({"version": newest}))));
                    group.push("update_to".into());
                }
                None => {
                    scene.form.insert("version".into(), json!(""));
                    scene.add(json!({"id": "update_field", "component": "TextField", "label": "Version", "value": bound("/form/version"), "placeholder": "v0.1.40", "weight": 1}));
                    scene.extend(button("update_to", "Update", "default", action("update", json!({"version": bound("/form/version")}))));
                    scene.add(row("update_row", vec!["update_field".into(), "update_to".into()]));
                    group.push("update_row".into());
                }
            }
        }
        scene.note(open, "updates", &mut group);
        card(scene, "updates_card", group, &mut children);
    }

    scene.add(column("claktories_tab", children));
    "claktories_tab".into()
}

/// The provider kinds a Claktory can be allowed, by the ids this release
/// knows them by.
pub const PROVIDERS: &[(&str, &str)] = &[("anthropic", "Anthropic"), ("openai-codex", "OpenAI"), ("openrouter", "OpenRouter"), ("grok", "Grok")];

/// The organization's own domain, for "Only acme.com accounts": its
/// first admitted domain.
fn org_domain(read: &Read) -> String {
    read.admission
        .as_ref()
        .and_then(|admission| admission.get("domains"))
        .and_then(Value::as_array)
        .and_then(|domains| domains.first())
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}'s", read.name))
}

fn card(scene: &mut Scene, id: &str, group: Vec<String>, children: &mut Vec<String>) {
    let inner = format!("{id}_group");
    scene.add(column(&inner, group));
    scene.add(json!({"id": id, "component": "Card", "child": inner}));
    children.push(id.into());
}

// ---- Devices ----

fn devices_tab(scene: &mut Scene, open: &View, read: &Read) -> String {
    let access = &read.access;
    let mut children = Vec::new();
    if !access.writes(Piece::Devices) {
        read_only(scene, "devices_ro", &mut children);
    }
    let org = read.name.as_str();

    // Waiting.
    if let Some(waiting) = read.waiting.as_ref().filter(|waiting| !waiting.is_empty()) {
        let row_of = |device: &crate::WaitingDevice| {
            let note = match &open.note {
                Some((at, words)) if at == &format!("waiting:{}", device.id) => words.clone(),
                _ => String::new(),
            };
            if device.another_account {
                json!({"id": device.id, "name": format!("Different Google account for {}", device.email),
                    "line": format!("{} · {}", device.name, device.platform),
                    "note": if note.is_empty() { format!("This isn't the Google account {} joined with, so this device can't be let in.", device.email) } else { note }})
            } else {
                json!({"id": device.id, "name": device.name, "line": format!("{} · {}", device.email, device.platform), "note": note})
            }
        };
        let (others, theirs): (Vec<_>, Vec<_>) = waiting.iter().partition(|device| device.another_account);
        scene.org.insert("waiting".into(), json!(theirs.iter().map(|device| row_of(device)).collect::<Vec<_>>()));
        scene.org.insert("waiting_other".into(), json!(others.iter().map(|device| row_of(device)).collect::<Vec<_>>()));
        scene.add(text("waiting_h", format!("Waiting · {}", waiting.len()), "heading"));
        scene.add(text("w_name", bound("name"), "body"));
        scene.add(text("w_line", bound("line"), "caption"));
        scene.add(text("w_note", bound("note"), "caption"));
        scene.add(json!({"id": "w_who", "component": "Column", "weight": 1, "children": ["w_name", "w_line", "w_note"]}));
        let mut cells = vec!["w_who".to_owned()];
        if access.writes(Piece::Devices) {
            scene.extend(button("w_no", "Don't allow", "borderless", action("decide", json!({"id": bound("id"), "allow": false}))));
            scene.extend(button("w_yes", "Allow", "primary", action("decide", json!({"id": bound("id"), "allow": true}))));
            cells.push("w_no".into());
            cells.push("w_yes".into());
        }
        scene.add(row("w_row", cells));
        scene.add(template("w_list", "w_row", "/org/waiting"));
        let mut group = vec!["waiting_h".to_owned(), "w_list".to_owned()];
        if !others.is_empty() {
            // Another Google account: only turned away, never let in.
            let mut cells = vec!["w_who".to_owned()];
            if access.writes(Piece::Devices) {
                cells.push("w_no".into());
            }
            scene.add(row("wo_row", cells));
            scene.add(template("wo_list", "wo_row", "/org/waiting_other"));
            group.push("wo_list".into());
        }
        card(scene, "waiting", group, &mut children);
    }

    // Rules.
    if let Some(admission) = &read.admission {
        let devices = admission.get("devices").cloned().unwrap_or_else(|| json!({}));
        let per_person = devices.get("per_person").and_then(Value::as_u64);
        let approval = devices.get("approval").and_then(Value::as_str).unwrap_or("");
        let mut group = vec!["rules_h".to_owned()];
        scene.add(text("rules_h", "Rules", "heading"));
        let approvals = vec![("always".to_owned(), "Always".to_owned()), ("after_first".into(), "After someone's first".into()), ("never".into(), "Never".into())];
        if access.writes(Piece::Admission) {
            scene.org.insert("per_person".into(), json!([per_person.map(|count| count.to_string()).unwrap_or_default()]));
            scene.org.insert("approval".into(), json!([approval]));
            scene.add(picker(
                "per_person",
                "Devices per person",
                doc::PER_PERSON.iter().map(|count| (count.to_string(), count.to_string())).collect(),
                "/org/per_person",
                action("per_person", json!({"value": bound("/org/per_person")})),
            ));
            scene.add(picker("approval", "An admin allows new devices", approvals, "/org/approval", action("approval", json!({"value": bound("/org/approval")}))));
        } else {
            scene.add(text("per_person", format!("Devices per person: {}", per_person.map(|count| count.to_string()).unwrap_or_else(|| format!("{org} hasn't set this"))), "body"));
            let words = approvals.iter().find(|(value, _)| value == approval).map(|(_, label)| label.clone()).unwrap_or_else(|| format!("{org} hasn't set this"));
            scene.add(text("approval", format!("An admin allows new devices: {words}"), "body"));
        }
        group.push("per_person".into());
        group.push("approval".into());
        scene.note(open, "rules", &mut group);
        card(scene, "rules", group, &mut children);
    }

    // Every device, by person.
    if let Some(people_doc) = &read.people {
        let revoked = doc::revoked(people_doc);
        let people = doc::people(people_doc);
        let mut count = 0;
        let groups: Vec<Value> = people
            .iter()
            .filter_map(|person| {
                let devices: Vec<Value> = person
                    .devices
                    .iter()
                    .filter(|device| !revoked.contains(&device.key))
                    .map(|device| {
                        json!({"key": device.key, "name": device.name, "title": format!("Remove {}'s {}?", person.name, device.name),
                            "body": format!("It's signed out of {org} right away. {0} can sign in on it again later if {org} still lets {0} in.", person.name)})
                    })
                    .collect();
                count += devices.len();
                (!devices.is_empty()).then(|| json!({"name": person.name, "devices": devices}))
            })
            .collect();
        scene.org.insert("devices".into(), json!(groups));
        let mut group = vec!["all_h".to_owned()];
        scene.add(text("all_h", format!("All devices · {count}"), "heading"));
        scene.add(text("d_person", bound("name"), "heading"));
        let mut cells = vec!["d_name".to_owned()];
        scene.add(json!({"id": "d_name", "component": "Text", "text": bound("name"), "variant": "body", "weight": 1}));
        if access.writes(Piece::People) {
            scene.add(json!({"id": "d_menu", "component": "Button", "child": "d_menu_t", "variant": "borderless",
                "menu": {"options": [{"label": "Remove…", "danger": true, "confirm": confirm(bound("title"), bound("body"), "Remove"),
                    "action": action("revoke_device", json!({"key": bound("key")}))}]}}));
            scene.add(json!({"id": "d_menu_t", "component": "Icon", "name": "ellipsis"}));
            cells.push("d_menu".into());
        }
        scene.add(row("d_row", cells));
        scene.add(template("d_rows", "d_row", "devices"));
        scene.add(column("d_group", vec!["d_person".into(), "d_rows".into()]));
        scene.add(json!({"id": "d_groups", "component": "Column", "children": {"componentId": "d_group", "path": "/org/devices"}}));
        group.push("d_groups".into());
        scene.note(open, "devices", &mut group);
        card(scene, "all_devices", group, &mut children);
    }
    scene.add(column("devices_tab", children));
    "devices_tab".into()
}

// ---- Usage ----

fn usage_tab(scene: &mut Scene, read: &Read) -> String {
    scene.add(json!({"id": "usage_tab", "component": "EmptyState", "title": "No usage yet",
        "body": format!("A Claktory's usage shows here once Usage is on under Shared with {}, on its page.", read.name), "icon": "chart-column"}));
    "usage_tab".into()
}

// ---- Actions ----

/// The words a failed change leaves under its control.
pub fn failed(error: &Failure, org: &str) -> String {
    match error {
        Failure::Edit(why) => why.clone(),
        Failure::Org(OrgError::Invalid(why)) => why.clone(),
        Failure::Org(OrgError::NotGranted(_) | OrgError::NoDriver) => "You don't have permission to change this.".into(),
        Failure::Org(OrgError::Locked) => format!("{org}'s Claktory is locked. Unlock its secrets to make changes."),
        Failure::Org(OrgError::NotHere) => "This isn't the org Claktory.".into(),
        Failure::Org(OrgError::Stale(_) | OrgError::Failed(_)) => "Couldn't save. Try again.".into(),
    }
}

/// The one value a picker sent: its first.
fn picked(context: &Value, key: &str) -> Option<String> {
    match context.get(key) {
        Some(Value::Array(values)) => values.first().and_then(Value::as_str).map(str::to_owned),
        Some(Value::String(value)) => Some(value.clone()),
        _ => None,
    }
}

/// Something the person did in `open`.
pub fn act(host: &mut impl Host, open: &mut View, name: &str, context: &Value) {
    let Some(membership) = host.membership().filter(|membership| membership.role == Role::Org) else { return };
    open.note = None;
    let by = host.driver().unwrap_or_default();
    let now = host.now();
    let signed = Signed { by: &by, at: now };
    let org_place = edit::org_place(&membership);
    let page = open.page.clone().unwrap_or_default();
    let page_scope = doc::place(&page);
    let text = |key: &str| context.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_owned();

    let (group, result): (&str, Result<(), Failure>) = match name {
        "open_claktory" => {
            let id = text("id");
            open.page = (!id.is_empty()).then_some(id);
            open.tab = Tab::Claktories;
            return;
        }
        "add_claktory" => {
            let key = text("key");
            let role = if context.get("chat").and_then(Value::as_bool) == Some(true) { "chat" } else { "member" };
            let mut result = edit::change(host, Topic::Directory, "*", |body| doc::add_place(body, &key, &text("name"), role, &membership.here));
            // Listing the chat Claktory gives the admins `visitor` there
            // in the same action: its grants document, built afresh.
            if role == "chat"
                && let Ok(listed) = &result
                && let Some(chat) = crate::chat::place_in(&listed.body)
            {
                result = edit::change(host, Topic::Grants, &chat, |body| Ok(body.clone()));
            }
            if result.is_ok() {
                open.page = doc::endpoint(&key).ok();
                open.tab = Tab::Claktories;
            }
            ("add", result.map(drop))
        }
        "deploy_claktory" => {
            let role = if context.get("chat").and_then(Value::as_bool) == Some(true) { DeployRole::Chat } else { DeployRole::Member };
            let size = picked(context, "size").unwrap_or_else(|| "standard".to_owned());
            open.tab = Tab::Claktories;
            ("deploy", host.deploy(&text("name"), &size, &text("host"), role).map(drop).map_err(Failure::Org))
        }
        "edit_person" => {
            let email = text("email");
            open.editing_person = (!email.is_empty()).then_some(email);
            open.tab = Tab::People;
            return;
        }
        "person_hold" => {
            let email = text("email");
            let piece = PIECES.into_iter().find(|piece| piece.name() == text("piece"));
            let hold = picked(context, "value").as_deref().and_then(Hold::parse);
            let result = match (piece, hold) {
                (Some(piece), Some(hold)) => set_person_hold(host, &membership, &email, piece, hold, &signed),
                _ => Err(Failure::Edit("That isn't one of the organization's pieces.".into())),
            };
            ("people", result)
        }
        "edit_agent" => {
            let id = text("agent");
            open.editing = (!id.is_empty()).then_some(id);
            open.tab = Tab::People;
            return;
        }
        "admit" => ("join", edit::change(host, Topic::Admission, &org_place, |body| doc::admit(body, &text("entry"))).map(drop)),
        "stop_admitting" => ("join", edit::change(host, Topic::Admission, &org_place, |body| Ok(doc::stop_admitting(body, &text("entry")))).map(drop)),
        "admin" => {
            let who = doc::person(&text("email"), &membership.org);
            let Ok(who) = who else { return };
            let admin = context.get("admin").and_then(Value::as_bool) == Some(true);
            let gives = Gives::Bundle("admin".into());
            let result = edit::change(host, Topic::Grants, &org_place, |body| {
                Ok(if admin { doc::grant(body, &who, &gives, &org_place, &signed) } else { doc::ungrant(body, &who, &gives, &org_place) })
            });
            ("people", result.map(drop))
        }
        "remove_person" => {
            let email = text("email");
            // An admin stops being one first, so the organization never
            // keeps an admin who can't get in.
            let Ok(who) = doc::person(&email, &membership.org) else { return };
            let gives = Gives::Bundle("admin".into());
            let unadmin = edit::change(host, Topic::Grants, &org_place, |body| Ok(doc::ungrant(body, &who, &gives, &org_place)));
            let result = match unadmin {
                Ok(_) | Err(Failure::Org(OrgError::NotGranted(_))) => edit::change(host, Topic::People, "*", |body| doc::remove_person(body, &email, now)).map(drop),
                Err(error) => Err(error),
            };
            ("people", result)
        }
        "restore_person" => ("removed", edit::change(host, Topic::People, "*", |body| doc::restore_person(body, &text("email"))).map(drop)),
        "revoke_device" => ("devices", edit::change(host, Topic::People, "*", |body| doc::revoke_device(body, &text("key"))).map(drop)),
        "decide" => {
            let id = text("id");
            let allow = context.get("allow").and_then(Value::as_bool) == Some(true);
            match host.decide_device(&id, allow) {
                Ok(()) => ("", Ok(())),
                Err(error) => {
                    let words = match &error {
                        OrgError::Invalid(why) => why.clone(),
                        other => failed(&Failure::Org(other.clone()), &org_name(host)),
                    };
                    open.note = Some((format!("waiting:{id}"), words));
                    open.locked = error == OrgError::Locked;
                    return;
                }
            }
        }
        "per_person" => {
            let count = picked(context, "value").and_then(|count| count.parse().ok());
            ("rules", edit::change(host, Topic::Admission, &org_place, |body| doc::device_rule(body, count, None)).map(drop))
        }
        "approval" => {
            let approval = picked(context, "value").unwrap_or_default();
            ("rules", edit::change(host, Topic::Admission, &org_place, |body| doc::device_rule(body, None, Some(&approval))).map(drop))
        }
        "hold" => {
            let agent = text("agent");
            let Some(group) = context.get("group").and_then(Value::as_u64).map(|group| group as usize).filter(|group| *group < AGENT_GROUPS.len()) else { return };
            let Some(hold) = picked(context, "value").as_deref().and_then(Hold::parse) else { return };
            ("agents", set_group(host, &membership, &agent, group, hold, &signed))
        }
        "owner" => {
            let email = picked(context, "value").filter(|email| !email.is_empty());
            ("page_people", set_owner(host, &membership, &page, email.as_deref(), None, &signed))
        }
        "can_use" => {
            let bundle = if picked(context, "value").as_deref() == Some("messages") { "message_app_only" } else { "owner" };
            ("page_people", set_owner(host, &membership, &page, None, Some(bundle), &signed))
        }
        "visitor" => {
            let add = context.get("add").and_then(Value::as_bool) == Some(true);
            let email = if add { picked(context, "pick").unwrap_or_default() } else { text("email") };
            if email.is_empty() {
                return;
            }
            let Ok(who) = doc::person(&email, &membership.org) else { return };
            let gives = Gives::Bundle("visitor".into());
            let result = edit::change(host, Topic::Grants, &page_scope, |body| {
                Ok(if add { doc::grant(body, &who, &gives, &page_scope, &signed) } else { doc::ungrant(body, &who, &gives, &page_scope) })
            });
            ("page_people", result.map(drop))
        }
        "pipes" => {
            let pipes = picked(context, "value").unwrap_or_default();
            ("pipes", edit::change(host, Topic::Settings, &page_scope, |body| doc::set_setting(body, "pipes", json!(pipes))).map(drop))
        }
        "outside" => {
            let add = text("add");
            let remove = text("remove");
            let result = edit::change(host, Topic::Settings, &page_scope, |body| {
                let outside = body.get("outside").cloned().unwrap_or_else(|| json!({"emails": [], "domains": []}));
                let next = if !add.is_empty() { doc::admit(&outside, &add)? } else { doc::stop_admitting(&outside, &remove) };
                doc::set_setting(body, "outside", next)
            });
            ("pipes", result.map(drop))
        }
        "provider" => {
            let kind = text("kind");
            let on = context.get("value").and_then(Value::as_bool) == Some(true);
            let result = edit::change(host, Topic::Settings, &page_scope, |body| {
                let mut providers = body.get("providers").and_then(Value::as_object).cloned().unwrap_or_default();
                if kind == "org_email_only" {
                    providers.insert("org_email_only".into(), json!(on));
                } else {
                    let mut kinds: Vec<String> = match providers.get("kinds").and_then(Value::as_array) {
                        Some(kinds) => kinds.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
                        None => PROVIDERS.iter().map(|(kind, _)| (*kind).to_owned()).collect(),
                    };
                    kinds.retain(|kept| kept != &kind);
                    if on {
                        kinds.push(kind.clone());
                    }
                    providers.insert("kinds".into(), json!(kinds));
                }
                doc::set_setting(body, "providers", Value::Object(providers))
            });
            ("providers", result.map(drop))
        }
        "share_usage" => {
            let on = context.get("value").and_then(Value::as_bool) == Some(true);
            ("shared", edit::change(host, Topic::Settings, &page_scope, |body| doc::set_setting(body, "up", if on { json!(["usage"]) } else { json!([]) })).map(drop))
        }
        "update" => {
            let version = text("version");
            if version.is_empty() {
                return;
            }
            let result = edit::change(host, Topic::Update, &page_scope, |body| {
                let mut next = body.as_object().cloned().unwrap_or_default();
                next.insert("version".into(), json!(version));
                next.insert("not_before".into(), json!(now));
                Ok(Value::Object(next))
            });
            ("updates", result.map(drop))
        }
        _ => {
            host.log(Level::Debug, &format!("No action \"{name}\"."));
            return;
        }
    };
    match result {
        Ok(()) => open.locked = false,
        Err(error) => {
            open.locked = error == Failure::Org(OrgError::Locked);
            let org = org_name(host);
            open.note = Some((group.to_owned(), failed(&error, &org)));
            open.resend = true;
        }
    }
}

/// Whether going from `held` to `hold` gives more.
fn wider(held: Hold, hold: Hold) -> bool {
    matches!((held, hold), (Hold::Off, Hold::Read | Hold::Change) | (Hold::Read, Hold::Change))
}

/// Sets what the person with `email` holds of `piece` by name.
fn set_person_hold(host: &mut impl Host, membership: &Membership, email: &str, piece: Piece, hold: Hold, signed: &Signed) -> Result<(), Failure> {
    let people = edit::read(host, Topic::People, "*").map_err(Failure::Org)?;
    if !doc::people(&people.body).iter().any(|person| person.email == email) {
        return Err(Failure::Edit(format!("No one in the organization has the email {email}.")));
    }
    let who = doc::person(email, &membership.org).map_err(Failure::Edit)?;
    let place = edit::org_place(membership);
    edit::change(host, Topic::Grants, &place, |body| Ok(doc::set_hold(body, &who, piece, hold, &place, signed))).map(drop)
}

/// Sets every piece of an agents' group to `hold`, in one publish.
fn set_group(host: &mut impl Host, membership: &Membership, agent: &str, group: usize, hold: Hold, signed: &Signed) -> Result<(), Failure> {
    if !host.agents().map_err(Failure::Org)?.iter().any(|known| known.id == agent) {
        return Err(Failure::Edit(format!("There's no agent \"{agent}\" here.")));
    }
    let who = doc::agent(agent, &membership.here);
    let place = edit::org_place(membership);
    let pieces = AGENT_GROUPS[group].1;
    edit::change(host, Topic::Grants, &place, |body| Ok(pieces.iter().fold(body.clone(), |next, piece| doc::set_hold(&next, &who, *piece, hold, &place, signed))))
        .map(drop)
}

fn org_name(host: &mut impl Host) -> String {
    host.read(Topic::Directory.name(), "*")
        .ok()
        .flatten()
        .and_then(|directory| directory.body.get("name").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| "The organization".into())
}

/// Makes `email` the owner of `place` (None: no one), or changes what the
/// owner may use (`bundle`), keeping the other as it is.
fn set_owner(host: &mut impl Host, membership: &Membership, place: &str, email: Option<&str>, bundle: Option<&str>, signed: &Signed) -> Result<(), Failure> {
    let scope = doc::place(place);
    let org = membership.org.clone();
    edit::change(host, Topic::Grants, &scope, |body| {
        let current = doc::OWNER_BUNDLES.iter().find_map(|kept| doc::holders(body, kept, &scope).into_iter().next().map(|who| (who, *kept)));
        let (who, kept_bundle) = match (bundle, &current) {
            (Some(_), Some((who, kept))) => (Some(who.clone()), *kept),
            (Some(_), None) => return Err("It has no owner yet.".into()),
            (None, current) => (email.map(|email| doc::person(email, &org)).transpose()?, current.as_ref().map(|(_, kept)| *kept).unwrap_or("owner")),
        };
        doc::set_owner(body, who.as_deref(), bundle.unwrap_or(kept_bundle), &scope, signed)
    })
    .map(drop)
}
