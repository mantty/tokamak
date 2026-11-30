//! Running a call on a service.

use rquickjs::{AsyncContext, AsyncRuntime};

use super::context::{prepare_worker_context, worker_runtime};
use super::invocation::Invocation;
use super::service_entry::{Call, invoke};
use super::worker::Worker;
use crate::request_model::handler::Lifetime;
use crate::services::bindings::{Reply, Scope};
use crate::worker::event_loop::AwaitedPromise;
use crate::worker::quickjs::Error;

pub(crate) async fn execute_service(
    worker: &impl Worker,
    call: Call,
    lifetime: &Lifetime,
    reply: &flume::Sender<Result<Reply, Error>>,
) -> Result<(), Error> {
    let (services, owner) = Invocation::start(lifetime);
    let (runtime, context) = worker_runtime(worker, &owner).await?;
    let awaited = AwaitedPromise::default();
    let invocation = context.async_with(async |ctx| -> Result<Reply, Error> {
        let bootstrap = prepare_worker_context(&ctx, worker, &awaited, &services, &owner)?;
        invoke(&ctx, &bootstrap, worker, call, &services.streams).await
    });
    let result = tokio::select! {
        result = crate::worker::event_loop::run(&runtime, &awaited, invocation) => result,
        () = lifetime.cancelled() => Err(Error::Engine("Service invocation was cancelled".into())),
    };
    let _ = reply.send(result);
    drain_streams(&runtime, &context, &awaited, &services, &owner, lifetime).await;
    if let Err(error) = owner
        .finish(&runtime, &context, &awaited, services.streams.until_none())
        .await
    {
        eprintln!("tokamak service waitUntil: {error}");
    }
    Ok(())
}

/// Runs the service Worker's streams until they close, or cancels them when
/// `lifetime` ends.
async fn drain_streams(
    runtime: &AsyncRuntime,
    context: &AsyncContext,
    awaited: &AwaitedPromise,
    services: &Scope,
    owner: &Invocation,
    lifetime: &Lifetime,
) {
    let streaming = context.async_with(async |_ctx| {
        services.streams.until_none().await;
        Ok(())
    });
    tokio::select! {
        result = crate::worker::event_loop::run(runtime, awaited, streaming) => {
            if let Err(error) = result { eprintln!("tokamak service stream: {error}"); }
        }
        () = lifetime.cancelled() => {
            owner.background_deadline();
            services.streams.cancel();
        },
    }
}
