#![allow(clippy::wildcard_imports)]

//! The request's virtual filesystem, as node:fs reaches it.

use super::*;
use tokamak_macros::host_function;

/// A request-owned VFS handle installed into a `QuickJS` context.
pub type VfsHandle = Arc<Mutex<VirtualFileSystem>>;

pub(super) struct VfsUserData(pub(super) VfsHandle);

// This userdata contains no JavaScript values, so changing the marker lifetime
// cannot change its representation or validity.
#[allow(clippy::elidable_lifetime_names)]
unsafe impl<'js> rquickjs::JsLifetime<'js> for VfsUserData {
    type Changed<'to> = VfsUserData;
}

/// Install the request VFS before any filesystem module is evaluated.
pub fn install(ctx: &Ctx<'_>, vfs: &VfsHandle) -> rquickjs::Result<()> {
    ctx.store_userdata(VfsUserData(Arc::clone(vfs)))?;
    Ok(())
}

tokamak_macros::host_functions! {
    pub(crate),
    "processCwd" => working_directory,
    "processChdir" => change_directory,
}

/// `process.cwd()`: the request VFS's working directory.
#[host_function]
pub fn working_directory(ctx: Ctx<'_>) -> rquickjs::Result<String> {
    with_vfs(&ctx, |vfs| vfs.working_directory().to_owned())
}

/// `process.chdir(directory)`.
#[host_function]
pub fn change_directory<'js>(ctx: Ctx<'js>, directory: Value<'js>) -> rquickjs::Result<()> {
    let Some(directory) = directory.as_string() else {
        return Err(throw_type_error(
            &ctx,
            "ERR_INVALID_ARG_TYPE",
            "The \"directory\" argument must be of type string",
        ));
    };
    let directory = directory.to_string()?;
    vfs_call(&ctx, "chdir", |vfs| vfs.change_directory(&directory))
}

/// Runs `operation` on the request's filesystem.
pub(super) fn with_vfs<T>(
    ctx: &Ctx<'_>,
    operation: impl FnOnce(&mut VirtualFileSystem) -> T,
) -> rquickjs::Result<T> {
    let vfs = ctx
        .userdata::<VfsUserData>()
        .map(|handle| Arc::clone(&handle.0))
        .ok_or_else(|| Exception::throw_internal(ctx, "tokamak VFS is not installed"))?;
    Ok(operation(&mut lock(&vfs)))
}

/// Runs `operation`, throwing its failure as workerd's system call `syscall`
/// reports it.
pub(super) fn vfs_call<T>(
    ctx: &Ctx<'_>,
    syscall: &str,
    operation: impl FnOnce(&mut VirtualFileSystem) -> VfsResult<T>,
) -> rquickjs::Result<T> {
    with_vfs(ctx, operation)?.or_else(|error| Err(vfs_exception(ctx, syscall, &error)?.throw()))
}
