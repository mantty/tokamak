//! Accepts the `WebView`'s connections on loopback over mutual TLS, speaks
//! HTTP/1.1 and WebSocket, and hands each request and event to a handler.

pub(crate) mod server;
pub(crate) mod transport;
