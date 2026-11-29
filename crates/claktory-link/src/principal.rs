use std::fmt;
use std::str::FromStr;

use crate::{Key, MAX_LEN, Malformed};

/// Who vouches for a person or a device: an organization (by its key), or a
/// personal Claktory (by its endpoint), which is its own issuer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Issuer {
    Org(Key),
    Claktory(Key),
}

impl fmt::Display for Issuer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Issuer::Org(key) => write!(f, "org.{}", key.b64()),
            Issuer::Claktory(key) => write!(f, "claktory.{}", key.hex()),
        }
    }
}

impl FromStr for Issuer {
    type Err = Malformed;

    fn from_str(text: &str) -> Result<Issuer, Malformed> {
        if let Some(key) = text.strip_prefix("org.") {
            Key::from_b64(key).map(Issuer::Org).ok_or(Malformed("an organization's key isn't 43 characters of base64url"))
        } else if let Some(key) = text.strip_prefix("claktory.") {
            Key::from_hex(key).map(Issuer::Claktory).ok_or(Malformed("a Claktory's endpoint isn't 64 lower-case hex characters"))
        } else {
            Err(Malformed("an issuer is org.<key> or claktory.<endpoint>"))
        }
    }
}

/// Something that asks to do something: it holds grants and signs
/// requests.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Principal {
    /// `org:<key>`: an organization, its own issuer.
    Organization(Key),
    /// `person:<subject>@<issuer>`: a person in an organization (their
    /// verified email), or a personal Claktory's owner while it isn't
    /// signed in (`owner`).
    Person { subject: String, issuer: Issuer },
    /// `acct:<account id>@<service host>`: a personal Claktory's owner,
    /// signed in to an account service (Person.identity_id).
    Account { id: String, host: String },
    /// `device:<endpoint>@<issuer>`: a device, admitted under one person.
    Device { key: Key, issuer: Issuer },
    /// `agent:<agent id>@claktory.<endpoint>`: an agent of that Claktory.
    Agent { id: String, claktory: Key },
    /// `claktory:<endpoint>@org.<key>`: a Claktory of an organization,
    /// speaking for itself (its own feed, its reports); a personal one is
    /// `claktory:<endpoint>`.
    Claktory { key: Key, org: Option<Key> },
}

impl Principal {
    /// A person in an organization, by the email Google verified: in lower
    /// case, printable ASCII.
    pub fn org_person(email: &str, org: Key) -> Result<Principal, Malformed> {
        let subject = email.to_ascii_lowercase();
        check_email(&subject)?;
        Ok(Principal::Person { subject, issuer: Issuer::Org(org) })
    }

    /// A personal Claktory's owner, while it isn't signed in.
    pub fn owner_of(claktory: Key) -> Principal {
        Principal::Person { subject: OWNER.to_owned(), issuer: Issuer::Claktory(claktory) }
    }
}

/// A personal Claktory's owner's subject.
const OWNER: &str = "owner";

fn check_email(email: &str) -> Result<(), Malformed> {
    let Some((local, domain)) = email.split_once('@') else { return Err(Malformed("an email has an @")) };
    let printable = email.bytes().all(|byte| byte.is_ascii_graphic() && !byte.is_ascii_uppercase() && !b"<>()[]\\,;:\"".contains(&byte));
    if local.is_empty() || domain.is_empty() || domain.contains('@') || !domain.contains('.') || !printable {
        return Err(Malformed("an email is one printable lower-case ASCII address"));
    }
    Ok(())
}

fn check_agent_id(id: &str) -> Result<(), Malformed> {
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-') {
        return Err(Malformed("an agent's id is lower-case letters, digits and -"));
    }
    Ok(())
}

fn check_account(id: &str, host: &str) -> Result<(), Malformed> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-') {
        return Err(Malformed("an account's id is 1 to 64 of A-Z a-z 0-9 _ -"));
    }
    let host_byte = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-:[]".contains(&byte);
    if host.is_empty() || !host.bytes().all(host_byte) {
        return Err(Malformed("an account service's host is a lower-case host name"));
    }
    Ok(())
}

impl fmt::Display for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Principal::Organization(key) => write!(f, "org:{}", key.b64()),
            Principal::Person { subject, issuer } => write!(f, "person:{subject}@{issuer}"),
            Principal::Account { id, host } => write!(f, "acct:{id}@{host}"),
            Principal::Device { key, issuer } => write!(f, "device:{}@{issuer}", key.hex()),
            Principal::Agent { id, claktory } => write!(f, "agent:{id}@{}", Issuer::Claktory(*claktory)),
            Principal::Claktory { key, org: Some(org) } => write!(f, "claktory:{}@{}", key.hex(), Issuer::Org(*org)),
            Principal::Claktory { key, org: None } => write!(f, "claktory:{}", key.hex()),
        }
    }
}

impl FromStr for Principal {
    type Err = Malformed;

    fn from_str(text: &str) -> Result<Principal, Malformed> {
        if text.len() > MAX_LEN || !text.is_ascii() {
            return Err(Malformed("a principal is ASCII, at most 512 bytes"));
        }
        let (kind, rest) = text.split_once(':').ok_or(Malformed("a principal is <kind>:<subject>"))?;
        let issued = || rest.rsplit_once('@').ok_or(Malformed("this kind of principal names its issuer after an @"));
        let principal = match kind {
            "org" => {
                Principal::Organization(Key::from_b64(rest).ok_or(Malformed("an organization's key isn't 43 characters of base64url"))?)
            }
            "person" => {
                let (subject, issuer) = issued()?;
                let issuer: Issuer = issuer.parse()?;
                match issuer {
                    Issuer::Org(_) => check_email(subject)?,
                    Issuer::Claktory(_) if subject == OWNER => {}
                    Issuer::Claktory(_) => return Err(Malformed("a personal Claktory's only person is its owner")),
                }
                Principal::Person { subject: subject.to_owned(), issuer }
            }
            "acct" => {
                let (id, host) = issued()?;
                check_account(id, host)?;
                Principal::Account { id: id.to_owned(), host: host.to_owned() }
            }
            "device" => {
                let (key, issuer) = issued()?;
                Principal::Device { key: Key::from_hex(key).ok_or(Malformed("a device is its 64-hex endpoint"))?, issuer: issuer.parse()? }
            }
            "agent" => {
                let (id, issuer) = issued()?;
                check_agent_id(id)?;
                match issuer.parse()? {
                    Issuer::Claktory(claktory) => Principal::Agent { id: id.to_owned(), claktory },
                    Issuer::Org(_) => return Err(Malformed("an agent is a Claktory's")),
                }
            }
            "claktory" => match rest.rsplit_once('@') {
                Some((key, issuer)) => match issuer.parse()? {
                    Issuer::Org(org) => Principal::Claktory {
                        key: Key::from_hex(key).ok_or(Malformed("a Claktory is its 64-hex endpoint"))?,
                        org: Some(org),
                    },
                    Issuer::Claktory(_) => return Err(Malformed("a Claktory's issuer is an organization")),
                },
                None => Principal::Claktory { key: Key::from_hex(rest).ok_or(Malformed("a Claktory is its 64-hex endpoint"))?, org: None },
            },
            _ => return Err(Malformed("an unknown kind of principal")),
        };
        Ok(principal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(byte: u8) -> Key {
        Key([byte; 32])
    }

    #[test]
    fn every_kind_reads_back_to_itself() {
        let org = key(7);
        let claktory = key(0xab);
        let principals = [
            Principal::Organization(org),
            Principal::org_person("Ana.Ruiz@UrCompany.com", org).unwrap(),
            Principal::owner_of(claktory),
            Principal::Account { id: "abc123".into(), host: "claktory.com".into() },
            Principal::Device { key: key(1), issuer: Issuer::Org(org) },
            Principal::Device { key: key(1), issuer: Issuer::Claktory(claktory) },
            Principal::Agent { id: "backend-2".into(), claktory },
            Principal::Claktory { key: claktory, org: Some(org) },
            Principal::Claktory { key: claktory, org: None },
        ];
        for principal in principals {
            let text = principal.to_string();
            assert_eq!(text.parse::<Principal>(), Ok(principal.clone()), "{text}");
        }
        assert_eq!(
            Principal::org_person("Ana.Ruiz@UrCompany.com", org).unwrap().to_string(),
            format!("person:ana.ruiz@urcompany.com@org.{}", org.b64())
        );
    }

    #[test]
    fn the_issuer_is_after_the_last_at_so_an_email_is_a_subject() {
        let org = key(9);
        let text = format!("person:ana@urcompany.com@org.{}", org.b64());
        assert_eq!(text.parse(), Ok(Principal::Person { subject: "ana@urcompany.com".into(), issuer: Issuer::Org(org) }));
        assert_eq!(
            "acct:abc@claktory.com".parse(),
            Ok(Principal::Account { id: "abc".into(), host: "claktory.com".into() }),
            "today's identity_id reads as it is"
        );
    }

    #[test]
    fn what_could_be_confused_with_another_is_refused() {
        let org = key(9).b64();
        let endpoint = key(1).hex();
        for text in [
            format!("person:Ana@urcompany.com@org.{org}"),
            format!("person:ana@urcompаny.com@org.{org}"),
            format!("person:ana urcompany@x.com@org.{org}"),
            format!("person:ana@org.{org}"),
            format!("person:somebody@claktory.{endpoint}"),
            format!("device:{}@org.{org}", key(0xab).hex().to_uppercase()),
            format!("device:{endpoint}@org.{org}="),
            format!("agent:Backend@claktory.{endpoint}"),
            format!("agent:backend@org.{org}"),
            format!("claktory:{endpoint}@claktory.{endpoint}"),
            "acct:abc@".to_owned(),
            "acct:a b@claktory.com".to_owned(),
            format!("robot:{endpoint}"),
            format!("org:{org}{}", "a".repeat(600)),
        ] {
            assert!(text.parse::<Principal>().is_err(), "{text}");
        }
    }
}
