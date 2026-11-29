#![allow(clippy::wildcard_imports)]

//! How node:fs functions are exported from its modules, and the signatures
//! they share.

use super::*;

/// A module's named exports and its default export object, set together.
pub(super) struct ModuleExports<'a, 'js> {
    pub(super) ctx: &'a Ctx<'js>,
    pub(super) exports: &'a Exports<'js>,
    pub(super) default: Object<'js>,
}

impl<'js> ModuleExports<'_, 'js> {
    pub(super) fn value(&self, name: &str, value: Value<'js>) -> rquickjs::Result<()> {
        self.exports.export(name, value.clone())?;
        self.default.set(name, value)
    }

    pub(super) fn function<F, P>(&self, name: &str, function: F) -> rquickjs::Result<()>
    where
        F: IntoJsFunc<'js, P> + 'js,
    {
        let function = Function::new(self.ctx.clone(), function)?;
        self.value(name, function.into_value())
    }
}

/// Exports a function from `node:fs` under a name.
pub(super) type Export = for<'a, 'js> fn(&ModuleExports<'a, 'js>, &str) -> rquickjs::Result<()>;

/// `(input, options?)` operations answering with a value.
pub(super) type ValueOperation =
    for<'js> fn(Ctx<'js>, Value<'js>, Opt<Value<'js>>) -> rquickjs::Result<Value<'js>>;

/// `(path, options?)` operations.
pub(super) type OptionsOperation =
    for<'js> fn(Ctx<'js>, Value<'js>, Opt<Value<'js>>) -> rquickjs::Result<()>;

/// `(first, second)` operations.
pub(super) type PairOperation =
    for<'js> fn(Ctx<'js>, Value<'js>, Value<'js>) -> rquickjs::Result<()>;

/// `(first, second, options?)` operations.
pub(super) type PairOptionsOperation =
    for<'js> fn(Ctx<'js>, Value<'js>, Value<'js>, Opt<Value<'js>>) -> rquickjs::Result<Value<'js>>;

/// `(path, uid, gid)` operations.
pub(super) type OwnerOperation =
    for<'js> fn(Ctx<'js>, Value<'js>, u32, u32) -> rquickjs::Result<()>;

/// `(fd)` operations.
pub(super) type DescriptorOperation = for<'js> fn(Ctx<'js>, u32) -> rquickjs::Result<()>;
