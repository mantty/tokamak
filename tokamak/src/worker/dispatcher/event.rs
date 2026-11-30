//! Delivering an event to the Worker.

use std::io;

use rquickjs::{FromJs, TypedArray};
use tokio_util::sync::CancellationToken;

use super::context::{prepare_worker_context, worker_runtime};
use super::entry::load_worker_exports;
use super::failure::{finish_promise, js_error, js_exception};
use super::invocation::Invocation;
use super::worker::Worker;
use crate::request_model::handler::{EventJob, Lifetime};
use crate::worker::event_loop::AwaitedPromise;
use crate::worker::quickjs::Error;

/// Runs the Worker's handler of `event` in a fresh `QuickJS` runtime, as a
/// request runs, interrupting it at `event.deadline`, and sends its reply to
/// `event.delivered`. The reply stands once the handler returns, whether or
/// not its `waitUntil` promises settle before the deadline.
pub(super) async fn execute_event(
    worker: &impl Worker,
    event: EventJob,
    stopped: &CancellationToken,
) {
    let EventJob {
        name,
        event,
        deadline,
        delivered,
    } = event;
    let lifetime = Lifetime {
        caller: stopped.child_token(),
        stopped: stopped.clone(),
        deadline: Some(deadline),
    };
    let (services, owner) = Invocation::start(&lifetime);
    let (runtime, context) = match worker_runtime(worker, &owner).await {
        Ok(invocation) => invocation,
        Err(error) => {
            let _ = delivered.send(Err(error.into()));
            return;
        }
    };
    let awaited = AwaitedPromise::default();
    let dispatch = context.async_with(async |ctx| -> Result<Vec<u8>, Error> {
        let bootstrap = prepare_worker_context(&ctx, worker, &awaited, &services, &owner)?;
        let exports = load_worker_exports(&ctx, worker).await?;
        let event = TypedArray::new(ctx.clone(), event)
            .map_err(|error| js_error("event payload", error))?;
        let pending = bootstrap
            .dispatch_event
            .call((exports, name.clone(), event))
            .map_err(|error| js_exception(&ctx, &name, error))?;
        let reply = finish_promise(&ctx, pending, "event").await?;
        let reply: TypedArray<u8> =
            FromJs::from_js(&ctx, reply).map_err(|error| js_exception(&ctx, "event", error))?;
        Ok(reply
            .as_bytes()
            .ok_or_else(|| js_error("event", "detached reply buffer"))?
            .to_vec())
    });
    let deadline = tokio::time::Instant::from_std(deadline);
    let delivery = tokio::select! {
        delivery = crate::worker::event_loop::run(&runtime, &awaited, dispatch) => delivery,
        () = tokio::time::sleep_until(deadline) => {
            let message = format!("{name} did not complete before its deadline");
            Err(io::Error::new(io::ErrorKind::TimedOut, message).into())
        }
        () = stopped.cancelled() => return,
    };
    if delivery.is_ok()
        && let Err(error) = owner
            .finish(&runtime, &context, &awaited, std::future::ready(()))
            .await
    {
        eprintln!("tokamak event waitUntil: {error}");
    }
    let _ = delivered.send(delivery.map_err(Into::into));
}
