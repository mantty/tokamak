//! The Worker's entry module: loading it, and its exports.

use rquickjs::{Ctx, Function, Module, Object, Value};

use super::failure::{eval_function, finish_promise, global, js_error, js_exception};
use super::worker::Worker;
use crate::worker::quickjs::Error;

/// Evaluate the Worker's entry module and return its default export, constructed
/// when it is a class.
pub(crate) async fn load_worker<'js>(
    ctx: &Ctx<'js>,
    worker: &impl Worker,
) -> Result<Object<'js>, Error> {
    let exports = load_worker_exports(ctx, worker).await?;
    let execution_context: Value = global(ctx, "__tokamak_context")?;
    let environment: Value = global(ctx, "__tokamak_env")?;
    let default: Value = exports
        .get("default")
        .map_err(|error| js_error("worker export", error))?;
    let instantiate = eval_function(
        ctx,
        "(worker, context, env) => typeof worker === 'function' ? new worker(context, env) : worker",
        "worker entrypoint",
    )?;
    instantiate
        .call((default, execution_context, environment))
        .map_err(|error| js_error("worker entrypoint", error))
}

/// Evaluate the Worker's entry module and return its exports.
pub(super) async fn load_worker_exports<'js>(
    ctx: &Ctx<'js>,
    worker: &impl Worker,
) -> Result<Object<'js>, Error> {
    let bytes = worker.entry_module()?;
    let module = unsafe { Module::load(ctx.clone(), &bytes) }
        .map_err(|error| js_exception(ctx, "load", error))?;
    let (module, evaluation) = module.eval().map_err(|error| js_error("evaluate", error))?;
    finish_promise::<()>(ctx, evaluation, "module initialization").await?;
    let exports = module
        .namespace()
        .map_err(|error| js_error("worker exports", error))?;
    ctx.globals()
        .set("__tokamak_exports", exports.clone())
        .map_err(|error| js_error("worker exports", error))?;
    let execution_context: Value = global(ctx, "__tokamak_context")?;
    if let Some(context) = execution_context.as_object() {
        context
            .set("exports", exports.clone())
            .map_err(|error| js_error("execution context exports", error))?;
    }
    Ok(exports)
}

/// The entrypoint's `fetch` handler bound to it, returning a promise.
pub(super) fn worker_fetch<'js>(
    ctx: &Ctx<'js>,
    entrypoint: &Object<'js>,
) -> Result<Function<'js>, Error> {
    let bind = eval_function(
        ctx,
        "(worker) => typeof worker.fetch === 'function' \
            ? (...args) => Promise.resolve(worker.fetch(...args)) \
            : undefined",
        "worker fetch",
    )?;
    let fetch: Option<Function> = bind
        .call((entrypoint.clone(),))
        .map_err(|error| js_error("worker fetch", error))?;
    fetch.ok_or_else(|| Error::Engine("worker fetch: the Worker does not export fetch".to_owned()))
}
