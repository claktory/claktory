//! A code that lets someone in (a device's pairing code, a pipe's invite, a
//! move's receive code, a computer's join code) is hidden in whatever an
//! agent reads, whoever wrote it, and each one hidden is told on the
//! channel the code's own Claktory cancels live ones from.

use std::path::Path;

use crate::common::{Client, View, apply_request, create_agent, create_project, send_message, start, temp_dir};
use crate::pipes::{call, idle, select};
use factory_agent::CodeKind;
use zeroize::Zeroizing;

const TOKEN: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
const SECRET: &str = "4b227777d4dd1fc61c6f884f48641d02b4d121d3fd328cb08b5531fcacdabf8a";

/// Every file under `dir` that holds `text`.
fn files_holding(dir: &Path, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if std::fs::read(&path).is_ok_and(|bytes| bytes.windows(text.len()).any(|window| window == text.as_bytes())) {
                found.push(path.display().to_string());
            }
        }
    }
    found
}

/// The person's message and files agents read hold codes: no agent sees
/// one, nothing Claktory keeps holds one, and each is told with its secret
/// part, a live one written alone too.
#[tokio::test]
async fn a_code_said_to_an_agent_or_read_by_it_is_hidden_and_told() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let mut seen = factory.take_code_sightings().expect("the sightings");
    assert!(factory.take_code_sightings().is_none(), "only the first caller gets them");
    factory.set_live_codes(vec![(CodeKind::Move, Zeroizing::new(SECRET.to_owned()))]);
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let site = dir.join("site");
    apply_request(&mut client, &mut view, create_project("Site", &site)).await;
    apply_request(&mut client, &mut view, create_agent("site", "Ana", "")).await;
    apply_request(&mut client, &mut view, create_agent("site", "Bo", "")).await;

    // The person pastes a pairing link.
    apply_request(&mut client, &mut view, select("ana")).await;
    let pairing = format!("factory://?t={TOKEN}&name=Home&e=k51qzi5uqu5dl&color=teal");
    apply_request(&mut client, &mut view, send_message("ana", &format!("Pair my phone with {pairing}"))).await;
    view.follow(&mut client, |view| view.entries.len() >= 2 && idle(view, "ana")).await;
    let shown = format!("{:?}", view.entries);
    assert!(shown.contains("Pair my phone with [pairing code hidden]") && !shown.contains(TOKEN), "{shown}");

    // A file holds a pipe invite, and the live move secret alone.
    let file = site.join("codes.txt");
    std::fs::write(&file, format!("invite: claktory-pipe://?w={TOKEN}&s={SECRET}&e=k51qzi5uqu5dl&x=1767225600\nmove: {SECRET}\n"))
        .expect("the file");
    let read = call(&mut client, &mut view, "ana", "read_file", &serde_json::json!({ "path": file }).to_string()).await;
    assert!(read.contains("invite: [pipe invite hidden]") && read.contains("move: [move code hidden]"), "{read}");
    assert!(!read.contains(SECRET) && !read.contains(TOKEN), "{read}");

    // A join code, read by another agent.
    let worker = format!(
        "claktory-worker:{}",
        base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, format!(r#"{{"e":"k51","c":"prime","t":"{SECRET}"}}"#))
    );
    std::fs::write(&file, format!("{worker}\n")).expect("the file");
    call(&mut client, &mut view, "bo", "read_file", &serde_json::json!({ "path": file }).to_string()).await;
    apply_request(&mut client, &mut view, select("ana")).await;
    let shown = format!("{:?}", view.entries);
    assert!(!shown.contains(SECRET) && !shown.contains(&worker[16..48]), "{shown}");

    let mut told = Vec::new();
    while let Ok(code) = seen.try_recv() {
        told.push((code.kind, code.token.to_string()));
    }
    for expected in [(CodeKind::Pairing, TOKEN), (CodeKind::Pipe, SECRET), (CodeKind::Move, SECRET), (CodeKind::Worker, SECRET)] {
        assert!(told.contains(&(expected.0, expected.1.to_owned())), "{expected:?} wasn't told: {told:?}");
    }

    std::fs::remove_file(&file).expect("the file goes");
    for value in [TOKEN, SECRET] {
        let kept = files_holding(&dir, value);
        assert!(kept.is_empty(), "kept in {kept:?}");
    }
}
