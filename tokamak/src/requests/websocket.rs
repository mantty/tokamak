//! The WebSocket a handler serves: its frames and the channels they cross.

use std::io;

use flume::{Receiver, Sender};

use crate::readiness::{Readiness, Waker};

const MAX_WEBSOCKET_QUEUE: usize = 100;

pub(crate) struct WebSocketJob {
    pub(crate) incoming: Receiver<WebSocketInbound>,
    pub(crate) outgoing: WebSocketOutgoing,
}

pub(crate) struct WebSocketBridge {
    pub(crate) incoming: Sender<WebSocketInbound>,
    pub(crate) outgoing: Receiver<WebSocketOutbound>,
    pub(crate) readiness: Readiness,
}

/// Queues frames for the connection thread and wakes its readiness wait.
///
/// Frames sent once the connection has ended are dropped. The end reaches the
/// handler through the job's `incoming` channel.
pub(crate) struct WebSocketOutgoing {
    // `sender` drops before `waker`, so the final wake finds the channel disconnected.
    sender: Sender<WebSocketOutbound>,
    waker: Waker,
}

impl WebSocketOutgoing {
    pub(crate) fn send(&self, frame: WebSocketOutbound) {
        if self.sender.send(frame).is_ok() {
            self.wake();
        }
    }

    pub(crate) async fn send_async(&self, frame: WebSocketOutbound) {
        if self.sender.send_async(frame).await.is_ok() {
            self.wake();
        }
    }

    fn wake(&self) {
        // A failed wake delays the frame until the next socket event; the frame is still queued.
        let _ = self.waker.wake();
    }
}

pub(crate) enum WebSocketInbound {
    Message { binary: bool, payload: Vec<u8> },
    Close { code: u16, reason: String },
}

pub(crate) enum WebSocketOutbound {
    Message { binary: bool, payload: Vec<u8> },
    Close { code: u16, reason: String },
    Ready,
}

pub(crate) fn websocket_channels() -> io::Result<(WebSocketJob, WebSocketBridge)> {
    let (incoming_sender, incoming_receiver) = flume::bounded(MAX_WEBSOCKET_QUEUE);
    let (outgoing_sender, outgoing_receiver) = flume::bounded(MAX_WEBSOCKET_QUEUE);
    let (readiness, waker) = Readiness::new()?;
    let job = WebSocketJob {
        incoming: incoming_receiver,
        outgoing: WebSocketOutgoing {
            sender: outgoing_sender,
            waker,
        },
    };
    let bridge = WebSocketBridge {
        incoming: incoming_sender,
        outgoing: outgoing_receiver,
        readiness,
    };
    Ok((job, bridge))
}
