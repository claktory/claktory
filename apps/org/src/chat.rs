//! The organization's chat Claktory (13): the directory lists it with the
//! role `chat`, and its admins hold `visitor` there, so they read and run
//! every room in it, and no one else holds `visitor` there.
//!
//! That's kept as part of building every grants document the app
//! publishes, not by particular buttons: the chat Claktory's own document
//! has its visitors set to exactly the admins each time it's built, and a
//! publish of the org Claktory's document (where admins are) builds the
//! chat Claktory's again after it. So making or removing an admin, or
//! removing a person, carries the chat Claktory's records with it.

use serde_json::Value;

use crate::doc::{self, Gives, Signed};
use crate::edit::{self, Changed, Failure};
use crate::topics::{Access, Piece, Topic};
use crate::{Host, OrgError};

/// The bundle admins hold on the chat Claktory.
pub const VISITOR: &str = "visitor";

/// The chat Claktory's place in `directory`, if it lists one that isn't
/// archived.
pub fn place_in(directory: &Value) -> Option<String> {
    doc::places(directory).into_iter().find(|place| place.role == "chat" && !place.archived).map(|place| doc::place(&place.id))
}

/// What a grants publish on one scope does for the chat Claktory.
pub enum Chat {
    /// Nothing: there's no chat Claktory, and this isn't the org
    /// Claktory's document.
    Nothing,
    /// This is the chat Claktory's document: its visitors become `admins`.
    Here { place: String, admins: Vec<String>, by: String, at: u64 },
    /// This is the org Claktory's document: the chat Claktory's is built
    /// again after it, when there's one.
    Follows { chat: Option<String> },
    /// The driver can't read the directory, so where the chat Claktory is
    /// isn't known: a change to who's an admin, or to who visits, is
    /// refused rather than leaving the chat Claktory's visitors behind.
    Unknown,
}

impl Chat {
    /// What a grants publish on `scope` has to do.
    pub fn of(host: &mut impl Host, scope: &str) -> Result<Chat, OrgError> {
        let Some(membership) = host.membership() else { return Ok(Chat::Nothing) };
        let org_place = edit::org_place(&membership);
        let chat = match edit::read(host, Topic::Directory, "*") {
            Ok(directory) => place_in(&directory.body),
            Err(OrgError::NotGranted(_)) => return Ok(Chat::Unknown),
            Err(error) => return Err(error),
        };
        if scope == org_place {
            return Ok(Chat::Follows { chat });
        }
        let Some(place) = chat.filter(|chat| chat == scope) else { return Ok(Chat::Nothing) };
        let org = edit::read(host, Topic::Grants, &org_place)?;
        let admins = doc::holders(&org.body, "admin", &org_place);
        let by = host.driver().unwrap_or_default();
        let at = host.now();
        Ok(Chat::Here { place, admins, by, at })
    }

    /// `next`, the document about to be published over `before`, as the
    /// chat Claktory needs it.
    pub fn build(&self, before: &Value, next: Value) -> Result<Value, Failure> {
        match self {
            Chat::Here { place, admins, by, at } => Ok(set_visitors(&next, admins, place, &Signed { by, at: *at })),
            Chat::Unknown => {
                let holders = |body: &Value, bundle: &str| {
                    let mut who: Vec<(String, String)> = doc::grants(body)
                        .into_iter()
                        .filter(|grant| grant.gives == Gives::Bundle(bundle.into()))
                        .map(|grant| (grant.who, grant.place))
                        .collect();
                    who.sort();
                    who
                };
                if ["admin", VISITOR].iter().any(|bundle| holders(before, bundle) != holders(&next, bundle)) {
                    return Err(Failure::Org(OrgError::NotGranted(Piece::Deploy.permission(Access::Read))));
                }
                Ok(next)
            }
            Chat::Nothing | Chat::Follows { .. } => Ok(next),
        }
    }

    /// After `changed` went through: the chat Claktory's document is built
    /// again when the org Claktory's changed.
    pub fn follow(&self, host: &mut impl Host, changed: &Changed) -> Result<(), Failure> {
        match self {
            Chat::Follows { chat: Some(chat) } if changed.published => {
                edit::change(host, Topic::Grants, chat, |body| Ok(body.clone())).map(drop)
            }
            _ => Ok(()),
        }
    }
}

/// `body` with exactly `admins` holding `visitor` on `place`: an admin who
/// holds it already keeps their record as it is, anyone else's is dropped.
pub fn set_visitors(body: &Value, admins: &[String], place: &str, signed: &Signed) -> Value {
    let visitor = Gives::Bundle(VISITOR.into());
    let mut next = body.clone();
    for who in doc::holders(body, VISITOR, place) {
        if !admins.contains(&who) {
            next = doc::ungrant(&next, &who, &visitor, place);
        }
    }
    for who in admins {
        next = doc::grant(&next, who, &visitor, place, signed);
    }
    next
}
