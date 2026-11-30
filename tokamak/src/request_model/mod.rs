//! What the gateway hands to a handler: requests, responses, WebSocket messages
//! and frames, events, and the interface every handler implements.

pub(crate) mod handler;
pub(crate) mod http;
pub(crate) mod readiness;
pub(crate) mod websocket;
pub(crate) mod websocket_frames;
