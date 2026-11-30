//! The assembly of an app's runtime: the APIs its Workers' contexts get, and
//! the functions that start it for a packaged app.

use std::path::Path;

use rquickjs::{Ctx, Module};

use super::error::{Error, Result};
use super::server::Runtime;
use crate::fs;
use crate::host_module::native;
use crate::shell_interface::config::Config;
use crate::shell_interface::event::Event;
use crate::worker::dispatcher::apis::Apis;
use crate::worker::dispatcher::app;
use crate::worker::dispatcher::packaged_app::PackagedApp;

/// The APIs every Worker's context gets.
pub(crate) struct RuntimeApis;

impl Apis for RuntimeApis {
    fn module<'js>(ctx: &Ctx<'js>, name: &str) -> Option<rquickjs::Result<Module<'js>>> {
        fs::module(ctx, name).or_else(|| native::module(ctx, name))
    }

    fn install_files(ctx: &Ctx<'_>, bundle: &Path) -> rquickjs::Result<()> {
        fs::install_files(ctx, bundle)
    }

    fn bundle_file(ctx: &Ctx<'_>, name: &str) -> rquickjs::Result<Vec<u8>> {
        fs::bundle_file(ctx, name)
    }
}

impl Runtime {
    /// Start the gateway and JavaScript runtime for a packaged app, whose
    /// stage is `background` until [`Runtime::deliver_start`].
    ///
    /// Blocks until the gateway is listening. `listener` receives every
    /// [`Event`], including those raised from background threads, so it must
    /// return promptly and must not panic.
    ///
    /// # Errors
    ///
    /// Returns an error when certificates, the packaged bundle, or `QuickJS`
    /// startup fail.
    pub fn start(config: Config, listener: impl Fn(Event) + Send + Sync + 'static) -> Result<Self> {
        Self::start_with(config, listener, |config, plugins| {
            let app = PackagedApp::<RuntimeApis>::load::<Error>(config, plugins)?;
            Ok(app::handler(app)?)
        })
    }
}

/// [`Runtime::start`] with a listener that logs each event through `report`.
#[cfg(any(target_os = "android", target_vendor = "apple"))]
fn start_reporting(config: Config, report: fn(&Event)) -> Result<Runtime> {
    Runtime::start(config, move |event| report(&event))
}

/// The start function the Apple shell calls.
#[cfg(target_vendor = "apple")]
mod apple {
    use std::ffi::{c_char, c_void};

    use super::start_reporting;
    use crate::embedding::apple_ffi::{self, TokamakPluginHandler};

    /// Start a tokamak runtime whose Worker calls `plugins`.
    ///
    /// # Safety
    ///
    /// All string pointers must reference NUL-terminated UTF-8 strings.
    /// `plugins` must stay valid until the runtime stops. `error` must be
    /// writable for `error_len` bytes when non-null.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn tokamak_runtime_start(
        packaged_dir: *const c_char,
        state_dir: *const c_char,
        storage_dir: *const c_char,
        excluded_storage_dir: *const c_char,
        host: *const c_char,
        plugins: TokamakPluginHandler,
        error: *mut c_char,
        error_len: usize,
    ) -> *mut c_void {
        let directories = [packaged_dir, state_dir, storage_dir, excluded_storage_dir];
        let result = unsafe { apple_ffi::start(directories, host, plugins, start_reporting) };
        apple_ffi::into_handle(result, error, error_len)
    }
}

/// The start function the Android shell calls.
#[cfg(target_os = "android")]
mod android {
    use jni::JNIEnv;
    use jni::objects::{JClass, JObject, JString};
    use jni::sys::jlong;

    use super::start_reporting;
    use crate::embedding::android_jni;

    /// Start the runtime, whose Worker calls `plugins`, a
    /// `TokamakRuntime.Plugins`. Return an opaque handle, or throw on failure.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_tokamak_runtime_TokamakRuntime_nativeStart(
        mut env: JNIEnv,
        _: JClass,
        packaged_dir: JString,
        state_dir: JString,
        storage_dir: JString,
        excluded_storage_dir: JString,
        host: JString,
        plugins: JObject,
    ) -> jlong {
        let directories = [
            &packaged_dir,
            &state_dir,
            &storage_dir,
            &excluded_storage_dir,
        ];
        let result = android_jni::shell(&mut env, &plugins).and_then(|shell| {
            android_jni::start(&mut env, directories, &host, shell, start_reporting)
        });
        android_jni::into_handle(&mut env, result, "runtime startup failed")
    }
}
