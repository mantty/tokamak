//! Dispatches an app's requests and events to its Workers, and runs them.

pub(crate) mod apis;
pub(crate) mod app;
mod bindings;
pub(crate) mod bootstrap;
mod context;
mod delivery;
pub(crate) mod dispatch;
mod entry;
mod environment;
mod event;
mod failure;
mod fetch;
mod invocation;
mod loader;
mod packaged;
pub(crate) mod packaged_app;
mod packaged_worker;
mod request;
mod response;
mod service_call;
mod service_entry;
mod websocket;
mod worker;
