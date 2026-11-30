//! Platform packs as `tok` finds and runs them.

use std::collections::BTreeMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use anyhow::{Context, Result, bail};
use tokamak_cli::{
    MANIFEST_FILE, Platform, PlatformPackManifest, Target, load_manifest, script_command,
};

use crate::host::paths::command_path;

const PLATFORM_PACK_PATH_ENV: &str = "TOKAMAK_PLATFORM_PACK_PATH";

/// A platform pack: its root directory and its manifest.
pub(crate) struct PlatformPack {
    root: PathBuf,
    pub(crate) manifest: PlatformPackManifest,
}

impl PlatformPack {
    /// The platform pack in `directory`, or else the installed one, that
    /// builds `platform`.
    pub(crate) fn load(platform: Platform, directory: Option<&Path>) -> Result<Self> {
        let manifest_path = fs::canonicalize(resolve_manifest(platform, directory)?)?;
        let manifest = load_manifest(&manifest_path)
            .with_context(|| format!("invalid platform pack: {}", manifest_path.display()))?;
        manifest
            .validate_cli_version(env!("CARGO_PKG_VERSION"))
            .with_context(|| format!("incompatible platform pack: {}", manifest_path.display()))?;
        if manifest.target.platform() != platform {
            bail!(
                "platform pack {} cannot build {}",
                manifest.target,
                platform.display_name()
            );
        }
        let root = manifest_path
            .parent()
            .context("platform-pack manifest must have a parent directory")?
            .to_path_buf();
        Ok(Self { root, manifest })
    }

    /// The installed platform pack that builds `platform`, or why none is
    /// installed. An installed pack that cannot load is an error.
    pub(crate) fn installed(platform: Platform) -> Result<Result<Self, String>> {
        match resolve_manifest(platform, None) {
            Ok(_) => Self::load(platform, None).map(Ok),
            Err(missing) => Ok(Err(format!("{missing:#}"))),
        }
    }

    /// Build the app in `input` into `output`.
    pub(crate) fn build(
        &self,
        input: &Path,
        output: &Path,
        environment: &BTreeMap<String, OsString>,
    ) -> Result<()> {
        let (input, output) = (command_path(input), command_path(output));
        let arguments = [OsStr::new("build"), input.as_os_str(), output.as_os_str()];
        self.run(&arguments, environment)
    }

    /// Describe the methods the plugin package at `plugin` exports on the
    /// pack's `platforms`, which its `registration` file lists, into
    /// `output`: `description.json`, and the native files that go beside the
    /// registration file. Returns false when the host lacks the tools
    /// describing needs, which the entrypoint says.
    pub(crate) fn describe(
        &self,
        plugin: &Path,
        registration: &Path,
        output: &Path,
        platforms: &[&str],
    ) -> Result<bool> {
        let (plugin, registration, output) = (
            command_path(plugin),
            command_path(registration),
            command_path(output),
        );
        let mut arguments = vec![
            OsStr::new("describe"),
            plugin.as_os_str(),
            registration.as_os_str(),
            output.as_os_str(),
        ];
        arguments.extend(platforms.iter().map(OsStr::new));
        let status = self.status(&arguments, &BTreeMap::new())?;
        // EX_UNAVAILABLE, from sysexits.h.
        if status.code() == Some(69) {
            return Ok(false);
        }
        if !status.success() {
            bail!("platform-pack describe entrypoint failed with status {status}");
        }
        Ok(true)
    }

    /// Run the entrypoint from the pack root with `arguments`.
    pub(crate) fn run(
        &self,
        arguments: &[&OsStr],
        environment: &BTreeMap<String, OsString>,
    ) -> Result<()> {
        let status = self.status(arguments, environment)?;
        if status.success() {
            Ok(())
        } else {
            bail!("platform-pack build entrypoint failed with status {status}")
        }
    }

    fn status(
        &self,
        arguments: &[&OsStr],
        environment: &BTreeMap<String, OsString>,
    ) -> Result<ExitStatus> {
        let entrypoint = self.root.join(self.manifest.target.build_entrypoint_path());
        if !entrypoint.is_file() {
            bail!(
                "platform pack is missing its build entrypoint: {}",
                entrypoint.display()
            );
        }
        script_command(&command_path(&entrypoint))
            .args(arguments)
            .envs(environment)
            .current_dir(command_path(&self.root))
            .status()
            .with_context(|| format!("failed to run {}", entrypoint.display()))
    }
}

fn resolve_manifest(platform: Platform, explicit_dir: Option<&Path>) -> Result<PathBuf> {
    if let Some(directory) = explicit_dir {
        if directory.is_file() {
            bail!(
                "--platform-pack must point to a platform-pack directory, not a manifest file: {}",
                directory.display()
            );
        }
        if !directory.is_dir() {
            bail!("platform-pack directory not found: {}", directory.display());
        }
        let manifest = directory.join(MANIFEST_FILE);
        if manifest.is_file() {
            return Ok(manifest);
        }
        bail!("platform-pack manifest not found: {}", manifest.display());
    }

    let target = platform.default_target().map_err(anyhow::Error::from)?;
    if let Some(roots) = env::var_os(PLATFORM_PACK_PATH_ENV).filter(|roots| !roots.is_empty()) {
        return env::split_paths(&roots)
            .find_map(|root| manifest_in(&root, target))
            .with_context(|| {
                format!(
                    "{PLATFORM_PACK_PATH_ENV} does not contain a platform pack for {target}; npm installs @tokamakdev/platform-{target} with @tokamakdev/tok on hosts that can build it"
                )
            });
    }

    if let Some(manifest) = bundled_manifest(target).or_else(|| installed_manifest(target)) {
        return Ok(manifest);
    }

    bail!(
        "no platform pack found for {target}; install @tokamakdev/tok with npm, run the tokamak installer, pass --platform-pack, or build one with `cargo run -p xtask -- platform-pack --target {target}`"
    )
}

fn manifest_in(root: &Path, target: Target) -> Option<PathBuf> {
    let manifest = root.join(target.to_string()).join(MANIFEST_FILE);
    manifest.is_file().then_some(manifest)
}

/// The manifest under the installer's per-user data directory.
fn installed_manifest(target: Target) -> Option<PathBuf> {
    let root = env::home_dir()?.join(".local/share/tokamak/platform-packs");
    manifest_in(&root, target)
}

fn bundled_manifest(target: Target) -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let exe_dir = exe.parent()?;
    [
        exe_dir.join("platform-packs"),
        exe_dir.join("../share/tokamak/platform-packs"),
        exe_dir.join("../Resources/platform-packs"),
    ]
    .into_iter()
    .find_map(|root| manifest_in(&root, target))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::resolve_manifest;
    use tokamak_cli::{MANIFEST_FILE, Platform};

    /// A platform pack directory holding a manifest.
    fn pack_directory()
    -> Result<(tempfile::TempDir, std::path::PathBuf), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let manifest = directory.path().join(MANIFEST_FILE);
        fs::write(&manifest, "manifest")?;
        Ok((directory, manifest))
    }

    #[test]
    fn resolves_an_explicit_platform_pack_directory() -> Result<(), Box<dyn std::error::Error>> {
        let (directory, manifest) = pack_directory()?;

        assert_eq!(
            resolve_manifest(Platform::Macos, Some(directory.path()))?,
            manifest
        );
        Ok(())
    }

    #[test]
    fn rejects_an_explicit_manifest_file() -> Result<(), Box<dyn std::error::Error>> {
        let (_directory, manifest) = pack_directory()?;

        let Err(error) = resolve_manifest(Platform::Macos, Some(&manifest)) else {
            return Err("a manifest file was accepted as a platform pack".into());
        };
        assert!(
            error
                .to_string()
                .contains("must point to a platform-pack directory")
        );
        Ok(())
    }
}
