//! What the gateway hands to a handler: requests, responses, WebSocket
//! messages and events, and the interface every handler implements.

pub(crate) mod http;
pub(crate) mod websocket;

use std::time::Instant;

use flume::Sender;
use tokio_util::sync::CancellationToken;

use http::{HttpRequest, HttpResponse};
use websocket::WebSocketJob;

/// Why a handler could not answer a request.
pub(crate) type HandlerError = Box<dyn std::error::Error + Send + Sync>;

pub(crate) trait Handler: Send + Sync {
    /// Answers `job`, abandoning it once `stopped` is cancelled.
    fn handle(&self, job: Job, stopped: &CancellationToken) -> Result<(), HandlerError>;

    /// Delivers `event`, completing its invocation by the event's deadline.
    fn deliver(&self, event: EventJob, stopped: &CancellationToken);

    /// Starts work that lasts until `stopped` is cancelled.
    fn start(&self, _tokio: &tokio::runtime::Handle, _stopped: &CancellationToken) {}
}

/// An event for the Worker, named by the handler it calls.
pub(crate) struct EventJob {
    pub(crate) name: String,
    /// The encoded event payload.
    pub(crate) event: Vec<u8>,
    pub(crate) deadline: Instant,
    /// Receives the handler's encoded reply, or why the event failed.
    pub(crate) delivered: Sender<Result<Vec<u8>, HandlerError>>,
}

pub(crate) struct Job {
    pub(crate) cancelled: CancellationToken,
    pub(crate) deadline: Option<Instant>,
    pub(crate) request: HttpRequest,
    pub(crate) response: Sender<JobResponse>,
    pub(crate) websocket: Option<WebSocketJob>,
}

pub(crate) enum JobResponse {
    Http(HttpResponse),
    WebSocket,
}

/// The caller's work window and the host's independent shutdown signal.
#[derive(Clone)]
pub(crate) struct Lifetime {
    pub(crate) caller: CancellationToken,
    pub(crate) stopped: CancellationToken,
    pub(crate) deadline: Option<Instant>,
}
