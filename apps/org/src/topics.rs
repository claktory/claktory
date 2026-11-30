//! The organization's documents the app reads and publishes, and the
//! pieces of the org app each belongs to. factoryd checks the driver's
//! `org.<piece>.<access>` on every read and publish; the app uses the same
//! map to say what a refusal means and which pages to offer.

use serde_json::Value;

/// A topic of the feed, version 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Topic {
    /// Every Claktory in the organization, where it is and its relays.
    Directory,
    /// The people, their devices and the revoked devices.
    People,
    /// Who holds what on one place.
    Grants,
    /// One place's pipes, providers, devices and data going up.
    Settings,
    /// Who may enroll, and how devices are let in.
    Admission,
    /// The only version a place may update to.
    Update,
}

/// Where a document applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scoped {
    /// Every Claktory: scope `*`.
    Everywhere,
    /// The org Claktory alone.
    OrgClaktory,
    /// One place the caller names.
    Place,
}

/// A piece of the org app: what an admin can hand out on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Piece {
    Admission,
    People,
    Devices,
    Grants,
    Deploy,
    Providers,
    Pipes,
    Usage,
    Updates,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

impl Topic {
    pub const ALL: [Topic; 6] = [Topic::Directory, Topic::People, Topic::Grants, Topic::Settings, Topic::Admission, Topic::Update];

    pub fn name(self) -> &'static str {
        match self {
            Topic::Directory => "directory",
            Topic::People => "people",
            Topic::Grants => "grants",
            Topic::Settings => "settings",
            Topic::Admission => "admission",
            Topic::Update => "update",
        }
    }

    pub fn parse(name: &str) -> Option<Topic> {
        Topic::ALL.into_iter().find(|topic| topic.name() == name)
    }

    pub fn scoped(self) -> Scoped {
        match self {
            Topic::Directory | Topic::People => Scoped::Everywhere,
            Topic::Admission => Scoped::OrgClaktory,
            Topic::Grants | Topic::Settings | Topic::Update => Scoped::Place,
        }
    }

    /// The pieces that govern it. Settings is several: each of its fields
    /// is its own piece, and reading it needs any one of them.
    pub fn pieces(self) -> &'static [Piece] {
        match self {
            Topic::Directory => &[Piece::Deploy],
            Topic::People => &[Piece::People],
            Topic::Grants => &[Piece::Grants],
            Topic::Settings => &[Piece::Pipes, Piece::Providers, Piece::Usage, Piece::Devices],
            Topic::Admission => &[Piece::Admission],
            Topic::Update => &[Piece::Updates],
        }
    }
}

impl Piece {
    pub fn name(self) -> &'static str {
        match self {
            Piece::Admission => "admission",
            Piece::People => "people",
            Piece::Devices => "devices",
            Piece::Grants => "grants",
            Piece::Deploy => "deploy",
            Piece::Providers => "providers",
            Piece::Pipes => "pipes",
            Piece::Usage => "usage",
            Piece::Updates => "updates",
        }
    }

    /// The permission factoryd checks: `org.people.write`.
    pub fn permission(self, access: Access) -> String {
        let access = match access {
            Access::Read => "read",
            Access::Write => "write",
        };
        format!("org.{}.{access}", self.name())
    }
}

/// The piece a field of `settings` belongs to.
pub fn settings_piece(field: &str) -> Option<Piece> {
    match field {
        "pipes" | "outside" => Some(Piece::Pipes),
        "providers" => Some(Piece::Providers),
        "up" => Some(Piece::Usage),
        "devices" => Some(Piece::Devices),
        _ => None,
    }
}

/// The pieces a change of `settings` from `before` to `after` touches, so
/// the app can say up front which grants it needs.
pub fn settings_change(before: &Value, after: &Value) -> Result<Vec<Piece>, String> {
    let empty = serde_json::Map::new();
    let before = before.as_object().unwrap_or(&empty);
    let Some(after) = after.as_object() else { return Err("Settings must be a JSON object.".into()) };
    let mut pieces = Vec::new();
    for field in before.keys().chain(after.keys()) {
        if before.get(field) == after.get(field) {
            continue;
        }
        let Some(piece) = settings_piece(field) else { return Err(format!("Settings have no field \"{field}\".")) };
        if !pieces.contains(&piece) {
            pieces.push(piece);
        }
    }
    pieces.sort();
    Ok(pieces)
}
