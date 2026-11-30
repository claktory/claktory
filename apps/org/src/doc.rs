//! The organization's documents as the app changes them. Each change takes
//! a body and gives the next one, keeping every field it doesn't touch, so
//! a field a newer Claktory added survives an older app's edit. factoryd
//! checks the result against the topic's rules before it signs.

use serde_json::{Map, Value, json};

/// How a person or agent is named in grants.
/// A person's principal, for an email address only: anything else could
/// name someone it doesn't mean.
pub fn person(email: &str, org: &str) -> Result<String, String> {
    if !is_email(email) {
        return Err(format!("\"{email}\" isn't an email address."));
    }
    Ok(format!("person:{email}@org.{org}"))
}

pub fn agent(id: &str, here: &str) -> String {
    format!("agent:{id}@claktory.{here}")
}

pub fn place(endpoint: &str) -> String {
    format!("claktory:{endpoint}")
}

/// The email a person principal names, if it is one.
pub fn email_of(principal: &str) -> Option<&str> {
    let rest = principal.strip_prefix("person:")?;
    let (email, _) = rest.rsplit_once('@')?;
    Some(email)
}

/// The agent id an agent principal names, if it is one.
pub fn agent_of(principal: &str) -> Option<&str> {
    let rest = principal.strip_prefix("agent:")?;
    let (id, _) = rest.rsplit_once('@')?;
    Some(id)
}

fn object(body: &Value) -> Map<String, Value> {
    body.as_object().cloned().unwrap_or_default()
}

fn list<'a>(body: &'a Value, key: &str) -> &'a [Value] {
    body.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn strings(body: &Value, key: &str) -> Vec<String> {
    list(body, key).iter().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// Whether `text` reads as an email address.
pub fn is_email(text: &str) -> bool {
    let Some((name, domain)) = text.split_once('@') else { return false };
    !name.is_empty() && !name.contains(|c: char| c.is_whitespace() || c.is_control() || c == ':') && is_domain(domain)
}

/// Whether `text` reads as a domain name: acme.com.
pub fn is_domain(text: &str) -> bool {
    let labels: Vec<&str> = text.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
}

// ---- admission ----

/// Lets in `entry`: an email or a domain, in lower case.
pub fn admit(body: &Value, entry: &str) -> Result<Value, String> {
    let entry = entry.trim().trim_start_matches('@').to_lowercase();
    let key = if is_email(&entry) {
        "emails"
    } else if is_domain(&entry) {
        "domains"
    } else {
        return Err(format!("\"{entry}\" isn't an email address or a domain."));
    };
    let mut next = object(body);
    let mut entries = strings(body, key);
    if !entries.contains(&entry) {
        entries.push(entry);
    }
    next.insert(key.into(), json!(entries));
    Ok(Value::Object(next))
}

/// Stops letting in `entry`.
pub fn stop_admitting(body: &Value, entry: &str) -> Value {
    let mut next = object(body);
    for key in ["emails", "domains"] {
        let entries: Vec<String> = strings(body, key).into_iter().filter(|kept| kept != entry).collect();
        if body.get(key).is_some() {
            next.insert(key.into(), json!(entries));
        }
    }
    Value::Object(next)
}

pub const APPROVALS: [&str; 3] = ["always", "after_first", "never"];
pub const PER_PERSON: [u64; 5] = [1, 2, 3, 5, 10];

/// Sets a person's device limit, or when new devices need an admin.
pub fn device_rule(body: &Value, per_person: Option<u64>, approval: Option<&str>) -> Result<Value, String> {
    let mut next = object(body);
    let mut devices = body.get("devices").and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(count) = per_person {
        if !(1..=100).contains(&count) {
            return Err("A person can have from 1 to 100 devices.".into());
        }
        devices.insert("per_person".into(), json!(count));
    }
    if let Some(approval) = approval {
        if !APPROVALS.contains(&approval) {
            return Err(format!("Approval is one of {}.", APPROVALS.join(", ")));
        }
        devices.insert("approval".into(), json!(approval));
    }
    next.insert("devices".into(), Value::Object(devices));
    Ok(Value::Object(next))
}

// ---- people ----

/// A person as `people` lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub email: String,
    pub name: String,
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub key: String,
    pub name: String,
}

pub fn people(body: &Value) -> Vec<Person> {
    list(body, "people")
        .iter()
        .filter_map(|person| {
            let email = person.get("email")?.as_str()?.to_owned();
            let name = person.get("name").and_then(Value::as_str).filter(|name| !name.is_empty()).unwrap_or(&email).to_owned();
            let devices = list(person, "devices")
                .iter()
                .filter_map(|device| {
                    let key = device.get("key")?.as_str()?.to_owned();
                    let name = device.get("name").and_then(Value::as_str).unwrap_or("A device").to_owned();
                    Some(Device { key, name })
                })
                .collect();
            Some(Person { email, name, devices })
        })
        .collect()
}

pub fn revoked(body: &Value) -> Vec<String> {
    strings(body, "revoked_devices")
}

/// The people removed, who can't come back until restored.
pub fn removed(body: &Value) -> Vec<String> {
    list(body, "removed").iter().filter_map(|entry| entry.get("email").and_then(Value::as_str)).map(str::to_owned).collect()
}

/// Removes `email` from the organization: off the list, onto the removed
/// one, and every device of theirs revoked.
pub fn remove_person(body: &Value, email: &str, now: u64) -> Result<Value, String> {
    let all = list(body, "people");
    let Some(gone) = all.iter().find(|person| person.get("email").and_then(Value::as_str) == Some(email)) else {
        return Err(format!("{email} isn't in the organization."));
    };
    let mut revoked = revoked(body);
    for device in list(gone, "devices") {
        if let Some(key) = device.get("key").and_then(Value::as_str)
            && !revoked.iter().any(|kept| kept == key)
        {
            revoked.push(key.to_owned());
        }
    }
    let kept: Vec<Value> = all.iter().filter(|person| person.get("email").and_then(Value::as_str) != Some(email)).cloned().collect();
    let mut removed: Vec<Value> = list(body, "removed").to_vec();
    if !removed.iter().any(|entry| entry.get("email").and_then(Value::as_str) == Some(email)) {
        removed.push(json!({"email": email, "at": now}));
    }
    let mut next = object(body);
    next.insert("people".into(), json!(kept));
    next.insert("revoked_devices".into(), json!(revoked));
    next.insert("removed".into(), json!(removed));
    Ok(Value::Object(next))
}

/// Lets a removed person sign in again. Their old devices stay revoked.
pub fn restore_person(body: &Value, email: &str) -> Result<Value, String> {
    let removed = list(body, "removed");
    if !removed.iter().any(|entry| entry.get("email").and_then(Value::as_str) == Some(email)) {
        return Err(format!("{email} isn't removed."));
    }
    let kept: Vec<Value> = removed.iter().filter(|entry| entry.get("email").and_then(Value::as_str) != Some(email)).cloned().collect();
    let mut next = object(body);
    next.insert("removed".into(), json!(kept));
    Ok(Value::Object(next))
}

/// Signs one device out of the organization.
pub fn revoke_device(body: &Value, key: &str) -> Result<Value, String> {
    let held = list(body, "people").iter().any(|person| list(person, "devices").iter().any(|device| device.get("key").and_then(Value::as_str) == Some(key)));
    if !held {
        return Err("No one in the organization has that device.".into());
    }
    let mut revoked = revoked(body);
    if revoked.iter().any(|kept| kept == key) {
        return Ok(body.clone());
    }
    revoked.push(key.to_owned());
    let mut next = object(body);
    next.insert("revoked_devices".into(), json!(revoked));
    Ok(Value::Object(next))
}

// ---- grants ----

/// What a grant record gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gives {
    Bundle(String),
    Permission(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub who: String,
    pub gives: Gives,
    pub place: String,
}

pub fn grants(body: &Value) -> Vec<Grant> {
    list(body, "grants")
        .iter()
        .filter_map(|record| {
            let who = record.get("who")?.as_str()?.to_owned();
            let place = record.get("place")?.as_str()?.to_owned();
            let gives = match (record.get("bundle").and_then(Value::as_str), record.get("permission").and_then(Value::as_str)) {
                (Some(bundle), None) => Gives::Bundle(bundle.to_owned()),
                (None, Some(permission)) => Gives::Permission(permission.to_owned()),
                _ => return None,
            };
            Some(Grant { who, gives, place })
        })
        .collect()
}

/// Who holds `bundle` on `place`.
pub fn holders(body: &Value, bundle: &str, place: &str) -> Vec<String> {
    grants(body).into_iter().filter(|grant| grant.place == place && grant.gives == Gives::Bundle(bundle.into())).map(|grant| grant.who).collect()
}

/// Who signs a change and when, as the records say.
#[derive(Debug, Clone)]
pub struct Signed<'a> {
    pub by: &'a str,
    pub at: u64,
}

fn record(who: &str, gives: &Gives, place: &str, signed: &Signed) -> Value {
    let mut record = json!({"who": who, "place": place, "by": signed.by, "at": signed.at});
    match gives {
        Gives::Bundle(bundle) => record["bundle"] = json!(bundle),
        Gives::Permission(permission) => record["permission"] = json!(permission),
    }
    record
}

fn matches(record: &Value, who: &str, gives: &Gives, place: &str) -> bool {
    let wanted = match gives {
        Gives::Bundle(bundle) => ("bundle", bundle),
        Gives::Permission(permission) => ("permission", permission),
    };
    record.get("who").and_then(Value::as_str) == Some(who)
        && record.get("place").and_then(Value::as_str) == Some(place)
        && record.get(wanted.0).and_then(Value::as_str) == Some(wanted.1.as_str())
}

fn with_grants(body: &Value, records: Vec<Value>) -> Value {
    let mut next = object(body);
    next.insert("grants".into(), json!(records));
    Value::Object(next)
}

/// Gives `who` what `gives` names on `place`, once.
pub fn grant(body: &Value, who: &str, gives: &Gives, place: &str, signed: &Signed) -> Value {
    let mut records = list(body, "grants").to_vec();
    if !records.iter().any(|kept| matches(kept, who, gives, place)) {
        records.push(record(who, gives, place, signed));
    }
    with_grants(body, records)
}

/// Takes it back.
pub fn ungrant(body: &Value, who: &str, gives: &Gives, place: &str) -> Value {
    let records = list(body, "grants").iter().filter(|kept| !matches(kept, who, gives, place)).cloned().collect();
    with_grants(body, records)
}

/// What a Claktory's owner may use there.
pub const OWNER_BUNDLES: [&str; 2] = ["owner", "message_app_only"];

/// Makes `who` the owner of `place` with `bundle` (owner or
/// message_app_only), or leaves it without one (None); a Claktory has one
/// owner at most.
pub fn set_owner(body: &Value, who: Option<&str>, bundle: &str, place: &str, signed: &Signed) -> Result<Value, String> {
    if !OWNER_BUNDLES.contains(&bundle) {
        return Err(format!("An owner holds one of {}.", OWNER_BUNDLES.join(", ")));
    }
    let records: Vec<Value> = list(body, "grants")
        .iter()
        .filter(|kept| {
            let owner = OWNER_BUNDLES.iter().any(|owner| matches(kept, kept.get("who").and_then(Value::as_str).unwrap_or_default(), &Gives::Bundle((*owner).into()), place));
            !owner
        })
        .cloned()
        .collect();
    let next = with_grants(body, records);
    Ok(match who {
        Some(who) => grant(&next, who, &Gives::Bundle(bundle.into()), place, signed),
        None => next,
    })
}

/// How much of a piece an agent holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Off,
    Read,
    Change,
}

impl Hold {
    pub fn name(self) -> &'static str {
        match self {
            Hold::Off => "off",
            Hold::Read => "read",
            Hold::Change => "change",
        }
    }

    pub fn parse(name: &str) -> Option<Hold> {
        [Hold::Off, Hold::Read, Hold::Change].into_iter().find(|hold| hold.name() == name)
    }
}

/// What `who` holds of `piece` on `place`, the org Claktory's.
pub fn holds(body: &Value, who: &str, piece: crate::topics::Piece, place: &str) -> Hold {
    use crate::topics::Access;
    let has = |access| grants(body).iter().any(|grant| grant.who == who && grant.place == place && grant.gives == Gives::Permission(piece.permission(access)));
    if has(Access::Write) {
        Hold::Change
    } else if has(Access::Read) {
        Hold::Read
    } else {
        Hold::Off
    }
}

/// Sets what `who` holds of `piece` on `place`, the org Claktory's:
/// Change is read and write.
pub fn set_hold(body: &Value, who: &str, piece: crate::topics::Piece, hold: Hold, place: &str, signed: &Signed) -> Value {
    use crate::topics::Access;
    let read = Gives::Permission(piece.permission(Access::Read));
    let write = Gives::Permission(piece.permission(Access::Write));
    let mut next = ungrant(&ungrant(body, who, &read, place), who, &write, place);
    if hold != Hold::Off {
        next = grant(&next, who, &read, place, signed);
    }
    if hold == Hold::Change {
        next = grant(&next, who, &write, place, signed);
    }
    next
}

// ---- settings ----

pub const PIPES: [&str; 3] = ["none", "org", "outside"];

/// Sets one field of a place's settings, or takes it out (null): a field
/// left out means today's behaviour.
pub fn set_setting(body: &Value, field: &str, value: Value) -> Result<Value, String> {
    if crate::topics::settings_piece(field).is_none() {
        return Err(format!("Settings have no field \"{field}\"."));
    }
    if field == "pipes" && !value.as_str().is_some_and(|pipes| PIPES.contains(&pipes)) && !value.is_null() {
        return Err(format!("Pipes is one of {}.", PIPES.join(", ")));
    }
    let mut next = object(body);
    if value.is_null() {
        next.remove(field);
    } else {
        next.insert(field.into(), value);
    }
    Ok(Value::Object(next))
}

// ---- directory ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub id: String,
    pub name: String,
    pub role: String,
    pub archived: bool,
}

pub fn places(body: &Value) -> Vec<Place> {
    list(body, "places")
        .iter()
        .filter_map(|place| {
            let id = place.get("id")?.as_str()?.to_owned();
            let name = place.get("name").and_then(Value::as_str).filter(|name| !name.is_empty()).map(str::to_owned).unwrap_or_else(|| id.chars().take(8).collect());
            let role = place.get("role").and_then(Value::as_str).unwrap_or("member").to_owned();
            let archived = place.get("archived").and_then(Value::as_bool).unwrap_or(false);
            Some(Place { id, name, role, archived })
        })
        .collect()
}

/// A Claktory's endpoint key as the directory lists it: 64 characters,
/// 0-9 and a-f (any case given, kept lowercase).
pub fn endpoint(text: &str) -> Result<String, String> {
    let key = text.trim().to_lowercase();
    if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("A key is 64 characters: digits 0–9 and letters a–f.".into());
    }
    Ok(key)
}

/// The roles a Claktory can be added with: a member's, or the
/// organization's chat Claktory, which hosts its rooms.
pub const ADDED_ROLES: [&str; 2] = ["member", "chat"];

/// `directory` with one more Claktory, `name`, whose endpoint key is `key`,
/// in `role` (member or chat); never the organization's own (`here`), nor
/// one listed already, by key or by name, nor a second chat Claktory.
pub fn add_place(body: &Value, key: &str, name: &str, role: &str, here: &str) -> Result<Value, String> {
    if !ADDED_ROLES.contains(&role) {
        return Err(format!("A Claktory is added as one of {}.", ADDED_ROLES.join(", ")));
    }
    let key = endpoint(key)?;
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    if name.chars().count() > 64 {
        return Err("Names can be up to 64 characters.".into());
    }
    if key == here.to_lowercase() {
        return Err("That's the organization's own Claktory. It's listed already.".into());
    }
    let places = places(body);
    if let Some(listed) = places.iter().find(|place| place.id.to_lowercase() == key) {
        return Err(format!("That Claktory is listed already, as {}.", listed.name));
    }
    if places.iter().any(|place| place.name.to_lowercase() == name.to_lowercase()) {
        return Err(format!("A Claktory called {name} is listed already."));
    }
    if role == "chat"
        && let Some(chat) = places.iter().find(|place| place.role == "chat" && !place.archived)
    {
        let org = body.get("name").and_then(Value::as_str).filter(|name| !name.trim().is_empty()).unwrap_or("The organization");
        return Err(format!("{org}'s groups already run on {}.", chat.name));
    }
    let mut next = object(body);
    let mut listed = list(body, "places").to_vec();
    listed.push(json!({"id": key, "name": name, "role": role, "addresses": [], "archived": false}));
    next.insert("places".into(), Value::Array(listed));
    Ok(Value::Object(next))
}
