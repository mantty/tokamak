//! The stores behind a packaged app's storage bindings, in the app's private
//! data directory.
//!
//! The rest of the runtime reaches it only through [`ENTRY`], and its
//! JavaScript only through `bindings.ts`.

use std::io;
use std::sync::Arc;

use rquickjs::{Ctx, Module};

use crate::js_interop::typed::Serde;
use crate::package::format::{PackageLayout, StorageBinding};
use crate::worker::storage_part::{
    OpenedStorage, StorageCatalog, StorageDirectories, StorageEntry, StorageRuntime,
};

use super::catalog::Catalog;

pub(crate) use super::catalog::Storage;
use super::host::module::{HostModule, StorageHandle};

include!(concat!(env!("OUT_DIR"), "/storage_builtins.rs"));

/// The TypeScript signatures of the `tokamak:storage` module's exports.
#[cfg(test)]
pub(crate) fn declarations(
    types: &mut crate::typescript_types::Types,
) -> Vec<(&'static str, crate::typescript_types::Signature)> {
    use crate::typescript_types::JsType;
    // The runtime bootstrap reads the bindings from `__tokamak_storage`.
    super::catalog::InstalledBinding::typescript(types);
    super::host::module::host_declarations(types)
}

/// The storage part's entry point, exported as [`crate::package::entry_points::STORAGE_ENTRY_POINT`].
#[unsafe(export_name = "tokamak_storage")]
static ENTRY: StorageEntry = StorageEntry { open };

/// The stores `bindings` name, as the runtime uses them.
fn open(
    directories: &StorageDirectories,
    bindings: &[StorageBinding],
) -> io::Result<Box<dyn StorageCatalog>> {
    Ok(Box::new(Catalog::open(directories, bindings)?))
}

impl StorageCatalog for Catalog {
    fn bind(&mut self, app: &PackageLayout, bindings: &[StorageBinding]) -> OpenedStorage {
        Ok(Arc::new(Storage::bind(self, app, bindings)))
    }
}

impl StorageRuntime for Storage {
    fn attach(self: Arc<Self>, ctx: &Ctx<'_>) -> rquickjs::Result<()> {
        ctx.globals()
            .set("__tokamak_storage", Serde(self.installed.clone()))?;
        ctx.store_userdata(StorageHandle(self))?;
        Ok(())
    }

    fn module<'js>(&self, ctx: &Ctx<'js>, name: &str) -> Option<rquickjs::Result<Module<'js>>> {
        if name == "tokamak:storage" {
            return Some(Module::declare_def::<HostModule, _>(ctx.clone(), name));
        }
        let bytecode = crate::js_interop::modules::find_bytecode(STORAGE_BUILTINS, name)?;
        // Builtin bytecode is compiled with the runtime during its build.
        Some(unsafe { Module::load(ctx.clone(), bytecode) })
    }
}

#[cfg(test)]
mod tests;
