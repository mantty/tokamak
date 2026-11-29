#![forbid(unsafe_code)]
#![deny(missing_docs)]

//! Maintainer-only tokamak build tasks.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use sha2::{Digest, Sha256};
use tokamak_cli::{
    MANIFEST_FILE, PackVariable, Platform, PlatformPackManifest, PluginKeyKind, Target,
    copy_dir_contents, copy_file, script_command, write_manifest,
};

#[derive(Debug, Parser)]
#[command(name = "xtask", about = "tokamak maintainer tasks")]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Debug, Subcommand)]
enum Task {
    /// Build a platform pack from the current tokamak workspace.
    PlatformPack {
        /// Runtime target to build.
        #[arg(long)]
        target: Target,
    },
    /// Regenerate the SQLite source in the vendored libsqlite3-sys.
    Sqlite,
}

fn main() -> ExitCode {
    tokamak_cli::exit_code(run_task())
}

fn run_task() -> Result<()> {
    let cli = Cli::parse();
    match cli.task {
        Task::PlatformPack { target } => {
            let manifest = build_source_platform_pack(target)?;
            println!("Built platform pack: {}", manifest.display());
        }
        Task::Sqlite => regenerate()?,
    }
    Ok(())
}

struct WorkspaceLayout {
    root: PathBuf,
}

impl WorkspaceLayout {
    fn from_source() -> Result<Self> {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .filter(|root| root.join("Cargo.toml").is_file() && root.join("tokamak").is_dir())
            .map(|root| Self {
                root: root.to_path_buf(),
            })
            .context("source workspace is unavailable; run this command from a tokamak checkout")
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn platform_pack(&self, target: Target) -> PathBuf {
        self.root
            .join("target/tokamak-platform-packs")
            .join(target.to_string())
    }

    fn recipe_output(&self, target: Target) -> PathBuf {
        self.root
            .join("target/tokamak-platform-pack-staging")
            .join(target.to_string())
    }

    fn platform_recipe(&self, target: Target) -> PathBuf {
        let recipe = if target.platform() == Platform::Windows {
            "platform-pack.ps1"
        } else {
            "platform-pack"
        };
        self.platform_build(target).join(recipe)
    }

    /// The directory of the platform's pack recipe, entrypoint, and the
    /// variables and plugin keys its packs declare.
    fn platform_build(&self, target: Target) -> PathBuf {
        self.root
            .join("platforms")
            .join(target.platform().family())
            .join("build")
    }

    fn manifest(&self, target: Target) -> PathBuf {
        self.platform_pack(target).join(MANIFEST_FILE)
    }
}

/// An empty directory at `path`, replacing whatever was there.
fn reset_dir(path: &Path) -> Result<()> {
    if path.is_symlink() || path.is_file() {
        fs::remove_file(path)?;
    } else if path.is_dir() {
        fs::remove_dir_all(path)?;
    }
    fs::create_dir_all(path)?;
    Ok(())
}

/// Run `command`, failing unless it succeeds.
fn run(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("failed to run {}", command.get_program().to_string_lossy()))?;
    if status.success() {
        Ok(())
    } else {
        bail!(
            "{} failed with status {status}",
            command.get_program().to_string_lossy()
        )
    }
}

fn build_source_platform_pack(target: Target) -> Result<PathBuf> {
    let workspace = WorkspaceLayout::from_source()?;
    let pack_dir = workspace.platform_pack(target);
    let recipe_output = workspace.recipe_output(target);
    reset_dir(&pack_dir)?;
    reset_dir(&recipe_output)?;

    run_platform_recipe(&workspace, target, &recipe_output)?;
    copy_dir_contents(&recipe_output, &pack_dir).context("copy platform-pack artifacts")?;
    fs::remove_dir_all(&recipe_output)?;

    validate_entrypoint(&pack_dir, target)?;

    let manifest = PlatformPackManifest {
        tokamak_version: env!("CARGO_PKG_VERSION").to_owned(),
        target,
        variables: target_variables(&workspace, target)?,
        plugin_keys: plugin_keys(&workspace, target)?,
    };
    let manifest_path = workspace.manifest(target);
    write_manifest(&manifest_path, &manifest)?;
    Ok(manifest_path)
}

fn run_platform_recipe(workspace: &WorkspaceLayout, target: Target, output: &Path) -> Result<()> {
    let recipe = workspace.platform_recipe(target);
    if !recipe.is_file() {
        bail!("platform-pack recipe is missing: {}", recipe.display());
    }

    let target_dir = cargo_target_dir(workspace)?;
    run(script_command(&recipe)
        .args(["build", &target.to_string()])
        .arg(output)
        .current_dir(workspace.root())
        .env("CARGO_TARGET_DIR", target_dir))
    .with_context(|| format!("run platform-pack recipe {}", recipe.display()))
}

/// Where Cargo builds the workspace, which `CARGO_TARGET_DIR` or a Cargo
/// configuration can move; recipes find what they built there.
fn cargo_target_dir(workspace: &WorkspaceLayout) -> Result<PathBuf> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(workspace.root())
        .output()
        .context("run cargo metadata")?;
    if !output.status.success() {
        bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).context("parse cargo metadata")?;
    metadata["target_directory"]
        .as_str()
        .map(PathBuf::from)
        .context("cargo metadata has no target directory")
}

/// The variables a pack declares for `target`'s platform namespace.
fn target_variables(
    workspace: &WorkspaceLayout,
    target: Target,
) -> Result<BTreeMap<String, PackVariable>> {
    let path = workspace.platform_build(target).join("variables.json");
    let content = fs::read_to_string(&path)
        .with_context(|| format!("read platform-pack variables {}", path.display()))?;
    let mut namespaces: BTreeMap<String, BTreeMap<String, PackVariable>> =
        serde_json::from_str(&content)
            .with_context(|| format!("parse platform-pack variables {}", path.display()))?;
    let namespace = target.platform().namespace();
    namespaces.remove(namespace).with_context(|| {
        format!(
            "platform-pack variables {} do not declare the {namespace} namespace",
            path.display()
        )
    })
}

/// The keys a pack reads from a plugin's platform section.
fn plugin_keys(
    workspace: &WorkspaceLayout,
    target: Target,
) -> Result<BTreeMap<String, PluginKeyKind>> {
    let path = workspace.platform_build(target).join("plugin-keys.json");
    let content = fs::read_to_string(&path)
        .with_context(|| format!("read platform-pack plugin keys {}", path.display()))?;
    serde_json::from_str(&content)
        .with_context(|| format!("parse platform-pack plugin keys {}", path.display()))
}

fn validate_entrypoint(pack: &Path, target: Target) -> Result<()> {
    let entrypoint = pack.join(target.build_entrypoint_path());
    if entrypoint.is_file() {
        Ok(())
    } else {
        bail!(
            "platform-pack recipe did not produce its entrypoint: {}",
            entrypoint.display()
        )
    }
}

/// The SQLite release workerd builds.
const VERSION: &str = "3530400";
const SOURCE_YEAR: &str = "2026";
const SOURCE_SHA256: &str = "d18fa15aec74d8c17e1463f861095adc01b5ad190256acb4f91d22f0368d232b";
const GENERATED: [&str; 3] = ["sqlite3.c", "sqlite3.h", "sqlite3ext.h"];

/// Download the pinned SQLite source, apply the vendored patches, and write
/// the single-file source built with the workspace's SQLite options.
fn regenerate() -> Result<()> {
    let workspace = WorkspaceLayout::from_source()?;
    let options = options(&workspace.root().join(".cargo/config.toml"))?;
    let work = workspace.root().join("target/sqlite-source");
    reset_dir(&work)?;
    let archive = work.join("source.zip");
    let url = format!("https://sqlite.org/{SOURCE_YEAR}/sqlite-src-{VERSION}.zip");
    run(Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(&archive)
        .arg(&url))?;
    verify(&archive, &url)?;
    run(Command::new("unzip")
        .arg("-q")
        .arg(&archive)
        .arg("-d")
        .arg(&work))?;
    let source = work.join(format!("sqlite-src-{VERSION}"));
    let vendored = workspace.root().join("libsqlite3-sys");
    for patch in patches(&vendored.join("patches"))? {
        run(Command::new("patch")
            .args(["-p1", "--no-backup-if-mismatch", "-i"])
            .arg(&patch)
            .current_dir(&source))?;
    }
    run(Command::new("./configure")
        .arg("--disable-tcl")
        .current_dir(&source))?;
    run(Command::new("make")
        .arg("sqlite3.c")
        .arg("OPT_FEATURE_FLAGS=")
        .arg(format!("OPTS={options}"))
        .current_dir(&source))?;
    for file in GENERATED {
        copy_file(source.join(file), vendored.join("sqlite3").join(file))?;
    }
    fs::remove_dir_all(&work)?;
    Ok(())
}

/// The workspace's `LIBSQLITE3_FLAGS`, on one line.
fn options(path: &Path) -> Result<String> {
    let config: toml::Table = toml::from_str(&fs::read_to_string(path)?)?;
    let flags = config
        .get("env")
        .and_then(|env| env.get("LIBSQLITE3_FLAGS"))
        .and_then(toml::Value::as_str)
        .with_context(|| format!("{} does not set env.LIBSQLITE3_FLAGS", path.display()))?;
    Ok(flags.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn verify(archive: &Path, url: &str) -> Result<()> {
    let hex = hex::encode(Sha256::digest(fs::read(archive)?));
    if hex == SOURCE_SHA256 {
        Ok(())
    } else {
        bail!("{url} has SHA-256 {hex}, not {SOURCE_SHA256}")
    }
}

fn patches(directory: &Path) -> Result<Vec<std::path::PathBuf>> {
    let mut patches = fs::read_dir(directory)?
        .map(|entry| Ok(entry?.path()))
        .collect::<Result<Vec<_>>>()?;
    patches.retain(|path| {
        path.extension()
            .is_some_and(|extension| extension == "patch")
    });
    patches.sort();
    Ok(patches)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use tokamak_cli::{PluginKeyKind, Target, VariableKind};

    use super::{
        WorkspaceLayout, cargo_target_dir, options, plugin_keys, target_variables,
        validate_entrypoint,
    };

    #[test]
    fn resolves_workspace_artifacts_from_one_root() {
        let layout = WorkspaceLayout {
            root: "/workspace/tokamak".into(),
        };

        for (path, expected) in [
            (
                layout.platform_pack(Target::MacosArm64),
                "/workspace/tokamak/target/tokamak-platform-packs/macos-arm64",
            ),
            (
                layout.platform_recipe(Target::AndroidArm64),
                "/workspace/tokamak/platforms/android/build/platform-pack",
            ),
            (
                layout.platform_recipe(Target::IosArm64),
                "/workspace/tokamak/platforms/apple/build/platform-pack",
            ),
            (
                layout.platform_recipe(Target::WindowsX64),
                "/workspace/tokamak/platforms/windows/build/platform-pack.ps1",
            ),
            (
                layout.platform_build(Target::IosSimulatorArm64),
                "/workspace/tokamak/platforms/apple/build",
            ),
        ] {
            assert_eq!(path, Path::new(expected));
        }
    }

    #[test]
    fn finds_where_cargo_builds_the_workspace() -> anyhow::Result<()> {
        let workspace = WorkspaceLayout::from_source()?;

        let target_dir = cargo_target_dir(&workspace)?;

        // This test was built there, wherever Cargo was told to build.
        assert!(
            target_dir.is_absolute() && target_dir.is_dir(),
            "{}",
            target_dir.display()
        );
        Ok(())
    }

    #[test]
    fn selects_the_variables_for_the_target_namespace() -> anyhow::Result<()> {
        let workspace = WorkspaceLayout::from_source()?;
        let simulator = target_variables(&workspace, Target::IosSimulatorArm64)?;
        let macos = target_variables(&workspace, Target::MacosArm64)?;
        let windows = target_variables(&workspace, Target::WindowsX64)?;

        assert_eq!(
            simulator.get("plist").map(|variable| variable.kind),
            Some(VariableKind::Path)
        );
        assert!(simulator.contains_key("provisioning-profile"));
        assert!(!macos.contains_key("provisioning-profile"));
        assert!(windows.is_empty());
        Ok(())
    }

    #[test]
    fn reads_the_plugin_keys_each_pack_declares() -> anyhow::Result<()> {
        let workspace = WorkspaceLayout::from_source()?;

        assert_eq!(
            plugin_keys(&workspace, Target::IosSimulatorArm64)?.get("resources"),
            Some(&PluginKeyKind::Paths)
        );
        assert!(plugin_keys(&workspace, Target::AndroidArm64)?.contains_key("raw"));
        assert!(plugin_keys(&workspace, Target::WindowsX64)?.is_empty());
        Ok(())
    }

    #[test]
    fn rejects_a_pack_without_its_entrypoint() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let result = validate_entrypoint(directory.path(), Target::MacosArm64);

        assert!(result.is_err_and(|error| {
            error
                .to_string()
                .contains("platform-pack recipe did not produce its entrypoint")
        }));
        Ok(())
    }

    #[test]
    fn accepts_the_entrypoint_for_the_target() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        fs::create_dir(directory.path().join("build"))?;
        fs::write(directory.path().join("build/entrypoint.ps1"), "")?;

        validate_entrypoint(directory.path(), Target::WindowsX64)?;
        Ok(())
    }

    #[test]
    fn reads_the_workspace_sqlite_options_on_one_line() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let config = directory.path().join("config.toml");
        std::fs::write(
            &config,
            "[env]\nLIBSQLITE3_FLAGS = \"\"\"\n-DSQLITE_ENABLE_FTS5\n-USQLITE_USE_URI\n\"\"\"\n",
        )?;

        assert_eq!(options(&config)?, "-DSQLITE_ENABLE_FTS5 -USQLITE_USE_URI");
        Ok(())
    }
}
