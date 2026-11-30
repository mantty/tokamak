//! Building the development app for one device.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::platform_input::{
    App, BuildMetadata, output_path, plugin_output, prepare_platform_input, resolve_app, sources,
    write_build_metadata,
};
use crate::plugins::{discovery, lock};
use crate::project::requests::{DevelopmentRequest, DevelopmentSummary};
use crate::settings::resolution;

pub(crate) fn run_development(request: &DevelopmentRequest<'_>) -> Result<DevelopmentSummary> {
    let current_dir = env::current_dir()?;
    let sources = sources(request.options, request.tokamak, &current_dir);
    let build_dir = request.project.join("build");
    let (platform_settings, generated, app) = resolve(request, &sources, &build_dir)?;
    let input = stage(request, &sources, &app, &generated, &build_dir)?;
    let bundle_dir = output_path(&build_dir, request.platform, &app.slug);
    build_shell(request, &input, &bundle_dir, &platform_settings)?;
    Ok(DevelopmentSummary {
        bundle_dir,
        app_slug: app.slug,
        identifier: app.identifier,
    })
}

/// What `request` builds: the pack's settings, the keys plugins' build
/// scripts add under `build_dir`, and the app.
fn resolve(
    request: &DevelopmentRequest<'_>,
    sources: &resolution::Sources<'_>,
    build_dir: &Path,
) -> Result<(resolution::PlatformSettings, discovery::Generated, App)> {
    let platform = request.platform;
    let platform_settings = resolution::resolve(sources, platform, &request.pack.manifest)?;
    let plugins = &request.options.plugins;
    let plugin_settings = resolution::resolve_plugins(sources, platform, plugins)?;
    let output = plugin_output(build_dir, platform);
    let generated = discovery::generate(plugins, platform, &plugin_settings, &output)?;
    let app = resolve_app(&platform_settings, request.worker_name, platform)?;
    Ok((platform_settings, generated, app))
}

/// The input directory under `build_dir` that the pack builds `app` from,
/// with the plugins' files, the development marker and the metadata.
fn stage(
    request: &DevelopmentRequest<'_>,
    sources: &resolution::Sources<'_>,
    app: &App,
    generated: &discovery::Generated,
    build_dir: &Path,
) -> Result<PathBuf> {
    let manifest = &request.pack.manifest;
    let version = resolution::version(sources)?;
    let input = prepare_platform_input(build_dir, request.platform)?;
    let plugins = &request.options.plugins;
    discovery::stage(plugins, manifest, generated, &input.join("plugins"))
        .context("stage native plugin inputs")?;
    fs::write(input.join("app/.tokamak-development"), b"")?;
    write_build_metadata(
        &input,
        request.project,
        &BuildMetadata {
            app,
            manifest,
            version: version.as_deref(),
            development: Some(&request.connection),
            exported_symbols: &[tokamak::entry_points::DEVELOPMENT_ENTRY_POINT],
        },
    )
    .context("write development metadata")?;
    Ok(input)
}

/// Builds the development shell from `input` into `bundle_dir` with the
/// request's pack.
fn build_shell(
    request: &DevelopmentRequest<'_>,
    input: &Path,
    bundle_dir: &Path,
    platform_settings: &resolution::PlatformSettings,
) -> Result<()> {
    let family = request.platform.family();
    lock::stage(request.project, family, input, false)?;
    request
        .pack
        .build(input, bundle_dir, &platform_settings.pack_environment)
        .with_context(|| {
            format!(
                "build {} development shell using platform-pack entrypoint",
                request.platform.display_name()
            )
        })?;
    lock::keep(request.project, family, input)
}
