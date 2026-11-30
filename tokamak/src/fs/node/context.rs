//! What a Worker's context gets from node:fs: its modules and its file system.

use std::path::Path;
use std::sync::{Arc, Mutex};

use rquickjs::{Ctx, Module};

use super::exports::{MODULE_NAME, NodeFsModule, NodeFsPromisesModule, PROMISES_MODULE_NAME};
use super::handle::{install, with_vfs};
use crate::fs::vfs::{Bundle, VirtualFileSystem};

/// The node:fs module `name` declared in `ctx`, when `name` is one.
pub fn module<'js>(ctx: &Ctx<'js>, name: &str) -> Option<rquickjs::Result<Module<'js>>> {
    let ctx = ctx.clone();
    match name {
        MODULE_NAME => Some(Module::declare_def::<NodeFsModule, _>(ctx, name)),
        PROMISES_MODULE_NAME => Some(Module::declare_def::<NodeFsPromisesModule, _>(ctx, name)),
        _ => None,
    }
}

/// Gives `ctx` a file system of its own, with the directory `bundle` mounted
/// read-only at `/bundle`, before any file system module is evaluated.
pub fn install_files(ctx: &Ctx<'_>, bundle: &Path) -> rquickjs::Result<()> {
    let files = VirtualFileSystem::new(Bundle::new(bundle));
    install(ctx, &Arc::new(Mutex::new(files)))
}

/// The contents of `/bundle/<name>` in the file system of `ctx`.
pub fn bundle_file(ctx: &Ctx<'_>, name: &str) -> rquickjs::Result<Vec<u8>> {
    with_vfs(ctx, |vfs| vfs.read_file(&format!("/bundle/{name}")))?
        .map_err(|error| rquickjs::Error::new_loading_message(name, error.to_string()))
}

/// Adds the host types that `fs/node`'s TypeScript modules use to `types`.
#[cfg(test)]
pub(crate) fn declare_types(types: &mut crate::typescript_types::Types) {
    use super::file_handle::FileHandleState;
    use super::javascript_objects::{DirEntryRecord, StatRecord};
    use crate::typescript_types::JsType;

    <rquickjs::Class<'_, FileHandleState>>::typescript(types);
    DirEntryRecord::typescript(types);
    StatRecord::typescript(types);
}
