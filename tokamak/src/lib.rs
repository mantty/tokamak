#![deny(missing_docs)]

//! The tokamak runtime.
//!
//! A per-platform shell owns the application and drives this library: it
//! starts a [`Runtime`] for a packaged app, answers platform TLS challenges
//! with [`Certificates`], and reports runtime events.

// `tokamak-macros` names this crate's items by `::tokamak` paths, which then
// resolve here as they do in crates that depend on it.
extern crate self as tokamak;

#[cfg(all(feature = "native", target_os = "android"))]
mod android_jni;
#[cfg(all(feature = "native", target_vendor = "apple"))]
mod apple_ffi;
#[cfg(feature = "native")]
mod assets;
#[cfg(all(
    feature = "native",
    any(target_os = "android", target_vendor = "apple")
))]
mod bridge;
#[cfg(feature = "native")]
mod cache;
#[cfg(feature = "native")]
mod cancellation;
#[cfg(feature = "native")]
mod cert_validation;
#[cfg(feature = "native")]
mod certificates;
#[cfg(feature = "native")]
mod challenge;
mod compiler;
#[cfg(feature = "native")]
mod config;
#[cfg(feature = "native")]
mod dev_proxy;
#[cfg(feature = "native")]
mod dev_socket;
#[cfg(feature = "native")]
mod dispatcher;
pub mod entry_points;
#[cfg(feature = "native")]
mod error;
#[cfg(feature = "native")]
mod errors;
#[cfg(feature = "native")]
mod event;
#[cfg(feature = "native")]
mod event_loop;
#[cfg(feature = "native")]
mod fs;
#[cfg(feature = "native")]
mod gateway;
#[cfg(feature = "native")]
mod globals;
#[cfg(feature = "native")]
mod http_client;
#[cfg(feature = "native")]
mod lifecycle_events;
#[cfg(feature = "native")]
mod linked;
#[cfg(feature = "native")]
mod modules;
pub mod native_protocol;
#[cfg(feature = "native")]
mod network;
mod package;
mod packaging;
#[cfg(feature = "native")]
mod plugin_calls;
#[cfg(feature = "native")]
mod plugin_handler;
mod quickjs;
#[cfg(feature = "native")]
mod requests;
#[cfg(all(test, feature = "native"))]
mod runtime_contract_tests;
#[cfg(feature = "native")]
mod runtime_modules;
#[cfg(feature = "native")]
mod server;
#[cfg(feature = "native")]
mod services;
#[cfg(feature = "native")]
mod startup;
#[cfg(feature = "native")]
mod storage;
#[cfg(feature = "native")]
mod storage_part;
#[cfg(feature = "native")]
mod sync;
#[cfg(feature = "native")]
mod tasks;
#[cfg(all(test, feature = "native"))]
mod tests;
#[cfg(feature = "native")]
mod typed;
#[cfg(feature = "native")]
pub use config::DevProxyConfig;
#[cfg(feature = "native")]
pub use server::{Config, DevelopmentConfig, Runtime};
#[cfg(feature = "native")]
mod readiness;
#[cfg(feature = "native")]
mod tls;
#[cfg(feature = "native")]
mod transport;
pub mod typescript;
#[cfg(feature = "native")]
mod websocket_frames;
#[cfg(feature = "native")]
mod worker_bundle;

#[cfg(feature = "native")]
pub use certificates::{Certificates, Error as CertificateError};
#[cfg(feature = "native")]
pub use challenge::{Challenge, Decision};
#[cfg(feature = "native")]
pub use error::{Error, Result};
#[cfg(feature = "native")]
pub use event::Event;
pub use package::{
    AssetManifest, Backup, HtmlHandling, ModuleType, NotFoundHandling, PackageLayout,
    ServiceBinding, StorageBinding, WorkerEnvironment, WorkerManifest, store_id_problem,
};
pub use packaging::{
    Error as BundleError, has_handler, read_asset_manifest, read_worker_manifest,
    read_worker_module, write_asset_manifest, write_worker, write_worker_environment,
};
#[cfg(feature = "native")]
pub use plugin_handler::{PluginHandler, PluginReply};
pub use quickjs::Error as QuickJsError;
pub use quickjs::compile_module;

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
