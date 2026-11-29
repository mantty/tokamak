#![allow(clippy::wildcard_imports)]

//! Taking the arguments of a `node:fs` function called with a callback, and
//! calling the callback.

use super::*;

/// The arguments a callback is called with.
pub(super) type CallbackArguments<'js> = rquickjs::Result<Vec<Value<'js>>>;

/// Callback arguments for an operation result: `(null, value)`.
pub(super) fn reply<'js>(
    ctx: &Ctx<'js>,
    result: rquickjs::Result<impl IntoJs<'js>>,
) -> CallbackArguments<'js> {
    Ok(vec![Value::new_null(ctx.clone()), result?.into_js(ctx)?])
}

/// Callback arguments for a buffered transfer: `(null, count, buffer)`.
pub(super) fn reply_with_buffer<'js>(
    ctx: &Ctx<'js>,
    count: rquickjs::Result<u32>,
    buffer: Value<'js>,
) -> CallbackArguments<'js> {
    Ok(vec![
        Value::new_null(ctx.clone()),
        count?.into_js(ctx)?,
        buffer,
    ])
}

pub(super) fn take_arg<'js>(
    ctx: &Ctx<'js>,
    args: &mut Vec<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    if args.is_empty() {
        return Err(Exception::throw_type(ctx, "missing filesystem argument"));
    }
    Ok(args.remove(0))
}

/// The callback, which is the last argument.
pub(super) fn take_callback<'js>(
    ctx: &Ctx<'js>,
    args: &mut Vec<Value<'js>>,
) -> rquickjs::Result<Function<'js>> {
    args.pop()
        .and_then(|callback| Function::from_value(callback).ok())
        .ok_or_else(|| {
            throw_type_error(
                ctx,
                "ERR_INVALID_ARG_TYPE",
                "The \"callback\" argument must be of type function",
            )
        })
}

/// The next argument as an unsigned number.
pub(super) fn take_u32<'js>(ctx: &Ctx<'js>, args: &mut Vec<Value<'js>>) -> rquickjs::Result<u32> {
    numeric_u32(ctx, take_arg(ctx, args)?)
}

/// The next argument as a descriptor.
pub(super) fn take_descriptor<'js>(
    ctx: &Ctx<'js>,
    args: &mut Vec<Value<'js>>,
) -> rquickjs::Result<u32> {
    descriptor_value(ctx, take_arg(ctx, args)?)
}

pub(super) fn take_front_value<'js>(args: &mut Vec<Value<'js>>) -> Option<Value<'js>> {
    (!args.is_empty()).then(|| args.remove(0))
}

pub(super) fn take_opt_u32<'js>(
    ctx: &Ctx<'js>,
    args: &mut Vec<Value<'js>>,
) -> rquickjs::Result<Opt<u32>> {
    defined(args.pop())
        .map(|value| numeric_u32(ctx, value))
        .transpose()
        .map(Opt)
}

pub(super) fn take_opt_u64<'js>(
    ctx: &Ctx<'js>,
    args: &mut Vec<Value<'js>>,
) -> rquickjs::Result<Opt<u64>> {
    defined(args.pop())
        .map(|value| Coerced::<u64>::from_js(ctx, value).map(|value| value.0))
        .transpose()
        .map(Opt)
}

pub(super) fn callback_values<'js>(
    ctx: &Ctx<'js>,
    callback: Function<'js>,
    result: rquickjs::Result<Vec<Value<'js>>>,
) -> rquickjs::Result<()> {
    let values = match result {
        Ok(values) => values,
        Err(_error) if ctx.has_exception() => vec![ctx.catch()],
        Err(error) => return Err(error),
    };
    let task = Function::new(ctx.clone(), move |_: Ctx<'js>| {
        callback.call::<_, ()>((Rest(values.clone()),))
    })?;
    if let Some(queue_microtask) = ctx.globals().get::<_, Option<Function>>("queueMicrotask")? {
        queue_microtask.call::<_, ()>((task,))
    } else {
        task.call::<_, ()>(())
    }
}
