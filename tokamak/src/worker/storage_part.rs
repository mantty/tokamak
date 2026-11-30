//! The storage part, as the runtime uses it: the stores behind an app's
//! storage bindings, which an app links only when it has such bindings.

use std::fmt::Debug;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rquickjs::{Ctx, Module};

use crate::package::format::{Backup, PackageLayout, StorageBinding};

/// The directories that hold an app's stores.
pub(crate) struct StorageDirectories {
    /// The stores device backups include.
    pub(crate) included: PathBuf,
    /// The stores device backups leave out.
    pub(crate) excluded: PathBuf,
    /// The stores' temporary files, which device backups leave out.
    pub(crate) scratch: PathBuf,
}

impl StorageDirectories {
    /// `root` for the included stores, with the other two directories in it.
    #[cfg(test)]
    pub(crate) fn under(root: &Path) -> Self {
        Self {
            included: root.to_owned(),
            excluded: root.join("excluded"),
            scratch: root.join("scratch"),
        }
    }

    /// The directory of the stores with `backup`.
    pub(crate) fn of(&self, backup: Backup) -> &Path {
        match backup {
            Backup::Included => &self.included,
            Backup::Excluded => &self.excluded,
        }
    }
}

/// The storage part's entry point.
pub(crate) struct StorageEntry {
    /// Open the app's shared stores, retaining those named by any Worker.
    pub(crate) open: fn(&StorageDirectories, &[StorageBinding]) -> OpenedCatalog,
}

pub(crate) type OpenedCatalog = io::Result<Box<dyn StorageCatalog>>;

/// Application-owned stores with a separate binding view for each Worker.
pub(crate) trait StorageCatalog {
    fn bind(&mut self, app: &PackageLayout, bindings: &[StorageBinding]) -> OpenedStorage;
}

/// The stores the storage part opened.
pub(crate) type OpenedStorage = io::Result<Arc<dyn StorageRuntime>>;

/// The stores behind an app's storage bindings, as the runtime uses them.
pub(crate) trait StorageRuntime: Debug + Send + Sync {
    /// Give the request running in `ctx` the app's storage bindings.
    fn attach(self: Arc<Self>, ctx: &Ctx<'_>) -> rquickjs::Result<()>;

    /// The module `name`, when it is a storage module.
    fn module<'js>(&self, ctx: &Ctx<'js>, name: &str) -> Option<rquickjs::Result<Module<'js>>>;
}

/// The storage part, when the app's link kept it.
pub(crate) fn storage() -> Option<&'static StorageEntry> {
    // SAFETY: the storage part exports its `StorageEntry` under this name.
    unsafe { super::linked_parts::entry(crate::package::entry_points::STORAGE_ENTRY_POINT) }
}
