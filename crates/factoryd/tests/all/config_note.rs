//! An agent that leaves Claktory's settings file in a state Claktory
//! can't follow hears it in that call's own result, whatever tool wrote
//! the file.

use crate::common::{Client, View, apply_request, create_agent, create_project, home, shell_path, start, temp_dir};
use crate::pipes::call;

#[tokio::test]
async fn a_settings_file_claktory_cant_follow_is_said_in_the_result_of_the_call_that_wrote_it() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Lea", "")).await;
    let config = home(&dir).config_path();
    let settings: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&config).expect("config")).expect("json");
    let copy = |name: &str, settings: &serde_json::Value| {
        let path = dir.join(name);
        std::fs::write(&path, settings.to_string()).expect("write");
        format!(r#"{{"command":"cp {} {}"}}"#, shell_path(&path), shell_path(&config))
    };

    // A project written without its path, by bash.
    let mut lab = settings.clone();
    lab["projects"].as_array_mut().expect("projects").push(serde_json::json!({"id": "lab", "name": "Lab", "agents": ["lea"]}));
    let said = call(&mut client, &mut view, "lea", "bash", &copy("lab.json", &lab)).await;
    assert!(
        said.contains("Claktory can't use its settings file as it is now: config.json is not valid: missing field `path`"),
        "{said}"
    );
    assert!(said.contains("It keeps the last good settings until the file is fixed."), "{said}");

    // Given a path to a folder that isn't there, and a key Claktory
    // doesn't have for putting an agent on a computer.
    lab["projects"][1]["path"] = "lab".into();
    let lea = lab["agents"].as_array_mut().expect("agents").iter_mut().find(|agent| agent["id"] == "lea").expect("lea");
    lea["computer"] = "primex".into();
    let said = call(&mut client, &mut view, "lea", "bash", &copy("fixed.json", &lab)).await;
    assert!(
        said.contains("Claktory doesn't know these settings in its settings file, so they do nothing: projects[lab].agents, agents[lea].computer."),
        "{said}"
    );
    let folder = format!("Project Lab's folder {} isn't there: make it (mkdir -p), or fix its path.", home(&dir).root().join("lab").display());
    assert!(said.contains(&folder), "{said}");

    // What it was already told isn't said again; a change Claktory
    // follows says nothing.
    let lea = lab["agents"].as_array_mut().expect("agents").iter_mut().find(|agent| agent["id"] == "lea").expect("lea");
    lea["role"] = "Writer".into();
    let said = call(&mut client, &mut view, "lea", "bash", &copy("role.json", &lab)).await;
    assert!(!said.contains("Claktory"), "{said}");
    let said = call(&mut client, &mut view, "lea", "bash", r#"{"command":"echo nothing"}"#).await;
    assert!(!said.contains("Claktory"), "{said}");
}
