//! The packaged directory layout and the formats of the files in it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The packaged contents of a tokamak application.
///
/// `tokamak-cli` writes this layout and `tokamak` reads it. Both ask for paths
/// rather than naming files.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageLayout {
    root: PathBuf,
}

impl PackageLayout {
    /// Describe the layout rooted at a packaged app directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The packaged app directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The native-specific Worker's package.
    #[must_use]
    pub fn tokamak_worker(&self) -> Self {
        Self::new(self.root.join("tokamak"))
    }

    /// The manifest describing the split `QuickJS` Worker modules.
    #[must_use]
    pub fn worker_manifest(&self) -> PathBuf {
        self.root.join("worker-manifest.json")
    }

    /// The directory containing split `QuickJS` Worker modules.
    #[must_use]
    pub fn worker_modules(&self) -> PathBuf {
        self.root.join("worker-modules")
    }

    /// The normalized Worker environment bindings.
    #[must_use]
    pub fn worker_environment(&self) -> PathBuf {
        self.root.join("worker-environment.json")
    }

    /// The static asset routing manifest.
    #[must_use]
    pub fn asset_manifest(&self) -> PathBuf {
        self.root.join("asset-manifest.json")
    }

    /// The static asset directory.
    #[must_use]
    pub fn assets(&self) -> PathBuf {
        self.root.join("assets")
    }

    /// The read-only Worker `/bundle` directory.
    #[must_use]
    pub fn bundle(&self) -> PathBuf {
        self.root.join("bundle")
    }

    /// The migrations packaged for the D1 binding named `binding`.
    #[must_use]
    pub fn d1_migrations(&self, binding: &str) -> PathBuf {
        self.root.join("d1-migrations").join(binding)
    }

    /// The bytecode of the ES module `name`.
    pub(crate) fn worker_module(&self, name: &str) -> PathBuf {
        self.worker_modules().join(format!("{name}.qjs"))
    }
}

/// A packaged Worker module's type.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ModuleType {
    /// JavaScript ES module, packaged as bytecode.
    #[serde(rename = "ESModule")]
    EsModule,
    /// Text, imported as a string.
    Text,
    /// Binary data, imported as an `ArrayBuffer`.
    Data,
}

/// A packaged Worker's modules: ES modules as bytecode in
/// [`PackageLayout::worker_modules`], Text and Data modules as files in
/// [`PackageLayout::bundle`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkerManifest {
    /// Module name used to start the Worker.
    pub entry: String,
    /// Every module, by name, with its type.
    pub modules: BTreeMap<String, ModuleType>,
    /// The handlers the Tokamak worker's class defines, each a lifecycle
    /// handler's name or a plugin's `<plugin>.<event>`, as the app's build
    /// recorded them: the Worker runs for no other event. Without a record it
    /// runs for every event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handlers: Option<BTreeSet<String>>,
}

/// Test fixtures.
#[cfg(all(test, feature = "native"))]
mod testutil {
    use super::{ModuleType, WorkerManifest};

    impl WorkerManifest {
        /// A Worker of the ES modules `entry` and `others`.
        pub(crate) fn es_modules(entry: &str, others: &[&str]) -> Self {
            Self {
                entry: entry.to_owned(),
                modules: std::iter::once(&entry)
                    .chain(others)
                    .map(|name| ((*name).to_owned(), ModuleType::EsModule))
                    .collect(),
                handlers: None,
            }
        }
    }
}

/// A packaged app's static assets, in [`PackageLayout::assets`], and how
/// requests resolve to them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetManifest {
    /// The name of the Worker's binding to the assets.
    pub binding: String,
    /// The content type of each asset, by its path in the assets directory.
    pub files: BTreeMap<String, String>,
    /// The paths HTML assets are served at.
    pub html_handling: HtmlHandling,
    /// What serves a path no asset serves.
    pub not_found_handling: NotFoundHandling,
}

/// Cloudflare's `assets.html_handling`: the paths HTML assets are served at.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HtmlHandling {
    /// `page/index.html` at `/page/` and `page.html` at `/page`.
    #[default]
    AutoTrailingSlash,
    /// Both at `/page/`.
    ForceTrailingSlash,
    /// Both at `/page`.
    DropTrailingSlash,
    /// Each asset at its own path only.
    None,
}

/// Cloudflare's `assets.not_found_handling`: what serves a path no asset
/// serves.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotFoundHandling {
    /// Nothing.
    #[default]
    None,
    /// `/index.html`, with status 200.
    SinglePageApplication,
    /// The nearest `404.html` in the path's directory or above it, with
    /// status 404.
    #[serde(rename = "404-page")]
    Page404,
}

/// Bindings that tokamak passes to a Worker at runtime.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkerEnvironment {
    /// Text and JSON values declared in Wrangler's `vars` section.
    #[serde(default)]
    pub vars: BTreeMap<String, Value>,
    /// Bindings backed by stores on the device.
    #[serde(default)]
    pub storage: Vec<StorageBinding>,
    /// Bindings to packaged Workers and their exported entrypoints.
    #[serde(default)]
    pub services: BTreeMap<String, ServiceBinding>,
}

/// A receiving Worker and its module export.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ServiceBinding {
    /// Packaged service name: `main` or `tokamak`.
    pub service: String,
    /// Exported entrypoint, including `default`.
    pub entrypoint: String,
}

/// Whether device backups include a store.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Backup {
    /// Device backups include the store.
    #[default]
    Included,
    /// The store stays on the device only.
    Excluded,
}

/// A binding to a store on the device, identified as Cloudflare identifies
/// the resource it names.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum StorageBinding {
    /// A KV namespace.
    Kv {
        /// Binding name in the Worker's `env`.
        name: String,
        /// Namespace identifier.
        id: String,
        /// Whether device backups include the namespace.
        #[serde(default)]
        backup: Backup,
    },
    /// A D1 database.
    D1 {
        /// Binding name in the Worker's `env`.
        name: String,
        /// Database identifier.
        id: String,
        /// Whether device backups include the database.
        #[serde(default)]
        backup: Backup,
        /// Table recording applied migrations.
        migrations_table: String,
        /// Packaged migrations, relative to the binding's migrations
        /// directory, in the order they apply.
        migrations: Vec<String>,
    },
    /// An R2 bucket.
    R2 {
        /// Binding name in the Worker's `env`.
        name: String,
        /// Bucket name.
        id: String,
        /// Whether device backups include the bucket.
        #[serde(default)]
        backup: Backup,
    },
}

impl StorageBinding {
    /// Binding name in the Worker's `env`.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Kv { name, .. } | Self::D1 { name, .. } | Self::R2 { name, .. } => name,
        }
    }

    /// Identifier of the store the binding names.
    #[must_use]
    pub fn store(&self) -> &str {
        match self {
            Self::Kv { id, .. } | Self::D1 { id, .. } | Self::R2 { id, .. } => id,
        }
    }

    /// Whether device backups include the store the binding names.
    #[must_use]
    pub fn backup(&self) -> Backup {
        match self {
            Self::Kv { backup, .. } | Self::D1 { backup, .. } | Self::R2 { backup, .. } => *backup,
        }
    }
}

/// Longest store identifier; SQLite's suffixes then fit a 255-byte file name.
const MAX_STORE_ID_LENGTH: usize = 200;

/// Why `id` cannot name a store's files on every platform, when it cannot.
#[must_use]
pub fn store_id_problem(id: &str) -> Option<&'static str> {
    if id.is_empty() || id.len() > MAX_STORE_ID_LENGTH {
        return Some("must be 1 to 200 characters");
    }
    if !id
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "-_.$".contains(character))
    {
        return Some("may contain only ASCII letters, digits, '-', '_', '.' and '$'");
    }
    if id.starts_with('.') || id.ends_with('.') {
        return Some("must not start or end with '.'");
    }
    let stem = id.split('.').next().unwrap_or(id).to_ascii_uppercase();
    let numbered = (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.len() == 4
        && stem.ends_with(|character: char| character.is_ascii_digit());
    (numbered || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()))
        .then_some("is a device name Windows reserves")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::{
        PackageLayout, ServiceBinding, StorageBinding, WorkerEnvironment, store_id_problem,
    };
    use crate::package::files::{read_json, write_worker_environment as write};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    #[test]
    fn round_trips_text_and_json_vars() -> TestResult {
        let directory = tempfile::tempdir()?;
        let layout = PackageLayout::new(directory.path());
        let environment = WorkerEnvironment {
            services: BTreeMap::from([(
                "DEVICE".to_owned(),
                ServiceBinding {
                    service: "tokamak".to_owned(),
                    entrypoint: "Device".to_owned(),
                },
            )]),
            vars: BTreeMap::from([
                ("TEXT".to_owned(), json!("value")),
                ("JSON".to_owned(), json!({ "enabled": true })),
            ]),
            storage: vec![StorageBinding::D1 {
                name: "DB".to_owned(),
                id: "app".to_owned(),
                backup: super::Backup::Included,
                migrations_table: "d1_migrations".to_owned(),
                migrations: vec!["0001_init.sql".to_owned()],
            }],
        };

        write(&layout, &environment)?;

        assert_eq!(
            read_json::<WorkerEnvironment>(&layout.worker_environment())?,
            environment
        );
        Ok(())
    }

    #[test]
    fn describes_storage_bindings_by_type() -> TestResult {
        let binding: StorageBinding = serde_json::from_value(json!({
            "type": "d1", "name": "DB", "id": "app", "migrationsTable": "applied", "migrations": [],
        }))?;

        assert_eq!(binding.name(), "DB");
        assert_eq!(binding.store(), "app");
        Ok(())
    }

    #[test]
    fn accepts_only_identifiers_safe_as_file_names() {
        let too_long = "a".repeat(201);
        for (id, safe) in [
            ("0f2ac74b498b48028cb68387c421e279", true),
            ("8a5e1d43-7c3e-4bb6-9a8e-0d2f4c1b3e5a", true),
            ("app-files", true),
            ("SESSION", true),
            ("my.bucket", true),
            ("$DB_2", true),
            ("CONSOLE", true),
            ("", false),
            ("../escape", false),
            ("a/b", false),
            ("a\\b", false),
            (".hidden", false),
            ("trailing.", false),
            ("space d", false),
            ("CON", false),
            ("nul.db", false),
            ("com1", false),
            ("LPT9", false),
            ("é", false),
            (too_long.as_str(), false),
        ] {
            let problem = store_id_problem(id);
            assert_eq!(problem.is_none(), safe, "{id}: {problem:?}");
        }
    }
}
