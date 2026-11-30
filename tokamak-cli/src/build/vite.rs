//! The tokamak Vite plugin as `tok` runs it: `tok` activates it in the
//! project's build or development command and reads what it reports.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokamak_macros::JsType;

use super::project;
use crate::host::paths;
use crate::project::tokamak_config::{self, TokamakConfig};
use tokamak_cli::Platform;

/// How a missing report is fixed.
pub(crate) const PLUGIN_HINT: &str =
    "the Vite config must include tokamak() from @tokamakdev/tok/vite next to cloudflare()";

/// The plugin's output directory, and tok's build directory, which holds it.
pub(crate) struct VitePlugin {
    output: PathBuf,
    build_dir: PathBuf,
}

/// The plugin's `config.json`: the Vite root and the plugin's options.
#[derive(Deserialize, PartialEq, JsType)]
pub(crate) struct ConfigReport {
    root: PathBuf,
    config: serde_json::Value,
}

impl ConfigReport {
    /// The app's configuration.
    pub(crate) fn parse(&self) -> Result<TokamakConfig> {
        tokamak_config::parse_config(&self.root, &self.config)
    }
}

/// The plugin's `server.json`: the development server, its Worker and the
/// plugin's dev socket, or why the plugin cannot report the server.
#[derive(Deserialize, JsType)]
#[serde(untagged)]
pub(crate) enum ServerFile {
    Failed { error: String },
    Reported(ServerReport),
}

/// The development server, its Worker, and the plugin's dev socket.
#[derive(Deserialize, PartialEq, JsType)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServerReport {
    pub(crate) url: String,
    /// The PEM of the end-entity certificate of each chain an HTTPS server
    /// serves; empty when the plugin found none.
    #[serde(default)]
    pub(crate) certificates: String,
    /// The Worker's name without an environment's suffix; empty when the
    /// Wrangler configuration names none.
    #[serde(default)]
    pub(crate) worker_name: String,
    /// The loopback port of the plugin's dev socket, which takes the app's
    /// events.
    pub(crate) socket_port: u16,
}

impl VitePlugin {
    /// The plugin writing to `output` in tok's `build_dir`, which the
    /// project's commands read in Node's form.
    pub(crate) fn new(build_dir: &Path, output: &Path) -> Self {
        Self {
            output: paths::command_path(output),
            build_dir: paths::command_path(build_dir),
        }
    }

    /// Builds `project` with `command`, or else its default build, reporting
    /// into this plugin's directory, which is emptied first.
    pub(crate) fn build(&self, project: &Path, command: Option<&str>) -> Result<()> {
        self.clear()?;
        project::build(project, command, self.environment())
    }

    /// Remove what an earlier run reported.
    pub(crate) fn clear(&self) -> Result<()> {
        paths::reset_path(&self.output)
    }

    /// The environment variables that activate the plugin: its output, and
    /// tok's build directory, which the development server leaves unwatched.
    pub(crate) fn environment(&self) -> [(&'static str, &OsStr); 2] {
        [
            ("TOKAMAK_VITE_OUTPUT", self.output.as_os_str()),
            ("TOKAMAK_BUILD_DIR", self.build_dir.as_os_str()),
        ]
    }

    /// The environment variables that activate the plugin in a development
    /// server for a device on `platform`, whose dev socket takes connections
    /// carrying `session_token`.
    pub(crate) fn development_environment<'a>(
        &'a self,
        session_token: &'a str,
        platform: Platform,
    ) -> [(&'static str, &'a OsStr); 4] {
        let [output, build_dir] = self.environment();
        [
            output,
            build_dir,
            ("TOKAMAK_SESSION_TOKEN", OsStr::new(session_token)),
            ("TOKAMAK_PLATFORM", OsStr::new(platform.namespace())),
        ]
    }

    /// The app's configuration as `command`, which ran the plugin, reported it.
    pub(crate) fn config(&self, command: &str) -> Result<ConfigReport> {
        self.report("config.json")?.with_context(|| {
            format!("{command} did not report its tokamak configuration; {PLUGIN_HINT}")
        })
    }

    /// The handlers the Tokamak worker's class defines, as `command`, which
    /// ran the plugin, reported them.
    pub(crate) fn handlers(&self, command: &str) -> Result<BTreeSet<String>> {
        self.report("worker/handlers.json")?.with_context(|| {
            format!("{command} did not report the Tokamak worker's handlers; {PLUGIN_HINT}")
        })
    }

    /// The development server, once the plugin has reported it.
    pub(crate) fn server(&self) -> Result<Option<ServerReport>> {
        Ok(match self.report("server.json")? {
            None => None,
            Some(ServerFile::Reported(report)) => Some(report),
            Some(ServerFile::Failed { error }) => bail!("{error}"),
        })
    }

    fn report<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let path = self.output.join(name);
        if !path.is_file() {
            return Ok(None);
        }
        serde_json::from_slice(&fs::read(&path)?)
            .map(Some)
            .with_context(|| format!("read the tokamak Vite plugin's {}", path.display()))
    }
}
