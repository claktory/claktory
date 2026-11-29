//! What proves that a key speaks for a principal: a device's pass, signed
//! by its organization, and an agent's certificate, signed by its
//! Claktory.

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};

use crate::signed::{open, public, seal};
use crate::{Issuer, Key, Principal};

const PASS: &[u8] = b"claktory device pass v1\n";
const AGENT_KEY: &[u8] = b"claktory agent key v1\n";

/// How far a pass's or a certificate's times may be from the clock
/// checking them, in seconds.
pub const SKEW: i64 = 60;

/// An organization's word that whoever holds `device` is `person`'s device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevicePass {
    pub v: u32,
    /// The organization's key, base64url.
    pub org: String,
    /// The device's endpoint, 64 hex.
    pub device: String,
    /// The person: their verified email, in lower case.
    pub person: String,
    /// Google's id for the person's account, pinned with the email.
    pub sub: String,
    pub iat: i64,
    /// When it stops working, in unix seconds; None for never.
    pub exp: Option<i64>,
    pub serial: u64,
}

/// Why a pass or a certificate didn't check out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not signed by the key it must be, or not what it says it is.
    Bad,
    /// For another device, organization, Claktory or agent.
    NotThis,
    /// Past its `exp`, or made after now.
    Time,
}

impl DevicePass {
    /// Signs the pass with the organization's key, which must be `org`
    /// (one signed with another never verifies).
    pub fn issue(&self, org: &SigningKey) -> String {
        seal(PASS, &serde_json::to_vec(self).unwrap_or_default(), org)
    }

    /// The pass in `text`, if `org` signed it for the device `device`, and
    /// it's in force at `now`.
    pub fn verify(text: &str, org: &Key, device: &Key, now: i64) -> Result<DevicePass, Refused> {
        let payload = open(PASS, text, org).ok_or(Refused::Bad)?;
        let pass: DevicePass = serde_json::from_slice(&payload).map_err(|_| Refused::Bad)?;
        if pass.v != 1 || pass.org != org.b64() || pass.sub.is_empty() {
            return Err(Refused::Bad);
        }
        if pass.device != device.hex() {
            return Err(Refused::NotThis);
        }
        Principal::org_person(&pass.person, *org).map_err(|_| Refused::Bad)?;
        if pass.person != pass.person.to_ascii_lowercase() {
            return Err(Refused::Bad);
        }
        if pass.iat > now + SKEW || pass.exp.is_some_and(|exp| now > exp + SKEW) {
            return Err(Refused::Time);
        }
        Ok(pass)
    }

    /// The person it names.
    pub fn person(&self) -> Option<Principal> {
        Principal::org_person(&self.person, Key::from_b64(&self.org)?).ok()
    }

    /// The device, as a principal.
    pub fn device(&self) -> Option<Principal> {
        Some(Principal::Device { key: Key::from_hex(&self.device)?, issuer: Issuer::Org(Key::from_b64(&self.org)?) })
    }
}

/// A Claktory's word that `key` is its agent `agent`'s.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCertificate {
    pub v: u32,
    /// The Claktory's endpoint, 64 hex.
    pub place: String,
    /// The agent's id.
    pub agent: String,
    /// The agent's key, base64url.
    pub key: String,
    pub iat: i64,
}

impl AgentCertificate {
    /// A certificate for `agent`'s key, signed with the Claktory's endpoint
    /// key `claktory`.
    pub fn issue(claktory: &SigningKey, agent: &str, key: &Key, iat: i64) -> String {
        let certificate = AgentCertificate { v: 1, place: public(claktory).hex(), agent: agent.to_owned(), key: key.b64(), iat };
        seal(AGENT_KEY, &serde_json::to_vec(&certificate).unwrap_or_default(), claktory)
    }

    /// The agent `text` certifies `key` for, if the Claktory `claktory`
    /// signed it: as a principal.
    pub fn verify(text: &str, claktory: &Key, key: &Key, now: i64) -> Result<Principal, Refused> {
        let payload = open(AGENT_KEY, text, claktory).ok_or(Refused::Bad)?;
        let certificate: AgentCertificate = serde_json::from_slice(&payload).map_err(|_| Refused::Bad)?;
        if certificate.v != 1 || certificate.place != claktory.hex() {
            return Err(Refused::Bad);
        }
        if certificate.key != key.b64() {
            return Err(Refused::NotThis);
        }
        if certificate.iat > now + SKEW {
            return Err(Refused::Time);
        }
        let principal: Principal =
            format!("agent:{}@{}", certificate.agent, Issuer::Claktory(*claktory)).parse().map_err(|_| Refused::Bad)?;
        Ok(principal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_795_183_320;

    fn pass(org: &SigningKey, device: Key) -> DevicePass {
        DevicePass {
            v: 1,
            org: public(org).b64(),
            device: device.hex(),
            person: "ana@urcompany.com".into(),
            sub: "1077".into(),
            iat: NOW,
            exp: None,
            serial: 1,
        }
    }

    #[test]
    fn a_pass_works_for_its_device_under_its_organization_only() {
        let org = SigningKey::from_bytes(&[7; 32]);
        let other_org = SigningKey::from_bytes(&[8; 32]);
        let device = Key([1; 32]);
        let text = pass(&org, device).issue(&org);
        let checked = DevicePass::verify(&text, &public(&org), &device, NOW + 86_400 * 365).expect("in force, a year on");
        assert_eq!(checked.person().unwrap().to_string(), format!("person:ana@urcompany.com@org.{}", public(&org).b64()));
        assert_eq!(DevicePass::verify(&text, &public(&org), &Key([2; 32]), NOW), Err(Refused::NotThis), "another device");
        assert_eq!(DevicePass::verify(&text, &public(&other_org), &device, NOW), Err(Refused::Bad), "another organization");
        let forged = pass(&org, device).issue(&other_org);
        assert_eq!(DevicePass::verify(&forged, &public(&org), &device, NOW), Err(Refused::Bad), "signed by someone else");
        let (payload, signature) = text.split_once('.').unwrap();
        let mut edited = pass(&org, device);
        edited.person = "boss@urcompany.com".into();
        use base64::Engine;
        let edited =
            format!("{}.{signature}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&edited).unwrap()));
        assert_ne!(payload, edited.split_once('.').unwrap().0);
        assert_eq!(DevicePass::verify(&edited, &public(&org), &device, NOW), Err(Refused::Bad), "a changed person");
    }

    #[test]
    fn a_pass_with_an_end_stops_after_it() {
        let org = SigningKey::from_bytes(&[7; 32]);
        let device = Key([1; 32]);
        let mut ending = pass(&org, device);
        ending.exp = Some(NOW + 3600);
        let text = ending.issue(&org);
        assert!(DevicePass::verify(&text, &public(&org), &device, NOW + 3600 + SKEW).is_ok());
        assert_eq!(DevicePass::verify(&text, &public(&org), &device, NOW + 3600 + SKEW + 1), Err(Refused::Time));
        assert_eq!(DevicePass::verify(&text, &public(&org), &device, NOW - SKEW - 1), Err(Refused::Time), "made in the future");
    }

    #[test]
    fn a_pass_without_a_pinned_account_or_with_a_bad_email_is_refused() {
        let org = SigningKey::from_bytes(&[7; 32]);
        let device = Key([1; 32]);
        for change in [
            |p: &mut DevicePass| p.sub.clear(),
            |p: &mut DevicePass| p.person = "Ana@urcompany.com".into(),
            |p: &mut DevicePass| p.person = "ana".into(),
        ] {
            let mut bad = pass(&org, device);
            change(&mut bad);
            assert_eq!(DevicePass::verify(&bad.issue(&org), &public(&org), &device, NOW), Err(Refused::Bad), "{bad:?}");
        }
    }

    #[test]
    fn an_agents_certificate_names_it_only_for_its_key_and_its_claktory() {
        let claktory = SigningKey::from_bytes(&[3; 32]);
        let agent_key = public(&SigningKey::from_bytes(&[4; 32]));
        let text = AgentCertificate::issue(&claktory, "backend-2", &agent_key, NOW);
        let principal = AgentCertificate::verify(&text, &public(&claktory), &agent_key, NOW).expect("certified");
        assert_eq!(principal, Principal::Agent { id: "backend-2".into(), claktory: public(&claktory) });
        assert_eq!(AgentCertificate::verify(&text, &public(&claktory), &Key([5; 32]), NOW), Err(Refused::NotThis));
        let elsewhere = public(&SigningKey::from_bytes(&[6; 32]));
        assert_eq!(AgentCertificate::verify(&text, &elsewhere, &agent_key, NOW), Err(Refused::Bad));
        let as_pass = text.clone();
        assert_eq!(
            DevicePass::verify(&as_pass, &public(&claktory), &agent_key, NOW),
            Err(Refused::Bad),
            "a certificate never reads as a pass"
        );
        let bad_id = AgentCertificate::issue(&claktory, "../Rivet", &agent_key, NOW);
        assert_eq!(AgentCertificate::verify(&bad_id, &public(&claktory), &agent_key, NOW), Err(Refused::Bad));
    }
}
