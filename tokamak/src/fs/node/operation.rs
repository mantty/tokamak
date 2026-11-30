//! The operations `node:fs` exports in sync, callback and promise forms.

use super::*;

/// An operation by its signature. A shared signature compiles one host
/// wrapper for every operation that has it.
#[derive(Clone, Copy)]
pub(super) enum Operation {
    /// Checked with the [`EncodingCheck`] before a call with a callback.
    Value(ValueOperation, Option<EncodingCheck>),
    /// Called with a callback, it takes the callback as its second argument.
    Path(PathOperation),
    Options(OptionsOperation),
    Pair(PairOperation),
    PairOptions(PairOptionsOperation),
    Owner(OwnerOperation),
    Times(TimesOperation),
}

impl Operation {
    /// The function that runs the operation and returns its result.
    pub(super) fn sync<'js>(self, ctx: &Ctx<'js>) -> Result<Function<'js>> {
        let ctx = ctx.clone();
        match self {
            Self::Value(operation, _) => Function::new(ctx, operation),
            Self::Path(operation) => Function::new(ctx, operation),
            Self::Options(operation) => Function::new(ctx, operation),
            Self::Pair(operation) => Function::new(ctx, operation),
            Self::PairOptions(operation) => Function::new(ctx, operation),
            Self::Owner(operation) => Function::new(ctx, operation),
            Self::Times(operation) => Function::new(ctx, operation),
        }
    }

    /// The function that runs the operation and returns a promise of its
    /// result.
    pub(super) fn promise<'js>(self, ctx: &Ctx<'js>) -> Result<Function<'js>> {
        let ctx = ctx.clone();
        match self {
            Self::Value(operation, _) => {
                Function::new(ctx, move |ctx: Ctx<'js>, input, options| {
                    promise(ctx.clone(), operation(ctx, input, options))
                })
            }
            Self::Path(operation) => Function::new(ctx, move |ctx: Ctx<'js>, path| {
                promise_unit(ctx.clone(), operation(ctx, path))
            }),
            Self::Options(operation) => Function::new(ctx, move |ctx: Ctx<'js>, path, options| {
                promise_unit(ctx.clone(), operation(ctx, path, options))
            }),
            Self::Pair(operation) => Function::new(ctx, move |ctx: Ctx<'js>, first, second| {
                promise_unit(ctx.clone(), operation(ctx, first, second))
            }),
            Self::PairOptions(operation) => {
                Function::new(ctx, move |ctx: Ctx<'js>, first, second, options| {
                    promise_unit(
                        ctx.clone(),
                        operation(ctx, first, second, options).map(drop),
                    )
                })
            }
            Self::Owner(operation) => Function::new(ctx, move |ctx: Ctx<'js>, path, uid, gid| {
                promise_unit(ctx.clone(), operation(ctx, path, uid, gid))
            }),
            Self::Times(operation) => {
                Function::new(ctx, move |ctx: Ctx<'js>, path, atime, mtime| {
                    promise_unit(ctx.clone(), operation(ctx, path, atime, mtime))
                })
            }
        }
    }
}

/// The operations `node:fs` exports under a name with a callback, under that
/// name with `Sync` added, and from `node:fs/promises`.
pub(super) const OPERATIONS: &[(&str, Operation)] = &[
    (
        "readFile",
        Operation::Value(read_file_sync, Some(EncodingCheck::NullAllowed)),
    ),
    ("writeFile", Operation::PairOptions(write_file_sync)),
    ("chmod", Operation::Pair(chmod_sync)),
    ("lchmod", Operation::Pair(lchmod_sync)),
    ("lchown", Operation::Owner(lchown_sync)),
    ("link", Operation::Pair(link_sync)),
    ("lutimes", Operation::Times(lutimes_sync)),
    ("mkdir", Operation::Value(mkdir_sync, None)),
    (
        "mkdtemp",
        Operation::Value(mkdtemp_sync, Some(EncodingCheck::NullAllowed)),
    ),
    (
        "opendir",
        Operation::Value(opendir_sync, Some(EncodingCheck::ObjectOnly)),
    ),
    (
        "readdir",
        Operation::Value(readdir_sync, Some(EncodingCheck::NullRejected)),
    ),
    ("stat", Operation::Value(stat_sync, None)),
    ("lstat", Operation::Value(lstat_sync, None)),
    ("unlink", Operation::Path(unlink_sync)),
    ("rm", Operation::Options(rm_sync)),
    ("rmdir", Operation::Options(rmdir_sync)),
    ("rename", Operation::Pair(rename_sync)),
    ("symlink", Operation::Pair(symlink_sync)),
    (
        "readlink",
        Operation::Value(read_link_sync, Some(EncodingCheck::NullAllowed)),
    ),
    (
        "realpath",
        Operation::Value(realpath_sync, Some(EncodingCheck::NullAllowed)),
    ),
    ("statfs", Operation::Value(statfs_sync, None)),
    ("utimes", Operation::Times(utimes_sync)),
];
