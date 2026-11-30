//! The functions `node:fs/promises` alone exports.

use super::*;

/// Makes the function `node:fs/promises` exports under a name.
pub(super) type PromiseExport = for<'js> fn(&Ctx<'js>) -> Result<Function<'js>>;

pub(super) const PROMISES: &[(&str, PromiseExport)] = &[
    ("appendFile", |ctx| {
        Operation::PairOptions(append_file_sync).promise(ctx)
    }),
    ("access", |ctx| Function::new(ctx.clone(), access_promise)),
    ("chown", |ctx| Operation::Owner(chown_sync).promise(ctx)),
    ("cp", |ctx| Operation::PairOptions(cp_sync).promise(ctx)),
    ("glob", glob_promise),
    ("open", |ctx| Function::new(ctx.clone(), open_promise)),
    ("copyFile", |ctx| {
        Function::new(ctx.clone(), copy_file_promise)
    }),
    ("truncate", |ctx| {
        Function::new(ctx.clone(), truncate_promise)
    }),
];
