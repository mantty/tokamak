#![allow(clippy::wildcard_imports)]

//! The functions `node:fs/promises` exports.

use super::*;

/// Makes the function `node:fs/promises` exports under a name.
pub(super) type PromiseExport = for<'js> fn(&Ctx<'js>) -> rquickjs::Result<Function<'js>>;

/// `(path, atime, mtime)` operations.
pub(super) type TimesOperation =
    for<'js> fn(Ctx<'js>, Value<'js>, Value<'js>, Value<'js>) -> rquickjs::Result<()>;

pub(super) fn value_promise<'js>(
    ctx: &Ctx<'js>,
    operation: ValueOperation,
) -> rquickjs::Result<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, input: Value<'js>, options: Opt<Value<'js>>| {
            promise(ctx.clone(), operation(ctx, input, options))
        },
    )
}

pub(super) fn options_promise<'js>(
    ctx: &Ctx<'js>,
    operation: OptionsOperation,
) -> rquickjs::Result<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, input: Value<'js>, options: Opt<Value<'js>>| {
            promise_unit(ctx.clone(), operation(ctx, input, options))
        },
    )
}

pub(super) fn pair_promise<'js>(
    ctx: &Ctx<'js>,
    operation: PairOperation,
) -> rquickjs::Result<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, first: Value<'js>, second: Value<'js>| {
            promise_unit(ctx.clone(), operation(ctx, first, second))
        },
    )
}

pub(super) fn pair_options_promise<'js>(
    ctx: &Ctx<'js>,
    operation: PairOptionsOperation,
) -> rquickjs::Result<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, first: Value<'js>, second: Value<'js>, options: Opt<Value<'js>>| {
            promise_unit(
                ctx.clone(),
                operation(ctx, first, second, options).map(drop),
            )
        },
    )
}

pub(super) fn owner_promise<'js>(
    ctx: &Ctx<'js>,
    operation: OwnerOperation,
) -> rquickjs::Result<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, input: Value<'js>, uid: u32, gid: u32| {
            promise_unit(ctx.clone(), operation(ctx, input, uid, gid))
        },
    )
}

pub(super) fn times_promise<'js>(
    ctx: &Ctx<'js>,
    operation: TimesOperation,
) -> rquickjs::Result<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, input: Value<'js>, atime: Value<'js>, mtime: Value<'js>| {
            promise_unit(ctx.clone(), operation(ctx, input, atime, mtime))
        },
    )
}

/// The functions `node:fs/promises` exports, by name.
pub(super) const PROMISES: &[(&str, PromiseExport)] = &[
    ("readFile", |ctx| value_promise(ctx, read_file_sync)),
    ("writeFile", |ctx| {
        pair_options_promise(ctx, write_file_sync)
    }),
    ("appendFile", |ctx| {
        pair_options_promise(ctx, append_file_sync)
    }),
    ("access", |ctx| Function::new(ctx.clone(), access_promise)),
    ("chmod", |ctx| pair_promise(ctx, chmod_sync)),
    ("chown", |ctx| owner_promise(ctx, chown_sync)),
    ("cp", |ctx| pair_options_promise(ctx, cp_sync)),
    ("glob", glob_promise),
    ("lchmod", |ctx| pair_promise(ctx, lchmod_sync)),
    ("lchown", |ctx| owner_promise(ctx, lchown_sync)),
    ("link", |ctx| pair_promise(ctx, link_sync)),
    ("lutimes", |ctx| times_promise(ctx, lutimes_sync)),
    ("mkdir", |ctx| value_promise(ctx, mkdir_sync)),
    ("mkdtemp", |ctx| value_promise(ctx, mkdtemp_sync)),
    ("open", |ctx| Function::new(ctx.clone(), open_promise)),
    ("opendir", |ctx| value_promise(ctx, opendir_sync)),
    ("readdir", |ctx| value_promise(ctx, readdir_sync)),
    ("stat", |ctx| value_promise(ctx, stat_sync)),
    ("lstat", |ctx| value_promise(ctx, lstat_sync)),
    ("unlink", |ctx| Function::new(ctx.clone(), unlink_promise)),
    ("rm", |ctx| options_promise(ctx, rm_sync)),
    ("rmdir", |ctx| options_promise(ctx, rmdir_sync)),
    ("rename", |ctx| pair_promise(ctx, rename_sync)),
    ("copyFile", |ctx| {
        Function::new(ctx.clone(), copy_file_promise)
    }),
    ("symlink", |ctx| pair_promise(ctx, symlink_sync)),
    ("readlink", |ctx| value_promise(ctx, read_link_sync)),
    ("realpath", |ctx| value_promise(ctx, realpath_sync)),
    ("truncate", |ctx| {
        Function::new(ctx.clone(), truncate_promise)
    }),
    ("statfs", |ctx| value_promise(ctx, statfs_sync)),
    ("utimes", |ctx| times_promise(ctx, utimes_sync)),
];
