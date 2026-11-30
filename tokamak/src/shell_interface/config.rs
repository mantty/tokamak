//! What a shell starts a runtime with: what it serves, where it keeps
//! generated state, and in development the server it forwards to.

use std::path::PathBuf;
use std::sync::Arc;

use super::plugin_handler::PluginHandler;
use crate::package::format::PackageLayout;

/// What a runtime serves and where it keeps generated state.
#[derive(Clone, Debug)]
pub struct Config {
    /// Packaged application contents.
    pub app: PackageLayout,
    /// Writable per-app directory holding generated certificates.
    pub state_dir: PathBuf,
    /// Writable per-app directory holding the stores behind storage bindings
    /// that device backups include.
    pub storage_dir: PathBuf,
    /// Writable per-app directory holding the stores that device backups
    /// leave out.
    pub excluded_storage_dir: PathBuf,
    /// Stable HTTPS host the shell's `WebView` loads.
    pub host: String,
    /// The shell's plugins, which the Worker calls; without them, the Worker's
    /// plugin calls fail with `NotSupportedError`.
    pub plugins: Option<Arc<dyn PluginHandler>>,
}

/// Configuration for a runtime that forwards requests to a host development server.
#[derive(Clone, Debug)]
pub struct DevelopmentConfig {
    /// Writable per-app directory holding generated certificates.
    pub state_dir: PathBuf,
    /// Stable HTTPS host the shell's `WebView` loads.
    pub host: String,
    /// Host development-server connection.
    pub proxy: DevProxyConfig,
    /// The shell's plugins, which the development Worker calls.
    pub plugins: Option<Arc<dyn PluginHandler>>,
}

/// Host development-server connection settings.
#[derive(Clone, Debug)]
pub struct DevProxyConfig {
    /// HTTP or HTTPS endpoint exposed by the host development supervisor.
    pub endpoint: String,
    /// Credential identifying the current development session.
    pub session_token: String,
}
