//! Rooms followed live (`room.follow`): each follow a stream of frames to
//! one principal's device, of the rooms it reads, in the host's order.
//!
//! What changes a room (a post, a change of members, a seen mark, someone
//! leaving) is handed here once it's stored, under `order`, so frames go
//! out in the order the rooms' messages were numbered. A follow gets a
//! frame only while its principal still reads that room, checked at each
//! frame; one who leaves or is removed gets `gone` for it and nothing of it
//! after, until they're added again.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use claktory_link::{Key, Place, Principal};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::factory::Factory;
use crate::grants::{Decision, Permission, RoomAct};
use crate::link::{Caller, Refusal};
use crate::locking::lock;

/// Follows one principal may have open on this host, whatever Claktories
/// carry them.
pub(crate) const FOLLOWS_EACH: usize = 8;
/// Frames a follow may fall behind by before it's ended (its device
/// follows again and reads what it missed).
const AHEAD: usize = 256;

/// The follows open on this host.
#[derive(Default)]
pub(crate) struct Live {
    follows: Mutex<HashMap<u64, Follow>>,
    next: AtomicU64,
    /// Held from storing a change to handing out its frames.
    order: Mutex<()>,
    /// When each principal posted in the last minute.
    posted: Mutex<HashMap<String, VecDeque<Instant>>>,
    /// The organization's chat Claktory, as its documents said last.
    chat: Mutex<Option<Key>>,
    /// Tests: the chat Claktory the directory names, in place of one read.
    #[cfg(feature = "test-hooks")]
    pub(super) chat_for_tests: Mutex<Option<Key>>,
}

/// The organization's chat Claktory, as its documents said last.
pub(crate) fn chat(factory: &Factory) -> Option<Key> {
    *lock(&factory.links.rooms().chat)
}

pub(crate) fn set_chat(factory: &Factory, chat: Option<Key>) {
    *lock(&factory.links.rooms().chat) = chat;
}

struct Follow {
    who: Principal,
    /// The device key it was asked with, for a person's device.
    device: Option<Key>,
    /// The rooms it follows; None for every room it reads, now and later.
    rooms: Option<BTreeSet<String>>,
    /// Rooms it was told are gone, which send it nothing more.
    gone: BTreeSet<String>,
    frames: mpsc::Sender<Vec<u8>>,
}

/// Whether `who` may post once more this minute, whatever Claktory
/// carries it.
pub(crate) fn may_post_now(factory: &Factory, who: &str) -> bool {
    let now = Instant::now();
    let minute = Duration::from_secs(60);
    let mut posted = lock(&factory.links.rooms().posted);
    posted.retain(|_, times| times.back().is_some_and(|last| now.duration_since(*last) < minute));
    let times = posted.entry(who.to_owned()).or_default();
    while times.front().is_some_and(|first| now.duration_since(*first) >= minute) {
        times.pop_front();
    }
    if times.len() >= super::POSTS_A_MINUTE {
        return false;
    }
    times.push_back(now);
    true
}

/// Held while a change is stored and its frames handed out.
pub(crate) fn order(factory: &Factory) -> MutexGuard<'_, ()> {
    lock(&factory.links.rooms().order)
}

/// An open follow: its first frame, the frames after it, and what ends it
/// on this host when dropped.
pub(crate) struct Opened {
    pub(crate) first: Vec<u8>,
    pub(crate) frames: mpsc::Receiver<Vec<u8>>,
    pub(crate) open: Open,
}

/// Ends its follow when dropped.
pub(crate) struct Open {
    factory: Arc<Factory>,
    id: u64,
}

impl Drop for Open {
    fn drop(&mut self) {
        lock(&self.factory.links.rooms().follows).remove(&self.id);
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Which {
    Every(String),
    These(Vec<String>),
}

#[derive(Deserialize)]
struct Asked {
    rooms: Which,
}

fn reads(factory: &Factory, who: &Principal, room: &str) -> bool {
    let Some(here) = crate::link::here(factory) else { return false };
    let place = Place::Room { claktory: here, room: room.to_owned() };
    crate::grants::caller_may(factory, who, Permission::Room(RoomAct::Read), &place) == Decision::Allowed
}

/// room.follow: `{"rooms":[id]}` or `{"rooms":"*"}`; its first frame
/// `{"following":[id]}`, the rooms it follows now.
pub(crate) fn follow(factory: &Arc<Factory>, caller: &Caller, device: Option<Key>, body: &[u8]) -> Result<Opened, Refusal> {
    let asked: Asked = serde_json::from_slice(body).map_err(|_| super::bad("Say which rooms to follow."))?;
    let rooms = match asked.rooms {
        Which::Every(every) if every == "*" => None,
        Which::Every(_) => return Err(super::bad("Say which rooms to follow.")),
        Which::These(rooms) => Some(rooms.into_iter().filter(|room| claktory_link::room_id(room)).collect::<BTreeSet<_>>()),
    };
    let (sender, frames) = mpsc::channel(AHEAD);
    let live = factory.links.rooms();
    let id = live.next.fetch_add(1, Ordering::Relaxed);
    {
        let mut follows = lock(&live.follows);
        if follows.values().filter(|follow| follow.who == caller.principal).count() >= FOLLOWS_EACH {
            return Err(Refusal::refused("too_many", "Too many rooms followed at once."));
        }
        // Before the rooms are read, so nothing that comes meanwhile is
        // missed.
        let follow = Follow { who: caller.principal.clone(), device, rooms: rooms.clone(), gone: BTreeSet::new(), frames: sender };
        follows.insert(id, follow);
    }
    let open = Open { factory: factory.clone(), id };
    let following: Vec<String> = match &rooms {
        None => super::readable(factory, &caller.principal)?,
        Some(rooms) => rooms.iter().filter(|room| reads(factory, &caller.principal, room)).cloned().collect(),
    };
    if rooms.is_some() {
        if following.is_empty() {
            return Err(super::no_room());
        }
        if let Some(follow) = lock(&live.follows).get_mut(&id) {
            follow.rooms = Some(following.iter().cloned().collect());
        }
    }
    Ok(Opened { first: json!({ "following": following }).to_string().into_bytes(), frames, open })
}

/// What each follow of `room` gets: `messages` (just stored), its members
/// when some were among them, and `gone` for the people in `gone`.
pub(crate) fn changed(factory: &Factory, room: &str, messages: &[Value], gone: &[String]) {
    let added: BTreeSet<&str> = messages
        .iter()
        .filter(|message| message["event"] == "added" || message["event"] == "created")
        .flat_map(|message| message["who"].as_array().into_iter().flatten().filter_map(Value::as_str))
        .collect();
    let members_changed = messages.iter().any(|message| !message["event"].as_str().unwrap_or_default().is_empty());
    let members = if members_changed { super::members(factory, room).ok() } else { None };
    let mut frames: Vec<Value> = messages.iter().map(|message| json!({ "room": room, "message": message })).collect();
    if let Some(members) = members {
        frames.push(json!({ "room": room, "members": super::members_shown(factory, members) }));
    }
    let frames: Vec<Vec<u8>> = frames.iter().map(|frame| frame.to_string().into_bytes()).collect();
    let gone_frame = json!({ "room": room, "gone": true }).to_string().into_bytes();
    hand_out(factory, room, |who, was_gone| {
        let who = who.to_string();
        if gone.contains(&who) {
            Hand::Gone(&gone_frame)
        } else if was_gone && !added.contains(who.as_str()) {
            Hand::Nothing
        } else {
            Hand::Frames(&frames)
        }
    });
}

/// `who` saw `room` up to `seq`: the room's follows hear it.
pub(crate) fn seen(factory: &Factory, room: &str, who: &str, seq: i64) {
    let frame = json!({ "room": room, "seen": seq, "who": who }).to_string().into_bytes();
    let frames = [frame];
    hand_out(factory, room, |_, was_gone| if was_gone { Hand::Nothing } else { Hand::Frames(&frames) });
}

enum Hand<'a> {
    Nothing,
    Frames(&'a [Vec<u8>]),
    Gone(&'a [u8]),
}

/// Gives each follow of `room` what `what` says for its principal (and
/// whether it was told the room is gone), if it still reads the room; ends
/// a follow that fell too far behind, or that follows only rooms now gone.
fn hand_out<'a>(factory: &Factory, room: &str, what: impl Fn(&Principal, bool) -> Hand<'a>) {
    let live = factory.links.rooms();
    let follows: Vec<(u64, Principal, bool, mpsc::Sender<Vec<u8>>)> = lock(&live.follows)
        .iter()
        .filter(|(_, follow)| follow.rooms.as_ref().is_none_or(|rooms| rooms.contains(room)))
        .map(|(id, follow)| (*id, follow.who.clone(), follow.gone.contains(room), follow.frames.clone()))
        .collect();
    let mut ended = Vec::new();
    let mut went = Vec::new();
    let mut back = Vec::new();
    for (id, who, was_gone, sender) in follows {
        let sent = match what(&who, was_gone) {
            Hand::Nothing => continue,
            Hand::Gone(frame) => {
                went.push(id);
                sender.try_send(frame.to_vec()).is_ok()
            }
            Hand::Frames(frames) => {
                if !reads(factory, &who, room) {
                    continue;
                }
                if was_gone {
                    back.push(id);
                }
                frames.iter().all(|frame| sender.try_send(frame.clone()).is_ok())
            }
        };
        if !sent {
            ended.push(id);
        }
    }
    let mut follows = lock(&live.follows);
    for id in went {
        let Some(follow) = follows.get_mut(&id) else { continue };
        follow.gone.insert(room.to_owned());
        if let Some(rooms) = &mut follow.rooms {
            rooms.remove(room);
            if rooms.is_empty() {
                ended.push(id);
            }
        }
    }
    for id in back {
        if let Some(follow) = follows.get_mut(&id) {
            follow.gone.remove(room);
        }
    }
    for id in ended {
        // Dropping its sender ends its stream once what was sent is out.
        follows.remove(&id);
    }
}

/// Ends the follows of whoever no longer counts: a device the organization
/// doesn't list any more, or a person it no longer pins to the same account.
pub(crate) fn trust_changed(factory: &Factory, stays: impl Fn(&Principal, Option<&Key>) -> bool) {
    let live = factory.links.rooms();
    lock(&live.follows).retain(|_, follow| stays(&follow.who, follow.device.as_ref()));
}
