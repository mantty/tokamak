//! Parts of the runtime an app links only when it uses them.
//!
//! The rest of the runtime never refers to a part directly. The app's link
//! step keeps a part by exporting its entry point, and the runtime finds the
//! entry point among its own image's exported symbols, so an app that does
//! not export it links without the part and everything only it uses.

use std::ffi::{CStr, CString, c_void};
use std::io;
use std::sync::Arc;

use crate::plugins::calls::PluginCalls;
use crate::request_model::handler::Handler;
use crate::shell_interface::config::DevProxyConfig;

/// The development part's entry point.
pub(crate) struct DevelopmentEntry {
    /// The handler that forwards requests and events to the development
    /// server `config` names, and runs the development Worker's calls on the
    /// plugins.
    pub(crate) handler: DevelopmentStart,
}

/// The handler the development part created.
pub(crate) type DevelopmentHandler = io::Result<Arc<dyn Handler>>;

/// What creates the development part's handler.
pub(crate) type DevelopmentStart = fn(&DevProxyConfig, Arc<PluginCalls>) -> DevelopmentHandler;

/// What creates the development part's handler, when the app's link kept the
/// part.
pub(crate) fn development() -> Option<DevelopmentStart> {
    // SAFETY: the development part exports its `DevelopmentEntry` under this
    // name.
    let entry: Option<&DevelopmentEntry> =
        unsafe { entry(crate::package::entry_points::DEVELOPMENT_ENTRY_POINT) };
    entry.map(|entry| entry.handler)
}

/// The entry point the image containing the runtime exports as `name`.
///
/// # Safety
///
/// The symbol `name` must be an immutable `static` `T` of this build of the
/// runtime.
pub(crate) unsafe fn entry<T>(name: &str) -> Option<&'static T> {
    let name = CString::new(name).ok()?;
    let address = exported(&name)?;
    // SAFETY: the caller guarantees the symbol is a `T` that is never
    // written, and the image holding it stays loaded while the app runs.
    Some(unsafe { &*address.cast::<T>() })
}

/// The address of the symbol `name` the image containing the runtime
/// exports.
#[cfg(unix)]
fn exported(name: &CStr) -> Option<*const c_void> {
    // SAFETY: `dladdr` describes the loaded image containing this function,
    // which `dlopen` with `RTLD_NOLOAD` only references while `dlsym` runs.
    unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(exported as *const c_void, &raw mut info) == 0 {
            return None;
        }
        let mut image = libc::dlopen(info.dli_fname, libc::RTLD_NOLOAD | libc::RTLD_LAZY);
        if image.is_null() {
            // glibc does not know the main executable by its path, only as
            // the null path.
            image = libc::dlopen(std::ptr::null(), libc::RTLD_LAZY);
        }
        if image.is_null() {
            return None;
        }
        let symbol = libc::dlsym(image, name.as_ptr());
        libc::dlclose(image);
        (!symbol.is_null()).then_some(symbol.cast_const())
    }
}

/// The address of the symbol `name` the image containing the runtime
/// exports.
#[cfg(windows)]
fn exported(name: &CStr) -> Option<*const c_void> {
    const FROM_ADDRESS: u32 = 0x4;
    const UNCHANGED_REFCOUNT: u32 = 0x2;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut c_void) -> i32;
        fn GetProcAddress(module: *mut c_void, name: *const std::ffi::c_char) -> *mut c_void;
    }
    let mut image = std::ptr::null_mut();
    // SAFETY: the flags name the image containing this function by address,
    // without changing its reference count.
    unsafe {
        let address = exported as *const u16;
        if GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, address, &raw mut image) == 0 {
            return None;
        }
        let symbol = GetProcAddress(image, name.as_ptr());
        (!symbol.is_null()).then_some(symbol.cast_const())
    }
}
