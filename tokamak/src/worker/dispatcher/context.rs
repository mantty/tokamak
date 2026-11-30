//! A Worker's runtime and context, created for one invocation.

use std::sync::Arc;

use rquickjs::{AsyncContext, AsyncRuntime, Ctx, FromJs};

use super::bootstrap::Bootstrap;
use super::failure::{js_error, js_exception};
use super::invocation::Invocation;
use super::worker::Worker;
use crate::services::bindings::Scope;
use crate::worker::event_loop::AwaitedPromise;
use crate::worker::quickjs::Error;

/// A fresh `QuickJS` runtime that loads `worker`'s modules and is interrupted
/// once `owner` is.
pub(super) async fn worker_runtime(
    worker: &impl Worker,
    owner: &Arc<Invocation>,
) -> Result<(AsyncRuntime, AsyncContext), Error> {
    let runtime = AsyncRuntime::new().map_err(|error| js_error("runtime", error))?;
    let interrupted = Arc::clone(owner);
    runtime
        .set_interrupt_handler(Some(Box::new(move || interrupted.interrupted())))
        .await;
    let (resolver, loader) = worker.modules();
    runtime.set_loader(resolver, loader).await;
    let context = AsyncContext::full(&runtime)
        .await
        .map_err(|error| js_error("context", error))?;
    Ok((runtime, context))
}

/// Has `worker` fill `ctx`, and gives `owner` the Worker's `waitUntil` work,
/// returning the bootstrap's functions.
pub(super) fn prepare_worker_context<'js>(
    ctx: &Ctx<'js>,
    worker: &impl Worker,
    awaited: &AwaitedPromise,
    services: &Scope,
    owner: &Arc<Invocation>,
) -> Result<Bootstrap<'js>, Error> {
    ctx.store_userdata(awaited.clone())
        .map_err(|error| js_error("event loop", error))?;
    let bootstrap = worker.prepare(ctx, services)?;
    let bootstrap = Bootstrap::from_js(ctx, bootstrap.into_value())
        .map_err(|error| js_exception(ctx, "runtime initialization", error))?;
    owner.track_wait_until(ctx, &bootstrap.track_wait_until)?;
    Ok(bootstrap)
}
