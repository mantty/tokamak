//! What a shell and the runtime exchange: the runtime's configuration, its
//! lifecycle events, the platform's TLS challenges and the plugin handler.

pub(crate) mod challenge;
pub(crate) mod config;
pub(crate) mod event;
pub(crate) mod lifecycle_events;
pub(crate) mod plugin_handler;
