use std::fmt;
use std::str::FromStr;

use crate::{Key, MAX_LEN, Malformed};

/// Where a grant applies. A grant on a place covers every place under it
/// (`covers`): the organization covers its Claktories, a Claktory its apps,
/// an app its pieces.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// `org`: the organization this Claktory belongs to.
    Org,
    /// `claktory:<endpoint>`.
    Claktory(Key),
    /// `claktory:<endpoint>/app/<app id>`, or a piece of it,
    /// `…/app/<app id>/<piece>`.
    App { claktory: Key, app: String, piece: Option<String> },
    /// `claktory:<endpoint>/room/<room id>`: a room that Claktory hosts,
    /// its id 16 bytes in base64url.
    Room { claktory: Key, room: String },
}

impl Place {
    /// Whether a grant on `self` applies at `place`.
    pub fn covers(&self, place: &Place) -> bool {
        match (self, place) {
            (Place::Org, _) => true,
            (
                Place::Claktory(mine),
                Place::Claktory(theirs) | Place::App { claktory: theirs, .. } | Place::Room { claktory: theirs, .. },
            ) => mine == theirs,
            (Place::App { claktory: mine, app, piece: None }, Place::App { claktory: theirs, app: their_app, .. }) => {
                mine == theirs && app == their_app
            }
            (Place::App { piece: Some(_), .. } | Place::Room { .. }, _) => self == place,
            _ => false,
        }
    }
}

/// A room's id: 16 bytes, base64url without padding.
pub fn room_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// An app's id or a piece's name: lower-case letters, digits, `-`, `_` and
/// `.`, so a place never holds a `/` of its own.
fn check_name(name: &str) -> Result<(), Malformed> {
    if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_.".contains(&byte)) {
        return Err(Malformed("an app's id or piece is lower-case letters, digits, - _ and ."));
    }
    Ok(())
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Place::Org => f.write_str("org"),
            Place::Claktory(key) => write!(f, "claktory:{}", key.hex()),
            Place::App { claktory, app, piece: None } => write!(f, "claktory:{}/app/{app}", claktory.hex()),
            Place::App { claktory, app, piece: Some(piece) } => write!(f, "claktory:{}/app/{app}/{piece}", claktory.hex()),
            Place::Room { claktory, room } => write!(f, "claktory:{}/room/{room}", claktory.hex()),
        }
    }
}

impl FromStr for Place {
    type Err = Malformed;

    fn from_str(text: &str) -> Result<Place, Malformed> {
        if text.len() > MAX_LEN {
            return Err(Malformed("a place is at most 512 bytes"));
        }
        if text == "org" {
            return Ok(Place::Org);
        }
        let rest = text.strip_prefix("claktory:").ok_or(Malformed("a place is org or claktory:<endpoint>…"))?;
        let mut parts = rest.split('/');
        let claktory = Key::from_hex(parts.next().unwrap_or_default()).ok_or(Malformed("a Claktory is its 64-hex endpoint"))?;
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (None, ..) => Ok(Place::Claktory(claktory)),
            (Some("app"), Some(app), piece, None) => {
                check_name(app)?;
                if let Some(piece) = piece {
                    check_name(piece)?;
                }
                Ok(Place::App { claktory, app: app.to_owned(), piece: piece.map(str::to_owned) })
            }
            (Some("room"), Some(room), None, None) if room_id(room) => Ok(Place::Room { claktory, room: room.to_owned() }),
            _ => Err(Malformed("under a Claktory, a place is app/<id>, app/<id>/<piece> or room/<id>")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(claktory: Key, app: &str, piece: Option<&str>) -> Place {
        Place::App { claktory, app: app.into(), piece: piece.map(Into::into) }
    }

    #[test]
    fn places_read_back_to_themselves() {
        let here = Key([3; 32]);
        let room = Place::Room { claktory: here, room: "AAAAAAAAAAAAAAAAAAAAAA".into() };
        for place in [Place::Org, Place::Claktory(here), app(here, "org", None), app(here, "org", Some("people")), room] {
            assert_eq!(place.to_string().parse(), Ok(place.clone()), "{place}");
        }
        for text in ["claktory:", "claktory:xyz", "org/x", "claktory:0303/app", "something"] {
            assert!(text.parse::<Place>().is_err(), "{text}");
        }
        let endpoint = here.hex();
        for text in [
            format!("claktory:{endpoint}/app"),
            format!("claktory:{endpoint}/app/Org"),
            format!("claktory:{endpoint}/app/org/a/b"),
            format!("claktory:{endpoint}/files/x"),
            format!("claktory:{endpoint}/room/short"),
            format!("claktory:{endpoint}/room/AAAAAAAAAAAAAAAAAAAAAA/x"),
        ] {
            assert!(text.parse::<Place>().is_err(), "{text}");
        }
    }

    #[test]
    fn a_grant_covers_what_is_under_its_place_and_nothing_beside_it() {
        let (here, there) = (Key([3; 32]), Key([4; 32]));
        let whole = app(here, "org", None);
        let people = app(here, "org", Some("people"));
        assert!(Place::Org.covers(&Place::Claktory(there)) && Place::Org.covers(&people));
        assert!(Place::Claktory(here).covers(&people) && Place::Claktory(here).covers(&Place::Claktory(here)));
        assert!(!Place::Claktory(here).covers(&Place::Claktory(there)) && !Place::Claktory(here).covers(&Place::Org));
        assert!(whole.covers(&people) && !people.covers(&whole) && people.covers(&people));
        assert!(!people.covers(&app(here, "org", Some("grants"))));
        assert!(!whole.covers(&app(here, "member", None)) && !whole.covers(&app(there, "org", None)));
        let room = |claktory, id: &str| Place::Room { claktory, room: id.into() };
        let (one, two) = (room(here, "AAAAAAAAAAAAAAAAAAAAAA"), room(here, "BBBBBBBBBBBBBBBBBBBBBB"));
        assert!(Place::Claktory(here).covers(&one) && Place::Org.covers(&one) && one.covers(&one));
        assert!(!one.covers(&two) && !one.covers(&Place::Claktory(here)), "a room covers only itself");
        assert!(!Place::Claktory(there).covers(&one) && !whole.covers(&one));
    }
}
