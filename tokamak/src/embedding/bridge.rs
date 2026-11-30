//! What the Apple and Android bridges share when starting a runtime: both
//! receive every value as text.

use std::path::PathBuf;
use std::sync::Arc;

use crate::package::format::PackageLayout;
use crate::{Config, DevProxyConfig, DevelopmentConfig, Event, PluginHandler, Runtime};

/// What the shell gives a runtime it starts.
pub(crate) struct Shell<P> {
    /// The plugins the Worker calls.
    pub(crate) plugins: P,
    /// Logs the runtime's events.
    pub(crate) report: fn(&Event),
}

/// Starts a runtime serving the app packaged in the first of the four
/// directories with `start`, which is given the runtime's configuration and
/// the shell's event log.
pub(crate) fn start(
    [packaged_dir, state_dir, storage_dir, excluded_storage_dir]: [&str; 4],
    host: &str,
    shell: Shell<impl PluginHandler + 'static>,
    start: impl FnOnce(Config, fn(&Event)) -> crate::Result<Runtime>,
) -> Result<Runtime, String> {
    let config = Config {
        app: PackageLayout::new(packaged_dir),
        state_dir: PathBuf::from(state_dir),
        storage_dir: PathBuf::from(storage_dir),
        excluded_storage_dir: PathBuf::from(excluded_storage_dir),
        host: host.to_owned(),
        plugins: Some(Arc::new(shell.plugins)),
    };
    start(config, shell.report).map_err(|error| error.to_string())
}

/// Starts a runtime forwarding requests to the development server at
/// `endpoint`.
pub(crate) fn start_development(
    state_dir: &str,
    host: &str,
    endpoint: &str,
    session_token: &str,
    shell: Shell<impl PluginHandler + 'static>,
) -> Result<Runtime, String> {
    let config = DevelopmentConfig {
        state_dir: PathBuf::from(state_dir),
        host: host.to_owned(),
        proxy: DevProxyConfig {
            endpoint: endpoint.to_owned(),
            session_token: session_token.to_owned(),
        },
        plugins: Some(Arc::new(shell.plugins)),
    };
    let report = shell.report;
    Runtime::start_development(config, move |event| report(&event))
        .map_err(|error| error.to_string())
}
