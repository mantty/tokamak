//! Answering a request with the Worker.

use std::io;

use tokio_util::sync::CancellationToken;

use super::context::{prepare_worker_context, worker_runtime};
use super::delivery::deliver_response;
use super::fetch::{install_request, invoke_worker};
use super::invocation::Invocation;
use super::response::response_from_js;
use super::worker::Worker;
use crate::request_model::handler::{Job, Lifetime};
use crate::worker::event_loop::AwaitedPromise;
use crate::worker::quickjs::Error;

/// Runs `job` on the Worker from a blocking thread of the gateway's Tokio runtime.
pub(crate) fn execute_request(
    worker: &impl Worker,
    job: Job,
    stopped: &CancellationToken,
) -> Result<(), Error> {
    tokio::runtime::Handle::try_current()
        .map_err(io::Error::other)?
        .block_on(execute_request_async(worker, job, stopped))
}

async fn execute_request_async(
    worker: &impl Worker,
    job: Job,
    stopped: &CancellationToken,
) -> Result<(), Error> {
    let lifetime = Lifetime {
        caller: job.cancelled.clone(),
        stopped: stopped.clone(),
        deadline: job.deadline,
    };
    let (services, owner) = Invocation::start(&lifetime);
    let (runtime, context) = worker_runtime(worker, &owner).await?;
    let awaited = AwaitedPromise::default();
    let request = context.async_with(async |ctx| -> Result<(), Error> {
        let Job {
            cancelled: _,
            deadline: _,
            request,
            response: response_sender,
            websocket,
        } = job;
        let bootstrap = prepare_worker_context(&ctx, worker, &awaited, &services, &owner)?;
        install_request(&ctx, &request)?;
        let response = tokio::select! {
            response = invoke_worker(&ctx, worker, &bootstrap, &request) => response?,
            () = lifetime.cancelled() => return Ok(()),
        };
        let response = response_from_js(&ctx, &bootstrap.host_response, response)?;
        deliver_response(&ctx, response, &response_sender, websocket, &owner, stopped).await
    });
    let request = crate::worker::event_loop::run(&runtime, &awaited, request);
    let result = tokio::select! {
        result = request => result,
        () = lifetime.terminated() => Ok(()),
    };
    let background = owner
        .finish(&runtime, &context, &awaited, std::future::ready(()))
        .await;
    if owner.caller_interrupted() {
        Ok(())
    } else {
        result.and(background)
    }
}
