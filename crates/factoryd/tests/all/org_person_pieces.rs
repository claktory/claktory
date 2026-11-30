//! A person's pieces given by name on the org Claktory (the org app's
//! editor of a person's access): only a person changes them, in a view on
//! their own connection; bundles are anyone's with the grant as before;
//! no change leaves the organization without an admin; and every change
//! is put in force as bundle changes are.

use claktory_link::Place;
use claktory_link::document::Scope;
use factoryd::feed;
use serde_json::{Value, json};

use crate::org_apps::{Org, org};
use crate::org_deploy::{as_person, asked_in_view};

/// The org Claktory's grants in force: its version and records.
fn in_force(org: &Org) -> (u64, Vec<Value>) {
    let scope = Scope::Place(Place::Claktory(org.claktory.here));
    let version = feed::held_for_tests(&org.claktory.factory)
        .into_iter()
        .find(|(topic, held, _)| topic == "grants" && *held == scope.to_string())
        .map(|(_, _, version)| version)
        .expect("grants in force");
    let body = feed::document_for_tests(&org.claktory.factory, "grants", &scope).expect("grants");
    (version, body["grants"].as_array().cloned().unwrap_or_default())
}

/// The words that publish the org Claktory's grants as `records`, over
/// what's in force.
fn publish(org: &Org, records: Vec<Value>) -> String {
    let scope = Scope::Place(Place::Claktory(org.claktory.here));
    format!("publish grants {scope} {} {}", in_force(org).0, json!({"grants": records}))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_persons_pieces_are_a_persons_to_give_and_an_admin_always_stays() {
    let org = org().await;
    let factory = org.claktory.factory.clone();
    let place = format!("claktory:{}", org.claktory.here.hex());
    let (ana, bea) = (org.person("ana").to_string(), org.person("bea").to_string());
    org.grant(&[
        json!({"who": org.agent("ivo"), "permission": "org.grants.write"}),
        json!({"who": org.agent("ivo"), "permission": "org.grants.read"}),
        json!({"who": ana, "bundle": "admin"}),
        json!({"who": bea, "bundle": "visitor"}),
    ]);
    let piece = json!({"who": bea, "permission": "org.deploy.write", "place": place});
    let with_piece = |records: &mut Vec<Value>| records.push(piece.clone());

    // An agent with the grant, and a token the same user's programs hold,
    // give no one a piece.
    let refused = "NotGranted only a person changes what a person may do piece by piece, from their device";
    let (_, mut records) = in_force(&org);
    with_piece(&mut records);
    assert_eq!(org.ask("ivo", &publish(&org, records.clone())).await, refused);
    let windows = factory.app_viewer_local_for_test("local", org.person("ana"));
    assert_eq!(asked_in_view(&org, &windows, &publish(&org, records.clone())).await, refused);
    assert_eq!(as_person(&org, "bea", "may org.deploy.write").await, "may false");

    // Ana, in the view on her phone: in force at once, given by her.
    let said = as_person(&org, "ana", &publish(&org, records)).await;
    assert!(said.starts_with("published "), "{said}");
    assert_eq!(as_person(&org, "bea", "may org.deploy.write").await, "may true", "put in force as bundle changes are");
    let (_, records) = in_force(&org);
    let given = records.iter().find(|record| record["permission"] == "org.deploy.write" && record["who"] == bea).expect("given");
    assert_eq!(given["by"], json!(ana), "who gave it");

    // Bundles stay anyone's with the grant: the agent takes Bea's visitor
    // away, leaving her piece as it is.
    let kept: Vec<Value> = records.iter().filter(|record| !(record["who"] == bea && record["bundle"] == "visitor")).cloned().collect();
    let said = org.ask("ivo", &publish(&org, kept)).await;
    assert!(said.starts_with("published "), "{said}");
    assert_eq!(as_person(&org, "ana", "may org.deploy.write").await, "may true");

    // Nor can anyone leave the organization with no one to change its
    // grants: there's always an admin.
    let (_, records) = in_force(&org);
    let no_admins: Vec<Value> = records.iter().filter(|record| record["bundle"] != "admin").cloned().collect();
    let lockout = "Invalid The organization needs at least one admin.";
    assert_eq!(as_person(&org, "ana", &publish(&org, no_admins.clone())).await, lockout);
    assert_eq!(org.ask("ivo", &publish(&org, no_admins)).await, lockout);
}
