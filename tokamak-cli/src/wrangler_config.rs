//! Minimal Wrangler configuration loading for tokamak packaging.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokamak::{HtmlHandling, NotFoundHandling};

/// Where a build records the configuration it generated for deployment.
const DEPLOY_CONFIG: &str = ".wrangler/deploy/config.json";

/// Resolved subset of a Wrangler config that tokamak consumes.
#[derive(Debug)]
pub(crate) struct WranglerConfig {
    /// Absolute path to the config file that was parsed.
    pub(crate) path: PathBuf,
    /// Top-level Worker name used as the tokamak application identity.
    pub(crate) name: String,
    /// Environment-specific name used by service bindings.
    pub(crate) service_name: String,
    /// Worker entrypoint, resolved relative to the config file directory.
    pub(crate) main: PathBuf,
    /// Static asset configuration, when the Worker declares assets.
    pub(crate) assets: Option<WranglerAssets>,
    /// Text and JSON environment bindings declared in `vars`.
    pub(crate) vars: BTreeMap<String, Value>,
    /// The module rules Wrangler applies: those declared in `rules`, then its
    /// default rules, without the rules it drops.
    pub(crate) rules: Vec<WranglerRule>,
    /// Named Cloudflare bindings, other than storage, declared by the configuration.
    pub(crate) bindings: Vec<WranglerBinding>,
    /// Storage bindings declared by the configuration.
    pub(crate) storage: Vec<WranglerStorage>,
    /// Service bindings declared by the configuration.
    pub(crate) services: Vec<WranglerService>,
}

impl WranglerConfig {
    /// The names of the bindings other than variables: assets, stores,
    /// unsupported bindings and services, in that order.
    pub(crate) fn binding_names(&self) -> impl Iterator<Item = &str> {
        let assets = self.assets.iter().map(|assets| assets.binding.as_str());
        let storage = self.storage.iter().map(WranglerStorage::name);
        let bindings = self.bindings.iter().map(|binding| binding.name.as_str());
        let services = self.services.iter().map(|binding| binding.binding.as_str());
        assets.chain(storage).chain(bindings).chain(services)
    }
}

/// A binding to a Worker's exported entrypoint.
#[derive(Debug, Deserialize)]
pub(crate) struct WranglerService {
    pub(crate) binding: String,
    pub(crate) service: String,
    entrypoint: Option<String>,
    #[serde(flatten)]
    pub(crate) options: BTreeMap<String, Value>,
}

impl WranglerService {
    pub(crate) fn entrypoint(&self) -> &str {
        self.entrypoint.as_deref().unwrap_or("default")
    }
}

/// Configurations emitted by Cloudflare's build integration.
pub(crate) struct DeployConfig {
    pub(crate) main: PathBuf,
    pub(crate) auxiliaries: Vec<PathBuf>,
}

/// A storage binding declared in a Wrangler configuration, with the store
/// it names resolved as local Wrangler resolves it.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum WranglerStorage {
    /// A `kv_namespaces` entry.
    Kv {
        /// `binding`.
        name: String,
        /// `id`, or the binding name.
        id: String,
    },
    /// A `d1_databases` entry.
    D1 {
        /// `binding`.
        name: String,
        /// `database_id`, or the binding name.
        id: String,
        /// Where the database's migrations are.
        migrations: WranglerMigrations,
    },
    /// An `r2_buckets` entry.
    R2 {
        /// `binding`.
        name: String,
        /// `bucket_name`, or the binding name.
        id: String,
    },
}

impl WranglerStorage {
    /// Binding name in the Worker's `env`.
    pub(crate) fn name(&self) -> &str {
        let (Self::Kv { name, .. } | Self::D1 { name, .. } | Self::R2 { name, .. }) = self;
        name
    }

    /// Identifier of the store the binding names.
    pub(crate) fn store(&self) -> &str {
        let (Self::Kv { id, .. } | Self::D1 { id, .. } | Self::R2 { id, .. }) = self;
        id
    }

    /// The Wrangler configuration key that declares the binding.
    pub(crate) const fn kind(&self) -> &'static str {
        match self {
            Self::Kv { .. } => "kv_namespaces",
            Self::D1 { .. } => "d1_databases",
            Self::R2 { .. } => "r2_buckets",
        }
    }
}

/// A D1 binding's migrations settings.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct WranglerMigrations {
    /// `migrations_dir`, resolved against the configuration file that
    /// declares it.
    pub(crate) directory: PathBuf,
    /// `migrations_pattern`, relative to `directory`.
    pub(crate) pattern: String,
    /// `migrations_table`.
    pub(crate) table: String,
}

/// A named binding declared in a Wrangler configuration.
#[derive(Debug)]
pub(crate) struct WranglerBinding {
    /// Binding name exposed to the Worker.
    pub(crate) name: String,
    /// Wrangler configuration key that declares the binding.
    pub(crate) kind: &'static str,
    /// The Cloudflare feature the binding provides.
    pub(crate) feature: &'static str,
}

/// The Wrangler configuration keys of the bindings, other than storage, that
/// the packaged app does not provide, each with its Cloudflare feature.
const BINDING_KINDS: [(&str, &str); 14] = [
    ("ai", "Workers AI"),
    ("analytics_engine_datasets", "Analytics Engine"),
    ("browser", "Browser Rendering"),
    ("dispatch_namespaces", "dispatch namespaces"),
    ("durable_objects", "Durable Objects"),
    ("hyperdrive", "Hyperdrive"),
    ("images", "Images"),
    ("mtls_certificates", "mTLS bindings"),
    ("pipelines", "Pipelines"),
    ("queues", "Queues"),
    ("rate_limiting", "rate limiting"),
    ("secrets_store_secrets", "Secrets Store"),
    ("send_email", "Email Routing"),
    ("vectorize", "Vectorize"),
];

/// A Wrangler rule selecting additional Worker modules.
#[derive(Debug, Deserialize)]
pub(crate) struct WranglerRule {
    /// Module type applied to matching files.
    #[serde(rename = "type")]
    pub(crate) module_type: WranglerModuleType,
    /// POSIX glob patterns evaluated relative to the directory of
    /// [`WranglerConfig::main`].
    pub(crate) globs: Vec<String>,
    /// Whether later matching rules may also apply.
    #[serde(default)]
    fallthrough: bool,
}

/// A module type in Wrangler's module rules, each named as Wrangler names it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub(crate) enum WranglerModuleType {
    ESModule,
    CommonJS,
    CompiledWasm,
    Text,
    Data,
}

/// Static asset subset of a Wrangler config that tokamak consumes.
#[derive(Debug)]
pub(crate) struct WranglerAssets {
    /// Static asset directory, resolved relative to the config file directory.
    pub(crate) directory: PathBuf,
    /// Worker binding name. Defaults to `ASSETS`.
    pub(crate) binding: String,
    /// Cloudflare-style HTML path handling mode.
    pub(crate) html_handling: HtmlHandling,
    /// Cloudflare-style asset miss handling mode.
    pub(crate) not_found_handling: NotFoundHandling,
}

/// The configuration a build generated for deployment, found as Wrangler
/// finds it: through the `configPath` of the first `.wrangler/deploy/config.json`
/// in `start` or its parent directories, relative to that file's directory.
pub(crate) fn deploy_config(start: &Path) -> Result<DeployConfig> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RawDeployConfig {
        config_path: PathBuf,
        #[serde(default)]
        auxiliary_workers: Vec<AuxiliaryWorker>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct AuxiliaryWorker {
        config_path: PathBuf,
    }

    let pointer = std::path::absolute(start)?
        .ancestors()
        .map(|directory| directory.join(DEPLOY_CONFIG))
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| {
            anyhow!(
                "no {DEPLOY_CONFIG} found in {} or its parent directories",
                start.display()
            )
        })?;
    let deploy: RawDeployConfig = parse_config(&pointer)?;
    let resolve = |path: PathBuf| -> Result<PathBuf> {
        let path = pointer.parent().unwrap_or(Path::new(".")).join(path);
        if !path.is_file() {
            bail!("wrangler config not found starting from {}", path.display());
        }
        Ok(path)
    };
    Ok(DeployConfig {
        main: resolve(deploy.config_path)?,
        auxiliaries: deploy
            .auxiliary_workers
            .into_iter()
            .map(|worker| resolve(worker.config_path))
            .collect::<Result<_>>()?,
    })
}

/// Load a generated Wrangler configuration file: fail when it cannot be read
/// or parsed, or omits a field tokamak needs to package a Worker.
pub(crate) fn load_config(config_path: &Path) -> Result<WranglerConfig> {
    let config_path = std::path::absolute(config_path)?;
    let raw: RawWranglerConfig = parse_config(&config_path)?;
    let config_dir = config_path.parent().unwrap_or(Path::new("."));
    let main = raw
        .main
        .ok_or_else(|| missing_field(&config_path, "main"))?;
    let service_name = raw
        .name
        .or_else(|| raw.top_level_name.clone())
        .ok_or_else(|| missing_field(&config_path, "name"))?;
    let name = raw.top_level_name.unwrap_or_else(|| service_name.clone());
    let assets = raw
        .assets
        .map(|assets| resolve_assets(&config_path, config_dir, assets))
        .transpose()?;
    let storage = collect_storage(&config_path, config_dir, &raw.other)?;

    Ok(WranglerConfig {
        main: config_dir.join(main),
        assets,
        vars: raw.vars,
        rules: applied_rules(
            raw.rules
                .unwrap_or_default()
                .into_iter()
                .map(resolve_rule)
                .collect::<Result<Vec<_>>>()?,
        ),
        storage,
        services: raw.services,
        bindings: collect_bindings(&raw.other),
        name,
        service_name,
        path: config_path,
    })
}

fn missing_field(config_path: &Path, field: &str) -> anyhow::Error {
    anyhow!(
        "wrangler config {} is missing required field {field}",
        config_path.display()
    )
}

#[derive(Debug, Deserialize)]
struct RawWranglerConfig {
    name: Option<String>,
    /// The Worker's name without an environment's suffix, in a generated
    /// configuration.
    #[serde(rename = "topLevelName")]
    top_level_name: Option<String>,
    main: Option<String>,
    assets: Option<RawWranglerAssets>,
    #[serde(default)]
    vars: BTreeMap<String, Value>,
    rules: Option<Vec<WranglerRule>>,
    #[serde(default)]
    services: Vec<WranglerService>,
    #[serde(flatten)]
    other: BTreeMap<String, Value>,
}

#[derive(Debug, Deserialize)]
struct RawWranglerAssets {
    directory: Option<String>,
    binding: Option<String>,
    html_handling: Option<String>,
    not_found_handling: Option<String>,
}

fn resolve_assets(
    config_path: &Path,
    config_dir: &Path,
    assets: RawWranglerAssets,
) -> Result<WranglerAssets> {
    let directory = assets
        .directory
        .ok_or_else(|| missing_field(config_path, "assets.directory"))?;
    let binding = assets.binding.unwrap_or_else(|| "ASSETS".to_owned());
    if binding.is_empty() {
        bail!("invalid asset configuration: assets.binding must not be empty");
    }

    Ok(WranglerAssets {
        directory: config_dir.join(directory),
        binding,
        html_handling: asset_setting("html_handling", assets.html_handling)?,
        not_found_handling: asset_setting("not_found_handling", assets.not_found_handling)?,
    })
}

/// The `assets.{field}` setting `value`, or its default.
fn asset_setting<T: DeserializeOwned + Default>(field: &str, value: Option<String>) -> Result<T> {
    let Some(value) = value else {
        return Ok(T::default());
    };
    serde_json::from_value(Value::String(value.clone())).map_err(|_| {
        anyhow!("invalid asset configuration: unsupported assets.{field} value '{value}'")
    })
}

/// `rules` followed by Wrangler's default rules, without the rules Wrangler
/// drops: those after a rule of the same type without `fallthrough`.
fn applied_rules(rules: Vec<WranglerRule>) -> Vec<WranglerRule> {
    let defaults = [
        (
            WranglerModuleType::Text,
            &["**/*.txt", "**/*.html", "**/*.sql"][..],
        ),
        (WranglerModuleType::Data, &["**/*.bin"]),
        (
            WranglerModuleType::CompiledWasm,
            &["**/*.wasm", "**/*.wasm?module"],
        ),
    ]
    .map(|(module_type, globs)| WranglerRule {
        module_type,
        globs: globs.iter().map(|glob| (*glob).to_owned()).collect(),
        fallthrough: false,
    });
    let mut completed = Vec::new();
    let mut applied = Vec::new();
    for rule in rules.into_iter().chain(defaults) {
        if completed.contains(&rule.module_type) {
            continue;
        }
        if !rule.fallthrough {
            completed.push(rule.module_type);
        }
        applied.push(rule);
    }
    applied
}

fn resolve_rule(rule: WranglerRule) -> Result<WranglerRule> {
    if rule.globs.is_empty() {
        bail!("invalid module rule: rules.globs must not be empty");
    }
    Ok(rule)
}

#[derive(Deserialize)]
struct RawKvNamespace {
    binding: Option<String>,
    id: Option<String>,
}

#[derive(Deserialize)]
struct RawR2Bucket {
    binding: Option<String>,
    bucket_name: Option<String>,
}

#[derive(Deserialize)]
struct RawD1Database {
    binding: Option<String>,
    database_id: Option<String>,
    migrations_dir: Option<String>,
    migrations_pattern: Option<String>,
    migrations_table: Option<String>,
}

fn collect_storage(
    config_path: &Path,
    config_dir: &Path,
    values: &BTreeMap<String, Value>,
) -> Result<Vec<WranglerStorage>> {
    let mut storage = storage_of_kind(config_path, values, "kv_namespaces", resolve_kv)?;
    storage.extend(storage_of_kind(
        config_path,
        values,
        "d1_databases",
        |raw| resolve_d1(config_dir, raw),
    )?);
    storage.extend(storage_of_kind(
        config_path,
        values,
        "r2_buckets",
        resolve_r2,
    )?);
    Ok(storage)
}

/// The bindings of one kind, each resolved from its configuration entry.
fn storage_of_kind<T: DeserializeOwned>(
    config_path: &Path,
    values: &BTreeMap<String, Value>,
    kind: &'static str,
    resolve: impl Fn(T) -> Result<WranglerStorage>,
) -> Result<Vec<WranglerStorage>> {
    let invalid = |error: &dyn Display| {
        anyhow!(
            "invalid {kind} binding in {}: {error}",
            config_path.display()
        )
    };
    let Some(entries) = values.get(kind) else {
        return Ok(Vec::new());
    };
    Vec::<T>::deserialize(entries)
        .map_err(|error| invalid(&error))?
        .into_iter()
        .map(|raw| resolve(raw).map_err(|error| invalid(&error)))
        .collect()
}

fn binding_name(binding: Option<String>) -> Result<String> {
    binding
        .filter(|binding| !binding.is_empty())
        .context("every binding needs a non-empty \"binding\" name")
}

fn resolve_kv(raw: RawKvNamespace) -> Result<WranglerStorage> {
    let name = binding_name(raw.binding)?;
    Ok(WranglerStorage::Kv {
        id: raw.id.unwrap_or_else(|| name.clone()),
        name,
    })
}

fn resolve_r2(raw: RawR2Bucket) -> Result<WranglerStorage> {
    let name = binding_name(raw.binding)?;
    Ok(WranglerStorage::R2 {
        id: raw.bucket_name.unwrap_or_else(|| name.clone()),
        name,
    })
}

fn resolve_d1(config_dir: &Path, raw: RawD1Database) -> Result<WranglerStorage> {
    let name = binding_name(raw.binding)?;
    let pattern = match (&raw.migrations_dir, raw.migrations_pattern) {
        (_, None) => "*.sql".to_owned(),
        (Some(directory), Some(pattern)) => pattern_within(directory, &pattern)?,
        (None, Some(pattern)) => bail!("migrations_pattern \"{pattern}\" needs migrations_dir"),
    };
    let directory = raw
        .migrations_dir
        .unwrap_or_else(|| "migrations".to_owned());
    Ok(WranglerStorage::D1 {
        id: raw.database_id.unwrap_or_else(|| name.clone()),
        name,
        migrations: WranglerMigrations {
            directory: config_dir.join(directory),
            pattern,
            table: raw
                .migrations_table
                .unwrap_or_else(|| "d1_migrations".to_owned()),
        },
    })
}

/// `pattern`, which Wrangler requires to lie within `directory`, relative to
/// `directory`.
fn pattern_within(directory: &str, pattern: &str) -> Result<String> {
    let directory = normalize_relative_path(directory);
    let pattern = normalize_relative_path(pattern);
    if directory == "." {
        return Ok(pattern);
    }
    pattern
        .strip_prefix(&format!("{directory}/"))
        .map(str::to_owned)
        .with_context(|| {
            format!("migrations_pattern \"{pattern}\" must start with \"{directory}/\"")
        })
}

/// A relative path with forward slashes and without `.` segments, as
/// Wrangler normalizes migrations settings before comparing them.
fn normalize_relative_path(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." if segments.last().is_some_and(|last| *last != "..") => {
                segments.pop();
            }
            segment => segments.push(segment),
        }
    }
    if segments.is_empty() {
        ".".to_owned()
    } else {
        segments.join("/")
    }
}

/// The bindings of `BINDING_KINDS` in `values`, by kind, then name.
fn collect_bindings(values: &BTreeMap<String, Value>) -> Vec<WranglerBinding> {
    let mut bindings = Vec::new();
    for (kind, feature) in BINDING_KINDS {
        let mut names = Vec::new();
        if let Some(value) = values.get(kind) {
            collect_binding_names(kind, value, &mut names);
        }
        names.sort();
        bindings.extend(names.into_iter().map(|name| WranglerBinding {
            name,
            kind,
            feature,
        }));
    }
    bindings
}

/// The keys under which a binding kind's configuration object nests its
/// bindings.
const NESTED_BINDING_KEYS: [(&str, &[&str]); 2] = [
    ("durable_objects", &["bindings"]),
    ("queues", &["producers", "consumers"]),
];

fn collect_binding_names(kind: &str, value: &Value, names: &mut Vec<String>) {
    let nested: Vec<&Value> = match value {
        Value::Array(values) => values.iter().collect(),
        Value::Object(values) => {
            let nested: Vec<&Value> = NESTED_BINDING_KEYS
                .iter()
                .filter(|(nesting_kind, _)| *nesting_kind == kind)
                .flat_map(|(_, keys)| keys.iter().filter_map(|key| values.get(*key)))
                .collect();
            let name = ["binding", "name", "queue", "dataset", "id"]
                .into_iter()
                .find_map(|key| values.get(key).and_then(Value::as_str))
                .unwrap_or("<unnamed>");
            names.extend(nested.is_empty().then(|| name.to_owned()));
            nested
        }
        Value::String(name) => {
            names.push(name.clone());
            Vec::new()
        }
        _ => Vec::new(),
    };
    for value in nested {
        collect_binding_names(kind, value, names);
    }
}

/// Whether `path`, with forward slashes, matches the glob `pattern`.
pub(crate) fn glob_matches(pattern: &str, path: &str) -> bool {
    let pattern = pattern.trim_start_matches("./");
    let path = path.trim_start_matches("./");
    let pattern = pattern.split('/').collect::<Vec<_>>();
    let path = path.split('/').collect::<Vec<_>>();
    glob_segments(&pattern, &path)
}

fn glob_segments(pattern: &[&str], path: &[&str]) -> bool {
    match pattern {
        [] => path.is_empty(),
        ["**", rest @ ..] => {
            glob_segments(rest, path) || (!path.is_empty() && glob_segments(pattern, &path[1..]))
        }
        [segment, rest @ ..] => {
            !path.is_empty() && segment_matches(segment, path[0]) && glob_segments(rest, &path[1..])
        }
    }
}

fn segment_matches(pattern: &str, value: &str) -> bool {
    let pattern = pattern.as_bytes();
    let value = value.as_bytes();
    let mut states = vec![(0, 0)];
    while let Some((pattern_index, value_index)) = states.pop() {
        match (pattern.get(pattern_index), value.get(value_index)) {
            (None, None) => return true,
            (Some(b'*'), next) => {
                states.push((pattern_index + 1, value_index));
                states.extend(next.map(|_| (pattern_index, value_index + 1)));
            }
            (Some(&wanted), Some(&next)) => states.extend(
                (wanted == b'?' || wanted == next).then_some((pattern_index + 1, value_index + 1)),
            ),
            _ => {}
        }
    }
    false
}

fn parse_config<T: DeserializeOwned>(config_path: &Path) -> Result<T> {
    let content =
        fs::read(config_path).with_context(|| format!("read {}", config_path.display()))?;
    serde_json::from_slice(&content)
        .map_err(|error| anyhow!("invalid wrangler config {}: {error}", config_path.display()))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    use anyhow::{Context, Result, bail};
    use serde_json::{Value, json};

    use super::{
        HtmlHandling, NotFoundHandling, WranglerMigrations, WranglerModuleType, WranglerRule,
        WranglerStorage, applied_rules, collect_bindings, deploy_config, glob_matches, load_config,
        normalize_relative_path, pattern_within,
    };

    /// The message loading `path` fails with.
    fn load_error(path: &Path) -> Result<String> {
        match load_config(path) {
            Ok(_) => bail!("{} loaded", path.display()),
            Err(error) => Ok(format!("{error:#}")),
        }
    }

    #[test]
    fn collects_named_bindings_from_wrangler_like_shapes() -> Result<()> {
        let values = serde_json::from_str::<BTreeMap<String, Value>>(
            r#"{
                "vectorize": [{"binding": "INDEX", "index_name": "index"}],
                "durable_objects": {"bindings": [{"name": "ROOMS", "class_name": "Room"}]},
                "queues": {"producers": [{"binding": "EVENTS", "queue": "events"}]}
            }"#,
        )?;
        let bindings = collect_bindings(&values);
        assert_eq!(
            bindings
                .iter()
                .map(|binding| (binding.kind, binding.name.as_str()))
                .collect::<Vec<_>>(),
            [
                ("durable_objects", "ROOMS"),
                ("queues", "EVENTS"),
                ("vectorize", "INDEX"),
            ]
        );
        Ok(())
    }

    #[test]
    fn collects_binding_names_from_every_shape() -> Result<()> {
        let values = serde_json::from_str::<BTreeMap<String, Value>>(
            r#"{
                "ai": { "binding": "AI" },
                "analytics_engine_datasets": [{ "dataset": "events" }],
                "durable_objects": { "name": "ROOMS", "class_name": "Room" },
                "images": "IMAGES",
                "pipelines": [{ "pipeline": "pipeline" }],
                "queues": {
                    "producers": [{ "binding": "OUT", "queue": "out" }],
                    "consumers": [{ "queue": "in" }]
                },
                "rate_limiting": 5
            }"#,
        )?;
        assert_eq!(
            collect_bindings(&values)
                .iter()
                .map(|binding| (binding.kind, binding.name.as_str()))
                .collect::<Vec<_>>(),
            [
                ("ai", "AI"),
                ("analytics_engine_datasets", "events"),
                ("durable_objects", "ROOMS"),
                ("images", "IMAGES"),
                ("pipelines", "<unnamed>"),
                ("queues", "OUT"),
                ("queues", "in"),
            ]
        );
        Ok(())
    }

    #[test]
    fn resolves_storage_bindings_with_local_wrangler_fallbacks() -> Result<()> {
        let (directory, config) = config_file(
            r#"{
                "name": "app",
                "main": "worker.js",
                "kv_namespaces": [{ "binding": "SETTINGS", "id": "abc", "preview_id": "p" }, { "binding": "SESSION" }],
                "r2_buckets": [{ "binding": "FILES", "bucket_name": "files" }, { "binding": "UPLOADS" }],
                "queues": { "producers": [{ "binding": "EVENTS", "queue": "events" }] },
                "d1_databases": [
                    { "binding": "DB", "database_name": "app", "database_id": "db-id", "migrations_dir": "db/migrations", "migrations_table": "applied" },
                    { "binding": "LOCAL" }
                ]
            }"#,
        )?;

        let loaded = load_config(&config)?;

        assert_eq!(
            loaded.storage,
            vec![
                WranglerStorage::Kv {
                    name: "SETTINGS".to_owned(),
                    id: "abc".to_owned(),
                },
                WranglerStorage::Kv {
                    name: "SESSION".to_owned(),
                    id: "SESSION".to_owned(),
                },
                WranglerStorage::D1 {
                    name: "DB".to_owned(),
                    id: "db-id".to_owned(),
                    migrations: WranglerMigrations {
                        directory: directory.path().join("db/migrations"),
                        pattern: "*.sql".to_owned(),
                        table: "applied".to_owned(),
                    },
                },
                WranglerStorage::D1 {
                    name: "LOCAL".to_owned(),
                    id: "LOCAL".to_owned(),
                    migrations: WranglerMigrations {
                        directory: directory.path().join("migrations"),
                        pattern: "*.sql".to_owned(),
                        table: "d1_migrations".to_owned(),
                    },
                },
                WranglerStorage::R2 {
                    name: "FILES".to_owned(),
                    id: "files".to_owned(),
                },
                WranglerStorage::R2 {
                    name: "UPLOADS".to_owned(),
                    id: "UPLOADS".to_owned(),
                },
            ]
        );
        assert_eq!(
            loaded
                .bindings
                .iter()
                .map(|binding| binding.kind)
                .collect::<Vec<_>>(),
            ["queues"]
        );
        Ok(())
    }

    #[test]
    fn applies_default_rules_without_those_wrangler_drops() {
        let rule = |module_type, glob: &str, fallthrough| WranglerRule {
            module_type,
            globs: vec![glob.to_owned()],
            fallthrough,
        };
        let applied = applied_rules(vec![
            rule(WranglerModuleType::Text, "**/*.md", false),
            rule(WranglerModuleType::Data, "**/*.txt", true),
            rule(WranglerModuleType::Text, "**/*.csv", false),
        ]);

        assert_eq!(
            applied
                .iter()
                .map(|rule| (rule.module_type, rule.globs[0].as_str()))
                .collect::<Vec<_>>(),
            [
                (WranglerModuleType::Text, "**/*.md"),
                (WranglerModuleType::Data, "**/*.txt"),
                (WranglerModuleType::Data, "**/*.bin"),
                (WranglerModuleType::CompiledWasm, "**/*.wasm"),
            ]
        );
    }

    /// Write `contents` as the `wrangler.json` of a new directory.
    fn config_file(contents: &str) -> Result<(tempfile::TempDir, std::path::PathBuf)> {
        let directory = tempfile::tempdir()?;
        let config = directory.path().join("wrangler.json");
        fs::write(&config, contents)?;
        Ok((directory, config))
    }

    #[test]
    fn parses_module_rules() -> Result<()> {
        let (_directory, config) = config_file(
            r#"{
                "name": "demo-app",
                "main": "worker/entry.mjs",
                "rules": [
                    { "type": "Text", "globs": ["**/*.md"] },
                    { "type": "Data", "globs": ["**/*.dat"], "fallthrough": true }
                ]
            }"#,
        )?;

        let rules = load_config(&config)?.rules;

        assert_eq!(
            rules[..2]
                .iter()
                .map(|rule| (rule.module_type, rule.globs.join(","), rule.fallthrough))
                .collect::<Vec<_>>(),
            [
                (WranglerModuleType::Text, "**/*.md".to_owned(), false),
                (WranglerModuleType::Data, "**/*.dat".to_owned(), true),
            ]
        );
        Ok(())
    }

    #[test]
    fn names_the_app_after_the_top_level_worker() -> Result<()> {
        let (_directory, config) = config_file(
            r#"{ "name": "app-production", "topLevelName": "app", "main": "index.js" }"#,
        )?;

        let loaded = load_config(&config)?;
        assert_eq!(loaded.name, "app");
        assert_eq!(loaded.service_name, "app-production");
        Ok(())
    }

    #[test]
    fn follows_the_deploy_config_from_a_nested_directory() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let deploy = directory.path().join(".wrangler/deploy");
        fs::create_dir_all(&deploy)?;
        fs::create_dir_all(directory.path().join("dist/app"))?;
        fs::create_dir_all(directory.path().join("src"))?;
        let generated = directory.path().join("dist/app/wrangler.json");
        fs::write(&generated, r#"{ "name": "app", "main": "index.js" }"#)?;
        fs::write(
            deploy.join("config.json"),
            r#"{ "configPath": "../../dist/app/wrangler.json", "auxiliaryWorkers": [] }"#,
        )?;

        assert_eq!(
            deploy_config(&directory.path().join("src"))?.main,
            deploy.join("../../dist/app/wrangler.json")
        );
        Ok(())
    }

    #[test]
    fn reports_a_missing_deploy_config_or_generated_config() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let Err(error) = deploy_config(directory.path()) else {
            bail!("found a deploy config");
        };
        assert_eq!(
            error.to_string(),
            format!(
                "no .wrangler/deploy/config.json found in {} or its parent directories",
                directory.path().display()
            )
        );

        let deploy = directory.path().join(".wrangler/deploy");
        fs::create_dir_all(&deploy)?;
        fs::write(
            deploy.join("config.json"),
            r#"{ "configPath": "missing.json" }"#,
        )?;
        let Err(error) = deploy_config(directory.path()) else {
            bail!("found a missing generated config");
        };
        assert!(error.to_string().ends_with("missing.json"), "{error}");
        Ok(())
    }

    #[test]
    fn rejects_missing_required_fields() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let config = directory.path().join("wrangler.json");
        for (source, field) in [
            ("{}", "main"),
            (r#"{ "main": "worker.mjs" }"#, "name"),
            (
                r#"{ "name": "demo-app", "main": "worker.mjs", "assets": {} }"#,
                "assets.directory",
            ),
        ] {
            fs::write(&config, source)?;
            let message = load_error(&config)?;
            assert!(
                message.ends_with(&format!("is missing required field {field}")),
                "{message}"
            );
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_values() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let config = directory.path().join("wrangler.json");
        for (source, expected) in [
            (r#"{ "main": "#, "invalid wrangler config"),
            (
                r#"{ "name": "demo-app", "main": "worker.mjs", "assets": { "directory": "public", "html_handling": "surprising" } }"#,
                "invalid asset configuration",
            ),
            (
                r#"{ "name": "demo-app", "main": "worker.mjs", "assets": { "directory": "public", "not_found_handling": "surprising" } }"#,
                "invalid asset configuration",
            ),
            (
                r#"{ "name": "demo-app", "main": "worker.mjs", "assets": { "directory": "public", "binding": "" } }"#,
                "invalid asset configuration",
            ),
            (
                r#"{ "name": "demo-app", "main": "worker.mjs", "d1_databases": [{ "database_id": "db" }] }"#,
                "invalid d1_databases binding",
            ),
        ] {
            fs::write(&config, source)?;
            let message = load_error(&config)?;
            assert!(message.starts_with(expected), "{message}");
        }
        Ok(())
    }

    #[test]
    fn parses_values_and_resolves_paths() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let config = root.join("wrangler.json");
        fs::write(
            &config,
            r#"{
                "name": "demo-app",
                "main": "build/server/entry.mjs",
                "compatibility_flags": ["nodejs_compat"],
                "vars": { "TEXT": "value", "JSON": { "enabled": true } },
                "assets": {
                    "directory": "build/client",
                    "binding": "STATIC",
                    "html_handling": "drop-trailing-slash",
                    "not_found_handling": "single-page-application"
                }
            }"#,
        )?;

        let config = load_config(&config)?;

        assert_eq!(config.name, "demo-app");
        assert_eq!(config.main, root.join("build/server/entry.mjs"));
        let assets = config.assets.context("assets should be parsed")?;
        assert_eq!(assets.directory, root.join("build/client"));
        assert_eq!(assets.binding, "STATIC");
        assert_eq!(assets.html_handling, HtmlHandling::DropTrailingSlash);
        assert_eq!(
            assets.not_found_handling,
            NotFoundHandling::SinglePageApplication
        );
        assert_eq!(config.vars.get("TEXT"), Some(&json!("value")));
        assert_eq!(config.vars.get("JSON"), Some(&json!({ "enabled": true })));
        Ok(())
    }

    #[test]
    fn binds_assets_as_assets_by_default() -> Result<()> {
        let (_directory, config) = config_file(
            r#"{
                "name": "demo-app",
                "main": "index.js",
                "assets": { "directory": "public", "html_handling": "none", "not_found_handling": "404-page" }
            }"#,
        )?;

        let assets = load_config(&config)?
            .assets
            .context("assets should be parsed")?;
        assert_eq!(assets.binding, "ASSETS");
        assert_eq!(assets.html_handling, HtmlHandling::None);
        assert_eq!(assets.not_found_handling, NotFoundHandling::Page404);
        Ok(())
    }

    #[test]
    fn requires_migrations_patterns_within_their_directory() -> Result<()> {
        assert_eq!(
            pattern_within("./drizzle", "drizzle/*/migration.sql")?,
            "*/migration.sql"
        );
        assert_eq!(pattern_within(".", "sql/*.sql")?, "sql/*.sql");
        assert!(pattern_within("db", "other/*.sql").is_err());
        Ok(())
    }

    #[test]
    fn normalizes_relative_paths_as_wrangler_does() {
        for (path, expected) in [
            ("./migrations/", "migrations"),
            ("db\\migrations", "db/migrations"),
            ("a/../b", "b"),
            ("../../db", "../../db"),
            ("./", "."),
        ] {
            assert_eq!(normalize_relative_path(path), expected, "{path}");
        }
    }

    #[test]
    fn matches_globs_segment_by_segment() {
        for (pattern, path, expected) in [
            ("*.sql", "0001_init.sql", true),
            ("*.sql", "nested/0001.sql", false),
            ("**/*.js", "index.js", true),
            ("**/*.js", "assets/lazy.js", true),
            ("**/*.js", "assets/lazy.mjs", false),
            (
                "./drizzle/*/migration.sql",
                "drizzle/0001/migration.sql",
                true,
            ),
            ("*/migration.sql", "0001/other.sql", false),
            ("?.sql", "1.sql", true),
            ("?.sql", "12.sql", false),
            ("?", "", false),
            ("*", "", true),
            ("a*b?c", "aXXbYc", true),
            ("a*b?c", "abc", false),
            ("*x", "abc", false),
            ("data.bin", "data.bin", true),
            ("data.bin", "data.bix", false),
            ("data.bin", "data.bin2", false),
        ] {
            assert_eq!(glob_matches(pattern, path), expected, "{pattern} {path}");
        }
    }
}
