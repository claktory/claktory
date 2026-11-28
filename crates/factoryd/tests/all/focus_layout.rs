//! Focus mode's layout on each device: the list, and the agent's
//! conversation beside requests and beside reviews, kept in the backend so
//! the device opens it as it left it.

use crate::common::{Client, View, apply_request, start, temp_dir};
use factory_protocol::v1::{self, client_message, server_message::Body};

fn set(list: Option<bool>, conversation: Option<bool>, review_conversation: Option<bool>) -> client_message::Body {
    client_message::Body::SetFocusLayout(v1::SetFocusLayout {
        show_list: list,
        show_conversation: conversation,
        show_review_conversation: review_conversation,
    })
}

fn layouts(view: &View) -> Vec<(String, bool, bool, bool)> {
    view.workspace
        .settings
        .clone()
        .expect("settings")
        .focus_layouts
        .into_iter()
        .map(|layout| (layout.device, layout.show_list, layout.show_conversation, layout.show_review_conversation))
        .collect()
}

#[tokio::test]
async fn each_device_keeps_its_own_focus_layout_and_the_defaults_are_no_row() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    assert!(layouts(&view).is_empty(), "no device changed it");

    // Hiding the conversation beside requests keeps the rest at their
    // defaults: the list shown, the conversation hidden beside reviews.
    let reply = apply_request(&mut client, &mut view, set(None, Some(false), None)).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    assert_eq!(layouts(&view), [("local".to_owned(), true, false, false)]);
    // Each change sets only its own switch.
    apply_request(&mut client, &mut view, set(Some(false), None, Some(true))).await;
    assert_eq!(layouts(&view), [("local".to_owned(), false, false, true)]);

    // Kept across a restart.
    drop(client);
    drop(factory);
    let (addr, factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    assert_eq!(layouts(&view), [("local".to_owned(), false, false, true)]);

    // Back to the defaults, the device isn't listed.
    apply_request(&mut client, &mut view, set(Some(true), Some(true), Some(false))).await;
    assert!(layouts(&view).is_empty(), "{:?}", layouts(&view));
    drop(factory);
}
