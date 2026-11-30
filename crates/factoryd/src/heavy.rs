//! Heavy jobs' build slots on a computer (this one, or a worker's for the
//! agents placed on it): a background command started with `heavy` waits
//! for one, so only a few builds and test suites run at once however many
//! agents start one. Shared jobs go first come first served; a release's
//! (`Lane::Release`) goes ahead of every shared one and has a slot of its
//! own besides. A slot frees when its job ends, however it ends (its holder
//! is dropped), and a job taken out of the queue (stopped while it waits)
//! never runs. The person or a lead moves a waiting job to the front of its
//! line (`prioritize`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use factory_agent::tools::slots::{Lane, Queued, Slot, Turn};
use tokio::sync::oneshot;

use crate::locking::lock;

/// The lane of the slot each running task holds, so one that runs on
/// across a restart holds it again (`Slots::occupy`).
pub(crate) const TASKS_HEAVY: &str = "
-- The line a background task's heavy job waited in, while it holds a build
-- slot: 'shared' or 'release'; null for any other task.
ALTER TABLE tasks ADD COLUMN heavy TEXT;
";

/// The slots the person set for each computer agents are placed on.
pub(crate) const COMPUTERS_HEAVY: &str = "
-- Heavy jobs its agents run there at once; 0: automatic, from its cores.
ALTER TABLE computers ADD COLUMN heavy_slots INTEGER NOT NULL DEFAULT 0;
";

/// A lane as `tasks.heavy` keeps it.
pub(crate) fn lane_name(lane: Lane) -> &'static str {
    match lane {
        Lane::Shared => "shared",
        Lane::Release => "release",
    }
}

pub(crate) fn lane_named(name: &str) -> Option<Lane> {
    match name {
        "shared" => Some(Lane::Shared),
        "release" => Some(Lane::Release),
        _ => None,
    }
}

/// The slots when the person set none: one for every 6 processor cores,
/// at least one.
pub(crate) fn automatic() -> usize {
    std::thread::available_parallelism().map_or(1, |cores| (cores.get() / 6).max(1))
}

/// The most slots the person may set for a computer.
pub(crate) const MOST_SLOTS: u32 = 64;

/// The shared slots for a setting: `automatic` for 0.
pub(crate) fn slots_for(setting: u32) -> usize {
    match setting {
        0 => automatic(),
        set => usize::try_from(set).unwrap_or(usize::MAX),
    }
}

/// An agent's task.
type Key = (String, String);

/// Which slot a job holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Shared,
    /// The one only a release takes.
    Release,
}

struct Waiter {
    key: Key,
    lane: Lane,
    /// Which wait it is, for as long as it waits.
    ticket: i64,
    /// Its place in its line: lower goes first. Its ticket, unless it was
    /// moved to the front.
    order: i64,
    wake: oneshot::Sender<Kind>,
}

#[derive(Default)]
struct Queue {
    shared: usize,
    release: bool,
    waiting: Vec<Waiter>,
    /// Given a slot their job hasn't taken up yet, by ticket.
    granted: HashMap<i64, (Key, Lane, Kind)>,
    /// Running, with the lane each waited in.
    held: HashMap<Key, (Lane, usize)>,
    next: i64,
}

impl Queue {
    /// In the order they're served: releases first, then each line by
    /// ticket.
    fn sort(&mut self) {
        self.waiting.sort_by_key(|waiter| (waiter.lane != Lane::Release, waiter.order));
    }

    /// A slot `lane` may take now, if one is free.
    fn free(&self, lane: Lane, capacity: usize) -> Option<Kind> {
        match lane {
            Lane::Release if !self.release => Some(Kind::Release),
            _ if self.shared < capacity => Some(Kind::Shared),
            _ => None,
        }
    }

    fn take(&mut self, kind: Kind) {
        match kind {
            Kind::Shared => self.shared += 1,
            Kind::Release => self.release = true,
        }
    }

    fn give_back(&mut self, kind: Kind) {
        match kind {
            Kind::Shared => self.shared = self.shared.saturating_sub(1),
            Kind::Release => self.release = false,
        }
    }

    /// Gives free slots to the jobs at the front, in order, until the
    /// first that can't have one.
    fn serve(&mut self, capacity: usize) {
        self.sort();
        while let Some(first) = self.waiting.first() {
            let Some(kind) = self.free(first.lane, capacity) else { break };
            let waiter = self.waiting.remove(0);
            if waiter.wake.send(kind).is_ok() {
                self.take(kind);
                self.granted.insert(waiter.ticket, (waiter.key, waiter.lane, kind));
            }
        }
    }
}

/// A computer's build slots.
pub(crate) struct Slots {
    queue: Mutex<Queue>,
    capacity: AtomicUsize,
    me: Weak<Slots>,
}

impl Slots {
    pub(crate) fn new(capacity: usize) -> Arc<Slots> {
        Arc::new_cyclic(|me| Slots { queue: Mutex::default(), capacity: AtomicUsize::new(capacity.max(1)), me: me.clone() })
    }

    fn capacity(&self) -> usize {
        self.capacity.load(Ordering::Relaxed)
    }

    /// How many shared slots there are, from now on: more serves the
    /// jobs waiting now; fewer lets the running ones finish.
    pub(crate) fn set_capacity(&self, capacity: usize) {
        self.capacity.store(capacity.max(1), Ordering::Relaxed);
        lock(&self.queue).serve(self.capacity());
    }

    fn holder(&self, key: Key, lane: Lane, kind: Kind) -> Slot {
        let mut queue = lock(&self.queue);
        let entry = queue.held.entry(key.clone()).or_insert((lane, 0));
        entry.1 += 1;
        Box::new(Held { slots: self.me.clone(), key, kind })
    }

    /// A job that held a slot before Claktory restarted, and runs on:
    /// it holds one again until it ends, past the count if need be.
    pub(crate) fn occupy(&self, agent: &str, task: &str, lane: Lane) -> Slot {
        let kind = if lane == Lane::Release && !lock(&self.queue).release { Kind::Release } else { Kind::Shared };
        lock(&self.queue).take(kind);
        self.holder((agent.to_owned(), task.to_owned()), lane, kind)
    }

    /// Where `agent`'s task stands: Some(place) while it waits (1 for the
    /// next to go).
    pub(crate) fn place(&self, agent: &str, task: &str) -> Option<usize> {
        let mut queue = lock(&self.queue);
        queue.sort();
        queue.waiting.iter().position(|waiter| waiter.key.0 == agent && waiter.key.1 == task).map(|at| at + 1)
    }

    /// The lane of the slot `agent`'s task holds, if it holds one.
    pub(crate) fn lane_of(&self, agent: &str, task: &str) -> Option<Lane> {
        lock(&self.queue).held.get(&(agent.to_owned(), task.to_owned())).map(|(lane, _)| *lane)
    }

    /// Moves `agent`'s waiting task to the front of its line; false if it
    /// isn't waiting.
    pub(crate) fn prioritize(&self, agent: &str, task: &str) -> bool {
        let mut queue = lock(&self.queue);
        let first = queue.waiting.iter().map(|waiter| waiter.order).min().unwrap_or(0);
        let Some(waiter) = queue.waiting.iter_mut().find(|waiter| waiter.key.0 == agent && waiter.key.1 == task) else { return false };
        waiter.order = first - 1;
        let capacity = self.capacity();
        queue.serve(capacity);
        true
    }

    /// Takes `agent`'s waiting task out of the queue: it never runs, and
    /// ends as stopped. False if it isn't waiting.
    pub(crate) fn cancel(&self, agent: &str, task: &str) -> bool {
        let mut queue = lock(&self.queue);
        let before = queue.waiting.len();
        queue.waiting.retain(|waiter| !(waiter.key.0 == agent && waiter.key.1 == task));
        queue.waiting.len() != before
    }

    /// A job that left the queue before it took up its slot (its wait was
    /// dropped): out of the line, or its slot given back.
    fn left(&self, ticket: i64) {
        let mut queue = lock(&self.queue);
        queue.waiting.retain(|waiter| waiter.ticket != ticket);
        if let Some((_, _, kind)) = queue.granted.remove(&ticket) {
            queue.give_back(kind);
        }
        let capacity = self.capacity();
        queue.serve(capacity);
    }

    /// A granted slot taken up by its job: it holds it from now on.
    fn claim(&self, ticket: i64) -> Option<Slot> {
        let (key, lane, kind) = lock(&self.queue).granted.remove(&ticket)?;
        Some(self.holder(key, lane, kind))
    }
}

/// A slot held: given back when it's dropped.
struct Held {
    slots: Weak<Slots>,
    key: Key,
    kind: Kind,
}

impl Drop for Held {
    fn drop(&mut self) {
        let Some(slots) = self.slots.upgrade() else { return };
        let capacity = slots.capacity();
        let mut queue = lock(&slots.queue);
        queue.give_back(self.kind);
        if let Some(held) = queue.held.get_mut(&self.key) {
            held.1 -= 1;
            if held.1 == 0 {
                queue.held.remove(&self.key);
            }
        }
        queue.serve(capacity);
    }
}

/// A job's wait: leaves the queue when it's dropped before its job took
/// up the slot.
struct Waiting {
    slots: Weak<Slots>,
    ticket: i64,
    claimed: bool,
}

impl Waiting {
    fn taken_up(&mut self) {
        self.claimed = true;
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if !self.claimed
            && let Some(slots) = self.slots.upgrade()
        {
            slots.left(self.ticket);
        }
    }
}

impl factory_agent::tools::slots::Slots for Slots {
    fn queue(&self, agent: &str, task: &str, lane: Lane) -> Queued {
        let key = (agent.to_owned(), task.to_owned());
        let capacity = self.capacity();
        let (ticket, receive, ahead) = {
            let mut queue = lock(&self.queue);
            let ahead = queue.waiting.iter().filter(|waiter| lane == Lane::Shared || waiter.lane == Lane::Release).count();
            if ahead == 0
                && let Some(kind) = queue.free(lane, capacity)
            {
                queue.take(kind);
                drop(queue);
                return Queued::Now(self.holder(key, lane, kind));
            }
            queue.next += 1;
            let ticket = queue.next;
            let (wake, receive) = oneshot::channel();
            queue.waiting.push(Waiter { key, lane, ticket, order: ticket, wake });
            queue.serve(capacity);
            (ticket, receive, ahead)
        };
        let mut waiting = Waiting { slots: self.me.clone(), ticket, claimed: false };
        let turn: Turn = Box::pin(async move {
            receive.await.ok()?;
            let slots = waiting.slots.upgrade()?;
            let slot = slots.claim(waiting.ticket);
            waiting.taken_up();
            slot
        });
        Queued::Wait { ahead, turn }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use factory_agent::tools::slots::Slots as _;

    fn now(queued: Queued) -> Slot {
        match queued {
            Queued::Now(slot) => slot,
            Queued::Wait { .. } => panic!("expected a slot now"),
        }
    }

    fn wait(queued: Queued) -> (usize, Turn) {
        match queued {
            Queued::Wait { ahead, turn } => (ahead, turn),
            Queued::Now(_) => panic!("expected to wait"),
        }
    }

    /// Whether `turn` has its slot by now, without waiting for it.
    fn ready(turn: &mut Turn) -> Option<Option<Slot>> {
        let waker = std::task::Waker::noop();
        match turn.as_mut().poll(&mut std::task::Context::from_waker(waker)) {
            std::task::Poll::Ready(slot) => Some(slot),
            std::task::Poll::Pending => None,
        }
    }

    /// Two slots: two run, the third waits, and it runs once one ends.
    #[test]
    fn slots_limit_how_many_run_at_once() {
        let slots = Slots::new(2);
        let first = now(slots.queue("a", "task-1", Lane::Shared));
        let _second = now(slots.queue("b", "task-1", Lane::Shared));
        let (ahead, mut third) = wait(slots.queue("c", "task-1", Lane::Shared));
        assert_eq!((ahead, slots.place("c", "task-1")), (0, Some(1)));
        assert!(ready(&mut third).is_none());
        drop(first);
        let slot = ready(&mut third).expect("its turn").expect("a slot");
        assert_eq!((slots.lane_of("c", "task-1"), slots.place("c", "task-1")), (Some(Lane::Shared), None));
        drop(slot);
        assert_eq!(slots.lane_of("c", "task-1"), None);
    }

    /// Waiting jobs go in the order they came; a release goes ahead of
    /// them all, and takes its own slot while the shared ones are busy.
    #[test]
    fn waiting_jobs_go_in_order_and_a_release_first() {
        let slots = Slots::new(1);
        let running = now(slots.queue("a", "task-1", Lane::Shared));
        let (_, mut b) = wait(slots.queue("b", "task-1", Lane::Shared));
        let (_, mut c) = wait(slots.queue("c", "task-1", Lane::Shared));
        let release = now(slots.queue("r", "task-1", Lane::Release));
        assert_eq!(slots.lane_of("r", "task-1"), Some(Lane::Release));
        // A second release waits behind the first, ahead of the shared jobs.
        let (_, mut again) = wait(slots.queue("r", "task-2", Lane::Release));
        assert_eq!((slots.place("r", "task-2"), slots.place("b", "task-1"), slots.place("c", "task-1")), (Some(1), Some(2), Some(3)));
        drop(running);
        let again = ready(&mut again).expect("the release first").expect("a slot");
        assert!(ready(&mut b).is_none() && ready(&mut c).is_none());
        drop(release);
        assert!(ready(&mut b).is_none(), "the release slot is only a release's");
        drop(again);
        let _b = ready(&mut b).expect("then b").expect("a slot");
        assert!(ready(&mut c).is_none());
    }

    /// A job stopped while it waits never gets a slot, and one whose wait
    /// is dropped (its time limit came first) gives its place up.
    #[test]
    fn a_job_out_of_the_queue_never_holds_a_slot() {
        let slots = Slots::new(1);
        let running = now(slots.queue("a", "task-1", Lane::Shared));
        let (_, mut stopped) = wait(slots.queue("b", "task-1", Lane::Shared));
        let (_, timed_out) = wait(slots.queue("c", "task-1", Lane::Shared));
        let (_, mut last) = wait(slots.queue("d", "task-1", Lane::Shared));
        assert!(slots.cancel("b", "task-1") && !slots.cancel("b", "task-1"));
        assert!(matches!(ready(&mut stopped), Some(None)));
        drop(timed_out);
        assert_eq!(slots.place("d", "task-1"), Some(1));
        drop(running);
        let _last = ready(&mut last).expect("d's turn").expect("a slot");
    }

    /// A granted slot its job never took up (its wait dropped at once) goes
    /// to the next.
    #[test]
    fn a_slot_given_to_a_job_that_left_goes_to_the_next() {
        let slots = Slots::new(1);
        let running = now(slots.queue("a", "task-1", Lane::Shared));
        let (_, gone) = wait(slots.queue("b", "task-1", Lane::Shared));
        let (_, mut next) = wait(slots.queue("c", "task-1", Lane::Shared));
        drop(running);
        drop(gone);
        let _next = ready(&mut next).expect("c's turn").expect("a slot");
    }

    /// Moving a waiting job to the front: it goes next.
    #[test]
    fn a_job_moved_to_the_front_goes_next() {
        let slots = Slots::new(1);
        let running = now(slots.queue("a", "task-1", Lane::Shared));
        let (_, mut b) = wait(slots.queue("b", "task-1", Lane::Shared));
        let (_, mut c) = wait(slots.queue("c", "task-1", Lane::Shared));
        assert!(slots.prioritize("c", "task-1") && !slots.prioritize("a", "task-1"));
        assert_eq!((slots.place("c", "task-1"), slots.place("b", "task-1")), (Some(1), Some(2)));
        drop(running);
        let _c = ready(&mut c).expect("c first").expect("a slot");
        assert!(ready(&mut b).is_none());
    }

    /// More slots serve those waiting at once; a job from before a restart
    /// holds one again.
    #[test]
    fn more_slots_serve_the_waiting_and_a_job_from_before_holds_one() {
        let slots = Slots::new(1);
        let before = slots.occupy("a", "task-1", Lane::Shared);
        let (_, mut b) = wait(slots.queue("b", "task-1", Lane::Shared));
        assert!(ready(&mut b).is_none());
        slots.set_capacity(2);
        let _b = ready(&mut b).expect("b's turn").expect("a slot");
        drop(before);
        assert_eq!(slots.lane_of("a", "task-1"), None);
    }
}
