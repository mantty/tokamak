//! Tests that connect to a runtime's gateway as the `WebView` does.
#![cfg(feature = "native")]

mod common;
mod dev_proxy;
#[cfg(target_os = "macos")]
mod packaged_worker;
