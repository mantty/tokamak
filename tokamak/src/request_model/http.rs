//! The HTTP requests a handler answers and its responses.

use std::time::{Duration, Instant};

use flume::{Receiver, RecvTimeoutError, Sender, bounded};
use hyper::StatusCode;
use hyper::header::{HeaderMap, HeaderValue};
use tokio_util::sync::CancellationToken;

const RESPONSE_STREAM_QUEUE: usize = 8;

pub(crate) type BodyChunk = Result<Vec<u8>, String>;

#[derive(Clone)]
pub(crate) struct HttpRequest {
    /// Whether the connection stays open after the response, decided by the gateway.
    pub(crate) persistent: bool,
    pub(crate) method: String,
    pub(crate) target: String,
    pub(crate) url: String,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Option<Vec<u8>>,
}

pub(crate) struct HttpResponse {
    pub(crate) status: u16,
    pub(crate) status_text: String,
    pub(crate) headers: HeaderMap,
    pub(crate) body: HttpBody,
}

pub(crate) enum HttpBody {
    Buffered(Vec<u8>),
    Stream(BodyStream),
}

pub(crate) struct BodyStream {
    receiver: Receiver<BodyChunk>,
    cancelled: CancellationToken,
}

impl BodyStream {
    #[cfg(test)]
    pub(crate) fn recv(&self) -> Result<BodyChunk, flume::RecvError> {
        self.receiver.recv()
    }

    /// The next chunk, waiting at most `timeout` for it.
    pub(crate) fn recv_timeout(&self, timeout: Duration) -> Result<BodyChunk, RecvTimeoutError> {
        self.receiver.recv_timeout(timeout)
    }

    /// Whether the body's reader or writer gave it up.
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.is_cancelled()
    }

    /// Tells the body's writer that nothing reads it any more.
    pub(crate) fn cancel(&self) {
        self.cancelled.cancel();
    }
}

impl HttpResponse {
    pub(crate) fn text(status: u16, body: &str) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert(
            "content-type",
            HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        Self::buffered(status, headers, body.as_bytes().to_vec())
    }

    pub(crate) fn buffered(status: u16, headers: HeaderMap, body: Vec<u8>) -> Self {
        Self {
            status,
            status_text: StatusCode::from_u16(status)
                .ok()
                .and_then(|code| code.canonical_reason())
                .unwrap_or("")
                .to_owned(),
            headers,
            body: HttpBody::Buffered(body),
        }
    }
}

pub(crate) fn response_stream() -> (Sender<BodyChunk>, CancellationToken, HttpBody) {
    let (sender, receiver) = bounded(RESPONSE_STREAM_QUEUE);
    let cancelled = CancellationToken::new();
    (
        sender,
        cancelled.clone(),
        HttpBody::Stream(BodyStream {
            receiver,
            cancelled,
        }),
    )
}

impl HttpBody {
    /// The whole body, once it has all arrived by `deadline`.
    pub(crate) fn collect(self, deadline: Instant) -> Result<Vec<u8>, String> {
        let stream = match self {
            Self::Buffered(body) => return Ok(body),
            Self::Stream(stream) => stream,
        };
        let mut body = Vec::new();
        loop {
            match stream.receiver.recv_deadline(deadline) {
                Ok(chunk) => body.extend(chunk?),
                Err(RecvTimeoutError::Disconnected) => return Ok(body),
                Err(RecvTimeoutError::Timeout) => return Err("the body timed out".to_owned()),
            }
        }
    }
}

impl Drop for BodyStream {
    fn drop(&mut self) {
        self.cancelled.cancel();
    }
}
