//! A connection's requests fit in a debug build's stack, with room to spare.
//! A debug build gives every temporary of an async fn's poll its own place
//! on the stack, so a request handled inline in a big function costs every
//! request that much more.

use crate::common::{Client, View, apply_request, create_agent, create_project, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, client_message};

/// Well under the 2 MiB a test's thread (and a tokio worker) gets.
const STACK: usize = 1024 * 1024;

fn idle(view: &View, id: &str) -> bool {
    let agent = view.agent(id);
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

#[test]
fn a_connection_and_an_agents_reply_fit_in_half_a_test_threads_stack() {
    let run = std::thread::Builder::new().stack_size(STACK).spawn(|| {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        runtime.block_on(Box::pin(async {
            let dir = temp_dir();
            let (addr, _factory) = start(&dir).await;
            let (mut client, workspace, _) = Client::connect(addr).await;
            let mut view = View { workspace, ..View::default() };
            apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
            apply_request(&mut client, &mut view, create_agent("site", "Builder", "")).await;
            let rename = v1::UpdateAgent { agent_id: "builder".into(), role: Some("Backend".into()), ..Default::default() };
            apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(rename)).await;
            apply_request(&mut client, &mut view, send_message("builder", "hello")).await;
            view.follow(&mut client, |view| view.entries.len() == 2 && idle(view, "builder")).await;
            let settings = v1::UpdateSettings { name: Some("Claktory".into()), ..Default::default() };
            apply_request(&mut client, &mut view, client_message::Body::UpdateSettings(settings)).await;
        }));
    });
    run.expect("a thread").join().expect("the requests ran");
}
