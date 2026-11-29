//! The R2 binding's host functions for multipart uploads.

use rquickjs::{Class, Ctx};
use tokamak_macros::host_function;

use super::r2::{Writer, written};
use super::{in_bucket, now_milliseconds};
use crate::storage::r2::{ObjectMetadata, R2Object, UploadedPart};
use crate::typed::Serde;

tokamak_macros::host_functions! {
    pub(super),
    "r2CreateUpload" => Async(r2_create_upload),
    "r2UploadPart" => Async(r2_upload_part),
    "r2CompleteUpload" => Async(r2_complete_upload),
    "r2AbortUpload" => Async(r2_abort_upload),
}

/// Resolve to the ID of a new upload of the object `key`, which gets
/// `metadata`.
#[host_function]
async fn r2_create_upload(
    ctx: Ctx<'_>,
    binding: String,
    key: String,
    metadata: Serde<ObjectMetadata>,
) -> rquickjs::Result<String> {
    in_bucket(&ctx, binding, move |bucket| {
        bucket.create_upload(&key, &metadata.0)
    })
    .await
}

/// Record the body `writer` wrote as part `number` of an upload, resolving to
/// the part's etag.
#[host_function]
async fn r2_upload_part<'js>(
    ctx: Ctx<'js>,
    binding: String,
    key: String,
    upload: String,
    number: i64,
    writer: Class<'js, Writer>,
) -> rquickjs::Result<String> {
    let body = written(&ctx, &writer)?;
    in_bucket(&ctx, binding, move |bucket| {
        bucket.upload_part(&key, &upload, number, body.finish()?)
    })
    .await
}

/// Join the `parts` of an upload into the object `key`, resolving to the
/// object's metadata.
#[host_function]
async fn r2_complete_upload(
    ctx: Ctx<'_>,
    binding: String,
    key: String,
    upload: String,
    parts: Serde<Vec<UploadedPart>>,
) -> rquickjs::Result<Serde<R2Object>> {
    in_bucket(&ctx, binding, move |bucket| {
        bucket
            .complete_upload(&key, &upload, &parts.0, now_milliseconds())
            .map(Serde)
    })
    .await
}

#[host_function]
async fn r2_abort_upload(
    ctx: Ctx<'_>,
    binding: String,
    key: String,
    upload: String,
) -> rquickjs::Result<()> {
    in_bucket(&ctx, binding, move |bucket| {
        bucket.abort_upload(&key, &upload)
    })
    .await
}
