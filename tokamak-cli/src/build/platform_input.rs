//! The input a platform pack builds an app from: the app's name and
//! identifier, the input directory, and the metadata the pack reads.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use tokamak_cli::{Platform, PlatformPackManifest};

use crate::host::paths;
use crate::project::requests::{DevelopmentConnection, ProjectRequest};
use crate::project::tokamak_config::{TokamakConfig, app_name_problem, slug};
use crate::settings::resolution;

/// Where `request`'s settings come from, with the `tokamak()` options.
pub(crate) fn sources<'a>(
    request: &'a ProjectRequest,
    tokamak: &'a TokamakConfig,
    current_dir: &'a Path,
) -> resolution::Sources<'a> {
    resolution::Sources::new(
        &request.top,
        &request.namespaced_options,
        Some(tokamak),
        current_dir,
    )
}

/// The app on one platform: its display name, the name's slug, and its
/// application identifier.
pub(crate) struct App {
    pub(crate) name: String,
    pub(crate) slug: String,
    pub(crate) identifier: String,
}

pub(crate) struct BuildMetadata<'a> {
    pub(crate) app: &'a App,
    pub(crate) manifest: &'a PlatformPackManifest,
    pub(crate) version: Option<&'a str>,
    /// The session a development app connects to.
    pub(crate) development: Option<&'a DevelopmentConnection<'a>>,
    /// The entry points of the optional runtime parts the app links, which
    /// its executable exports.
    pub(crate) exported_symbols: &'a [&'a str],
}

/// Where plugins' build scripts write the files they generate for `platform`.
pub(crate) fn plugin_output(build_dir: &Path, platform: Platform) -> PathBuf {
    build_dir
        .join(".tokamak")
        .join("plugins")
        .join(platform.directory_name())
}

/// The app on `platform`, named by `settings` or else by the Worker name,
/// which must then be its own slug.
pub(crate) fn resolve_app(
    settings: &resolution::PlatformSettings,
    worker_name: &str,
    platform: Platform,
) -> Result<App> {
    let (name, app_slug) = match settings.name.as_deref() {
        Some(name) => (name.to_owned(), slug(name)),
        None if slug(worker_name) == worker_name && app_name_problem(worker_name).is_none() => {
            (worker_name.to_owned(), worker_name.to_owned())
        }
        None => bail!(
            "{} has no name, and the Worker name {worker_name:?} is not a valid app name \
             (lowercase letters and digits joined by single hyphens, at most 63 characters); \
             set --name, TOKAMAK_NAME, or `name` in the tokamak() options",
            platform.display_name()
        ),
    };
    let identifier = resolve_identifier(settings.identifier.clone(), &app_slug, platform)?;
    Ok(App {
        name,
        slug: app_slug,
        identifier,
    })
}

fn resolve_identifier(
    identifier: Option<String>,
    app_slug: &str,
    platform: Platform,
) -> Result<String> {
    let identifier = identifier.unwrap_or_else(|| default_identifier(app_slug, platform));
    validate_platform_identifier(platform, identifier)
}

fn default_identifier(app_slug: &str, platform: Platform) -> String {
    if platform == Platform::Android {
        let mut name = app_slug.replace('-', "_");
        if name
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_digit())
        {
            name.insert_str(0, "app_");
        }
        format!("com.tokamak.{name}")
    } else {
        format!("com.tokamak.{app_slug}")
    }
}

fn validate_platform_identifier(platform: Platform, identifier: String) -> Result<String> {
    let valid = match platform {
        Platform::Android => {
            let parts = identifier.split('.').collect::<Vec<_>>();
            parts.len() >= 2
                && parts.iter().all(|part| {
                    part.chars()
                        .next()
                        .is_some_and(|character| character.is_ascii_alphabetic())
                        && part
                            .chars()
                            .all(|character| character.is_ascii_alphanumeric() || character == '_')
                })
        }
        Platform::Ios | Platform::IosSimulator | Platform::Macos => {
            !identifier.starts_with('.')
                && !identifier.ends_with('.')
                && !identifier.contains("..")
                && identifier
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || ".-".contains(character))
        }
        Platform::Windows => {
            !identifier.is_empty()
                && identifier
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || ".-_".contains(character))
        }
    };
    if valid {
        Ok(identifier)
    } else {
        bail!(
            "invalid {} identifier `{identifier}`",
            platform.display_name()
        )
    }
}

pub(crate) fn prepare_platform_input(build_dir: &Path, platform: Platform) -> Result<PathBuf> {
    let staging = build_dir.join(".tokamak").join(platform.directory_name());
    let input = staging.join("input");
    paths::reset_path(&input)
        .with_context(|| format!("reset build input directory: {}", input.display()))?;
    let metadata = input.join("metadata");
    fs::create_dir_all(&metadata)
        .with_context(|| format!("create build input directory: {}", metadata.display()))?;
    fs::create_dir_all(input.join("app"))?;
    Ok(input)
}

pub(crate) fn output_path(build_dir: &Path, platform: Platform, app_slug: &str) -> PathBuf {
    build_dir
        .join(platform.directory_name())
        .join(platform.output_name(app_slug))
}

pub(crate) fn write_build_metadata(
    input: &Path,
    project: &Path,
    metadata: &BuildMetadata<'_>,
) -> Result<()> {
    let app = metadata.app;
    let metadata_dir = input.join("metadata");
    let values = [
        ("app-name", app.name.clone()),
        ("app-slug", app.slug.clone()),
        ("identifier", app.identifier.clone()),
        ("host", format!("{}.tokamak.local", app.slug)),
        (
            "platform",
            metadata.manifest.target.platform().namespace().to_owned(),
        ),
        ("target", metadata.manifest.target.to_string()),
        ("project-dir", project.display().to_string()),
        (
            "exported-symbols",
            metadata
                .exported_symbols
                .iter()
                .flat_map(|symbol| [*symbol, "\n"])
                .collect(),
        ),
    ];
    for (name, value) in values {
        fs::write(metadata_dir.join(name), value)?;
    }
    let development = metadata.development;
    let optional_values = [
        ("version", metadata.version),
        (
            "dev-endpoint",
            development.map(|development| development.endpoint.as_str()),
        ),
        (
            "dev-session-token",
            development.map(|development| development.session_token),
        ),
        (
            "device-id",
            development.map(|development| development.device_id),
        ),
    ];
    for (name, value) in optional_values
        .into_iter()
        .filter_map(|(name, value)| value.map(|value| (name, value)))
    {
        fs::write(metadata_dir.join(name), value)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{resolve_app, resolve_identifier};
    use crate::settings::resolution::PlatformSettings;

    use tokamak_cli::Platform;

    #[test]
    fn resolves_names_with_the_worker_name_as_fallback() -> Result<(), Box<dyn std::error::Error>> {
        let named = |name: Option<&str>| PlatformSettings {
            name: name.map(str::to_owned),
            identifier: None,
            pack_environment: BTreeMap::new(),
        };
        let app = resolve_app(&named(Some("Myapp Pro")), "worker_name", Platform::Macos)?;
        assert_eq!(
            (
                app.name.as_str(),
                app.slug.as_str(),
                app.identifier.as_str()
            ),
            ("Myapp Pro", "myapp-pro", "com.tokamak.myapp-pro")
        );
        let app = resolve_app(&named(None), "worker-name", Platform::Macos)?;
        assert_eq!(
            (app.name.as_str(), app.slug.as_str()),
            ("worker-name", "worker-name")
        );
        for worker_name in [
            "",
            "worker_name",
            "Upper",
            "-leading",
            "trailing-",
            "double--hyphen",
            &"a".repeat(64),
        ] {
            assert!(
                resolve_app(&named(None), worker_name, Platform::Macos).is_err(),
                "accepted {worker_name}"
            );
        }
        Ok(())
    }

    #[test]
    fn resolves_identifiers_with_platform_defaults() {
        for (identifier, platform, expected) in [
            (
                Some("com.example.ios"),
                Platform::Ios,
                Some("com.example.ios"),
            ),
            (None, Platform::Android, Some("com.tokamak.demo_app")),
            (None, Platform::Ios, Some("com.tokamak.demo-app")),
            (Some("com..app"), Platform::Ios, None),
        ] {
            assert_eq!(
                resolve_identifier(identifier.map(str::to_owned), "demo-app", platform)
                    .ok()
                    .as_deref(),
                expected,
                "{identifier:?} on {platform:?}"
            );
        }
    }
}
