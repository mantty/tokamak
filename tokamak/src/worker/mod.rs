//! Loads a packaged app and runs its Workers in `QuickJS`.

#[cfg(feature = "native")]
pub(crate) mod assets;
#[cfg(feature = "native")]
pub(crate) mod dispatcher;
#[cfg(feature = "native")]
mod event_loop;
#[cfg(feature = "native")]
pub(crate) mod linked_parts;
pub(crate) mod quickjs;
#[cfg(feature = "native")]
pub(crate) mod storage_part;
#[cfg(feature = "native")]
pub(crate) mod worker_bundle;
