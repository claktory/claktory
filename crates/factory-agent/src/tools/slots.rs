//! Heavy jobs' slots: a background command started with `heavy` (a build,
//! a test suite) waits for one of its computer's slots, then runs, so a few
//! run at once however many agents start one. The program running the
//! agent keeps the slots and their queue (`Slots`); bash only asks.

use std::future::Future;
use std::pin::Pin;

/// Which line a heavy job waits in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lane {
    /// Builds and tests: the computer's shared slots, first come first
    /// served.
    Shared,
    /// A release's build: ahead of every shared job, with a slot of its
    /// own besides the shared ones.
    Release,
}

/// A slot held, freed when it's dropped.
pub type Slot = Box<dyn Send + Sync>;

/// A slot to wait for: resolves with it at the job's turn, or None once
/// the job was taken out of the queue (stopped). Dropping it leaves the
/// queue.
pub type Turn = Pin<Box<dyn Future<Output = Option<Slot>> + Send>>;

/// Where a heavy job stands as it's queued.
pub enum Queued {
    /// A slot was free and nobody waited: it runs now.
    Now(Slot),
    /// It waits, `ahead` jobs before it.
    Wait { ahead: usize, turn: Turn },
}

/// The slots of the computer a command runs on.
pub trait Slots: Send + Sync {
    /// Queues `agent`'s task `task` in `lane`.
    fn queue(&self, agent: &str, task: &str, lane: Lane) -> Queued;
}
