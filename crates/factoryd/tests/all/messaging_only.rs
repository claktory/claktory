//! Whom an agent messages in its own project: anyone there, or only those
//! it chose, and its lead always. The choice is its own: it never changes
//! who messages it.

use crate::common::{Client, View, apply_request, create_agent, create_project, start, temp_dir};
use crate::pipes::call;
use factory_protocol::v1::{self, client_message, server_message::Body};

/// Site with Lea, Bo (who reports to Lea), Max and Cy.
async fn setup() -> (Client, View) {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    for name in ["Lea", "Bo", "Max", "Cy"] {
        apply_request(&mut client, &mut view, create_agent("site", name, "")).await;
    }
    let lead = v1::UpdateAgent { agent_id: "bo".into(), lead_id: Some("lea".into()), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(lead)).await;
    (client, view)
}

fn update(agent: &str, option: &str, value: v1::OptionValue) -> client_message::Body {
    let change = v1::ExtensionChange { id: "agents".into(), option_id: option.into(), value: Some(value), ..Default::default() };
    client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: agent.into(), extension: Some(change), ..Default::default() })
}

/// `agent` messages only `others` in its project, or anyone there again
/// with None.
async fn only(client: &mut Client, view: &mut View, agent: &str, others: Option<&[&str]>) {
    if let Some(others) = others {
        let chosen = v1::OptionValue { agent_ids: others.iter().map(|other| (*other).to_owned()).collect(), ..Default::default() };
        let reply = apply_request(client, view, update(agent, "in_project", chosen)).await;
        assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    }
    let on = v1::OptionValue { on: others.is_some(), ..Default::default() };
    let reply = apply_request(client, view, update(agent, "in_project_only", on)).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
}

/// Whom `agent`'s agents_status lists, by id.
async fn listed(client: &mut Client, view: &mut View, agent: &str) -> Vec<String> {
    let status = call(client, view, agent, "agents_status", "{}").await;
    status.lines().filter_map(|line| line.split_whitespace().next()).map(str::to_owned).collect()
}

/// Whether a send went (the agent may be working, and read it later).
fn sent(said: &str) -> bool {
    said.starts_with("Sent")
}

#[tokio::test]
async fn an_agents_list_says_whom_it_messages_and_never_who_messages_it() {
    let (mut client, mut view) = setup().await;
    // No list: everyone in the project, as always.
    assert_eq!(listed(&mut client, &mut view, "bo").await, ["lea", "max", "cy"]);
    assert!(sent(&call(&mut client, &mut view, "bo", "agents_send", r#"{"to": "cy", "text": "Hi."}"#).await));

    only(&mut client, &mut view, "bo", Some(&["max"])).await;
    // Max, and its lead Lea, without naming her.
    assert_eq!(listed(&mut client, &mut view, "bo").await, ["lea", "max"]);
    let refused = call(&mut client, &mut view, "bo", "agents_send", r#"{"to": "cy", "text": "Hi again."}"#).await;
    assert_eq!(refused, "No agent you can message is called \"cy\"; you can message: lea, max.");
    assert!(sent(&call(&mut client, &mut view, "bo", "agents_send", r#"{"to": "lea", "text": "Status."}"#).await));
    // Its quiet copies go to its lead the same way.
    let copied = call(&mut client, &mut view, "bo", "agents_send", r#"{"to": "max", "text": "Over to you.", "copy_lead": true}"#).await;
    assert!(sent(&copied) && copied.ends_with("\nCopied quietly to Lea."), "{copied}");

    // The others still message Bo: its list is only its own.
    assert!(sent(&call(&mut client, &mut view, "cy", "agents_send", r#"{"to": "bo", "text": "Ping."}"#).await));
    assert_eq!(listed(&mut client, &mut view, "cy").await, ["lea", "bo", "max"]);

    // Max messages only Bo, and has no lead to reach.
    only(&mut client, &mut view, "max", Some(&["bo"])).await;
    let refused = call(&mut client, &mut view, "max", "agents_send", r#"{"to": "lea", "text": "Hi."}"#).await;
    assert_eq!(refused, "No agent you can message is called \"lea\"; you can message: bo.");
    assert!(sent(&call(&mut client, &mut view, "lea", "agents_send", r#"{"to": "max", "text": "Hi."}"#).await));

    // Bo's only choice deleted: it still messages only its lead.
    apply_request(&mut client, &mut view, client_message::Body::DeleteAgent(v1::DeleteAgent { agent_id: "max".into() })).await;
    assert_eq!(listed(&mut client, &mut view, "bo").await, ["lea"]);

    // Turned off, everyone again.
    only(&mut client, &mut view, "bo", None).await;
    assert!(sent(&call(&mut client, &mut view, "bo", "agents_send", r#"{"to": "cy", "text": "Back."}"#).await));
}

/// The chosen agents are its own project's: one from another project is
/// refused, and `also`, which reaches other projects, refuses its own.
#[tokio::test]
async fn only_its_own_projects_agents_can_be_chosen() {
    let (mut client, mut view) = setup().await;
    let dir = temp_dir();
    apply_request(&mut client, &mut view, create_project("Lab", &dir.join("lab"))).await;
    apply_request(&mut client, &mut view, create_agent("lab", "Ola", "")).await;
    let agents = view.workspace.extensions.iter().find(|extension| extension.id == "agents").expect("Messaging");
    let within: Vec<(&str, bool)> = agents.options.iter().map(|option| (option.id.as_str(), option.within_project)).collect();
    assert!(within.contains(&("in_project", true)) && within.contains(&("also", false)), "{within:?}");
    let unless: Vec<(&str, &str)> =
        agents.options.iter().map(|option| (option.id.as_str(), option.includes_project_unless.as_str())).collect();
    assert!(unless.contains(&("also", "in_project_only")) && unless.contains(&("in_project", "")), "{unless:?}");

    only(&mut client, &mut view, "bo", Some(&["max"])).await;
    let chosen = v1::OptionValue { agent_ids: vec!["max".into(), "ola".into()], ..Default::default() };
    let reply = apply_request(&mut client, &mut view, update("bo", "in_project", chosen)).await;
    let Body::Error(error) = reply else { panic!("{reply:?}") };
    assert!(error.message.contains("agents in its own project, Site, and Ola isn't"), "{}", error.message);
    assert_eq!(view.agent("bo").extensions[0].options["in_project"].agent_ids, ["max"]);

    let also = v1::OptionValue { agent_ids: vec!["ola".into(), "cy".into()], ..Default::default() };
    let reply = apply_request(&mut client, &mut view, update("bo", "also", also)).await;
    let Body::Error(error) = reply else { panic!("{reply:?}") };
    assert!(error.message.contains("agents outside its own project, Site, and Cy is in it"), "{}", error.message);
    let also = v1::OptionValue { agent_ids: vec!["ola".into()], ..Default::default() };
    let reply = apply_request(&mut client, &mut view, update("bo", "also", also)).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    assert_eq!(listed(&mut client, &mut view, "bo").await, ["lea", "max", "ola"]);
    assert_eq!(view.agent("bo").extensions[0].options["also"].agent_ids, ["ola"]);
    assert!(sent(&call(&mut client, &mut view, "bo", "agents_send", r#"{"to": "ola", "text": "Hi."}"#).await));
}
