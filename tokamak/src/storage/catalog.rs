//! The stores a packaged app's bindings name: each store's location, and the
//! bindings each Worker sees.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;
use tokamak_macros::JsType;

use super::d1::{D1Database, Migrations};
use super::kv::KvNamespace;
use super::r2::R2Bucket;
use super::store::{Location, Open, remove_entries, text};
use crate::package::format::{Backup, PackageLayout, StorageBinding, store_id_problem};
use crate::sync::mutex::lock;
use crate::worker::storage_part::StorageDirectories;

/// The stores a packaged app's bindings name, each opened on first use.
#[derive(Debug)]
pub(crate) struct Storage {
    pub(super) bindings: BTreeMap<String, Binding>,
    /// The bindings for the Worker's `env`, ordered by name.
    pub(super) installed: Vec<InstalledBinding>,
}

#[derive(Debug)]
pub(super) enum Binding {
    Kv(Arc<Store<KvNamespace>>),
    D1 {
        database: Arc<Store<D1Database>>,
        migrations: Migrations,
        /// The outcome of applying `migrations` in this process.
        migrated: OnceLock<Result<(), String>>,
    },
    R2(Arc<Store<R2Bucket>>),
}

/// A store's location and, once used, the store.
#[derive(Debug)]
pub(super) struct Store<T> {
    pub(super) location: Location,
    pub(super) opened: Mutex<Option<Arc<T>>>,
}

/// A binding the Worker's `env` receives.
#[derive(Clone, Debug, Serialize, JsType)]
pub(crate) struct InstalledBinding {
    pub(super) name: String,
    #[serde(rename = "type")]
    pub(super) kind: StoreKind,
}

/// The kind of store a binding names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsType)]
#[serde(rename_all = "lowercase")]
pub(super) enum StoreKind {
    Kv,
    D1,
    R2,
}

impl StoreKind {
    /// The directory of the stores of this kind.
    pub(super) fn directory(self) -> &'static str {
        match self {
            Self::Kv => "kv",
            Self::D1 => "d1",
            Self::R2 => "r2",
        }
    }
}

pub(super) struct Catalog {
    pub(super) namespaces: Stores<KvNamespace>,
    pub(super) databases: Stores<D1Database>,
    pub(super) buckets: Stores<R2Bucket>,
}

impl Catalog {
    pub(super) fn open(
        directories: &StorageDirectories,
        bindings: &[StorageBinding],
    ) -> io::Result<Self> {
        for binding in bindings {
            if let Some(problem) = store_id_problem(binding.store()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "store `{}` of binding {} {problem}",
                        binding.store(),
                        binding.name()
                    ),
                ));
            }
        }
        Ok(Self {
            namespaces: Stores::open(directories, StoreKind::Kv, bindings)?,
            databases: Stores::open(directories, StoreKind::D1, bindings)?,
            buckets: Stores::open(directories, StoreKind::R2, bindings)?,
        })
    }

    /// The store `binding` names and, for a database, its migrations in `app`.
    fn entry(&mut self, app: &PackageLayout, binding: &StorageBinding) -> Binding {
        match binding {
            StorageBinding::Kv { .. } => Binding::Kv(self.namespaces.get(binding)),
            StorageBinding::R2 { .. } => Binding::R2(self.buckets.get(binding)),
            StorageBinding::D1 {
                name,
                migrations_table,
                migrations,
                ..
            } => Binding::D1 {
                database: self.databases.get(binding),
                migrations: Migrations {
                    directory: app.d1_migrations(name),
                    names: migrations.clone(),
                    table: migrations_table.clone(),
                },
                migrated: OnceLock::new(),
            },
        }
    }
}

impl Storage {
    #[cfg(test)]
    pub(crate) fn open(
        directories: &StorageDirectories,
        app: &PackageLayout,
        bindings: &[StorageBinding],
    ) -> io::Result<Self> {
        Ok(Self::bind(
            &mut Catalog::open(directories, bindings)?,
            app,
            bindings,
        ))
    }

    pub(super) fn bind(
        catalog: &mut Catalog,
        app: &PackageLayout,
        bindings: &[StorageBinding],
    ) -> Self {
        let mut entries = BTreeMap::new();
        let mut kinds = BTreeMap::new();
        for binding in bindings {
            let entry = catalog.entry(app, binding);
            entries.insert(binding.name().to_owned(), entry);
            kinds.insert(binding.name(), kind_of(binding));
        }
        let installed = kinds
            .into_iter()
            .map(|(name, kind)| InstalledBinding {
                name: name.to_owned(),
                kind,
            })
            .collect();
        Self {
            bindings: entries,
            installed,
        }
    }

    /// Answer a D1 service request for the binding `name`, returning the
    /// response body and the database's bookmark.
    ///
    /// The binding's migrations apply before its first query in a process.
    /// A failed migration fails every query until a later process applies it.
    pub(crate) fn d1_query(&self, name: &str, body: &str, format: &str) -> (String, String) {
        match self.d1(name) {
            Ok(database) => database.query(body, format),
            Err(error) => (super::d1::failure_body(&error), String::new()),
        }
    }

    pub(super) fn d1(&self, name: &str) -> Result<Arc<D1Database>, String> {
        let Some(Binding::D1 {
            database,
            migrations,
            migrated,
        }) = self.bindings.get(name)
        else {
            return Err(format!("{name} is not a D1 binding"));
        };
        let database = database.get()?;
        migrated
            .get_or_init(|| database.migrate(migrations))
            .clone()?;
        Ok(database)
    }

    /// The KV namespace the binding `name` names.
    pub(crate) fn kv(&self, name: &str) -> Result<Arc<KvNamespace>, String> {
        let Some(Binding::Kv(namespace)) = self.bindings.get(name) else {
            return Err(format!("{name} is not a KV binding"));
        };
        namespace.get()
    }

    /// The R2 bucket the binding `name` names.
    pub(crate) fn r2(&self, name: &str) -> Result<Arc<R2Bucket>, String> {
        let Some(Binding::R2(bucket)) = self.bindings.get(name) else {
            return Err(format!("{name} is not an R2 binding"));
        };
        bucket.get()
    }
}

/// The stores of one kind, each shared by the bindings that name it.
pub(super) struct Stores<T> {
    /// The kind's directory in each of the app's storage directories.
    pub(super) directories: StorageDirectories,
    pub(super) by_id: BTreeMap<String, Arc<Store<T>>>,
}

impl<T: Open> Stores<T> {
    /// The stores of `kind`, after deleting from each directory every store
    /// that none of `bindings` names there.
    pub(super) fn open(
        directories: &StorageDirectories,
        kind: StoreKind,
        bindings: &[StorageBinding],
    ) -> io::Result<Self> {
        let stores = Self {
            directories: StorageDirectories {
                included: directories.included.join(kind.directory()),
                excluded: directories.excluded.join(kind.directory()),
                scratch: directories.scratch.join(kind.directory()),
            },
            by_id: BTreeMap::new(),
        };
        let named = |backup| -> BTreeSet<&str> {
            bindings
                .iter()
                .filter(|binding| kind_of(binding) == kind && binding.backup() == backup)
                .map(StorageBinding::store)
                .collect()
        };
        let (included, excluded) = (named(Backup::Included), named(Backup::Excluded));
        for (backup, named) in [(Backup::Included, &included), (Backup::Excluded, &excluded)] {
            remove_entries(stores.directories.of(backup), |name| {
                T::FILES
                    .iter()
                    .filter_map(|suffix| name.strip_suffix(suffix))
                    .any(|store| named.contains(store))
            })?;
        }
        remove_entries(&stores.directories.scratch, |name| {
            included.contains(name) || excluded.contains(name)
        })?;
        Ok(stores)
    }

    /// The store `binding` names.
    pub(super) fn get(&mut self, binding: &StorageBinding) -> Arc<Store<T>> {
        let id = binding.store();
        let location = Location {
            path: self
                .directories
                .of(binding.backup())
                .join(format!("{id}{}", T::SUFFIX)),
            scratch: self.directories.scratch.join(id),
        };
        Arc::clone(self.by_id.entry(id.to_owned()).or_insert_with(|| {
            Arc::new(Store {
                location,
                opened: Mutex::new(None),
            })
        }))
    }
}

impl<T: Open> Store<T> {
    /// The open store, opening it when this is its first use.
    pub(super) fn get(&self) -> Result<Arc<T>, String> {
        let mut opened = lock(&self.opened);
        if let Some(store) = opened.as_ref() {
            return Ok(Arc::clone(store));
        }
        if let Some(directory) = self.location.path.parent() {
            fs::create_dir_all(directory).map_err(text)?;
        }
        let store = Arc::new(T::open(&self.location)?);
        *opened = Some(Arc::clone(&store));
        Ok(store)
    }
}

pub(super) fn kind_of(binding: &StorageBinding) -> StoreKind {
    match binding {
        StorageBinding::Kv { .. } => StoreKind::Kv,
        StorageBinding::D1 { .. } => StoreKind::D1,
        StorageBinding::R2 { .. } => StoreKind::R2,
    }
}
