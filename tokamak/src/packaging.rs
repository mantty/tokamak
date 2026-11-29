//! Reading and writing the files of a packaged app.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::de::DeserializeOwned;
use thiserror::Error;

use crate::compiler::{SourceText, compile_module};
use crate::package::WorkerEnvironment;
use crate::package::{AssetManifest, ModuleType, PackageLayout, WorkerManifest};

/// Failures reading or writing a packaged app.
#[derive(Debug, Error)]
pub enum Error {
    /// Operating-system IO failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// JSON encoding or decoding failed.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// An ES module did not compile.
    #[error("compile Worker module {name}: {message}")]
    Compile {
        /// The module's name.
        name: String,
        /// Why it did not compile.
        message: String,
    },
}

/// Result type for package layout and bytecode operations.
pub type Result<T> = std::result::Result<T, Error>;

/// Package the Worker `manifest` describes, from its module files in `root`:
/// ES modules compiled to bytecode, Text and Data modules copied into its
/// `/bundle`.
///
/// # Errors
///
/// Returns an error when a module cannot be read, compiled or written.
pub fn write_worker(layout: &PackageLayout, root: &Path, manifest: &WorkerManifest) -> Result<()> {
    std::fs::create_dir_all(layout.bundle())?;
    for (name, module_type) in &manifest.modules {
        let source = std::fs::read(root.join(name))?;
        match module_type {
            ModuleType::EsModule => {
                write_file(
                    &layout.worker_module(name),
                    &compile_worker_module(name, &source)?,
                )?;
            }
            ModuleType::Text | ModuleType::Data => {
                write_file(&layout.bundle().join(name), &source)?;
            }
        }
    }
    write_file(
        &layout.worker_manifest(),
        &serde_json::to_vec_pretty(manifest)?,
    )
}

/// Whether the packaged app serves static assets.
#[cfg(any(test, feature = "native"))]
pub(crate) fn serves_assets(layout: &PackageLayout) -> bool {
    layout.asset_manifest().is_file()
}

/// Read the packaged Worker's manifest.
///
/// # Errors
///
/// Returns an error when the manifest cannot be read or decoded.
pub fn read_worker_manifest(layout: &PackageLayout) -> Result<WorkerManifest> {
    read_json(&layout.worker_manifest())
}

/// Whether a Worker whose build recorded `handlers` runs for the events that
/// call `handler`.
pub(crate) fn handles(handlers: Option<&BTreeSet<String>>, handler: &str) -> bool {
    handlers.is_none_or(|handlers| handlers.contains(handler))
}

/// Whether the Tokamak worker packaged in `app` runs for the events that call
/// `handler`, which a shell reads before it starts the runtime.
#[must_use]
pub fn has_handler(app: &PackageLayout, handler: &str) -> bool {
    read_worker_manifest(&app.tokamak_worker())
        .is_ok_and(|manifest| handles(manifest.handlers.as_ref(), handler))
}

/// The bytecode of the packaged ES module `name`.
///
/// # Errors
///
/// Returns an error when the module cannot be read or decoded.
pub fn read_worker_module(layout: &PackageLayout, name: &str) -> Result<Vec<u8>> {
    let module = std::fs::read(layout.worker_module(name))?;
    if !module.starts_with(&[0x1f, 0x8b]) {
        return Ok(module);
    }
    let mut bytecode = Vec::new();
    GzDecoder::new(module.as_slice()).read_to_end(&mut bytecode)?;
    Ok(bytecode)
}

/// Write the packaged app's asset manifest.
///
/// # Errors
///
/// Returns an error when the manifest cannot be encoded or written.
pub fn write_asset_manifest(layout: &PackageLayout, manifest: &AssetManifest) -> Result<()> {
    write_file(
        &layout.asset_manifest(),
        &serde_json::to_vec_pretty(manifest)?,
    )
}

/// Read the packaged app's asset manifest.
///
/// # Errors
///
/// Returns an error when the manifest cannot be read or decoded.
pub fn read_asset_manifest(layout: &PackageLayout) -> Result<AssetManifest> {
    read_json(&layout.asset_manifest())
}

/// `name`'s bytecode, gzip-compressed unless that makes it larger, so each
/// module decodes independently and small modules stay cheap.
fn compile_worker_module(name: &str, source: &[u8]) -> Result<Vec<u8>> {
    let bytecode =
        compile_module(name, source, SourceText::Embedded).map_err(|message| Error::Compile {
            name: name.to_owned(),
            message,
        })?;
    let mut compressor = GzEncoder::new(Vec::new(), Compression::best());
    compressor.write_all(&bytecode)?;
    let compressed = compressor.finish()?;
    Ok(if compressed.len() < bytecode.len() {
        compressed
    } else {
        bytecode
    })
}

fn write_file(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    std::fs::write(path, contents)?;
    Ok(())
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

/// Write the normalized Worker environment into an app bundle.
///
/// # Errors
///
/// Returns an error when the environment cannot be serialized or written.
pub fn write_worker_environment(
    layout: &PackageLayout,
    environment: &WorkerEnvironment,
) -> Result<()> {
    std::fs::write(
        layout.worker_environment(),
        serde_json::to_vec(environment)?,
    )?;
    Ok(())
}

/// Read the normalized Worker environment from an app bundle.
///
/// # Errors
///
/// Returns an error when the environment cannot be read or parsed.
#[cfg(feature = "native")]
pub(crate) fn read_worker_environment(layout: &PackageLayout) -> Result<WorkerEnvironment> {
    read_json(&layout.worker_environment())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;

    use super::{
        has_handler, read_asset_manifest, read_worker_manifest, read_worker_module, serves_assets,
        write_asset_manifest, write_worker,
    };
    use crate::compiler::{SourceText, compile_module};
    use crate::package::{
        AssetManifest, HtmlHandling, ModuleType, NotFoundHandling, PackageLayout, WorkerManifest,
    };

    #[test]
    fn resolves_every_path_under_the_app_root() {
        let layout = PackageLayout::new("/apps/example");
        for (path, expected) in [
            (
                layout.worker_manifest(),
                "/apps/example/worker-manifest.json",
            ),
            (layout.worker_modules(), "/apps/example/worker-modules"),
            (
                layout.worker_environment(),
                "/apps/example/worker-environment.json",
            ),
            (layout.asset_manifest(), "/apps/example/asset-manifest.json"),
            (layout.assets(), "/apps/example/assets"),
            (layout.bundle(), "/apps/example/bundle"),
            (layout.d1_migrations("DB"), "/apps/example/d1-migrations/DB"),
        ] {
            assert_eq!(path, std::path::Path::new(expected));
        }
    }

    #[test]
    fn reports_no_assets_without_a_manifest() {
        assert!(!serves_assets(&PackageLayout::new("/apps/missing")));
    }

    #[test]
    fn reports_the_handlers_the_tokamak_worker_runs_for() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let app = PackageLayout::new(directory.path());
        assert!(!has_handler(&app, "_onStart"), "without a Tokamak worker");

        let worker = app.tokamak_worker();
        fs::create_dir_all(worker.root())?;
        let recorded = r#"{"entry":"index.js","modules":{},"handlers":["_onStart"]}"#;
        fs::write(worker.worker_manifest(), recorded)?;
        assert!(has_handler(&app, "_onStart"));
        assert!(!has_handler(&app, "_beforeStart"));

        fs::write(
            worker.worker_manifest(),
            r#"{"entry":"index.js","modules":{}}"#,
        )?;
        assert!(has_handler(&app, "_beforeStart"), "without a record");
        Ok(())
    }

    #[test]
    fn packages_es_modules_as_bytecode_and_copies_text_and_data_modules()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("worker");
        let large = format!("export default {:?};", "quickjs bytecode".repeat(128));
        fs::create_dir_all(root.join("assets"))?;
        fs::write(root.join("entry.js"), "export default 1;")?;
        fs::write(root.join("assets/large.js"), &large)?;
        fs::write(root.join("assets/page.html"), "<p>page</p>")?;
        let manifest = WorkerManifest {
            entry: "entry.js".to_owned(),
            modules: BTreeMap::from([
                ("entry.js".to_owned(), ModuleType::EsModule),
                ("assets/large.js".to_owned(), ModuleType::EsModule),
                ("assets/page.html".to_owned(), ModuleType::Text),
            ]),
            handlers: None,
        };
        let layout = PackageLayout::new(directory.path().join("app"));

        write_worker(&layout, &root, &manifest)?;

        assert_eq!(read_worker_manifest(&layout)?, manifest);
        for (name, source) in [
            ("entry.js", "export default 1;"),
            ("assets/large.js", &large),
        ] {
            let bytecode = compile_module(name, source.as_bytes(), SourceText::Embedded)?;
            assert_eq!(read_worker_module(&layout, name)?, bytecode);
        }
        assert!(
            fs::metadata(layout.worker_modules().join("assets/large.js.qjs"))?.len()
                < fs::metadata(root.join("assets/large.js"))?.len()
        );
        assert_eq!(
            fs::read_to_string(layout.bundle().join("assets/page.html"))?,
            "<p>page</p>"
        );
        Ok(())
    }

    #[test]
    fn reports_the_module_that_does_not_compile() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        fs::write(directory.path().join("entry.js"), "export default {")?;
        let manifest = WorkerManifest {
            entry: "entry.js".to_owned(),
            modules: BTreeMap::from([("entry.js".to_owned(), ModuleType::EsModule)]),
            handlers: None,
        };

        let error = write_worker(
            &PackageLayout::new(directory.path().join("app")),
            directory.path(),
            &manifest,
        )
        .err()
        .ok_or("the module compiled")?;

        assert!(
            error
                .to_string()
                .starts_with("compile Worker module entry.js: "),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn writes_the_asset_manifest_in_wrangler_terms() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let layout = PackageLayout::new(directory.path());
        let manifest = AssetManifest {
            binding: "STATIC".to_owned(),
            files: BTreeMap::from([("index.html".to_owned(), "text/html".to_owned())]),
            html_handling: HtmlHandling::DropTrailingSlash,
            not_found_handling: NotFoundHandling::Page404,
        };

        write_asset_manifest(&layout, &manifest)?;

        let json: serde_json::Value = serde_json::from_slice(&fs::read(layout.asset_manifest())?)?;
        assert_eq!(json["htmlHandling"], "drop-trailing-slash");
        assert_eq!(json["notFoundHandling"], "404-page");
        assert_eq!(read_asset_manifest(&layout)?, manifest);
        assert!(serves_assets(&layout));
        Ok(())
    }
}
