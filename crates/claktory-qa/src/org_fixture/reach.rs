use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use claktory_link::Key;
use claktory_link::door::{self, ListsAnswer, Push, ReachAnswer, SignedBy, SignedByEndpoint};
use claktory_link::envelope::MAX_SKEW;
use serde_json::{Value, json};

pub(crate) const PATH: &str = "/door/";
const MOST_LISTS: usize = 4 * door::MOST_SEALED_PLACES + 64 * 1024;
const MOST_REACH: usize = 128;

#[derive(Default)]
struct Snapshot {
    version: u64,
    places: BTreeMap<String, String>,
    advertised: bool,
}

pub(crate) struct ReachDoor {
    org: Key,
    snapshot: Mutex<Snapshot>,
}

impl ReachDoor {
    pub(crate) fn new(org: Key) -> Arc<Self> {
        Arc::new(Self { org, snapshot: Mutex::default() })
    }

    pub(crate) fn advertised(&self) -> bool {
        self.snapshot().advertised
    }

    pub(crate) fn routes(self: Arc<Self>) -> Router {
        Router::new()
            .route(&format!("{PATH}{}", door::LISTS_PATH), post(lists).layer(DefaultBodyLimit::max(MOST_LISTS)))
            .route(&format!("{PATH}{}", door::REACH_PATH), post(reach).layer(DefaultBodyLimit::max(MOST_REACH)))
            .with_state(self)
    }

    fn snapshot(&self) -> MutexGuard<'_, Snapshot> {
        self.snapshot.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn one_header<'a>(headers: &'a HeaderMap, name: &'static str) -> Option<&'a str> {
    let all = headers.get_all(name);
    let mut values = all.iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn fresh(time: u64) -> bool {
    SystemTime::now().duration_since(UNIX_EPOCH).is_ok_and(|now| now.as_secs().abs_diff(time) <= MAX_SKEW as u64)
}

fn list_signer(headers: &HeaderMap, uri: &Uri, body: &[u8]) -> Option<Key> {
    if uri.query().is_some() {
        return None;
    }
    let signed = SignedBy {
        org: one_header(headers, door::ORG_HEADER)?,
        time: one_header(headers, door::TIME_HEADER)?,
        signature: one_header(headers, door::SIGNATURE_HEADER)?,
    };
    let digest = one_header(headers, door::DIGEST_HEADER)?;
    let verified = door::verify_request_digest(signed, "POST", uri.path(), digest)?;
    (fresh(verified.time) && door::content_digest(body) == digest).then_some(verified.org)
}

fn reach_signer(headers: &HeaderMap, uri: &Uri, body: &[u8]) -> Option<Key> {
    if uri.query().is_some() {
        return None;
    }
    let signed = SignedByEndpoint {
        endpoint: one_header(headers, door::ENDPOINT_HEADER)?,
        time: one_header(headers, door::TIME_HEADER)?,
        signature: one_header(headers, door::SIGNATURE_HEADER)?,
    };
    let verified = door::verify_reach(signed, "POST", uri.path(), body)?;
    fresh(verified.time).then_some(verified.endpoint)
}

fn refusal(status: StatusCode, code: &str) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(json!({"error": code}))).into_response()
}

async fn lists(State(door): State<Arc<ReachDoor>>, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    if list_signer(&headers, &uri, &body) != Some(door.org) {
        return refusal(StatusCode::FORBIDDEN, door::error::BAD_REQUEST);
    }
    let Ok(push) = serde_json::from_slice::<Push>(&body) else {
        return refusal(StatusCode::BAD_REQUEST, door::error::BAD_REQUEST);
    };
    if push.v != 1 || push.version == 0 || push.org != door.org.b64() {
        return refusal(StatusCode::BAD_REQUEST, door::error::BAD_REQUEST);
    }
    if push.lists.places.iter().any(|(key, places)| {
        !Key::from_hex(key).is_some_and(|parsed| parsed.hex() == *key)
            || !push.lists.endpoints.contains(key)
            || places.is_empty()
            || places.len() > door::MOST_SEALED_PLACES
            || !places.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    }) {
        return refusal(StatusCode::BAD_REQUEST, door::error::BAD_REQUEST);
    }
    let mut snapshot = door.snapshot();
    let status = if push.version < snapshot.version {
        StatusCode::CONFLICT
    } else {
        if push.version > snapshot.version {
            snapshot.version = push.version;
            snapshot.advertised |= !push.lists.places.is_empty();
            snapshot.places = push.lists.places;
        }
        StatusCode::OK
    };
    (status, [(header::CACHE_CONTROL, "no-store")], Json(ListsAnswer { version: snapshot.version, notices: Vec::new() })).into_response()
}

async fn reach(State(door): State<Arc<ReachDoor>>, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let Some(endpoint) = reach_signer(&headers, &uri, &body) else {
        eprintln!("org-up: reach forbidden");
        return refusal(StatusCode::FORBIDDEN, door::error::BAD_REQUEST);
    };
    if !serde_json::from_slice::<Value>(&body).is_ok_and(|body| body.as_object().is_some_and(|object| object.is_empty())) {
        eprintln!("org-up: reach bad body");
        return refusal(StatusCode::BAD_REQUEST, door::error::BAD_REQUEST);
    }
    let Some(places) = door.snapshot().places.get(&endpoint.hex()).cloned() else {
        eprintln!("org-up: reach unknown");
        return refusal(StatusCode::NOT_FOUND, door::error::UNKNOWN);
    };
    eprintln!("org-up: reach served");
    ([(header::CACHE_CONTROL, "no-store")], Json(ReachAnswer { places })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use claktory_link::door::{Lists, Place, PlaceRole, Places};
    use claktory_link::signed::public;
    use ed25519_dalek::SigningKey;
    use reqwest::{Client, RequestBuilder};

    fn headers<const N: usize>(mut request: RequestBuilder, headers: [(&'static str, String); N]) -> RequestBuilder {
        for (name, value) in headers {
            request = request.header(name, value);
        }
        request
    }

    #[tokio::test]
    async fn each_device_gets_only_its_sealed_places_from_the_newest_snapshot() {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let org_key = SigningKey::from_bytes(&[1; 32]);
            let other_org = SigningKey::from_bytes(&[2; 32]);
            let first = SigningKey::from_bytes(&[3; 32]);
            let second = SigningKey::from_bytes(&[4; 32]);
            let unknown = SigningKey::from_bytes(&[5; 32]);
            let org = public(&org_key);
            let door = ReachDoor::new(org);
            let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn({
                let router = door.clone().routes();
                async move { axum::serve(listener, router).await.unwrap() }
            });
            let http = Client::builder().no_proxy().build().unwrap();
            let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
            let lists_path = format!("{PATH}{}", door::LISTS_PATH);
            let reach_path = format!("{PATH}{}", door::REACH_PATH);
            let ask = |key: &SigningKey, signed_path: &str, at: u64| {
                let body = b"{}";
                headers(http.post(format!("{base}{reach_path}")), door::sign_reach(key, "POST", signed_path, at, body))
                    .body(body.as_slice())
            };
            let places = |key: &SigningKey, endpoint: Key, name: &str| {
                let signed = Places {
                    v: 1,
                    org: org.b64(),
                    device: public(key).hex(),
                    person: "qa@example.test".into(),
                    places: vec![Place { endpoint: endpoint.hex(), name: name.into(), role: PlaceRole::Member }],
                    iat: time as i64,
                    serial: 1,
                }
                .sign(&org_key);
                door::seal(&signed, &public(key)).expect("seal places for the device")
            };
            let first_places = places(&first, public(&unknown), "First member");
            let second_places = places(&second, public(&other_org), "Second member");
            let first_id = public(&first).hex();
            let second_id = public(&second).hex();
            let push = |key: &SigningKey, version: u64, include_first: bool| {
                let mut lists = Lists::default();
                if include_first {
                    lists.endpoints.insert(first_id.clone());
                    lists.places.insert(first_id.clone(), first_places.clone());
                }
                lists.endpoints.insert(second_id.clone());
                lists.places.insert(second_id.clone(), second_places.clone());
                let body = serde_json::to_vec(&Push { v: 1, org: org.b64(), version, claim: None, lists }).unwrap();
                headers(http.post(format!("{base}{lists_path}")), door::sign_request(key, "POST", &lists_path, time, &body)).body(body)
            };

            assert!(!door.advertised());
            assert_eq!(ask(&first, &reach_path, time).send().await.unwrap().status(), StatusCode::NOT_FOUND);
            assert_eq!(push(&other_org, 1, true).send().await.unwrap().status(), StatusCode::FORBIDDEN);
            assert!(!door.advertised());
            assert_eq!(push(&org_key, 2, true).send().await.unwrap().status(), StatusCode::OK);
            assert!(door.advertised());
            for (device, expected) in [(&first, &first_places), (&second, &second_places)] {
                let answer = ask(device, &reach_path, time).send().await.unwrap().error_for_status().unwrap().bytes().await.unwrap();
                let answer = ReachAnswer::parse(&answer).unwrap();
                assert!(answer.places == *expected, "the door returned the wrong entry");
            }
            let response = ask(&unknown, &reach_path, time).send().await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert_eq!(door::Refusal::parse(&response.bytes().await.unwrap()).unwrap().error, door::error::UNKNOWN);
            for bad in [ask(&first, &lists_path, time), ask(&first, &reach_path, time - (MAX_SKEW as u64 + 1))] {
                assert_eq!(bad.send().await.unwrap().status(), StatusCode::FORBIDDEN);
            }
            let tampered = ask(&first, &reach_path, time).body("{ }");
            assert_eq!(tampered.send().await.unwrap().status(), StatusCode::FORBIDDEN);
            let nonempty = br#"{"places":[]}"#;
            let signed_nonempty =
                headers(http.post(format!("{base}{reach_path}")), door::sign_reach(&first, "POST", &reach_path, time, nonempty))
                    .body(nonempty.as_slice());
            assert_eq!(signed_nonempty.send().await.unwrap().status(), StatusCode::BAD_REQUEST);
            assert_eq!(push(&org_key, 3, false).send().await.unwrap().status(), StatusCode::OK);
            assert_eq!(push(&org_key, 2, true).send().await.unwrap().status(), StatusCode::CONFLICT);
            assert_eq!(push(&org_key, 3, true).send().await.unwrap().status(), StatusCode::OK);
            assert_eq!(ask(&first, &reach_path, time).send().await.unwrap().status(), StatusCode::NOT_FOUND);
            assert_eq!(http.post(format!("{base}{PATH}{}", door::TICKET_PATH)).send().await.unwrap().status(), StatusCode::NOT_FOUND);
            server.abort();
            let _ = server.await;
        })
        .await
        .expect("the reach fixture test timed out");
    }
}
