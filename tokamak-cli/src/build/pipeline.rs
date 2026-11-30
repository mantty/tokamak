use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use tokamak_cli::Platform;

use super::platform_input::{
    App, BuildMetadata, output_path, plugin_output, prepare_platform_input, resolve_app, sources,
    write_build_metadata,
};
use super::vite::VitePlugin;
use super::worker_graph::{CompiledWorker, exported_symbols, load_graph};
use crate::platform_packs::packs::PlatformPack;
use crate::plugins::{discovery, lock};
use crate::project::requests::{BuildRequest, BuildSummary};
use crate::settings::resolution;

struct BuildContext<'a> {
    /// The canonical project directory.
    project: &'a Path,
    build_dir: &'a Path,
    workers: &'a [CompiledWorker<'a>],
    plugins: &'a [discovery::Plugin],
    version: &'a str,
    update_lock: bool,
}

/// A platform whose pack is loaded and whose settings are resolved.
struct PlatformBuild {
    platform: Platform,
    pack: PlatformPack,
    settings: resolution::PlatformSettings,
    /// The keys plugins' build scripts added for the platform.
    generated: discovery::Generated,
    app: App,
}

pub(crate) fn run(request: &BuildRequest) -> Result<Vec<BuildSummary>> {
    validate_request(request)?;
    let (project, build_dir) = directories(request)?;
    let packs = load_packs(request)?;
    let current_dir = env::current_dir()?;
    let plugin = VitePlugin::new(&build_dir, &build_dir.join(".tokamak").join("vite"));
    let options = &request.project;
    let plugins = &options.plugins;
    for (platform, pack) in request.platforms.iter().zip(&packs) {
        resolution::check(
            &options.top,
            &options.namespaced_options,
            *platform,
            &pack.manifest,
            plugins,
        )?;
    }
    build_project(request, &plugin, &project)?;
    let tokamak = plugin.config("the build")?.parse()?;
    let sources = sources(options, &tokamak, &current_dir);
    let version = required_version(&sources)?;
    let graph = load_graph(&project, &tokamak.bindings)?;
    let builds = request
        .platforms
        .iter()
        .zip(packs)
        .map(|(platform, pack)| {
            let settings = resolution::resolve(&sources, *platform, &pack.manifest)?;
            let plugin_settings = resolution::resolve_plugins(&sources, *platform, plugins)?;
            let generated = discovery::generate(
                plugins,
                *platform,
                &plugin_settings,
                &plugin_output(&build_dir, *platform),
            )?;
            discovery::check(plugins, &pack.manifest, &generated)?;
            Ok(PlatformBuild {
                platform: *platform,
                app: resolve_app(&settings, graph.name(), *platform)?,
                settings,
                generated,
                pack,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let cache = build_dir.join(".tokamak").join("worker");
    let workers = graph.compile(&cache, &tokamak.bindings, || plugin.handlers("the build"))?;
    let context = BuildContext {
        project: &project,
        build_dir: &build_dir,
        workers: &workers,
        plugins,
        version: &version,
        update_lock: request.update_lock,
    };

    builds
        .iter()
        .map(|build| build_platform(build, &context))
        .collect()
}

/// The canonical project directory and build directory of `request`, which
/// creates the build directory.
fn directories(request: &BuildRequest) -> Result<(PathBuf, PathBuf)> {
    let project = fs::canonicalize(&request.project.project_dir)?;
    let build_dir = project.join(request.build_dir.as_deref().unwrap_or(Path::new("build")));
    fs::create_dir_all(&build_dir)?;
    Ok((project, fs::canonicalize(build_dir)?))
}

/// The platform pack of each platform `request` builds.
fn load_packs(request: &BuildRequest) -> Result<Vec<PlatformPack>> {
    let directory = request.project.platform_pack_dir.as_deref();
    let packs = request
        .platforms
        .iter()
        .map(|platform| PlatformPack::load(*platform, directory));
    packs.collect()
}

/// Builds `project` with `request`'s command, or else `TOKAMAK_BUILD`'s,
/// unless the request skips the build.
fn build_project(request: &BuildRequest, plugin: &VitePlugin, project: &Path) -> Result<()> {
    if request.skip_project_build {
        return Ok(());
    }
    let command = match request.build_command.clone() {
        Some(command) => Some(command),
        None => resolution::process_environment("TOKAMAK_BUILD")?,
    };
    plugin.build(project, command.as_deref())
}

fn validate_request(request: &BuildRequest) -> Result<()> {
    if request.platforms.is_empty() {
        bail!("at least one build platform is required");
    }
    let project = &request.project;
    if !project.project_dir.is_dir() {
        bail!(
            "project directory does not exist: {}",
            project.project_dir.display()
        );
    }
    if project.platform_pack_dir.is_some() && request.platforms.len() > 1 {
        bail!("--platform-pack can only be used with a single platform");
    }
    Ok(())
}

fn build_platform(build: &PlatformBuild, context: &BuildContext<'_>) -> Result<BuildSummary> {
    let platform = build.platform;
    let input = stage_platform(build, context)?;
    let output = output_path(context.build_dir, platform, &build.app.slug);
    lock::stage(
        context.project,
        platform.family(),
        &input,
        context.update_lock,
    )?;
    let environment = &build.settings.pack_environment;
    build
        .pack
        .build(&input, &output, environment)
        .with_context(|| {
            format!(
                "build {} using platform-pack entrypoint",
                platform.display_name()
            )
        })?;
    lock::keep(context.project, platform.family(), &input)?;
    Ok(BuildSummary {
        platform,
        bundle_dir: output,
    })
}

/// The input directory the pack builds `build` from, with the app's
/// Workers, its plugins' files and the metadata.
fn stage_platform(build: &PlatformBuild, context: &BuildContext<'_>) -> Result<PathBuf> {
    let manifest = &build.pack.manifest;
    let input = prepare_platform_input(context.build_dir, build.platform)?;
    for worker in context.workers {
        worker
            .package(&input.join("app"))
            .context("prepare the tokamak application package")?;
    }
    discovery::stage(
        context.plugins,
        manifest,
        &build.generated,
        &input.join("plugins"),
    )
    .context("stage native plugin inputs")?;
    write_build_metadata(
        &input,
        context.project,
        &BuildMetadata {
            app: &build.app,
            manifest,
            version: Some(context.version),
            development: None,
            exported_symbols: exported_symbols(context.workers.iter().map(|worker| worker.config)),
        },
    )
    .context("write platform build metadata")?;
    Ok(input)
}

fn required_version(sources: &resolution::Sources<'_>) -> Result<String> {
    resolution::version(sources)?.ok_or_else(|| {
        anyhow::anyhow!(
            "tokamak version is required for `tok build`; set --version, TOKAMAK_VERSION, or `version` in the tokamak() options"
        )
    })
}
