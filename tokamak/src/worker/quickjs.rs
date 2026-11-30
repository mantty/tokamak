//! `QuickJS` runtime integration for tokamak.

use thiserror::Error;

/// `QuickJS` runtime failures.
#[derive(Debug, Error)]
pub enum Error {
    /// Runtime configuration could not be serialized or decoded.
    #[cfg(feature = "native")]
    #[error(transparent)]
    Configuration(#[from] serde_json::Error),
    /// The JavaScript engine rejected an operation.
    #[error("QuickJS operation failed: {0}")]
    Engine(String),
    /// Native IO failed.
    #[cfg(feature = "native")]
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Runtime startup failed.
    #[cfg(feature = "native")]
    #[error("QuickJS startup failed: {0}")]
    Startup(String),
}

/// Compile one named Worker module to `QuickJS` bytecode.
///
/// The name is retained in the bytecode and is used to resolve its relative
/// imports when the module is loaded.
///
/// # Errors
///
/// Returns an error when `QuickJS` cannot compile or serialize the module.
pub fn compile_module(name: &str, source: &[u8]) -> Result<Vec<u8>, Error> {
    crate::package::compiler::compile_module(
        name,
        source,
        crate::package::compiler::SourceText::Embedded,
    )
    .map_err(Error::Engine)
}

#[cfg(test)]
mod tests {
    use super::compile_module;
    use rquickjs::{ArrayBuffer, Context, Module, Runtime};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct OwnedBytes {
        bytes: Vec<u8>,
        drops: Arc<AtomicUsize>,
    }

    // The vector owns its allocation until the ArrayBuffer releases this source.
    unsafe impl rquickjs::ArrayBufferSource for OwnedBytes {
        fn as_ptr(&self) -> *mut u8 {
            self.bytes.as_ptr().cast_mut()
        }
        fn len(&self) -> usize {
            self.bytes.len()
        }
    }

    impl Drop for OwnedBytes {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Each transfer method with a smaller, equal and larger length than the
    /// buffer's 4 bytes.
    const TRANSFERS: [(&str, u8); 8] = [
        ("transfer", 0),
        ("transfer", 2),
        ("transfer", 4),
        ("transfer", 8),
        ("transferToFixedLength", 0),
        ("transferToFixedLength", 2),
        ("transferToFixedLength", 4),
        ("transferToFixedLength", 8),
    ];

    /// The bytes 1 to 4 after a transfer to `length` bytes.
    fn transferred(length: u8) -> Vec<u8> {
        let mut bytes = vec![1, 2, 3, 4];
        bytes.resize(usize::from(length), 0);
        bytes
    }

    #[test]
    fn transferred_external_buffers_release_their_owner_once()
    -> Result<(), Box<dyn std::error::Error>> {
        for (method, length) in TRANSFERS {
            let drops = Arc::new(AtomicUsize::new(0));
            let runtime = Runtime::new()?;
            let context = Context::full(&runtime)?;
            context.with(|ctx| -> rquickjs::Result<()> {
                let source = OwnedBytes { bytes: vec![1, 2, 3, 4], drops: Arc::clone(&drops) };
                ctx.globals().set("original", ArrayBuffer::from_source(ctx.clone(), source)?)?;
                let data: Vec<u8> = ctx.eval(format!("globalThis.moved = original.{method}({length}); Array.from(new Uint8Array(moved))"))?;
                assert_eq!(data, transferred(length));
                assert_eq!(ctx.eval::<usize, _>("original.byteLength")?, 0);
                ctx.globals().remove("original")?;
                assert_eq!(drops.load(Ordering::Relaxed), usize::from(length != 4));
                ctx.globals().remove("moved")?;
                assert_eq!(drops.load(Ordering::Relaxed), 1);
                Ok(())
            })?;
            runtime.run_gc();
            assert_eq!(drops.load(Ordering::Relaxed), 1, "{method}({length})");
        }
        Ok(())
    }

    #[test]
    fn rust_vector_buffers_support_transfer_and_resize() -> Result<(), Box<dyn std::error::Error>> {
        let runtime = Runtime::new()?;
        let context = Context::full(&runtime)?;
        for (method, length) in TRANSFERS {
            context.with(|ctx| -> rquickjs::Result<()> {
                let mut bytes = Vec::with_capacity(31);
                bytes.extend_from_slice(&[1_u8, 2, 3, 4]);
                ctx.globals()
                    .set("bytes", rquickjs::TypedArray::new(ctx.clone(), bytes)?)?;
                let data: Vec<u8> = ctx.eval(format!(
                    "Array.from(new Uint8Array(bytes.buffer.{method}({length})))"
                ))?;
                assert_eq!(data, transferred(length));
                assert_eq!(ctx.eval::<usize, _>("bytes.byteLength")?, 0);
                ctx.globals().remove("bytes")?;
                Ok(())
            })?;
            runtime.run_gc();
        }
        Ok(())
    }

    #[test]
    fn compiles_and_loads_a_module_bytecode_blob() -> Result<(), Box<dyn std::error::Error>> {
        let bytecode = compile_module("value.mjs", b"export const value = 42;")?;
        let runtime = Runtime::new()?;
        let context = Context::full(&runtime)?;

        context.with(|ctx| -> Result<(), rquickjs::Error> {
            let module = unsafe { Module::load(ctx.clone(), &bytecode) }?;
            let (module, evaluation) = module.eval()?;
            evaluation.finish::<()>()?;
            let value: i32 = module.get("value")?;
            assert_eq!(value, 42);
            Ok(())
        })?;
        Ok(())
    }
}
