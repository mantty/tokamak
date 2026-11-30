//! A packaged Worker, and what the runtime gives each of its invocations.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::Value;

use crate::package::format::{ModuleType, PackageLayout, WorkerManifest};

/// A packaged Worker whose modules are loaded independently by `QuickJS`.
#[derive(Clone, Debug)]
pub struct WorkerBundle {
    pub(crate) entry: String,
    /// The type of each module, by name.
    pub(crate) module_types: Arc<BTreeMap<String, ModuleType>>,
    /// The handlers the app's build recorded for the Worker.
    pub(crate) handlers: Option<Arc<BTreeSet<String>>>,
    /// The packaged app holding the Worker. Its bundle directory holds the
    /// Text and Data modules.
    pub(crate) app: PackageLayout,
}

impl WorkerBundle {
    /// Describe the Worker `manifest` lists, packaged in `app`.
    #[must_use]
    pub fn new(manifest: WorkerManifest, app: PackageLayout) -> Self {
        Self {
            entry: manifest.entry,
            module_types: Arc::new(manifest.modules),
            handlers: manifest.handlers.map(Arc::new),
            app,
        }
    }
}

/// Test fixtures.
#[cfg(test)]
mod testutil {
    use super::WorkerBundle;
    use crate::package::format::{PackageLayout, WorkerManifest};

    impl WorkerBundle {
        /// The Worker of the ES module `source`, packaged in `directory`.
        pub(crate) fn of_source(
            source: impl AsRef<[u8]>,
            directory: &std::path::Path,
        ) -> std::result::Result<Self, crate::package::files::Error> {
            let manifest = WorkerManifest::es_modules("worker.mjs", &[]);
            let app = PackageLayout::new(directory.join("app"));
            std::fs::write(directory.join("worker.mjs"), source)?;
            crate::package::files::write_worker(&app, directory, &manifest)?;
            Ok(Self::new(manifest, app))
        }
    }
}

/// Configuration passed to packaged `QuickJS` requests.
#[derive(Clone, Debug)]
pub(crate) struct RuntimeConfig {
    /// The app's static assets, when it has any.
    pub(crate) assets: Option<Arc<super::assets::Assets>>,
    /// The Worker's Cache API store.
    pub(crate) cache: Arc<crate::globals::cache::Caches>,
    /// Text and JSON Worker environment bindings.
    pub(crate) environment: BTreeMap<String, Value>,
    /// The stores behind storage bindings, when the app has any.
    pub(crate) storage: Option<Arc<dyn super::storage_part::StorageRuntime>>,
    /// Service bindings available to this Worker.
    pub(crate) services: Option<crate::services::bindings::Bindings>,
    /// The shell's plugins, which the Worker calls.
    pub(crate) plugins: Option<Arc<crate::plugins::calls::PluginCalls>>,
}

/// A packaged Worker that a service binding can name.
#[derive(Debug)]
pub(crate) struct Service {
    pub(crate) bundle: WorkerBundle,
    pub(crate) config: RuntimeConfig,
    /// The Worker's service bindings, by name.
    pub(crate) bindings: BTreeMap<String, crate::package::format::ServiceBinding>,
}
