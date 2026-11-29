//! Mutex access that outlives a panic in another holder.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// The guard of `mutex`, whose data stays usable after a panic poisoned it.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
