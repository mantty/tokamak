//! The runtime's APIs, as building a Worker's context needs them.

use std::path::Path;

use rquickjs::{Ctx, Module};

/// What the runtime's APIs give a Worker's context.
pub(crate) trait Apis: 'static {
    /// The API module `name` declared in `ctx`, when `name` is one.
    fn module<'js>(ctx: &Ctx<'js>, name: &str) -> Option<rquickjs::Result<Module<'js>>>;

    /// Gives `ctx` its file system, with the directory `bundle` mounted
    /// read-only at `/bundle`.
    fn install_files(ctx: &Ctx<'_>, bundle: &Path) -> rquickjs::Result<()>;

    /// The contents of the `/bundle` file `name` in the file system of `ctx`.
    fn bundle_file(ctx: &Ctx<'_>, name: &str) -> rquickjs::Result<Vec<u8>>;
}
