//! What tok's commands are asked to do, and what they report.

use std::ffi::OsString;
use std::fmt::{self, Display, Formatter};
use std::path::{Path, PathBuf};

use tokamak_cli::Platform;

use super::tokamak_config::TokamakConfig;
use crate::host::paths::command_path;
use crate::platform_packs::packs::PlatformPack;
use crate::plugins::discovery;
use crate::settings::resolution;

/// The project a command works on, and what its settings are resolved from.
pub(crate) struct ProjectRequest {
    pub(crate) project_dir: PathBuf,
    pub(crate) platform_pack_dir: Option<PathBuf>,
    pub(crate) top: resolution::TopOptions,
    pub(crate) namespaced_options: resolution::NamespacedOptions,
    /// The project's plugins.
    pub(crate) plugins: Vec<discovery::Plugin>,
}

/// What `tok build` builds.
pub(crate) struct BuildRequest {
    pub(crate) platforms: Vec<Platform>,
    pub(crate) project: ProjectRequest,
    pub(crate) build_dir: Option<PathBuf>,
    /// The command that builds the project.
    pub(crate) build_command: Option<String>,
    pub(crate) skip_project_build: bool,
    /// Whether to resolve plugins' native dependencies afresh.
    pub(crate) update_lock: bool,
}

pub(crate) struct BuildSummary {
    pub(crate) platform: Platform,
    pub(crate) bundle_dir: PathBuf,
}

/// Says which platform's bundle was built and where it is.
impl Display for BuildSummary {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Built {} bundle: {}",
            self.platform.display_name(),
            command_path(&self.bundle_dir).display()
        )
    }
}

/// The development app to build for one device.
pub(crate) struct DevelopmentRequest<'a> {
    pub(crate) platform: Platform,
    /// The canonical project directory.
    pub(crate) project: &'a Path,
    pub(crate) pack: &'a PlatformPack,
    pub(crate) options: &'a ProjectRequest,
    pub(crate) tokamak: &'a TokamakConfig,
    pub(crate) worker_name: &'a str,
    pub(crate) connection: DevelopmentConnection<'a>,
}

/// How a development app reaches its session.
pub(crate) struct DevelopmentConnection<'a> {
    /// The address of the session's relay, as the device reaches it.
    pub(crate) endpoint: String,
    pub(crate) session_token: &'a str,
    pub(crate) device_id: &'a str,
}

pub(crate) struct DevelopmentSummary {
    pub(crate) bundle_dir: PathBuf,
    pub(crate) app_slug: String,
    pub(crate) identifier: String,
}

/// Development command inputs collected by the CLI.
pub(crate) struct DevSessionRequest {
    pub(crate) device_id: String,
    pub(crate) project: ProjectRequest,
    pub(crate) host_address: Option<String>,
    pub(crate) command: Vec<OsString>,
}
