//! The failures of running a Worker, and reading values that must be there.

use std::io;

use crate::js_interop::typed::JsPromise;
use crate::worker::quickjs::Error;
use rquickjs::{Ctx, FromJs, Function, Object};

pub(super) fn receiver_closed(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, message)
}

/// The `name` property of `object`.
pub(super) fn property<'js, T: FromJs<'js>>(object: &Object<'js>, name: &str) -> Result<T, Error> {
    object.get(name).map_err(|error| js_error(name, error))
}

/// The global `name` of `ctx`.
pub(super) fn global<'js, T: FromJs<'js>>(ctx: &Ctx<'js>, name: &str) -> Result<T, Error> {
    ctx.globals()
        .get(name)
        .map_err(|error| js_error(name, error))
}

/// The function `source` evaluates to.
pub(super) fn eval_function<'js>(
    ctx: &Ctx<'js>,
    source: &str,
    stage: &str,
) -> Result<Function<'js>, Error> {
    ctx.eval(source).map_err(|error| js_error(stage, error))
}

pub(super) fn js_error(stage: &str, error: impl std::fmt::Display) -> Error {
    Error::Engine(format!("{stage}: {error}"))
}

pub(super) fn js_exception(ctx: &Ctx<'_>, stage: &str, error: impl std::fmt::Display) -> Error {
    let value = ctx.catch();
    let detail = value.as_exception().map_or_else(
        || error.to_string(),
        |exception| {
            let message = exception.message().unwrap_or_default();
            let stack = exception.stack().unwrap_or_default();
            if stack.is_empty() {
                message
            } else {
                format!("{message}\n{stack}")
            }
        },
    );
    Error::Engine(format!("{stage}: {detail}"))
}

pub(super) async fn finish_promise<'js, T: FromJs<'js>>(
    ctx: &Ctx<'js>,
    promise: impl Into<JsPromise<'js, T>>,
    stage: &'static str,
) -> Result<T, Error> {
    let _waiting = crate::worker::event_loop::PromiseWait::enter(ctx, stage);
    promise
        .into()
        .into_future()
        .await
        .map_err(|error| js_exception(ctx, stage, error))
}
