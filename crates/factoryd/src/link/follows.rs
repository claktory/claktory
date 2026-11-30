//! Follows a device's own Claktory carries (LinkFollow): each a stream to
//! another Claktory of the organization, opened with the device's own
//! signed request, whose frames go back to that device's connection alone,
//! byte for byte (LinkFrame), until it ends (LinkClosed). Nothing in them
//! is read or kept here: a room's are sealed to the device.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use claktory_link::Key;
use factory_protocol::v1::{self, server_message::Body};
use tokio::sync::mpsc;

use crate::factory::Factory;
use crate::locking::lock;

/// Follows one device may have carried at once, over all its connections.
pub(crate) const EACH_DEVICE: usize = 4;
const FRAMES_AHEAD: usize = 64;

/// How many follows each device has carried now.
#[derive(Default)]
pub(crate) struct Counts(Mutex<HashMap<Key, usize>>);

/// One connection's follows: what they push, for it alone. Dropped with
/// the connection, it ends them all.
pub(crate) struct Port {
    sender: mpsc::Sender<Body>,
    receiver: tokio::sync::Mutex<mpsc::Receiver<Body>>,
    open: Arc<Mutex<HashMap<u64, tokio::task::AbortHandle>>>,
}

impl Port {
    pub(crate) fn new() -> Port {
        let (sender, receiver) = mpsc::channel(FRAMES_AHEAD);
        Port { sender, receiver: tokio::sync::Mutex::new(receiver), open: Arc::default() }
    }

    /// The next frame or close for this connection.
    pub(crate) async fn next(&self) -> Body {
        match self.receiver.lock().await.recv().await {
            Some(body) => body,
            // It holds a sender itself: never.
            None => std::future::pending().await,
        }
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        for (_, task) in lock(&self.open).drain() {
            task.abort();
        }
    }
}

/// A device's place among its carried follows, given back when dropped.
struct Counted {
    factory: Arc<Factory>,
    device: Key,
}

impl Drop for Counted {
    fn drop(&mut self) {
        let mut counts = lock(&self.factory.links.carried_follows().0);
        if let Some(count) = counts.get_mut(&self.device) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.device);
            }
        }
    }
}

fn count(factory: &Arc<Factory>, device: Key) -> Option<Counted> {
    let mut counts = lock(&factory.links.carried_follows().0);
    let count = counts.entry(device).or_default();
    if *count >= EACH_DEVICE {
        return None;
    }
    *count += 1;
    Some(Counted { factory: factory.clone(), device })
}

/// LinkFollow: checks it as `carry` checks a request, opens the stream and
/// sends the device's request on it; from then on its frames come through
/// `port`, then LinkClosed.
pub(crate) async fn follow(
    factory: &Arc<Factory>,
    device_endpoint: &str,
    request: v1::LinkFollow,
    port: &Port,
) -> Result<(), (v1::ErrorCode, String)> {
    let carried = super::carried(factory, device_endpoint, &request.target, &request.frame)?;
    let id = request.follow;
    if lock(&port.open).contains_key(&id) {
        return Err((v1::ErrorCode::InvalidRequest, "That follow is already open.".to_owned()));
    }
    let Some(counted) = count(factory, carried.device) else {
        return Err((v1::ErrorCode::RateLimited, "Too many follows open on this device.".to_owned()));
    };
    let mut receive = super::open_stream(factory, carried.target, &carried.relays, &carried.addresses, &carried.frame)
        .await
        .map_err(|error| (v1::ErrorCode::Unreachable, format!("That Claktory can't be reached now: {error}.")))?;
    let sender = port.sender.clone();
    let open = port.open.clone();
    let carrier = factory.clone();
    // Held until the follow is listed, so it can't end and unlist itself
    // first.
    let mut listed = lock(&port.open);
    let task = tokio::spawn(async move {
        let _counted = counted;
        let code = loop {
            match super::next_frame(&mut receive).await {
                // Out of the organization: nothing more is carried.
                Ok(Some(_)) if crate::feed::traffic(&carrier).is_err() => break "unreachable",
                Ok(Some(frame)) => {
                    if sender.send(Body::LinkFrame(v1::LinkFrame { follow: id, frame: frame.encode() })).await.is_err() {
                        return;
                    }
                }
                Ok(None) => break "",
                Err(super::CallError::BadAnswer) => break "bad_answer",
                Err(super::CallError::Unreachable(_)) => break "unreachable",
            }
        };
        lock(&open).remove(&id);
        let _ = sender.send(Body::LinkClosed(v1::LinkClosed { follow: id, code: code.to_owned() })).await;
    });
    if listed.contains_key(&id) {
        task.abort();
        return Err((v1::ErrorCode::InvalidRequest, "That follow is already open.".to_owned()));
    }
    listed.insert(id, task.abort_handle());
    Ok(())
}

/// LinkUnfollow: ends a follow this connection opened; one that already
/// ended is no error.
pub(crate) fn unfollow(port: &Port, request: &v1::LinkUnfollow) {
    if let Some(task) = lock(&port.open).remove(&request.follow) {
        task.abort();
    }
}

/// Tests: a connection's follows, as `crate::connection` holds them.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub struct PortForTests(Port);

#[cfg(feature = "test-hooks")]
impl PortForTests {
    #[allow(clippy::new_without_default)]
    pub fn new() -> PortForTests {
        PortForTests(Port::new())
    }

    /// LinkFollow, from the device connected with `device_endpoint`.
    pub async fn follow(
        &self,
        factory: &Arc<Factory>,
        device_endpoint: &str,
        request: v1::LinkFollow,
    ) -> Result<(), (v1::ErrorCode, String)> {
        follow(factory, device_endpoint, request, &self.0).await
    }

    pub async fn next(&self) -> Body {
        self.0.next().await
    }

    pub fn unfollow(&self, follow: u64) {
        unfollow(&self.0, &v1::LinkUnfollow { follow });
    }
}
