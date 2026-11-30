//! Calling `node:fs` functions with a callback.

use super::*;
use CallbackOperation::{Custom, Descriptor, DescriptorAlone, Shared};

/// An operation given the arguments before the callback. An error from it is
/// thrown to the caller; failed [`CallbackArguments`] go to the callback.
pub(super) type CustomOperation =
    for<'js> fn(&Ctx<'js>, Vec<Value<'js>>) -> Result<CallbackArguments<'js>>;

/// How a `node:fs` function called with a callback takes its arguments.
#[derive(Clone, Copy)]
pub(super) enum CallbackOperation {
    /// The operation's own arguments.
    Shared(Operation),
    /// `(fd)`.
    Descriptor(DescriptorOperation),
    /// `(fd)`, run without a callback when called with the descriptor alone.
    DescriptorAlone(DescriptorOperation),
    /// Arguments the operation takes for itself.
    Custom(CustomOperation),
}

pub(super) fn callback_call<'js>(
    ctx: Ctx<'js>,
    operation: CallbackOperation,
    args: Rest<Value<'js>>,
) -> Result<()> {
    let mut args = args.0;
    if let (DescriptorAlone(operation), 1) = (operation, args.len()) {
        let descriptor = take_descriptor(&ctx, &mut args)?;
        return operation(ctx, descriptor);
    }
    let callback = take_callback(&ctx, &mut args)?;
    let result = callback_arguments(&ctx, operation, args)?;
    callback_values(&ctx, callback, result)
}

/// The arguments the callback of `operation` is called with. An error taking
/// the operation's own arguments is thrown to the caller instead.
fn callback_arguments<'js>(
    ctx: &Ctx<'js>,
    operation: CallbackOperation,
    mut args: Vec<Value<'js>>,
) -> Result<CallbackArguments<'js>> {
    let result = match operation {
        Shared(Operation::Value(operation, check)) => {
            let input = take_arg(ctx, &mut args)?;
            let options = Opt(args.pop());
            if let Some(check) = check {
                check_encoding(ctx, options.0.as_ref(), check)?;
            }
            reply(ctx, operation(ctx.clone(), input, options))
        }
        Shared(Operation::Path(operation)) => {
            let input = take_arg(ctx, &mut args)?;
            if !args.is_empty() {
                return Err(invalid_arg_type(ctx, "callback", "of type function"));
            }
            reply(ctx, operation(ctx.clone(), input))
        }
        Shared(Operation::Options(operation)) => {
            let input = take_arg(ctx, &mut args)?;
            let options = Opt(args.pop());
            reply(ctx, operation(ctx.clone(), input, options))
        }
        Shared(Operation::Pair(operation)) => {
            let first = take_arg(ctx, &mut args)?;
            let second = take_arg(ctx, &mut args)?;
            reply(ctx, operation(ctx.clone(), first, second))
        }
        Shared(Operation::PairOptions(operation)) => {
            let first = take_arg(ctx, &mut args)?;
            let second = take_arg(ctx, &mut args)?;
            let options = Opt(args.pop());
            reply(ctx, operation(ctx.clone(), first, second, options))
        }
        Shared(Operation::Owner(operation)) => {
            let input = take_arg(ctx, &mut args)?;
            let uid = take_u32(ctx, &mut args)?;
            let gid = take_u32(ctx, &mut args)?;
            reply(ctx, operation(ctx.clone(), input, uid, gid))
        }
        Shared(Operation::Times(operation)) => {
            let input = take_arg(ctx, &mut args)?;
            let atime = take_arg(ctx, &mut args)?;
            let mtime = take_arg(ctx, &mut args)?;
            reply(ctx, operation(ctx.clone(), input, atime, mtime))
        }
        Descriptor(operation) | DescriptorAlone(operation) => {
            let descriptor = take_descriptor(ctx, &mut args)?;
            reply(ctx, operation(ctx.clone(), descriptor))
        }
        Custom(operation) => return operation(ctx, args),
    };
    Ok(result)
}

/// The functions `node:fs` alone exports that take a callback, by name.
pub(super) const CALLBACKS: &[(&str, CallbackOperation)] = &[
    ("access", Custom(access_callback)),
    ("exists", Custom(exists_callback)),
    ("appendFile", Custom(append_file_callback)),
    ("chown", Shared(Operation::Owner(chown_callback))),
    ("close", DescriptorAlone(close_sync)),
    ("copyFile", Custom(copy_file_callback)),
    ("cp", Custom(cp_callback)),
    ("fchmod", Custom(fchmod_callback)),
    ("fchown", Custom(fchown_callback)),
    ("fdatasync", Descriptor(fsync_sync)),
    ("fstat", Custom(fstat_callback)),
    ("fsync", DescriptorAlone(fsync_sync)),
    ("ftruncate", Custom(ftruncate_callback)),
    ("futimes", Custom(futimes_callback)),
    ("glob", Shared(Operation::Value(glob_sync, None))),
    ("open", Custom(open_callback)),
    ("readv", Custom(readv_callback)),
    ("truncate", Custom(truncate_callback)),
    ("write", Custom(write_callback)),
    ("writev", Custom(writev_callback)),
];

/// `(path, data, options?)`, written as `writeFile` writes when given
/// options, as workerd does.
fn append_file_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> Result<CallbackArguments<'js>> {
    let input = take_arg(ctx, &mut args)?;
    let data = take_arg(ctx, &mut args)?;
    let write: PairOptionsOperation = if args.is_empty() {
        append_file_sync
    } else {
        write_file_sync
    };
    Ok(reply(ctx, write(ctx.clone(), input, data, Opt(args.pop()))))
}

fn ftruncate_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let length = take_opt_u64(ctx, &mut args)?;
    Ok(reply(ctx, ftruncate_sync(ctx.clone(), descriptor, length)))
}

fn open_callback<'js>(ctx: &Ctx<'js>, mut args: Vec<Value<'js>>) -> Result<CallbackArguments<'js>> {
    let input = take_arg(ctx, &mut args)?;
    let flags = take_front_value(&mut args);
    let mode = take_front_value(&mut args);
    Ok(reply(
        ctx,
        open_sync(ctx.clone(), input, Opt(flags), Opt(mode)),
    ))
}

fn truncate_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> Result<CallbackArguments<'js>> {
    let input = take_arg(ctx, &mut args)?;
    let length = take_opt_u64(ctx, &mut args)?;
    Ok(reply(ctx, truncate_sync(ctx.clone(), input, length)))
}

fn access_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> Result<CallbackArguments<'js>> {
    let input = take_arg(ctx, &mut args)?;
    let mode = take_opt_u32(ctx, &mut args)?;
    Ok(reply(ctx, access_sync(ctx.clone(), input, mode)))
}

/// Answers with the result alone, without an error argument.
fn exists_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> Result<CallbackArguments<'js>> {
    let input = take_arg(ctx, &mut args)?;
    Ok(Ok(vec![exists_sync(ctx.clone(), input)?.into_js(ctx)?]))
}

fn fchmod_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let mode = take_arg(ctx, &mut args)?;
    Ok(reply(ctx, fchmod_sync(ctx.clone(), descriptor, mode)))
}

fn fchown_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let uid = take_u32(ctx, &mut args)?;
    let gid = take_u32(ctx, &mut args)?;
    Ok(reply(ctx, fchown_sync(ctx.clone(), descriptor, uid, gid)))
}

fn fstat_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let options = Opt(args.pop());
    Ok(reply(ctx, fstat_sync(ctx.clone(), descriptor, options)))
}

fn futimes_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let atime = take_arg(ctx, &mut args)?;
    let mtime = take_arg(ctx, &mut args)?;
    Ok(reply(
        ctx,
        futimes_sync(ctx.clone(), descriptor, atime, mtime),
    ))
}
