#![deny(missing_docs)]

//! The tokamak runtime.
//!
//! A per-platform shell owns the application and drives this library: it
//! starts a [`Runtime`] for a packaged app, answers platform TLS challenges
//! with [`Certificates`], and reports runtime events.

// `tokamak-macros` names this crate's items by `::tokamak` paths, which then
// resolve here as they do in crates that depend on it.
extern crate self as tokamak;

pub mod native_protocol;
mod package;
pub mod typescript_types;
mod worker;

#[cfg(feature = "native")]
mod compression;
#[cfg(feature = "native")]
mod crypto;
#[cfg(feature = "native")]
mod development;
#[cfg(feature = "native")]
mod embedding;
#[cfg(feature = "native")]
mod fs;
#[cfg(feature = "native")]
mod gateway;
#[cfg(feature = "native")]
mod globals;
#[cfg(feature = "native")]
mod host_module;
#[cfg(feature = "native")]
mod intl;
#[cfg(feature = "native")]
mod js_interop;
#[cfg(feature = "native")]
mod network;
#[cfg(feature = "native")]
mod plugins;
#[cfg(feature = "native")]
mod request_model;
#[cfg(feature = "native")]
mod services;
#[cfg(feature = "native")]
mod shell_interface;
#[cfg(feature = "native")]
mod storage;
#[cfg(feature = "native")]
mod sync;
#[cfg(feature = "native")]
mod tls;

#[cfg(feature = "native")]
pub use embedding::error::{Error, Result};
#[cfg(feature = "native")]
pub use embedding::server::{Config, DevelopmentConfig, Runtime};
#[cfg(feature = "native")]
pub use shell_interface::challenge::{Challenge, Decision};
#[cfg(feature = "native")]
pub use shell_interface::config::DevProxyConfig;
#[cfg(feature = "native")]
pub use shell_interface::event::Event;
#[cfg(feature = "native")]
pub use shell_interface::plugin_handler::{PluginHandler, PluginReply};
#[cfg(feature = "native")]
pub use tls::certificates::{Certificates, Error as CertificateError};

pub use package::entry_points;
pub use package::files::{
    Error as BundleError, has_handler, read_asset_manifest, read_worker_manifest,
    read_worker_module, write_asset_manifest, write_worker, write_worker_environment,
};
pub use package::format::{
    AssetManifest, Backup, HtmlHandling, ModuleType, NotFoundHandling, PackageLayout,
    ServiceBinding, StorageBinding, WorkerEnvironment, WorkerManifest, store_id_problem,
};
pub use worker::quickjs::Error as QuickJsError;
pub use worker::quickjs::compile_module;

/// Return the URL a shell's `WebView` loads.
#[must_use]
pub fn frontend_url(host: &str) -> String {
    format!("https://{host}/")
}

#[cfg(test)]
#[test]
fn frontend_url_uses_the_stable_host() {
    assert_eq!(
        frontend_url("app.tokamak.local"),
        "https://app.tokamak.local/"
    );
}
