//! Shared poison-recovering locks for state that stays usable after a panic.

/// Locks a mutex, keeping its contents if a previous owner panicked.
pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The order Factory's two main locks are taken in: the workspace
/// (`Factory::lock`) first, then the database (`Store::db`). Never the
/// workspace while holding the database: a thread that does waits on one
/// holding the workspace and waiting for the database, and both wait for
/// ever. Debug builds panic on the wrong order as it's taken.
pub(crate) mod order {
    #[cfg(debug_assertions)]
    thread_local! {
        static DATABASE_HELD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// This thread took the database.
    pub(crate) fn database_taken() {
        #[cfg(debug_assertions)]
        DATABASE_HELD.with(|held| held.set(held.get() + 1));
    }

    /// This thread let the database go.
    pub(crate) fn database_released() {
        #[cfg(debug_assertions)]
        DATABASE_HELD.with(|held| held.set(held.get().saturating_sub(1)));
    }

    /// This thread takes the workspace: never while it holds the database.
    pub(crate) fn taking_workspace() {
        #[cfg(debug_assertions)]
        DATABASE_HELD.with(|held| {
            assert!(held.get() == 0, "the workspace lock taken while holding the database: take the workspace first, or let the database go");
        });
    }
}
