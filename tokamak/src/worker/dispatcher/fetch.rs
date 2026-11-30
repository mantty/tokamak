//! Calling the Worker's `fetch` handler with the host's request.

use rquickjs::{Ctx, Object, Promise, TypedArray, Value};

use super::bootstrap::{Bootstrap, RequestDescriptor};
use super::entry::{load_worker, worker_fetch};
use super::failure::{finish_promise, global, js_error, js_exception};
use super::worker::Worker;
use crate::request_model::http::HttpRequest;
use crate::worker::quickjs::Error;

pub(super) async fn invoke_worker<'js>(
    ctx: &Ctx<'js>,
    worker: &impl Worker,
    bootstrap: &Bootstrap<'js>,
    request: &HttpRequest,
) -> Result<Value<'js>, Error> {
    let entrypoint = load_worker(ctx, worker).await?;
    let fetch = worker_fetch(ctx, &entrypoint)?;
    let body = request
        .body
        .as_deref()
        .map(|body| TypedArray::<u8>::new_copy(ctx.clone(), body))
        .transpose()
        .map_err(|error| js_error("request body", error))?;
    let request = bootstrap
        .host_request
        .call((RequestDescriptor::new(request), body))
        .map_err(|error| js_exception(ctx, "request", error))?;
    let environment: Object = global(ctx, "__tokamak_env")?;
    let execution_context: Object = global(ctx, "__tokamak_context")?;
    let response: Promise = fetch
        .call((request, environment, execution_context))
        .map_err(|error| js_error("fetch", error))?;
    finish_promise(ctx, response, "response").await
}

/// Install the request's descriptor as `__tokamak_request`.
pub(super) fn install_request(ctx: &Ctx<'_>, request: &HttpRequest) -> Result<(), Error> {
    ctx.globals()
        .set("__tokamak_request", RequestDescriptor::new(request))
        .map_err(|error| js_error("setup", error))
}
