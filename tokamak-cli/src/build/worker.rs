//! Worker package preparation.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokamak::{
    AssetManifest, ModuleType, PackageLayout, ServiceBinding, WorkerEnvironment, WorkerManifest,
    write_worker, write_worker_environment,
};
use tokamak_cli::copy_dir_contents;
use walkdir::WalkDir;

use super::storage;
use crate::host::paths::{self, slash_path};
use crate::project::wrangler_config::{
    WranglerAssets, WranglerConfig, WranglerModuleType, glob_matches,
};

/// What a compiled Worker was compiled from, and what it is.
#[derive(Deserialize, Serialize)]
struct WorkerCache {
    inputs: String,
    outputs: String,
}

/// The Worker `wrangler` describes, which runs only for the events that call
/// its `handlers` when it has a record of them, compiled into a package
/// directory under `cache_dir`; an earlier compilation is reused while its
/// inputs are unchanged.
pub(crate) fn compile(
    cache_dir: &Path,
    wrangler: &WranglerConfig,
    handlers: Option<BTreeSet<String>>,
) -> Result<PathBuf> {
    let (root, mut manifest) = collect_modules(wrangler)?;
    manifest.handlers = handlers;
    let mut files = manifest
        .modules
        .keys()
        .map(|name| root.join(name))
        .collect::<Vec<_>>();
    // The running tok compiles and packages the modules, so it is an input too.
    files.push(std::env::current_exe()?);
    let inputs = format!(
        "{}:{}",
        serde_json::to_string(&manifest)?,
        hash_paths(&files)?
    );
    let marker = cache_dir.join("state.json");
    let compiled = cache_dir.join("compiled");
    let cached = fs::read(&marker)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<WorkerCache>(&bytes).ok());
    if let Some(state) = cached
        && state.inputs == inputs
        && PackageLayout::new(&compiled).worker_manifest().is_file()
        && state.outputs == hash_tree(&compiled)?
    {
        return Ok(compiled);
    }
    paths::reset_path(&compiled)?;
    write_worker(&PackageLayout::new(&compiled), root, &manifest)?;
    let outputs = hash_tree(&compiled)?;
    fs::write(
        marker,
        serde_json::to_vec(&WorkerCache { inputs, outputs })?,
    )?;
    Ok(compiled)
}

/// Package the app in `app_dir`: the `compiled` Worker with its environment,
/// storage and assets.
pub(crate) fn package(
    app_dir: &Path,
    compiled: &Path,
    wrangler: &WranglerConfig,
    binding_settings: &storage::BindingSettings,
    services: BTreeMap<String, ServiceBinding>,
) -> Result<()> {
    let layout = PackageLayout::new(app_dir);
    fs::create_dir_all(app_dir)?;
    write_worker_environment(
        &layout,
        &WorkerEnvironment {
            services,
            vars: wrangler.vars.clone(),
            storage: storage::package(wrangler, binding_settings, &layout)?,
        },
    )?;
    if let Some(assets) = &wrangler.assets {
        copy_dir_contents(&assets.directory, &layout.assets())?;
        write_asset_manifest(&layout, assets)?;
    }
    copy_dir_contents(compiled, app_dir)
}

/// Write `layout`'s asset manifest: each file in its assets directory with its
/// content type, and `assets`'s routing settings.
fn write_asset_manifest(layout: &PackageLayout, assets: &WranglerAssets) -> Result<()> {
    let root = layout.assets();
    let mut files = BTreeMap::new();
    for file in WalkDir::new(&root) {
        let file = file?;
        if !file.file_type().is_file() {
            continue;
        }
        let content_type = mime_guess::from_path(file.path()).first_or_octet_stream();
        files.insert(
            slash_path(file.path().strip_prefix(&root)?)?,
            content_type.essence_str().to_owned(),
        );
    }
    let manifest = AssetManifest {
        binding: assets.binding.clone(),
        files,
        html_handling: assets.html_handling,
        not_found_handling: assets.not_found_handling,
    };
    tokamak::write_asset_manifest(layout, &manifest)?;
    Ok(())
}

/// The directory of `main` and the Worker's modules in it, as `wrangler deploy`
/// finds them for a configuration with `no_bundle`: `main`, and the files its
/// module rules match.
fn collect_modules(wrangler: &WranglerConfig) -> Result<(&Path, WorkerManifest)> {
    let root = wrangler
        .main
        .parent()
        .context("the Worker's main module has no directory")?;
    let entry = slash_path(wrangler.main.strip_prefix(root)?)?;
    let mut modules = BTreeMap::from([(entry.clone(), ModuleType::EsModule)]);
    for file in WalkDir::new(root) {
        let file = file?;
        if !file.file_type().is_file() || file.path() == wrangler.path {
            continue;
        }
        let name = slash_path(file.path().strip_prefix(root)?)?;
        let Some(rule_type) = rule_type(&name, wrangler) else {
            continue;
        };
        let module_type = module_type(&name, rule_type)?;
        modules.entry(name).or_insert(module_type);
    }
    let manifest = WorkerManifest {
        entry,
        modules,
        handlers: None,
    };
    Ok((root, manifest))
}

/// The type of the first of `wrangler`'s rules with a glob that matches `name`.
fn rule_type(name: &str, wrangler: &WranglerConfig) -> Option<WranglerModuleType> {
    wrangler
        .rules
        .iter()
        .find(|rule| rule.globs.iter().any(|glob| glob_matches(glob, name)))
        .map(|rule| rule.module_type)
}

/// The type the runtime loads the module `name`, of `rule_type`, as.
fn module_type(name: &str, rule_type: WranglerModuleType) -> Result<ModuleType> {
    match rule_type {
        WranglerModuleType::ESModule => Ok(ModuleType::EsModule),
        WranglerModuleType::Text => Ok(ModuleType::Text),
        WranglerModuleType::Data => Ok(ModuleType::Data),
        WranglerModuleType::CommonJS | WranglerModuleType::CompiledWasm => bail!(
            "Worker module {name} is a {rule_type:?} module; tokamak supports ESModule, Text and Data modules"
        ),
    }
}

// Content fingerprints for reusable build outputs.

fn hash_tree(root: &Path) -> Result<String> {
    let mut files = Vec::new();
    for entry in WalkDir::new(root).follow_links(true) {
        let entry = entry?;
        if entry.file_type().is_file() {
            files.push(entry.path().to_path_buf());
        }
    }
    hash_paths(&files)
}

fn hash_paths(paths: &[PathBuf]) -> Result<String> {
    let mut paths = paths.to_vec();
    paths.sort();
    let mut hash = Sha256::new();
    for path in paths {
        let mut file = File::open(&path).with_context(|| format!("read {}", path.display()))?;
        let name = path.as_os_str().as_encoded_bytes();
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name);
        hash.update(file.metadata()?.len().to_le_bytes());
        let mut buffer = [0; 16 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hash.update(&buffer[..read]);
        }
    }
    Ok(hex::encode(hash.finalize()))
}

#[cfg(test)]
mod tests {
    use tokamak::{HtmlHandling, NotFoundHandling};

    use super::*;

    /// The Worker `root/index.js` with the module rules `rules`, as JSON.
    fn worker(root: &Path, rules: &str) -> Result<WranglerConfig> {
        fs::write(
            root.join("wrangler.json"),
            format!(r#"{{"name":"app","main":"index.js","rules":{rules}}}"#),
        )?;
        crate::project::wrangler_config::load_config(&root.join("wrangler.json"))
    }

    fn write(root: &Path, files: &[&str]) -> Result<()> {
        for name in files {
            let path = root.join(name);
            fs::create_dir_all(path.parent().context("no parent")?)?;
            fs::write(path, "")?;
        }
        Ok(())
    }

    #[test]
    fn collects_modules_as_wrangler_does_without_bundling() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        write(
            root,
            &[
                "index.js",
                "assets/lazy.js",
                "chunks/page.mjs",
                "assets/page.html",
                "assets/data.bin",
                "assets/query.sql",
                "notes.md",
                "index.js.map",
                ".vite/manifest.json",
            ],
        )?;
        let wrangler = worker(
            root,
            r#"[{"type":"ESModule","globs":["**/*.js","**/*.mjs"]}]"#,
        )?;

        let (module_root, manifest) = collect_modules(&wrangler)?;

        assert_eq!(module_root, root);
        assert_eq!(
            manifest,
            WorkerManifest {
                entry: "index.js".to_owned(),
                modules: BTreeMap::from([
                    ("assets/data.bin".to_owned(), ModuleType::Data),
                    ("assets/lazy.js".to_owned(), ModuleType::EsModule),
                    ("assets/page.html".to_owned(), ModuleType::Text),
                    ("assets/query.sql".to_owned(), ModuleType::Text),
                    ("chunks/page.mjs".to_owned(), ModuleType::EsModule),
                    ("index.js".to_owned(), ModuleType::EsModule),
                ]),
                handlers: None,
            }
        );
        Ok(())
    }

    #[test]
    fn rejects_webassembly_and_commonjs_modules() -> Result<()> {
        for (file, rules, expected) in [
            (
                "assets/add.wasm",
                "[]",
                "assets/add.wasm is a CompiledWasm module",
            ),
            (
                "legacy.cjs",
                r#"[{"type":"CommonJS","globs":["**/*.cjs"]}]"#,
                "legacy.cjs is a CommonJS module",
            ),
        ] {
            let directory = tempfile::tempdir()?;
            write(directory.path(), &["index.js", file])?;
            let error = collect_modules(&worker(directory.path(), rules)?).map(|_| ());
            assert!(
                error.as_ref().is_err_and(|error| error.to_string()
                    == format!(
                        "Worker module {expected}; tokamak supports ESModule, Text and Data modules"
                    )),
                "{error:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn packages_into_a_new_subpackage() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        write(root, &["index.js"])?;
        let wrangler = worker(root, "[]")?;
        let compiled = compile(&root.join("cache"), &wrangler, None)?;
        let app = PackageLayout::new(root.join("app")).tokamak_worker();

        let binding_settings = BTreeMap::new();
        package(
            app.root(),
            &compiled,
            &wrangler,
            &binding_settings,
            BTreeMap::new(),
        )?;

        assert!(app.worker_manifest().is_file());
        assert!(app.worker_environment().is_file());
        Ok(())
    }

    #[test]
    fn writes_content_types_and_routing_modes() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let layout = PackageLayout::new(directory.path());
        fs::create_dir_all(layout.assets().join("styles"))?;
        fs::write(layout.assets().join("index.html"), "home")?;
        fs::write(layout.assets().join("styles/app.css"), "body{}")?;
        let assets = WranglerAssets {
            directory: layout.assets(),
            binding: "ASSETS".to_owned(),
            html_handling: HtmlHandling::DropTrailingSlash,
            not_found_handling: NotFoundHandling::SinglePageApplication,
        };

        write_asset_manifest(&layout, &assets)?;

        assert_eq!(
            tokamak::read_asset_manifest(&layout)?,
            AssetManifest {
                binding: "ASSETS".to_owned(),
                files: [("index.html", "text/html"), ("styles/app.css", "text/css")]
                    .map(|(file, content_type)| (file.to_owned(), content_type.to_owned()))
                    .into(),
                html_handling: HtmlHandling::DropTrailingSlash,
                not_found_handling: NotFoundHandling::SinglePageApplication,
            }
        );
        Ok(())
    }
}
