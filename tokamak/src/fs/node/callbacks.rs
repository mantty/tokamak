#![allow(clippy::wildcard_imports)]

//! Calling `node:fs` functions with a callback.

use super::*;

/// How a `node:fs` function called with a callback takes its arguments.
/// An operation given the arguments before the callback. An error from it is
/// thrown to the caller; failed [`CallbackArguments`] go to the callback.
pub(super) type CustomOperation =
    for<'js> fn(&Ctx<'js>, Vec<Value<'js>>) -> rquickjs::Result<CallbackArguments<'js>>;

#[derive(Clone, Copy)]
pub(super) enum CallbackOperation {
    /// `(input, options?)`, answering with a value, with the options checked
    /// before the call when it names a check.
    Value(ValueOperation, Option<EncodingCheck>),
    /// `(path, options?)`.
    Options(OptionsOperation),
    /// `(first, second)`.
    Pair(PairOperation),
    /// `(first, second, options?)`.
    PairOptions(PairOptionsOperation),
    /// `(path, uid, gid)`.
    Owner(OwnerOperation),
    /// `(path, atime, mtime)`.
    Times(TimesOperation),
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
) -> rquickjs::Result<()> {
    let mut args = args.0;
    if let (CallbackOperation::DescriptorAlone(operation), 1) = (operation, args.len()) {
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
) -> rquickjs::Result<CallbackArguments<'js>> {
    let result = match operation {
        CallbackOperation::Value(operation, check) => {
            let input = take_arg(ctx, &mut args)?;
            let options = Opt(args.pop());
            if let Some(check) = check {
                check_encoding(ctx, options.0.as_ref(), check)?;
            }
            reply(ctx, operation(ctx.clone(), input, options))
        }
        CallbackOperation::Options(operation) => {
            let input = take_arg(ctx, &mut args)?;
            let options = Opt(args.pop());
            reply(ctx, operation(ctx.clone(), input, options))
        }
        CallbackOperation::Pair(operation) => {
            let first = take_arg(ctx, &mut args)?;
            let second = take_arg(ctx, &mut args)?;
            reply(ctx, operation(ctx.clone(), first, second))
        }
        CallbackOperation::PairOptions(operation) => {
            let first = take_arg(ctx, &mut args)?;
            let second = take_arg(ctx, &mut args)?;
            let options = Opt(args.pop());
            reply(ctx, operation(ctx.clone(), first, second, options))
        }
        CallbackOperation::Owner(operation) => {
            let input = take_arg(ctx, &mut args)?;
            let uid = take_u32(ctx, &mut args)?;
            let gid = take_u32(ctx, &mut args)?;
            reply(ctx, operation(ctx.clone(), input, uid, gid))
        }
        CallbackOperation::Times(operation) => {
            let input = take_arg(ctx, &mut args)?;
            let atime = take_arg(ctx, &mut args)?;
            let mtime = take_arg(ctx, &mut args)?;
            reply(ctx, operation(ctx.clone(), input, atime, mtime))
        }
        CallbackOperation::Descriptor(operation)
        | CallbackOperation::DescriptorAlone(operation) => {
            let descriptor = take_descriptor(ctx, &mut args)?;
            reply(ctx, operation(ctx.clone(), descriptor))
        }
        CallbackOperation::Custom(operation) => return operation(ctx, args),
    };
    Ok(result)
}

/// The functions `node:fs` exports that take a callback, by name.
pub(super) const CALLBACKS: &[(&str, CallbackOperation)] = &[
    ("access", CallbackOperation::Custom(access_callback)),
    ("exists", CallbackOperation::Custom(exists_callback)),
    (
        "appendFile",
        CallbackOperation::Custom(append_file_callback),
    ),
    ("chmod", CallbackOperation::Pair(chmod_sync)),
    ("chown", CallbackOperation::Owner(chown_callback)),
    ("close", CallbackOperation::DescriptorAlone(close_sync)),
    ("copyFile", CallbackOperation::Custom(copy_file_callback)),
    ("cp", CallbackOperation::Custom(cp_callback)),
    ("fchmod", CallbackOperation::Custom(fchmod_callback)),
    ("fchown", CallbackOperation::Custom(fchown_callback)),
    ("fdatasync", CallbackOperation::Descriptor(fsync_sync)),
    ("fstat", CallbackOperation::Custom(fstat_callback)),
    ("fsync", CallbackOperation::DescriptorAlone(fsync_sync)),
    ("ftruncate", CallbackOperation::Custom(ftruncate_callback)),
    ("futimes", CallbackOperation::Custom(futimes_callback)),
    ("glob", CallbackOperation::Value(glob_sync, None)),
    ("lchmod", CallbackOperation::Pair(lchmod_sync)),
    ("lchown", CallbackOperation::Owner(lchown_sync)),
    ("link", CallbackOperation::Pair(link_sync)),
    ("lstat", CallbackOperation::Value(lstat_sync, None)),
    ("lutimes", CallbackOperation::Times(lutimes_sync)),
    ("mkdir", CallbackOperation::Value(mkdir_sync, None)),
    (
        "mkdtemp",
        CallbackOperation::Value(mkdtemp_sync, Some(EncodingCheck::NullAllowed)),
    ),
    ("open", CallbackOperation::Custom(open_callback)),
    (
        "opendir",
        CallbackOperation::Value(opendir_sync, Some(EncodingCheck::ObjectOnly)),
    ),
    (
        "readFile",
        CallbackOperation::Value(read_file_sync, Some(EncodingCheck::NullAllowed)),
    ),
    (
        "readlink",
        CallbackOperation::Value(read_link_sync, Some(EncodingCheck::NullAllowed)),
    ),
    ("readv", CallbackOperation::Custom(readv_callback)),
    (
        "readdir",
        CallbackOperation::Value(readdir_sync, Some(EncodingCheck::NullRejected)),
    ),
    (
        "realpath",
        CallbackOperation::Value(realpath_sync, Some(EncodingCheck::NullAllowed)),
    ),
    ("rename", CallbackOperation::Pair(rename_sync)),
    ("rm", CallbackOperation::Options(rm_sync)),
    ("rmdir", CallbackOperation::Options(rmdir_sync)),
    ("stat", CallbackOperation::Value(stat_sync, None)),
    ("statfs", CallbackOperation::Value(statfs_sync, None)),
    ("symlink", CallbackOperation::Pair(symlink_sync)),
    ("truncate", CallbackOperation::Custom(truncate_callback)),
    ("unlink", CallbackOperation::Custom(unlink_callback)),
    ("utimes", CallbackOperation::Times(utimes_sync)),
    ("write", CallbackOperation::Custom(write_callback)),
    ("writeFile", CallbackOperation::PairOptions(write_file_sync)),
    ("writev", CallbackOperation::Custom(writev_callback)),
];

fn unlink_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let input = take_arg(ctx, &mut args)?;
    Ok(reply(ctx, unlink_sync(ctx.clone(), input)))
}

/// `(path, data, options?)`, written as `writeFile` writes when given
/// options, as workerd does.
fn append_file_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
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
) -> rquickjs::Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let length = take_opt_u64(ctx, &mut args)?;
    Ok(reply(ctx, ftruncate_sync(ctx.clone(), descriptor, length)))
}

fn open_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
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
) -> rquickjs::Result<CallbackArguments<'js>> {
    let input = take_arg(ctx, &mut args)?;
    let length = take_opt_u64(ctx, &mut args)?;
    Ok(reply(ctx, truncate_sync(ctx.clone(), input, length)))
}

fn access_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let input = take_arg(ctx, &mut args)?;
    let mode = take_opt_u32(ctx, &mut args)?;
    Ok(reply(ctx, access_sync(ctx.clone(), input, mode)))
}

/// Answers with the result alone, without an error argument.
fn exists_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let input = take_arg(ctx, &mut args)?;
    Ok(Ok(vec![exists_sync(ctx.clone(), input)?.into_js(ctx)?]))
}

fn fchmod_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let mode = take_arg(ctx, &mut args)?;
    Ok(reply(ctx, fchmod_sync(ctx.clone(), descriptor, mode)))
}

fn fchown_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let uid = take_u32(ctx, &mut args)?;
    let gid = take_u32(ctx, &mut args)?;
    Ok(reply(ctx, fchown_sync(ctx.clone(), descriptor, uid, gid)))
}

fn fstat_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let options = Opt(args.pop());
    Ok(reply(ctx, fstat_sync(ctx.clone(), descriptor, options)))
}

fn futimes_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let atime = take_arg(ctx, &mut args)?;
    let mtime = take_arg(ctx, &mut args)?;
    Ok(reply(
        ctx,
        futimes_sync(ctx.clone(), descriptor, atime, mtime),
    ))
}
