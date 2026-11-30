//! The member app against a stand-in host holding a member Claktory's
//! documents.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::*;

const HERE: &str = "0000000000000000000000000000000000000000000000000000000000000002";

fn place() -> String {
    format!("claktory:{HERE}")
}

struct Stand {
    docs: BTreeMap<(String, String), Value>,
    driver: Option<String>,
    texts: BTreeMap<String, String>,
}

impl Stand {
    fn new() -> Self {
        let mut docs = BTreeMap::new();
        docs.insert(("directory".into(), "*".into()), json!({"name": "Acme", "places": [{"id": HERE, "name": "Sales", "role": "member"}]}));
        docs.insert(("people".into(), "*".into()), json!({"people": [{"email": "ana@acme.com", "name": "Ana"}, {"email": "bo@acme.com", "name": "Bo"}]}));
        docs.insert(("grants".into(), place()), json!({"grants": [
            {"who": "person:ana@acme.com@org.K", "bundle": "owner", "place": place()},
            {"who": "person:bo@acme.com@org.K", "bundle": "visitor", "place": place()}]}));
        docs.insert(("settings".into(), place()), json!({"pipes": "org", "providers": {"kinds": ["anthropic", "openai-codex"], "org_email_only": true}}));
        Stand { docs, driver: Some("person:ana@acme.com@org.K".into()), texts: BTreeMap::new() }
    }

    fn lines(&self) -> Vec<String> {
        ["part", "owner", "visitors", "can_use", "pipes", "providers", "updates", "shared"].iter().filter_map(|id| self.texts.get(*id).cloned()).collect()
    }
}

impl Host for Stand {
    fn push_view(&mut self, _surface: &str, message: &Value) -> Result<(), String> {
        let body = message.get("createSurface").or_else(|| message.get("updateComponents")).unwrap();
        for component in body["components"].as_array().unwrap() {
            if let Some(text) = component["text"].as_str() {
                self.texts.insert(component["id"].as_str().unwrap().into(), text.into());
            }
        }
        Ok(())
    }

    fn log(&mut self, _level: Level, _message: &str) {}

    fn membership(&mut self) -> Option<Membership> {
        Some(Membership { org: "K".into(), here: HERE.into() })
    }

    fn driver(&mut self) -> Option<String> {
        self.driver.clone()
    }

    fn read(&mut self, topic: &str, scope: &str) -> Result<Option<Value>, OrgError> {
        if self.driver.is_none() {
            return Err(OrgError::NoDriver);
        }
        Ok(self.docs.get(&(topic.to_owned(), scope.to_owned())).cloned())
    }
}

#[test]
fn the_owner_reads_what_the_organization_set() {
    let mut stand = Stand::new();
    App::default().view_open(&mut stand, "main", "s").unwrap();
    assert_eq!(
        stand.lines(),
        [
            "Sales is part of Acme.",
            "Owner: Ana (you)",
            "Visitor: Bo",
            "Can use: Everything",
            "Pipes: Only within Acme",
            "Providers: Anthropic, OpenAI · only Acme accounts",
            "Updates: Acme updates this Claktory.",
            "Shared with Acme: Acme hasn't set this",
        ]
    );
}

#[test]
fn a_change_shows_in_the_open_view() {
    let mut stand = Stand::new();
    let mut app = App::default();
    app.view_open(&mut stand, "main", "s").unwrap();
    stand.docs.insert(("update".into(), place()), json!({"version": "v0.1.40", "not_before": 0}));
    stand.docs.insert(("grants".into(), place()), json!({"grants": [{"who": "person:ana@acme.com@org.K", "bundle": "message_app_only", "place": place()}]}));
    app.on_document(&mut stand, "s");
    let lines = stand.lines();
    assert!(lines.contains(&"Updates: Acme updates this Claktory. Allowed now: v0.1.40.".to_owned()), "{lines:?}");
    assert!(lines.contains(&"Can use: Messages only".to_owned()), "{lines:?}");
}

#[test]
fn a_record_for_another_place_isnt_shown_as_this_ones() {
    let mut stand = Stand::new();
    stand.docs.insert(("grants".into(), place()), json!({"grants": [{"who": "person:bo@acme.com@org.K", "bundle": "owner", "place": "claktory:elsewhere"}]}));
    App::default().view_open(&mut stand, "main", "s").unwrap();
    assert!(stand.lines().contains(&"Owner: No owner".to_owned()));
}
