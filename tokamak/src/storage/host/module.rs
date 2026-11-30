//! The `tokamak:storage` module: native functions the storage bindings'
//! JavaScript calls. Storage work runs on the blocking thread pool, so it
//! never blocks JavaScript.

use std::any::Any;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::storage::catalog::Storage;
use crate::storage::r2::{Failure, R2Bucket};
use crate::storage::store::text;
use rquickjs::module::{Declarations, Exports, ModuleDef};
use rquickjs::{Ctx, Exception, TypedArray};

/// A packaged app's storage, installed into each request's context.
pub(crate) struct StorageHandle(pub(crate) Arc<Storage>);

// This userdata contains no JavaScript values, so changing the marker lifetime
// cannot change its representation or validity.
#[allow(clippy::elidable_lifetime_names)]
unsafe impl<'js> rquickjs::JsLifetime<'js> for StorageHandle {
    type Changed<'to> = StorageHandle;
}

/// The `tokamak:storage` module.
pub(crate) struct HostModule;

impl ModuleDef for HostModule {
    fn declare(declarations: &Declarations) -> rquickjs::Result<()> {
        let tables = [
            super::d1::HOST_EXPORTS,
            super::kv::HOST_EXPORTS,
            super::r2::HOST_EXPORTS,
            super::r2_objects::HOST_EXPORTS,
            super::r2_uploads::HOST_EXPORTS,
        ];
        for name in tables.into_iter().flatten() {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> rquickjs::Result<()> {
        super::d1::export_host_functions(ctx, exports)?;
        super::kv::export_host_functions(ctx, exports)?;
        super::r2::export_host_functions(ctx, exports)?;
        super::r2_objects::export_host_functions(ctx, exports)?;
        super::r2_uploads::export_host_functions(ctx, exports)
    }
}

/// The TypeScript signatures of this module's exports.
#[cfg(test)]
pub(crate) fn host_declarations(
    types: &mut crate::typescript_types::Types,
) -> Vec<(&'static str, crate::typescript_types::Signature)> {
    let mut declarations = super::d1::host_declarations(types);
    declarations.extend(super::kv::host_declarations(types));
    declarations.extend(super::r2::host_declarations(types));
    declarations.extend(super::r2_objects::host_declarations(types));
    declarations.extend(super::r2_uploads::host_declarations(types));
    declarations
}

/// A copy of `array`'s bytes, which blocking work can own.
pub(super) fn owned_bytes(ctx: &Ctx<'_>, array: &TypedArray<'_, u8>) -> rquickjs::Result<Vec<u8>> {
    array
        .as_bytes()
        .map(<[u8]>::to_vec)
        .ok_or_else(|| Exception::throw_type(ctx, "Detached buffer"))
}

/// Run `work` on the blocking thread pool, rejecting with its error.
///
/// Every operation shares one blocking task type, so `work`'s output is
/// boxed.
pub(super) async fn blocking<T: Send + 'static>(
    ctx: &Ctx<'_>,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> rquickjs::Result<T> {
    let output = run_blocking(ctx, Box::new(move || Ok(Box::new(work()?)))).await?;
    output
        .downcast()
        .map(|output| *output)
        .map_err(|_| Exception::throw_internal(ctx, "blocking work returned another type"))
}

/// Work for the blocking thread pool, with its output boxed.
type Job = Box<dyn FnOnce() -> Result<Box<dyn Any + Send>, String> + Send>;

async fn run_blocking(ctx: &Ctx<'_>, job: Job) -> rquickjs::Result<Box<dyn Any + Send>> {
    tokio::task::spawn_blocking(job)
        .await
        .map_err(text)
        .and_then(|result| result)
        .map_err(|error| crate::js_interop::errors::throw_message(ctx, &error))
}

/// Seconds since the Unix epoch.
pub(super) fn now() -> i64 {
    now_milliseconds() / 1000
}

/// Milliseconds since the Unix epoch.
pub(super) fn now_milliseconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

pub(super) fn storage(ctx: &Ctx<'_>) -> rquickjs::Result<Arc<Storage>> {
    ctx.userdata::<StorageHandle>()
        .map(|handle| Arc::clone(&handle.0))
        .ok_or_else(|| Exception::throw_internal(ctx, "storage is not available"))
}

/// Run `work` on the bucket the binding `binding` names, on the blocking
/// thread pool, rejecting with its failure.
pub(super) async fn in_bucket<T: Send + 'static>(
    ctx: &Ctx<'_>,
    binding: String,
    work: impl FnOnce(&R2Bucket) -> Result<T, Failure> + Send + 'static,
) -> rquickjs::Result<T> {
    let storage = storage(ctx)?;
    blocking(ctx, move || work(&*storage.r2(&binding)?).map_err(text)).await
}
