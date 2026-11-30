//! One app's runtime, as a shell drives it: its start sequence, and what a shell
//! asks of it while it runs.

#[cfg(target_os = "android")]
mod android_jni;
#[cfg(target_vendor = "apple")]
mod apple_ffi;
pub(crate) mod assembly;
#[cfg(any(target_os = "android", target_vendor = "apple"))]
mod bridge;
pub(crate) mod error;
#[cfg(test)]
mod runtime_contract_tests;
pub(crate) mod server;
#[cfg(test)]
pub(crate) mod tests;
