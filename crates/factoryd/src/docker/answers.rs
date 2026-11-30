//! Engine answers narrowed to the agent's own before they go back: the
//! event stream, the disk use summary and the network list.

use bytes::Bytes;
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Frame, Incoming};
use serde_json::Value;

use super::engine::{self, Engine};
use super::proxy::Body;
use super::rules::{LABEL, Names};

/// The most of one event line kept while waiting for its end.
const LINE_MOST: usize = 1 << 20;

/// Whether an event line is about one of `agent`'s objects: its actor
/// carries the agent's label.
fn own_event(line: &[u8], agent: &str) -> bool {
    serde_json::from_slice::<Value>(line).is_ok_and(|event| event["Actor"]["Attributes"][LABEL].as_str() == Some(agent))
}

/// The engine's event stream with only the agent's own events: the
/// engine was asked for those alone, and each line is checked again.
pub(crate) fn events(body: Incoming, agent: String) -> Body {
    struct Reading {
        body: Incoming,
        buffer: Vec<u8>,
        agent: String,
        ended: bool,
    }
    let stream = futures_util::stream::unfold(Reading { body, buffer: Vec::new(), agent, ended: false }, |mut reading| async move {
        loop {
            if let Some(at) = reading.buffer.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = reading.buffer.drain(..=at).collect();
                if own_event(&line, &reading.agent) {
                    return Some((Ok(Frame::data(Bytes::from(line))), reading));
                }
                continue;
            }
            if reading.ended {
                return None;
            }
            match reading.body.frame().await {
                None => {
                    reading.ended = true;
                    let rest = std::mem::take(&mut reading.buffer);
                    if !rest.is_empty() && own_event(&rest, &reading.agent) {
                        return Some((Ok(Frame::data(Bytes::from(rest))), reading));
                    }
                    return None;
                }
                Some(Err(error)) => {
                    reading.ended = true;
                    return Some((Err(Box::new(error) as Box<dyn std::error::Error + Send + Sync>), reading));
                }
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        reading.buffer.extend_from_slice(&data);
                        if reading.buffer.len() > LINE_MOST && !reading.buffer.contains(&b'\n') {
                            reading.buffer.clear();
                        }
                    }
                }
            }
        }
    });
    StreamBody::new(stream).boxed()
}

/// `/system/df`'s answer with only the agent's images, containers and
/// volumes, and no build cache (whose entries aren't anyone's).
pub(crate) fn system_df(bytes: &Bytes, names: &Names) -> Bytes {
    let Ok(mut df) = serde_json::from_slice::<Value>(bytes) else { return Bytes::from_static(b"{}") };
    let labelled = |item: &Value, labels: &str| item[labels][LABEL].as_str() == Some(names.agent());
    if let Some(images) = df["Images"].as_array_mut() {
        images.retain(|image| {
            labelled(image, "Labels")
                || image["RepoTags"].as_array().is_some_and(|tags| !tags.is_empty() && tags.iter().all(|tag| tag.as_str().is_some_and(|tag| names.image(tag))))
        });
    }
    for (list, labels) in [("Containers", "Labels"), ("Volumes", "Labels")] {
        if let Some(items) = df[list].as_array_mut() {
            items.retain(|item| labelled(item, labels));
        }
    }
    if df.get("BuildCache").is_some() {
        df["BuildCache"] = Value::Array(Vec::new());
    }
    Bytes::from(df.to_string())
}

/// The network list (asked for the agent's alone) with the engine's
/// default network added, which every container may join.
pub(crate) async fn networks(engine: &Engine, bytes: &Bytes) -> Bytes {
    let Ok(Value::Array(mut list)) = serde_json::from_slice::<Value>(bytes) else { return bytes.clone() };
    let default = match engine.kind {
        engine::Kind::Docker => "bridge",
        engine::Kind::Podman => "podman",
    };
    if !list.iter().any(|network| network["Name"] == default)
        && let Ok(network) = engine::json(&engine.socket, &format!("/networks/{default}")).await
    {
        list.push(network);
    }
    Bytes::from(Value::Array(list).to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_event_is_the_agent_s_by_its_label() {
        let mine = json!({"Type": "container", "Actor": {"Attributes": {"claktory.agent": "mia", "name": "claktory-mia_web"}}});
        let theirs = json!({"Type": "container", "Actor": {"Attributes": {"claktory.agent": "bo"}}});
        let image = json!({"Type": "image", "Actor": {"Attributes": {"name": "postgres:16"}}});
        assert!(own_event(mine.to_string().as_bytes(), "mia"));
        assert!(!own_event(theirs.to_string().as_bytes(), "mia"));
        assert!(!own_event(image.to_string().as_bytes(), "mia"));
    }

    #[test]
    fn disk_use_shows_only_the_agent_s() {
        let df = json!({
            "LayersSize": 10,
            "Images": [{"RepoTags": ["postgres:16"]}, {"RepoTags": ["claktory-mia/app:1"]}, {"RepoTags": [], "Labels": {"claktory.agent": "mia"}}],
            "Containers": [{"Labels": {"claktory.agent": "mia"}}, {"Labels": {}}],
            "Volumes": [{"Labels": null}, {"Labels": {"claktory.agent": "mia"}}],
            "BuildCache": [{"ID": "x"}]
        });
        let narrowed: Value = serde_json::from_slice(&system_df(&Bytes::from(df.to_string()), &Names::new("mia"))).expect("json");
        assert_eq!(narrowed["Images"].as_array().map(Vec::len), Some(2));
        assert_eq!(narrowed["Containers"].as_array().map(Vec::len), Some(1));
        assert_eq!(narrowed["Volumes"].as_array().map(Vec::len), Some(1));
        assert_eq!(narrowed["BuildCache"], json!([]));
    }
}
