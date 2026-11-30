//! Calling a method of a service entrypoint a Worker exports.

use std::sync::Arc;

use rquickjs::Ctx;

use super::bootstrap::Bootstrap;
use super::entry::load_worker_exports;
use super::failure::{finish_promise, js_exception};
use super::worker::Worker;
use crate::services::bindings::{Message, MessageCodec, Reply, Streams};
use crate::worker::quickjs::Error;

/// A call on a service: the entrypoint, its method and the arguments.
pub(crate) struct Call {
    pub(crate) entrypoint: String,
    pub(crate) method: String,
    pub(crate) arguments: Message,
}

/// Runs `call` on the entrypoint `worker` exports and returns its reply, whose
/// streams join `streams`.
pub(super) async fn invoke<'js>(
    ctx: &Ctx<'js>,
    bootstrap: &Bootstrap<'js>,
    worker: &impl Worker,
    call: Call,
    streams: &Arc<Streams>,
) -> Result<Reply, Error> {
    let codec = MessageCodec::new(ctx, bootstrap.service_streams.clone(), streams);
    let exports = load_worker_exports(ctx, worker).await?;
    let arguments = call
        .arguments
        .into_js(&codec)
        .map_err(|error| js_exception(ctx, "service arguments", error))?;
    let pending = bootstrap
        .invoke_service
        .call((exports, call.entrypoint, call.method, arguments))
        .map_err(|error| js_exception(ctx, "service invocation", error))?;
    let result = finish_promise(ctx, pending, "service result").await?;
    Reply::from_js(result, &codec).map_err(|error| js_exception(ctx, "service result", error))
}
