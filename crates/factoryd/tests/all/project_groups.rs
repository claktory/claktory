//! Project groups: projects gathered under named rows in the sidebar that
//! fold away the same on every device, kept in config.json and arranged by
//! the person or by Rivet. Arrangement only, so messaging, leads and
//! archiving work as before; deleting a group keeps its projects.

use std::sync::Arc;

use crate::common::{Client, MODEL, Scripted, View, apply_request, create_agent, create_project, start_with_models, temp_dir};
use crate::pipes::call;
use factory_protocol::v1::{self, ErrorCode, client_message::Body as Request, server_message::Body};

fn group_named<'a>(view: &'a View, name: &str) -> &'a v1::ProjectGroup {
    view.workspace.project_groups.iter().find(|group| group.name == name).expect("the group")
}

fn names(view: &View) -> Vec<String> {
    view.workspace.project_groups.iter().map(|group| group.name.clone()).collect()
}

fn group_of(view: &View, project: &str) -> String {
    view.workspace.projects.iter().find(|known| known.id == project).expect("the project").group_id.clone()
}

fn ack(reply: Body) {
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
}

async fn refused(client: &mut Client, view: &mut View, request: Request) -> (ErrorCode, String) {
    match apply_request(client, view, request).await {
        Body::Error(error) => (error.code(), error.message),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn create(name: &str, project: &str) -> Request {
    Request::CreateProjectGroup(v1::CreateProjectGroup { name: name.into(), project_id: project.into() })
}

fn set(project: &str, group: &str) -> Request {
    Request::SetProjectGroup(v1::SetProjectGroup { project_id: project.into(), group_id: group.into() })
}

fn move_before(group: &str, before: &str) -> Request {
    Request::MoveProjectGroup(v1::MoveProjectGroup { group_id: group.into(), before_id: before.into() })
}

/// A Claktory whose Rivet runs on the scripted model, with Site, Shop and
/// Lab.
async fn setup(dir: &std::path::Path) -> (std::net::SocketAddr, Arc<factoryd::Factory>, Client, View) {
    std::fs::create_dir_all(dir.join("home")).expect("home");
    let config = serde_json::json!({
        "agents": [{"id": "rivet", "name": "Rivet", "model": MODEL, "effort": "off", "extensions": {"agents": {"admin": true}}}],
    });
    std::fs::write(dir.join("home/config.json"), config.to_string()).expect("config");
    let (addr, factory) = start_with_models(dir, Arc::new(Scripted::signed_in())).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    for name in ["Site", "Shop", "Lab"] {
        ack(apply_request(&mut client, &mut view, create_project(name, &dir.join(name.to_lowercase()))).await);
    }
    (addr, factory, client, view)
}

fn saved(dir: &std::path::Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("home/config.json")).expect("config")).expect("JSON")
}

#[tokio::test]
async fn projects_gather_into_groups_that_fold_away_and_deleting_one_keeps_its_projects() {
    let dir = temp_dir();
    let (addr, _factory, mut client, mut view) = setup(&dir).await;
    assert!(view.workspace.project_groups.is_empty());
    assert!(saved(&dir).get("project_groups").is_none(), "written only once there's one");

    // Move to group… → New group… from Site: made with Site in it, open.
    ack(apply_request(&mut client, &mut view, create("  Clients\nwork ", "site")).await);
    let clients = group_named(&view, "Clients work").clone();
    assert_eq!((clients.collapsed, clients.position), (false, 0));
    assert!(clients.created_ms > 0);
    assert_eq!((group_of(&view, "site"), group_of(&view, "shop")), (clients.id.clone(), String::new()));

    // Names: one line, needed, and one each whatever the case.
    let refusal = |message: &str| (ErrorCode::InvalidRequest, message.to_owned());
    assert_eq!(refused(&mut client, &mut view, create(" \n ", "")).await, refusal("Give the group a name."));
    assert_eq!(
        refused(&mut client, &mut view, create("clients WORK", "")).await,
        refusal("There's already a group named clients WORK.")
    );
    assert_eq!(refused(&mut client, &mut view, create("Ghosts", "nowhere")).await.0, ErrorCode::NotFound);
    assert_eq!(names(&view), ["Clients work"], "nothing made by a refusal");

    // A new group goes first.
    ack(apply_request(&mut client, &mut view, create("Internal", "")).await);
    let internal = group_named(&view, "Internal").clone();
    assert_eq!(names(&view), ["Internal", "Clients work"]);
    assert_eq!(view.workspace.project_groups.iter().map(|group| group.position).collect::<Vec<_>>(), [0, 1]);

    // In and out; a project is in one group at most.
    ack(apply_request(&mut client, &mut view, set("shop", &clients.id)).await);
    ack(apply_request(&mut client, &mut view, set("lab", &clients.id)).await);
    ack(apply_request(&mut client, &mut view, set("lab", &internal.id)).await);
    assert_eq!((group_of(&view, "shop"), group_of(&view, "lab")), (clients.id.clone(), internal.id.clone()));
    ack(apply_request(&mut client, &mut view, set("lab", "")).await);
    assert_eq!(group_of(&view, "lab"), "");
    assert_eq!(refused(&mut client, &mut view, set("nowhere", &clients.id)).await.0, ErrorCode::NotFound);

    // Dragged into order; a drag from a list that changed is refused.
    ack(apply_request(&mut client, &mut view, move_before(&internal.id, "")).await);
    assert_eq!(names(&view), ["Clients work", "Internal"]);
    ack(apply_request(&mut client, &mut view, move_before(&internal.id, &clients.id)).await);
    assert_eq!(names(&view), ["Internal", "Clients work"]);
    assert_eq!(
        refused(&mut client, &mut view, move_before(&clients.id, "group-gone")).await,
        refusal("The list changed while you were dragging. Try again.")
    );
    assert_eq!(names(&view), ["Internal", "Clients work"]);

    // Renamed, it keeps its place and its projects.
    let rename = Request::RenameProjectGroup(v1::RenameProjectGroup { group_id: clients.id.clone(), name: "Clients".into() });
    ack(apply_request(&mut client, &mut view, rename).await);
    assert_eq!(names(&view), ["Internal", "Clients"]);
    assert_eq!(group_of(&view, "site"), clients.id);

    // Folded, the same on every device.
    let fold = Request::SetProjectGroupCollapsed(v1::SetProjectGroupCollapsed { group_id: clients.id.clone(), collapsed: true });
    ack(apply_request(&mut client, &mut view, fold).await);
    assert!(group_named(&view, "Clients").collapsed);
    let (_other, workspace, _) = Client::connect(addr).await;
    assert!(workspace.project_groups.iter().any(|group| group.id == clients.id && group.collapsed), "another device sees it folded");

    // Kept in config.json, the groups in order with their projects.
    let written = saved(&dir);
    assert_eq!(written["project_groups"][0]["name"], "Internal");
    assert_eq!(written["project_groups"][1]["projects"], serde_json::json!(["site", "shop"]));

    // Deleting a group keeps its projects, outside any group; a device
    // still showing it is told it's gone.
    let delete = Request::DeleteProjectGroup(v1::DeleteProjectGroup { group_id: clients.id.clone() });
    ack(apply_request(&mut client, &mut view, delete.clone()).await);
    assert_eq!(names(&view), ["Internal"]);
    assert_eq!((group_of(&view, "site"), group_of(&view, "shop")), (String::new(), String::new()));
    assert_eq!(view.workspace.projects.len(), 3, "its projects stay");
    let gone = (ErrorCode::NotFound, "That group was deleted.".to_owned());
    assert_eq!(refused(&mut client, &mut view, delete).await, gone);
    assert_eq!(refused(&mut client, &mut view, set("site", &clients.id)).await, gone);
    let stale = Request::SetProjectGroupCollapsed(v1::SetProjectGroupCollapsed { group_id: clients.id.clone(), collapsed: false });
    assert_eq!(refused(&mut client, &mut view, stale).await, gone);

    // A deleted project leaves its group.
    ack(apply_request(&mut client, &mut view, set("lab", &internal.id)).await);
    ack(apply_request(&mut client, &mut view, Request::DeleteProject(v1::DeleteProject { project_id: "lab".into() })).await);
    assert_eq!(saved(&dir)["project_groups"][0].get("projects"), None);
}

#[tokio::test]
async fn groups_and_folds_stay_after_a_restart() {
    let dir = temp_dir();
    let (_addr, _factory, mut client, mut view) = setup(&dir).await;
    ack(apply_request(&mut client, &mut view, create("Clients", "site")).await);
    let clients = group_named(&view, "Clients").clone();
    let fold = Request::SetProjectGroupCollapsed(v1::SetProjectGroupCollapsed { group_id: clients.id.clone(), collapsed: true });
    ack(apply_request(&mut client, &mut view, fold).await);
    let (addr, _again) = start_with_models(&dir, Arc::new(Scripted::signed_in())).await;
    let (_client, workspace, _) = Client::connect(addr).await;
    let after = View { workspace, ..View::default() };
    assert_eq!(group_named(&after, "Clients"), &v1::ProjectGroup { collapsed: true, ..clients });
    assert_eq!(group_of(&after, "site"), group_named(&after, "Clients").id);
}

/// Written by hand (or by Rivet editing the file), a project listed twice
/// stays in the first group, and one that doesn't exist is left out.
#[tokio::test]
async fn the_settings_file_lists_each_project_once() {
    let dir = temp_dir();
    let (_addr, _factory, mut client, mut view) = setup(&dir).await;
    let path = dir.join("home/config.json");
    let mut config = saved(&dir);
    config["project_groups"] = serde_json::json!([
        {"id": "group-a", "name": "A", "projects": ["site", "ghost"]},
        {"id": "group-b", "name": "B", "projects": ["site", "shop"]},
    ]);
    std::fs::write(&path, serde_json::to_vec_pretty(&config).expect("JSON")).expect("written");
    view.follow(&mut client, |view| view.workspace.project_groups.len() == 2).await;
    assert_eq!((group_of(&view, "site"), group_of(&view, "shop")), ("group-a".to_owned(), "group-b".to_owned()));
    let written = saved(&dir);
    assert_eq!(written["project_groups"][0]["projects"], serde_json::json!(["site"]));
    assert_eq!(written["project_groups"][1]["projects"], serde_json::json!(["shop"]));
}

/// Grouping arranges the sidebar only: whom agents can message, their leads
/// and archiving are the same in a group as out of one.
#[tokio::test]
async fn grouping_changes_nothing_about_messaging_leads_or_archiving() {
    let dir = temp_dir();
    let (_addr, _factory, mut client, mut view) = setup(&dir).await;
    for (project, name) in [("site", "Mike"), ("site", "Sam"), ("shop", "Zoe")] {
        ack(apply_request(&mut client, &mut view, create_agent(project, name, "")).await);
    }
    let lead = v1::UpdateAgent { agent_id: "sam".into(), lead_id: Some("mike".into()), ..Default::default() };
    ack(apply_request(&mut client, &mut view, Request::UpdateAgent(lead)).await);
    let agents = |view: &View| {
        view.workspace.agents.iter().map(|agent| (agent.id.clone(), agent.project_id.clone(), agent.lead_id.clone())).collect::<Vec<_>>()
    };
    let projects = |view: &View| {
        view.workspace.projects.iter().map(|project| (project.id.clone(), project.archived, project.path.clone())).collect::<Vec<_>>()
    };
    let to_zoe = r#"{"to": "zoe", "text": "Hi"}"#;
    let refused_before = call(&mut client, &mut view, "mike", "agents_send", to_zoe).await;
    assert!(!refused_before.starts_with("Sent"), "Zoe is in another project: {refused_before}");
    let (agents_before, projects_before) = (agents(&view), projects(&view));

    // Site and Shop in one group: Mike still can't message Zoe.
    ack(apply_request(&mut client, &mut view, create("Clients", "site")).await);
    let clients = group_named(&view, "Clients").id.clone();
    ack(apply_request(&mut client, &mut view, set("shop", &clients)).await);
    assert_eq!(call(&mut client, &mut view, "mike", "agents_send", to_zoe).await, refused_before);
    assert_eq!((agents(&view), projects(&view)), (agents_before.clone(), projects_before));

    // Archived, a project keeps its group and nothing else changes; it
    // comes back to the group when unarchived.
    let archive = |archived: bool| Request::UpdateProject(v1::UpdateProject { project_id: "shop".into(), archived: Some(archived), ..Default::default() });
    ack(apply_request(&mut client, &mut view, archive(true)).await);
    assert_eq!(group_of(&view, "shop"), clients);
    ack(apply_request(&mut client, &mut view, archive(false)).await);
    assert_eq!(group_of(&view, "shop"), clients);
    ack(apply_request(&mut client, &mut view, set("shop", "")).await);
    assert!(!view.workspace.projects.iter().any(|project| project.archived));
    assert_eq!(agents(&view), agents_before);
}

#[tokio::test]
async fn rivet_arranges_projects_into_groups() {
    let dir = temp_dir();
    let (_addr, _factory, mut client, mut view) = setup(&dir).await;
    let said = call(&mut client, &mut view, "rivet", "projects_group", r#"{"action": "create", "name": "Clients", "project": "Site"}"#).await;
    assert_eq!(said, "Made the group Clients, first among the groups, and moved Site to it.");
    view.follow(&mut client, |view| view.workspace.project_groups.len() == 1).await;
    let clients = group_named(&view, "Clients").id.clone();
    assert_eq!(group_of(&view, "site"), clients);

    let said = call(&mut client, &mut view, "rivet", "projects_group", r#"{"action": "move", "project": "shop", "group": "clients"}"#).await;
    assert_eq!(said, "Moved Shop to the group Clients.");
    let said = call(&mut client, &mut view, "rivet", "projects_group", r#"{"action": "create", "name": "Internal"}"#).await;
    assert_eq!(said, "Made the group Internal, first among the groups. Move projects to it with action move.");
    let said = call(&mut client, &mut view, "rivet", "projects_group", r#"{"action": "order", "group": "Internal"}"#).await;
    assert_eq!(said, "Put the group Internal last.");
    let said = call(&mut client, &mut view, "rivet", "projects_group", r#"{"action": "rename", "group": "Internal", "name": "Ours"}"#).await;
    assert_eq!(said, "Renamed the group Internal to Ours.");
    view.follow(&mut client, |view| names(view) == ["Clients", "Ours"]).await;
    assert_eq!(group_of(&view, "shop"), clients);

    let said = call(&mut client, &mut view, "rivet", "projects_group", r#"{"action": "move", "project": "Site", "group": ""}"#).await;
    assert_eq!(said, "Moved Site out of its group.");
    let said = call(&mut client, &mut view, "rivet", "projects_group", r#"{"action": "delete", "group": "Clients"}"#).await;
    assert_eq!(said, "Deleted the group Clients; its project stays, outside any group.");
    view.follow(&mut client, |view| names(view) == ["Ours"]).await;
    assert_eq!((group_of(&view, "site"), group_of(&view, "shop")), (String::new(), String::new()));

    let said = call(&mut client, &mut view, "rivet", "projects_group", r#"{"action": "move", "project": "Shop", "group": "Nowhere"}"#).await;
    assert!(said.contains("There's no group \"Nowhere\""), "{said}");
    let said = call(&mut client, &mut view, "rivet", "projects_group", r#"{"action": "create", "name": "ours"}"#).await;
    assert!(said.contains("There's already a group named ours."), "{said}");
}
