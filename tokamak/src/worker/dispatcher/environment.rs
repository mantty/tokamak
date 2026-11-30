//! Giving a Worker's context its globals: its environment, the Node file
//! system, the stores and the runtime bootstrap.

use std::sync::Arc;

use rquickjs::{Ctx, Module, Object};

use super::apis::Apis;
use super::failure::{js_error, js_exception};
use super::loader::BOOTSTRAP;
use crate::worker::quickjs::Error;
use crate::worker::worker_bundle::{RuntimeConfig, WorkerBundle};

pub(super) fn install_worker_globals(ctx: &Ctx<'_>, config: &RuntimeConfig) -> Result<(), Error> {
    let environment = serde_json::to_string(&config.environment)?;
    ctx.eval::<(), _>(format!("globalThis.__tokamak_env = {environment};"))
        .map_err(|error| js_error("setup", error))?;
    crate::globals::cache::attach(ctx, &config.cache).map_err(|error| js_error("caches", error))?;
    if let Some(storage) = &config.storage {
        Arc::clone(storage)
            .attach(ctx)
            .map_err(|error| js_error("storage", error))?;
    }
    Ok(())
}

/// Install the file system and evaluate the runtime bootstrap, returning it.
pub(super) fn initialize_worker_context<'js, A: Apis>(
    ctx: &Ctx<'js>,
    worker: &WorkerBundle,
) -> Result<Object<'js>, Error> {
    A::install_files(ctx, &worker.app.bundle()).map_err(|error| js_error("node fs", error))?;
    let bootstrap = Module::import(ctx, BOOTSTRAP)
        .and_then(|promise| promise.finish::<Object>())
        .and_then(|exports| exports.get::<_, Object>("bootstrap"));
    bootstrap.map_err(|error| js_exception(ctx, "runtime initialization", error))
}
