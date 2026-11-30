//! Grants: who may do what, where. A request is allowed only when its
//! channel allows it (`crate::authority::class`) and a grant does: the one
//! asking holds a grant whose permissions include the request's
//! (`permission_of`), on its place or a place above it.
//!
//! A personal Claktory has one grant, implicit: its owner holds `all` on
//! it, and its paired devices are the owner's, so every request a person
//! sends is allowed exactly as before grants. An organization's Claktory
//! takes its grants from the organization's signed documents. What a
//! connection is sent is built from its grants too (`workspace`).
//!
//! On a Claktory in no organization, off unless `org.enabled` in
//! config.json: then nothing here is asked.

mod messages;
mod workspace;

use claktory_link::{Key, Place, Principal};

pub use messages::{permission_of, personal_only};
pub(crate) use workspace::{Sees, Watcher, hears, sees};

/// What a request needs. Each ClientMessage needs exactly one
/// (`permission_of`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Permission {
    /// Connect, and see one's own places.
    Enter,
    /// Everything an owner does that no other permission names: agents,
    /// projects, chats, files, settings, secrets, apps' views.
    Use,
    /// Add or remove a model provider's sign-in.
    Providers,
    /// Pair, allow and remove devices.
    Devices,
    /// Make, approve and change pipes.
    Pipes,
    /// Install an update.
    Updates,
    /// The Claktory's own account, its vault's passphrase and recovery
    /// key, moves, agents' containment, and the machine it runs on.
    Custody,
    MemberAppRead,
    MemberAppWrite,
    MessageApp,
    /// An agent calling an app's tools, on the app's place.
    AppCall,
    /// A piece of the organization's app.
    Org(OrgPiece, Access),
    /// Rooms a Claktory hosts (`crate::rooms`).
    Room(RoomAct),
}

/// What a room permission lets one do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoomAct {
    /// A room's messages and members; following it; marking it seen.
    Read,
    /// Posting to a room.
    Post,
    /// A room's name and members; deleting it.
    Manage,
    /// Opening a room of two (on the host).
    Start,
    /// Making a group room (on the host).
    Create,
}

const ROOM_ACTS: [(RoomAct, &str); 5] = [
    (RoomAct::Read, "room.read"),
    (RoomAct::Post, "room.post"),
    (RoomAct::Manage, "room.manage"),
    (RoomAct::Start, "room.start"),
    (RoomAct::Create, "room.create"),
];

/// The organization app's pieces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OrgPiece {
    Admission,
    People,
    Devices,
    Grants,
    Deploy,
    Providers,
    Pipes,
    Usage,
    Updates,
    Feed,
    Door,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Access {
    Read,
    Write,
}

const PIECES: [(OrgPiece, &str); 11] = [
    (OrgPiece::Admission, "admission"),
    (OrgPiece::People, "people"),
    (OrgPiece::Devices, "devices"),
    (OrgPiece::Grants, "grants"),
    (OrgPiece::Deploy, "deploy"),
    (OrgPiece::Providers, "providers"),
    (OrgPiece::Pipes, "pipes"),
    (OrgPiece::Usage, "usage"),
    (OrgPiece::Updates, "updates"),
    (OrgPiece::Feed, "feed"),
    (OrgPiece::Door, "door"),
];

const NAMED: [(Permission, &str); 11] = [
    (Permission::Enter, "enter"),
    (Permission::Use, "use"),
    (Permission::Providers, "providers"),
    (Permission::Devices, "devices"),
    (Permission::Pipes, "pipes"),
    (Permission::Updates, "updates"),
    (Permission::Custody, "custody"),
    (Permission::MemberAppRead, "member_app.read"),
    (Permission::MemberAppWrite, "member_app.write"),
    (Permission::MessageApp, "message_app"),
    (Permission::AppCall, "app.call"),
];

impl Permission {
    /// Its name in a grant record: "enter", "org.people.write".
    pub fn name(self) -> String {
        match self {
            Permission::Org(piece, access) => {
                let piece = PIECES.iter().find(|(known, _)| *known == piece).map(|(_, name)| *name).unwrap_or_default();
                format!("org.{piece}.{}", if access == Access::Read { "read" } else { "write" })
            }
            Permission::Room(act) => {
                ROOM_ACTS.iter().find(|(known, _)| *known == act).map(|(_, name)| (*name).to_owned()).unwrap_or_default()
            }
            other => NAMED.iter().find(|(known, _)| *known == other).map(|(_, name)| (*name).to_owned()).unwrap_or_default(),
        }
    }

    /// From its name; None for one this Claktory doesn't know, which grants
    /// nothing.
    pub fn named(name: &str) -> Option<Permission> {
        if let Some((_, permission)) = NAMED.iter().map(|(permission, known)| (*known, *permission)).find(|(known, _)| *known == name) {
            return Some(permission);
        }
        if let Some((act, _)) = ROOM_ACTS.iter().find(|(_, known)| *known == name) {
            return Some(Permission::Room(*act));
        }
        let (piece, access) = name.strip_prefix("org.")?.rsplit_once('.')?;
        let piece = PIECES.iter().find(|(_, known)| *known == piece)?.0;
        let access = match access {
            "read" => Access::Read,
            "write" => Access::Write,
            _ => return None,
        };
        Some(Permission::Org(piece, access))
    }
}

/// A named set of permissions. Bundles are defined here; a grant only
/// names one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bundle {
    /// Every permission: a personal Claktory's owner, on it.
    All,
    /// An organization's Claktory's owner: everything but the member app's
    /// writes, devices (the organization's), updates (the admin's) and the
    /// Claktory's custody (its account, moves, recovery, containment and
    /// the machine: the organization's).
    Owner,
    /// As the owner, but without adding or removing providers.
    Visitor,
    /// The organization's admin: getting in where it's granted (the org
    /// Claktory) and every piece of the organization's app. Nothing of
    /// anyone's agents, chats, files or secrets: an admin is no one in a
    /// member's Claktory.
    Admin,
    /// Only the message app.
    MessageAppOnly,
    /// In a room: reading and posting (given on a room).
    RoomMember,
    /// Running a room: reading, posting, its name and members (given on a
    /// room).
    RoomAdmin,
    /// Opening rooms of two (given on the host).
    Chatter,
}

const BUNDLES: [(Bundle, &str); 8] = [
    (Bundle::All, "all"),
    (Bundle::Owner, "owner"),
    (Bundle::Visitor, "visitor"),
    (Bundle::Admin, "admin"),
    (Bundle::MessageAppOnly, "message_app_only"),
    (Bundle::RoomMember, "room_member"),
    (Bundle::RoomAdmin, "room_admin"),
    (Bundle::Chatter, "chatter"),
];

impl Bundle {
    pub fn name(self) -> &'static str {
        BUNDLES.iter().find(|(bundle, _)| *bundle == self).map(|(_, name)| *name).unwrap_or_default()
    }

    /// From its name; None for one this Claktory doesn't know, which grants
    /// nothing.
    pub fn named(name: &str) -> Option<Bundle> {
        BUNDLES.iter().find(|(_, known)| *known == name).map(|(bundle, _)| *bundle)
    }

    pub fn allows(self, permission: Permission) -> bool {
        use Permission::{Enter, MemberAppRead, MessageApp, Org, Pipes, Providers, Room, Use};
        match self {
            Bundle::All => true,
            Bundle::Owner => matches!(permission, Enter | Use | Providers | Pipes | MemberAppRead | MessageApp | Room(_)),
            // A visitor on a host reads and runs every room as its owner
            // does: the organization's admins visit its chat Claktory (13).
            Bundle::Visitor => permission != Providers && Bundle::Owner.allows(permission),
            Bundle::Admin => matches!(permission, Enter | Org(..)),
            Bundle::MessageAppOnly => matches!(permission, Enter | MessageApp),
            Bundle::RoomMember => matches!(permission, Room(RoomAct::Read | RoomAct::Post)),
            Bundle::RoomAdmin => matches!(permission, Room(RoomAct::Read | RoomAct::Post | RoomAct::Manage)),
            Bundle::Chatter => permission == Room(RoomAct::Start),
        }
    }
}

/// What a grant gives: a bundle, or one permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Bundle(Bundle),
    Permission(Permission),
}

impl What {
    fn allows(self, permission: Permission) -> bool {
        match self {
            What::Bundle(bundle) => bundle.allows(permission),
            What::Permission(given) => given == permission,
        }
    }
}

/// Who may do what, where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub who: Principal,
    pub what: What,
    pub place: Place,
}

/// What `GrantSet::may` decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allowed,
    NotGranted,
}

/// The grants in force on a Claktory: a union, with no denies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GrantSet {
    grants: Vec<Grant>,
}

impl GrantSet {
    pub fn new(grants: Vec<Grant>) -> GrantSet {
        GrantSet { grants }
    }

    /// A personal Claktory's: its owner holds `all` on it.
    pub fn personal(owner: Principal, here: Key) -> GrantSet {
        GrantSet::new(vec![Grant { who: owner, what: What::Bundle(Bundle::All), place: Place::Claktory(here) }])
    }

    /// Whether `who` may do what needs `permission` at `place`. A grant on
    /// the organization reaches its Claktories only for the organization's
    /// own pieces (`Permission::Org`): getting into a Claktory, and what's
    /// in it, is granted on that Claktory.
    pub fn may(&self, who: &Principal, permission: Permission, place: &Place) -> Decision {
        let granted =
            self.grants.iter().any(|grant| grant.who == *who && reaches(grant, permission, place) && grant.what.allows(permission));
        if granted { Decision::Allowed } else { Decision::NotGranted }
    }

    /// Whether `who` holds the `all` bundle at `place`: a personal
    /// Claktory's owner, on it.
    pub fn holds_all(&self, who: &Principal, place: &Place) -> bool {
        self.grants.iter().any(|grant| {
            grant.who == *who && grant.place != Place::Org && grant.place.covers(place) && grant.what == What::Bundle(Bundle::All)
        })
    }

    /// The grants `who` holds, wherever.
    pub fn of(&self, who: &Principal) -> Vec<Grant> {
        self.grants.iter().filter(|grant| grant.who == *who).cloned().collect()
    }

    /// The bundles `who` holds at `place` or under it, by name: never the
    /// organization's own grants, which reach a Claktory only for the
    /// organization's pieces.
    pub fn bundles(&self, who: &Principal, place: &Place) -> Vec<String> {
        let mut names: Vec<String> = self
            .grants
            .iter()
            .filter(|grant| grant.who == *who && grant.place != Place::Org && place.covers(&grant.place))
            .filter_map(|grant| match grant.what {
                What::Bundle(bundle) => Some(bundle.name().to_owned()),
                What::Permission(_) => None,
            })
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// As `may`, counting only grants that name `permission` itself, not
    /// a bundle that holds it.
    pub fn names(&self, who: &Principal, permission: Permission, place: &Place) -> Decision {
        let named = self
            .grants
            .iter()
            .any(|grant| grant.who == *who && reaches(grant, permission, place) && grant.what == What::Permission(permission));
        if named { Decision::Allowed } else { Decision::NotGranted }
    }
}

/// Whether `grant` reaches `place` for `permission`.
fn reaches(grant: &Grant, permission: Permission, place: &Place) -> bool {
    grant.place.covers(place) && (grant.place != Place::Org || *place == Place::Org || matches!(permission, Permission::Org(..)))
}

/// Who's asking on a connection with the person's authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asker {
    /// A personal Claktory's paired device, or its own app: the owner,
    /// whoever that is when it asks (signing in to an account changes the
    /// owner's principal, never whose devices they are).
    Owner,
    /// A device of an organization's person, let in by its pass
    /// (`crate::org::members`): that person. What only the person may do
    /// (what `crate::authority::local_may` doesn't allow the Windows app:
    /// the boundary set, approving a pipe's wider grants, turning an
    /// agent's browser on) needs a grant that names it.
    Person(Principal),
}

/// Whether the grants in force changed, for the connections to see what
/// they may again (`watch`).
#[derive(Debug)]
pub(crate) struct State {
    changed: tokio::sync::watch::Sender<u64>,
}

impl Default for State {
    fn default() -> State {
        State { changed: tokio::sync::watch::Sender::new(0) }
    }
}

/// After the grants or the people in force changed: every connection works
/// out again what it may see.
pub(crate) fn changed(factory: &crate::Factory) {
    factory.grants.changed.send_modify(|count| *count = count.wrapping_add(1));
}

/// Wakes whenever `changed` is.
pub(crate) fn watch(factory: &crate::Factory) -> tokio::sync::watch::Receiver<u64> {
    factory.grants.changed.subscribe()
}

/// The refusal for a request no grant allows.
pub(crate) fn not_granted() -> (factory_protocol::v1::ErrorCode, &'static str) {
    (factory_protocol::v1::ErrorCode::NoGrant, "You don't have access to do this on this Claktory.")
}

/// This Claktory's owner's principal now: its account's, while it's signed
/// in to one, else its own owner.
fn owner(factory: &crate::Factory, here: Key) -> Principal {
    let account = factory.lock().config.account.clone();
    owner_by(factory, &account, here)
}

/// `owner`, by the account settings `account`.
fn owner_by(factory: &crate::Factory, account: &crate::config::AccountConfig, here: Key) -> Principal {
    match factory.account.signed_in_as(account) {
        Some((id, _, service)) => {
            let host = reqwest::Url::parse(&service).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or(service);
            Principal::Account { id, host }
        }
        None => Principal::owner_of(here),
    }
}

/// The grants in force here now: the organization's (what links were
/// given), and on a Claktory in no organization its owner's `all` too
/// (`owner`, as read now).
fn grants(factory: &crate::Factory, owner: Principal, here: Key) -> GrantSet {
    match crate::feed::pinned(factory) {
        Ok(pinned) => grants_where(factory, owner, here, pinned.is_some()),
        Err(_) => GrantSet::default(),
    }
}

/// `grants`, on a Claktory `pinned` to an organization or not.
fn grants_where(factory: &crate::Factory, owner: Principal, here: Key, pinned: bool) -> GrantSet {
    let given = crate::link::granted(factory);
    if pinned {
        return GrantSet::new(given);
    }
    let mut grants = GrantSet::personal(owner, here);
    grants.grants.extend(given);
    grants
}

/// Whether `caller`, asking over a link, may do what needs `permission`
/// at `place`. An agent of another Claktory asks with nothing this Claktory
/// can check about who gave it the write, so it holds no organization
/// piece's write.
pub(crate) fn caller_may(factory: &crate::Factory, caller: &Principal, permission: Permission, place: &Place) -> Decision {
    if matches!(caller, Principal::Agent { .. }) && matches!(permission, Permission::Org(_, Access::Write)) {
        return Decision::NotGranted;
    }
    let Some(here) = crate::link::here(factory) else {
        tracing::error!("no endpoint key, so no grant can be checked");
        return Decision::NotGranted;
    };
    let decision = grants(factory, owner(factory, here), here).may(caller, permission, place);
    // A room's own records widen nothing but that room's room.* (M13-3).
    match (decision, permission, place) {
        (Decision::NotGranted, Permission::Room(_), Place::Room { claktory, room }) if *claktory == here => {
            if crate::rooms::record_allows(factory, caller, permission, room) { Decision::Allowed } else { Decision::NotGranted }
        }
        _ => decision,
    }
}

/// The principal `asker` asks as here now: the owner's (as signed in
/// now), or the person's.
pub(crate) fn principal_of(factory: &crate::Factory, asker: &Asker) -> Option<Principal> {
    match asker {
        Asker::Owner => Some(owner(factory, crate::link::here(factory)?)),
        Asker::Person(person) => Some(person.clone()),
    }
}

/// Whether `who` holds `permission` at `place` here, by the grants in force
/// now: what an app that holds a role checks for whoever drives it.
pub(crate) fn holds(factory: &crate::Factory, who: &Principal, permission: Permission, place: &Place) -> bool {
    let Some(here) = crate::link::here(factory) else { return false };
    grants(factory, owner(factory, here), here).may(who, permission, place) == Decision::Allowed
}

/// The grants `who` holds here now: what a role app's surface of theirs
/// was opened under.
pub(crate) fn held_by(factory: &crate::Factory, who: &Principal) -> Vec<Grant> {
    let Some(here) = crate::link::here(factory) else { return Vec::new() };
    grants(factory, owner(factory, here), here).of(who)
}

/// The permission a request about an app that holds a role needs, and
/// where: the member app is read with `member_app.read` and managed with
/// `member_app.write`, on it; the org app is opened with `enter` (each of
/// its imports is checked as it's used) and managed with
/// `org.deploy.write`, on this Claktory. None for any other request.
fn for_role_app(factory: &crate::Factory, here: Key, body: &factory_protocol::v1::client_message::Body) -> Option<(Permission, Place)> {
    let (app, about) = messages::app_of(body)?;
    let app = match app {
        messages::AppRef::Id(id) => id.to_owned(),
        messages::AppRef::Surface(surface) => crate::apps::surfaces::app_of(factory, surface)?,
    };
    let role = crate::apps::org::role_of(factory, &app)?.role;
    let on_app = Place::App { claktory: here, app, piece: None };
    Some(match (role, about) {
        (crate::apps::bundle::OrgRole::Member, messages::AppUse::Open) => (Permission::MemberAppRead, on_app),
        (crate::apps::bundle::OrgRole::Member, messages::AppUse::Manage) => (Permission::MemberAppWrite, on_app),
        (crate::apps::bundle::OrgRole::Org, messages::AppUse::Open) => (Permission::Enter, Place::Claktory(here)),
        (crate::apps::bundle::OrgRole::Org, messages::AppUse::Manage) => {
            (Permission::Org(OrgPiece::Deploy, Access::Write), Place::Claktory(here))
        }
    })
}

/// What `body` needs here: `permission_of`, but a request about a computer
/// added already needs what the role it was added with does, whatever the
/// request says: a host's, deploying; a worker's, the Claktory's custody.
pub(crate) fn needed(factory: &crate::Factory, body: &factory_protocol::v1::client_message::Body) -> Permission {
    use factory_protocol::v1::client_message::Body;
    let computer = match body {
        Body::AddComputer(add) if !add.computer_id.is_empty() => Some(&add.computer_id),
        Body::RemoveComputer(remove) => Some(&remove.computer_id),
        Body::JoinComputerOverSsh(join) => Some(&join.computer_id),
        _ => None,
    };
    match computer.and_then(|id| factory.computers.role(factory, id)) {
        Some(factory_protocol::v1::ComputerRole::Host) => Permission::Org(OrgPiece::Deploy, Access::Write),
        Some(_) => Permission::Custody,
        None => permission_of(body),
    }
}

/// Whether `asker` may send `body` here, by its grants: None when it may,
/// or while `org.enabled` is off on a Claktory in no organization; the
/// refusal otherwise.
pub(crate) fn refused(
    factory: &crate::Factory,
    asker: &Asker,
    body: &factory_protocol::v1::client_message::Body,
) -> Option<(factory_protocol::v1::ErrorCode, &'static str)> {
    // On a Claktory pinned to an organization, always; elsewhere only while
    // organizations are being built and tried (`org.enabled`). Whether it's
    // pinned unknown, nothing.
    let Ok(pinned) = crate::feed::pinned(factory) else { return Some(not_granted()) };
    if pinned.is_some() && personal_only(body) {
        return Some(not_granted());
    }
    if *asker == Asker::Owner && !factory.lock().config.org.enabled && pinned.is_none() {
        return None;
    }
    let Some(here) = crate::link::here(factory) else {
        tracing::error!("no endpoint key, so no grant can be checked");
        return Some(not_granted());
    };
    // One reading of who the owner is, for both who asks and what's
    // granted, so a sign-in between the two can't tell them apart.
    let owner = owner(factory, here);
    let (who, named) = match asker {
        Asker::Owner => (owner.clone(), false),
        Asker::Person(person) => (person.clone(), !crate::authority::local_may(factory, body)),
    };
    let (permission, place) = for_role_app(factory, here, body).unwrap_or_else(|| (needed(factory, body), Place::Claktory(here)));
    let grants = grants(factory, owner, here);
    let allowed = |permission: Permission, place: &Place| {
        let decision = if named { grants.names(&who, permission, place) } else { grants.may(&who, permission, place) };
        decision == Decision::Allowed
    };
    // Needs you's History shows each record to whoever holds the grant its
    // decision needed (`needs_you::shown_by`), so any of those lists it.
    let history_by_grant = || {
        matches!(body, factory_protocol::v1::client_message::Body::ListNeedsYouHistory(_))
            && crate::needs_you::SHOWN_BY_GRANT.iter().any(|permission| allowed(*permission, &Place::Claktory(here)))
    };
    if allowed(permission, &place) || history_by_grant() { None } else { Some(not_granted()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claktory_link::Issuer;

    const ALL: [Permission; 14] = [
        Permission::Enter,
        Permission::Use,
        Permission::Providers,
        Permission::Devices,
        Permission::Pipes,
        Permission::Updates,
        Permission::Custody,
        Permission::MemberAppRead,
        Permission::MemberAppWrite,
        Permission::MessageApp,
        Permission::AppCall,
        Permission::Org(OrgPiece::People, Access::Read),
        Permission::Org(OrgPiece::Grants, Access::Write),
        Permission::Room(RoomAct::Manage),
    ];

    fn person(email: &str) -> Principal {
        Principal::org_person(email, Key([9; 32])).unwrap()
    }

    #[test]
    fn a_personal_claktorys_owner_may_do_everything_there_and_nobody_else_anything() {
        let here = Key([1; 32]);
        let owner = Principal::owner_of(here);
        let set = GrantSet::personal(owner.clone(), here);
        for permission in ALL {
            assert_eq!(set.may(&owner, permission, &Place::Claktory(here)), Decision::Allowed, "{permission:?}");
            let app = Place::App { claktory: here, app: "charts".into(), piece: None };
            assert_eq!(set.may(&owner, permission, &app), Decision::Allowed, "{permission:?} in an app");
        }
        let elsewhere = Place::Claktory(Key([2; 32]));
        assert_eq!(set.may(&owner, Permission::Enter, &elsewhere), Decision::NotGranted, "only on its own Claktory");
        let device = Principal::Device { key: Key([3; 32]), issuer: Issuer::Claktory(here) };
        assert_eq!(set.may(&device, Permission::Enter, &Place::Claktory(here)), Decision::NotGranted, "a device asks as its person");
        let account = Principal::Account { id: "abc".into(), host: "claktory.com".into() };
        assert_eq!(set.may(&account, Permission::Enter, &Place::Claktory(here)), Decision::NotGranted);
    }

    #[test]
    fn bundles_give_what_the_plan_says_and_no_more() {
        let here = Key([1; 32]);
        let place = Place::Claktory(here);
        let (alice, bob, carol, dana) = (person("alice@x.com"), person("bob@x.com"), person("carol@x.com"), person("dana@x.com"));
        let set = GrantSet::new(vec![
            Grant { who: alice.clone(), what: What::Bundle(Bundle::Owner), place: place.clone() },
            Grant { who: bob.clone(), what: What::Bundle(Bundle::Visitor), place: place.clone() },
            Grant { who: carol.clone(), what: What::Bundle(Bundle::MessageAppOnly), place: place.clone() },
            Grant { who: dana.clone(), what: What::Bundle(Bundle::Admin), place: Place::Org },
        ]);
        let may = |who: &Principal, permission| set.may(who, permission, &place) == Decision::Allowed;
        assert!(may(&alice, Permission::Providers) && !may(&bob, Permission::Providers), "a visitor can't add or remove providers");
        assert!(may(&bob, Permission::Use) && may(&bob, Permission::Pipes), "otherwise as the owner");
        assert!(!may(&alice, Permission::Custody) && !may(&bob, Permission::Custody), "the Claktory's custody is the organization's");
        assert!(may(&alice, Permission::MemberAppRead) && !may(&alice, Permission::MemberAppWrite), "the owner only reads the member app");
        assert!(!may(&alice, Permission::Updates) && !may(&alice, Permission::Devices), "updates and devices are the organization's");
        assert!(may(&carol, Permission::MessageApp) && may(&carol, Permission::Enter) && !may(&carol, Permission::Use));
        assert!(may(&dana, Permission::Org(OrgPiece::Grants, Access::Write)), "the organization's pieces, wherever they're asked");
        for permission in [Permission::Enter, Permission::Use, Permission::Custody] {
            assert!(!may(&dana, permission), "an admin on the organization is no one in a member's Claktory: {permission:?}");
        }
        let org_claktory = Place::Claktory(Key([2; 32]));
        let admin_there = GrantSet::new(vec![Grant { who: dana.clone(), what: What::Bundle(Bundle::Admin), place: org_claktory.clone() }]);
        assert_eq!(admin_there.may(&dana, Permission::Enter, &org_claktory), Decision::Allowed, "an admin gets into the org Claktory");
        assert_eq!(admin_there.may(&dana, Permission::Use, &org_claktory), Decision::NotGranted, "and uses its org app, nothing else");
        assert!(!may(&alice, Permission::Org(OrgPiece::People, Access::Read)), "only the admin has the organization's pieces");
        assert!(!may(&person("erin@x.com"), Permission::Enter), "nothing without a grant");
    }

    #[test]
    fn room_bundles_give_only_rooms_and_an_owner_or_a_visitor_runs_every_room() {
        use RoomAct::{Create, Manage, Post, Read, Start};
        let here = Key([1; 32]);
        let room = Place::Room { claktory: here, room: "AAAAAAAAAAAAAAAAAAAAAA".into() };
        let (ana, bob, carol, dana) = (person("ana@x.com"), person("bob@x.com"), person("carol@x.com"), person("dana@x.com"));
        let set = GrantSet::new(vec![
            Grant { who: ana.clone(), what: What::Bundle(Bundle::Owner), place: Place::Claktory(here) },
            Grant { who: bob.clone(), what: What::Bundle(Bundle::RoomAdmin), place: room.clone() },
            Grant { who: carol.clone(), what: What::Bundle(Bundle::Chatter), place: Place::Claktory(here) },
            Grant { who: dana.clone(), what: What::Bundle(Bundle::Visitor), place: Place::Claktory(here) },
        ]);
        let may = |who: &Principal, act, place: &Place| set.may(who, Permission::Room(act), place) == Decision::Allowed;
        for act in [Read, Post, Manage, Start, Create] {
            assert!(may(&ana, act, &room) && may(&ana, act, &Place::Claktory(here)), "the host's owner: {act:?}");
            assert!(may(&dana, act, &room) && may(&dana, act, &Place::Claktory(here)), "a visitor on the host, as the owner: {act:?}");
        }
        assert!(may(&bob, Read, &room) && may(&bob, Post, &room) && may(&bob, Manage, &room));
        assert!(!may(&bob, Create, &Place::Claktory(here)) && !may(&bob, Read, &Place::Claktory(here)), "a room's admin, on the room only");
        assert!(may(&carol, Start, &Place::Claktory(here)) && !may(&carol, Read, &room) && !may(&carol, Create, &Place::Claktory(here)));
        assert_eq!(set.may(&bob, Permission::Use, &room), Decision::NotGranted, "nothing but rooms");
    }

    #[test]
    fn one_permission_given_alone_gives_only_itself() {
        let here = Key([1; 32]);
        let rivet = Principal::Agent { id: "rivet".into(), claktory: here };
        let read = Permission::Org(OrgPiece::People, Access::Read);
        let set = GrantSet::new(vec![Grant { who: rivet.clone(), what: What::Permission(read), place: Place::Claktory(here) }]);
        assert_eq!(set.may(&rivet, read, &Place::Claktory(here)), Decision::Allowed);
        assert_eq!(set.may(&rivet, Permission::Org(OrgPiece::People, Access::Write), &Place::Claktory(here)), Decision::NotGranted);
    }

    #[test]
    fn names_read_back_and_unknown_ones_grant_nothing() {
        let pieces = PIECES.map(|(piece, _)| piece);
        let every = NAMED
            .iter()
            .map(|(permission, _)| *permission)
            .chain(pieces.iter().flat_map(|piece| [Permission::Org(*piece, Access::Read), Permission::Org(*piece, Access::Write)]))
            .chain(ROOM_ACTS.iter().map(|(act, _)| Permission::Room(*act)));
        for permission in every {
            assert_eq!(Permission::named(&permission.name()), Some(permission));
        }
        assert_eq!(Permission::named("org.people.write"), Some(Permission::Org(OrgPiece::People, Access::Write)));
        for unknown in ["", "org", "org.people", "org.people.delete", "org.nothing.read", "everything"] {
            assert_eq!(Permission::named(unknown), None, "{unknown}");
        }
        for (bundle, name) in BUNDLES {
            assert_eq!(Bundle::named(name), Some(bundle));
        }
        assert_eq!(Bundle::named("superuser"), None);
    }
}
