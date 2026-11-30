//! A Worker's WebSocket, carried between the client and the runtime.

use super::failure::{js_error, js_exception};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use crate::js_interop::typed::JsFunction;
use crate::request_model::websocket::{
    WebSocketInbound, WebSocketJob, WebSocketOutbound, WebSocketOutgoing,
};
use crate::worker::quickjs::Error;
use rquickjs::{
    ArrayBuffer, Class, Ctx, Exception, FromJs, IntoJs, JsLifetime, Object, Value, class::Trace,
};
use tokamak_macros::JsType;

/// Relays frames between the host's WebSocket and `native`, the runtime's end
/// of the Worker's socket.
pub(super) async fn websocket_loop<'js>(
    ctx: &Ctx<'js>,
    native: &NativeSocket<'js>,
    websocket: &WebSocketJob,
    stopped: &CancellationToken,
) -> Result<(), Error> {
    let changed = Arc::new(tokio::sync::Notify::new());
    let notifier = Class::instance(ctx.clone(), SocketNotifier::new(Arc::clone(&changed)))
        .map_err(|error| js_error("WebSocket notification", error))?;
    native
        .listen
        .call((notifier,))
        .map_err(|error| js_exception(ctx, "WebSocket", error))?;
    drain_pending_jobs(ctx);
    let mut open = true;
    while open {
        drain_websocket_outbox(native, &websocket.outgoing).await?;
        websocket
            .outgoing
            .send_async(WebSocketOutbound::Ready)
            .await;
        let event = loop {
            if stopped.is_cancelled() {
                return Ok(());
            }
            tokio::select! {
                event = websocket.incoming.recv_async() => break event,
                () = changed.notified() => {
                    drain_websocket_outbox(native, &websocket.outgoing).await?;
                },
                () = stopped.cancelled() => return Ok(()),
            }
        };
        open = deliver_websocket_event(ctx, native, event)?;
        drain_pending_jobs(ctx);
    }
    Ok(())
}

/// Delivers the host's WebSocket `event` to the runtime's `receive`, `close`
/// or `disconnect`, returning whether the connection is still open.
pub(super) fn deliver_websocket_event<'js>(
    ctx: &Ctx<'js>,
    native: &NativeSocket<'js>,
    event: Result<WebSocketInbound, flume::RecvError>,
) -> Result<bool, Error> {
    match event {
        Ok(WebSocketInbound::Message { binary, payload }) => {
            native
                .receive
                .call((WebSocketData { binary, payload },))
                .map_err(|error| js_exception(ctx, "WebSocket message", error))?;
            Ok(true)
        }
        // The client's close frame ended the connection.
        Ok(WebSocketInbound::Close { code, reason }) => {
            native
                .close
                .call((code, reason))
                .map_err(|error| js_exception(ctx, "WebSocket close", error))?;
            Ok(false)
        }
        // The connection ended without a close frame.
        Err(_) => {
            native
                .disconnect
                .call(())
                .map_err(|error| js_exception(ctx, "WebSocket close", error))?;
            Ok(false)
        }
    }
}

pub(super) async fn drain_websocket_outbox(
    native: &NativeSocket<'_>,
    outgoing: &WebSocketOutgoing,
) -> Result<(), Error> {
    let frames = native
        .take
        .call(())
        .map_err(|error| js_error("WebSocket outbox", error))?;
    for frame in frames {
        outgoing.send_async(frame.0).await;
    }
    Ok(())
}

/// Runs the microtasks waiting in `ctx`.
fn drain_pending_jobs(ctx: &Ctx<'_>) {
    while ctx.execute_pending_job() {}
}

/// The host's end of a Worker's WebSocket.
#[derive(FromJs, JsType)]
pub(crate) struct NativeSocket<'js> {
    /// Delivers a message from the client.
    pub(super) receive: JsFunction<'js, (WebSocketData,)>,
    /// Delivers the client's close frame's code and reason.
    pub(super) close: JsFunction<'js, (u16, String)>,
    /// Tells the socket that the connection ended without a close frame.
    pub(super) disconnect: JsFunction<'js, ()>,
    /// The frames the Worker has sent since the last call.
    pub(super) take: JsFunction<'js, (), Vec<OutboxFrame>>,
    /// Has the socket notify the host whenever the Worker sends a frame.
    pub(super) listen: JsFunction<'js, (Class<'js, SocketNotifier>,)>,
}

/// A WebSocket message from the client: an `ArrayBuffer` when binary, else
/// its payload decoded as UTF-8.
pub(crate) struct WebSocketData {
    pub(super) binary: bool,
    pub(super) payload: Vec<u8>,
}

impl<'js> IntoJs<'js> for WebSocketData {
    fn into_js(self, ctx: &Ctx<'js>) -> rquickjs::Result<Value<'js>> {
        if self.binary {
            ArrayBuffer::new(ctx.clone(), self.payload).map(ArrayBuffer::into_value)
        } else {
            String::from_utf8_lossy(&self.payload).into_js(ctx)
        }
    }
}

impl crate::typescript_types::JsType for WebSocketData {
    fn typescript(_: &mut crate::typescript_types::Types) -> String {
        "string | ArrayBuffer".to_owned()
    }
}

/// A frame the Worker sent on its WebSocket.
pub(crate) struct OutboxFrame(pub(super) WebSocketOutbound);

impl<'js> FromJs<'js> for OutboxFrame {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<Self> {
        let frame = Object::from_js(ctx, value)?;
        let frame_type: String = frame.get("type")?;
        let outbound = match frame_type.as_str() {
            "message" => {
                let binary: bool = frame.get("binary")?;
                let payload = if binary {
                    let data: ArrayBuffer = frame.get("data")?;
                    data.as_bytes()
                        .ok_or_else(|| Exception::throw_type(ctx, "WebSocket data was detached"))?
                        .to_vec()
                } else {
                    frame.get::<_, String>("data")?.into_bytes()
                };
                WebSocketOutbound::Message { binary, payload }
            }
            "close" => WebSocketOutbound::Close {
                code: frame.get("code")?,
                reason: frame.get("reason")?,
            },
            _ => return Err(Exception::throw_type(ctx, "Unknown WebSocket outbox frame")),
        };
        Ok(Self(outbound))
    }
}

impl crate::typescript_types::JsType for OutboxFrame {
    fn typescript(types: &mut crate::typescript_types::Types) -> String {
        types.named("OutboxFrame", std::any::type_name::<Self>(), |_| {
            crate::typescript_types::alias(
                "OutboxFrame",
                "{ type: \"message\"; binary: true; data: ArrayBuffer } \
                 | { type: \"message\"; binary: false; data: string } \
                 | { type: \"close\"; code: number; reason: string }",
            )
        })
    }
}

/// Wakes the host when the Worker sends a WebSocket frame.
#[derive(Trace, JsLifetime)]
#[rquickjs::class]
pub(crate) struct SocketNotifier {
    #[qjs(skip_trace)]
    changed: Arc<tokio::sync::Notify>,
}

#[tokamak_macros::js_methods]
#[rquickjs::methods]
impl SocketNotifier {
    pub fn notify(&self) {
        self.changed.notify_one();
    }
}

impl SocketNotifier {
    pub(super) fn new(changed: Arc<tokio::sync::Notify>) -> Self {
        Self { changed }
    }
}
