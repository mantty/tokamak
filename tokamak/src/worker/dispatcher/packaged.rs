//! Loading a packaged app: its Workers, their bindings and stores.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use super::worker::RecordedHandlers;
use crate::package::format::{PackageLayout, StorageBinding, WorkerEnvironment};
use crate::plugins::calls::PluginCalls;
use crate::shell_interface::config::Config;
use crate::worker::assets::Assets;
use crate::worker::quickjs::Error;
use crate::worker::storage_part::{StorageCatalog, StorageDirectories, StorageRuntime};
use crate::worker::worker_bundle::{RuntimeConfig, Service, WorkerBundle};

use thiserror::Error as Fail;

/// Why a packaged app could not be loaded.
#[derive(Debug, Fail)]
pub(crate) enum LoadError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    QuickJs(#[from] Error),
    #[error(transparent)]
    Bundle(#[from] crate::package::files::Error),
}

impl LoadError {
    /// This failure as `E`, which holds each of its causes.
    pub(crate) fn into_error<E>(self) -> E
    where
        E: From<io::Error> + From<Error> + From<crate::package::files::Error>,
    {
        match self {
            Self::Io(error) => error.into(),
            Self::QuickJs(error) => error.into(),
            Self::Bundle(error) => error.into(),
        }
    }
}

type Result<T> = std::result::Result<T, LoadError>;

/// The generated entrypoint through which the host delivers native events.
const EVENT_ENTRYPOINT: &str = "TokamakEvents";

struct Package {
    worker: WorkerBundle,
    environment: WorkerEnvironment,
}

impl Package {
    fn read(app: &PackageLayout) -> Result<Self> {
        let worker = WorkerBundle::new(
            crate::package::files::read_worker_manifest(app)?,
            app.clone(),
        );
        validate_worker(&worker)?;
        Ok(Self {
            worker,
            environment: crate::package::files::read_worker_environment(app)?,
        })
    }
}

/// A packaged app, loaded.
#[derive(Debug)]
pub(crate) struct LoadedApp {
    /// The app's Workers by service name: `main` and, when the app has a
    /// Tokamak worker, `tokamak`.
    pub(crate) services: BTreeMap<String, Service>,
    /// The app's static assets, when it packages any.
    pub(crate) assets: Option<Arc<Assets>>,
    /// The handlers recorded for the Tokamak worker, when the app has one.
    pub(crate) native: Option<RecordedHandlers>,
}

/// The packaged app `config` names, whose Workers reach the shell's plugins
/// through `plugins`.
pub(crate) fn load(config: &Config, plugins: &Arc<PluginCalls>) -> Result<LoadedApp> {
    let mut packages = BTreeMap::from([("main", Package::read(&config.app)?)]);
    let native = config.app.tokamak_worker();
    if native.root().try_exists()? {
        packages.insert("tokamak", Package::read(&native)?);
    }
    validate_bindings(&packages)?;
    let retained: Vec<_> = packages
        .values()
        .flat_map(|package| package.environment.storage.iter().cloned())
        .collect();
    let mut stores = open_storage(config, &retained)?;
    let native_handlers = packages
        .get("tokamak")
        .map(|package| package.worker.handlers.clone());
    let mut services = BTreeMap::new();
    for (name, package) in packages {
        let bundle = package.worker;
        let environment = package.environment;
        let native = (name == "tokamak").then(|| Arc::clone(plugins));
        let storage = stores
            .as_mut()
            .filter(|_| !environment.storage.is_empty())
            .map(|stores| stores.bind(&bundle.app, &environment.storage))
            .transpose()?;
        let config = service_config(&bundle.app, &environment, storage, native)?;
        services.insert(
            name.into(),
            Service {
                bundle,
                config,
                bindings: environment.services,
            },
        );
    }
    let assets = services
        .get("main")
        .and_then(|main: &Service| main.config.assets.clone());
    Ok(LoadedApp {
        services,
        assets,
        native: native_handlers,
    })
}

fn validate_bindings(packages: &BTreeMap<&str, Package>) -> Result<()> {
    for (name, package) in packages {
        let env = &package.environment;
        let app = &package.worker.app;
        let assets = crate::package::files::serves_assets(app)
            .then(|| crate::package::files::read_asset_manifest(app))
            .transpose()?;
        for (binding, target) in &env.services {
            let collision = env.vars.contains_key(binding)
                || env.storage.iter().any(|store| store.name() == binding)
                || assets
                    .as_ref()
                    .is_some_and(|assets| &assets.binding == binding)
                || binding == RUNTIME_MARKER;
            if collision {
                return Err(Error::Startup(format!(
                    "Service binding {binding} conflicts with another binding in {name}"
                ))
                .into());
            }
            if target.entrypoint == EVENT_ENTRYPOINT {
                return Err(Error::Startup(format!(
                    "Service binding {binding} targets {EVENT_ENTRYPOINT}, which only native events reach"
                ))
                .into());
            }
            if !packages.contains_key(target.service.as_str()) || target.entrypoint.is_empty() {
                return Err(Error::Startup(format!(
                    "Service binding {binding} has an invalid target {}:{}",
                    target.service, target.entrypoint
                ))
                .into());
            }
        }
    }
    Ok(())
}

fn validate_worker(worker: &WorkerBundle) -> Result<()> {
    let message = if worker.entry.is_empty() {
        "Worker entry module is empty".to_owned()
    } else if !worker.app.worker_module(&worker.entry).is_file() {
        format!("Worker entry module is missing: {}", worker.entry)
    } else {
        return Ok(());
    };
    Err(Error::Startup(message).into())
}

/// Set to "true" in a packaged app's Worker environment.
const RUNTIME_MARKER: &str = "TOKAMAK_RUNTIME";

#[cfg(test)]
fn quickjs_config(config: &Config, plugins: Arc<PluginCalls>) -> Result<RuntimeConfig> {
    let environment = crate::package::files::read_worker_environment(&config.app)?;
    let storage = open_storage(config, &environment.storage)?
        .map(|mut catalog| catalog.bind(&config.app, &environment.storage))
        .transpose()?;
    service_config(&config.app, &environment, storage, Some(plugins))
}

fn service_config(
    app: &PackageLayout,
    environment: &WorkerEnvironment,
    storage: Option<Arc<dyn StorageRuntime>>,
    plugins: Option<Arc<PluginCalls>>,
) -> Result<RuntimeConfig> {
    let mut vars = environment.vars.clone();
    vars.insert(RUNTIME_MARKER.to_owned(), "true".into());
    Ok(RuntimeConfig {
        assets: crate::package::files::serves_assets(app)
            .then(|| Assets::open(app))
            .transpose()?
            .map(Arc::new),
        cache: Arc::default(),
        services: None,
        environment: vars,
        storage,
        plugins,
    })
}

/// The stores the app's storage `bindings` name. An app without storage
/// bindings keeps no stores, so its storage directories are removed.
fn open_storage(
    config: &Config,
    bindings: &[StorageBinding],
) -> Result<Option<Box<dyn StorageCatalog>>> {
    let directories = StorageDirectories {
        included: config.storage_dir.clone(),
        excluded: config.excluded_storage_dir.clone(),
        scratch: config.state_dir.join("storage"),
    };
    if bindings.is_empty() {
        remove_directory(&directories.included)?;
        remove_directory(&directories.excluded)?;
        remove_directory(&directories.scratch)?;
        return Ok(None);
    }
    let entry = crate::worker::storage_part::storage().ok_or_else(|| {
        io::Error::other(
            "the app declares storage bindings, but its runtime was linked without storage",
        )
    })?;
    Ok(Some((entry.open)(&directories, bindings)?))
}

fn remove_directory(directory: &Path) -> io::Result<()> {
    match fs::remove_dir_all(directory) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::package::files::write_worker_environment as write_environment;
    use crate::package::format::{StorageBinding, WorkerEnvironment};
    use serde_json::json;

    use super::quickjs_config;
    use crate::shell_interface::config::Config;

    fn config(root: &std::path::Path) -> Config {
        Config {
            app: PackageLayout::new(root),
            state_dir: root.join("state"),
            storage_dir: root.join("storage"),
            excluded_storage_dir: root.join("storage-excluded"),
            host: "example.tokamak.local".to_owned(),
            plugins: None,
        }
    }
    use crate::package::files::write_asset_manifest;
    use crate::package::format::{AssetManifest, HtmlHandling, NotFoundHandling, PackageLayout};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn plugins() -> std::sync::Arc<crate::plugins::calls::PluginCalls> {
        crate::plugins::calls::PluginCalls::new(None)
    }

    #[test]
    fn serves_assets_only_when_the_app_packages_them() -> TestResult {
        let directory = tempfile::tempdir()?;
        let app = PackageLayout::new(directory.path());
        write_environment(&app, &WorkerEnvironment::default())?;

        assert!(
            quickjs_config(&config(directory.path()), plugins())?
                .assets
                .is_none()
        );

        write_asset_manifest(
            &app,
            &AssetManifest {
                binding: "ASSETS".to_owned(),
                files: BTreeMap::new(),
                html_handling: HtmlHandling::default(),
                not_found_handling: NotFoundHandling::default(),
            },
        )?;

        assert!(
            quickjs_config(&config(directory.path()), plugins())?
                .assets
                .is_some()
        );
        Ok(())
    }

    /// Write `environment` into a new app directory, returning that directory.
    fn write_packaged_environment(
        environment: &WorkerEnvironment,
    ) -> TestResult<tempfile::TempDir> {
        let directory = tempfile::tempdir()?;
        write_environment(&PackageLayout::new(directory.path()), environment)?;
        Ok(directory)
    }

    #[test]
    fn loads_packaged_worker_vars() -> TestResult {
        let directory = write_packaged_environment(&WorkerEnvironment {
            services: BTreeMap::new(),
            vars: BTreeMap::from([("JSON".to_owned(), json!({ "enabled": true }))]),
            storage: Vec::new(),
        })?;

        assert_eq!(
            quickjs_config(&config(directory.path()), plugins())?
                .environment
                .get("JSON"),
            Some(&json!({ "enabled": true }))
        );
        Ok(())
    }

    #[test]
    fn removes_the_stores_of_an_app_without_storage_bindings() -> TestResult {
        let directory = tempfile::tempdir()?;
        let app = PackageLayout::new(directory.path());
        write_environment(&app, &WorkerEnvironment::default())?;
        let config = config(directory.path());
        std::fs::create_dir_all(config.storage_dir.join("d1"))?;
        std::fs::write(config.storage_dir.join("d1/app.sqlite"), "")?;
        std::fs::create_dir_all(config.state_dir.join("storage/r2/files"))?;

        let runtime = quickjs_config(&config, plugins())?;

        assert!(runtime.storage.is_none());
        assert!(!config.storage_dir.exists());
        assert!(!config.state_dir.join("storage").exists());
        assert!(quickjs_config(&config, plugins())?.storage.is_none());
        Ok(())
    }

    // Unit test executables do not export the storage part's entry point, as
    // an app without storage bindings does not.
    #[test]
    fn refuses_storage_bindings_when_linked_without_storage() -> TestResult {
        let directory = write_packaged_environment(&WorkerEnvironment {
            services: BTreeMap::new(),
            vars: BTreeMap::new(),
            storage: vec![StorageBinding::Kv {
                name: "SESSION".to_owned(),
                id: "session".to_owned(),
                backup: crate::package::format::Backup::Included,
            }],
        })?;
        let config = config(directory.path());
        std::fs::create_dir_all(config.storage_dir.join("kv"))?;
        std::fs::write(config.storage_dir.join("kv/session.sqlite"), "")?;

        let error = quickjs_config(&config, plugins())
            .err()
            .ok_or("storage opened")?;

        assert!(
            error.to_string().contains("linked without storage"),
            "{error}"
        );
        assert!(config.storage_dir.join("kv/session.sqlite").is_file());
        Ok(())
    }

    #[test]
    fn marks_a_packaged_worker_environment() -> TestResult {
        let directory = tempfile::tempdir()?;
        let app = PackageLayout::new(directory.path());
        write_environment(&app, &WorkerEnvironment::default())?;

        assert_eq!(
            quickjs_config(&config(directory.path()), plugins())?
                .environment
                .get("TOKAMAK_RUNTIME"),
            Some(&json!("true"))
        );
        Ok(())
    }
}
