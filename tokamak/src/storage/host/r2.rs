//! The R2 binding's host functions for the bodies it reads and writes, and
//! running work on a bucket.

use std::sync::{Arc, Mutex};

use rquickjs::class::Trace;
use rquickjs::{Class, Ctx, JsLifetime, TypedArray};
use tokamak_macros::host_function;

use super::{blocking, in_bucket, owned_bytes};
use crate::storage::r2::{BodyReader, BodyWriter, Checksum};
use crate::storage::store::text;
use crate::sync::lock;
use crate::typed::Serde;

tokamak_macros::host_functions! {
    pub(super),
    "r2Read" => Async(r2_read),
    "r2CloseBody" => r2_close_body,
    "r2ObjectWriter" => Async(r2_object_writer),
    "r2PartWriter" => Async(r2_part_writer),
    "r2Write" => Async(r2_write),
}

/// A body the R2 binding reads, chunk by chunk.
#[derive(Trace, JsLifetime, tokamak_macros::JsClass)]
#[rquickjs::class(rename = "R2BodyReader")]
pub(crate) struct Reader {
    #[qjs(skip_trace)]
    pub(super) body: Arc<Mutex<Option<BodyReader>>>,
}

/// A body the R2 binding writes, chunk by chunk, before recording it.
#[derive(Trace, JsLifetime, tokamak_macros::JsClass)]
#[rquickjs::class(rename = "R2BodyWriter")]
pub(crate) struct Writer {
    #[qjs(skip_trace)]
    body: Arc<Mutex<Option<BodyWriter>>>,
}

/// Resolve to the next bytes `reader` reads, or undefined after the last.
#[host_function]
async fn r2_read<'js>(
    ctx: Ctx<'js>,
    reader: Class<'js, Reader>,
) -> rquickjs::Result<Option<TypedArray<'js, u8>>> {
    let body = Arc::clone(&reader.borrow().body);
    let chunk = blocking(&ctx, move || {
        let mut body = lock(&body);
        let chunk = match body.as_mut() {
            Some(reader) => reader.read().map_err(text)?,
            None => None,
        };
        if chunk.is_none() {
            body.take();
        }
        Ok(chunk)
    })
    .await?;
    chunk.map(|chunk| TypedArray::new(ctx, chunk)).transpose()
}

/// Close the body `reader` reads.
#[allow(clippy::needless_pass_by_value)]
#[host_function]
fn r2_close_body(reader: Class<'_, Reader>) {
    lock(&reader.borrow().body).take();
}

/// Resolve to a writer of a `length`-byte object body, checked against
/// `checksum` when there is one.
#[host_function]
async fn r2_object_writer(
    ctx: Ctx<'_>,
    binding: String,
    length: u64,
    checksum: Option<Serde<Checksum>>,
) -> rquickjs::Result<Class<'_, Writer>> {
    let checksum = checksum.map(|checksum| checksum.0);
    let body = in_bucket(&ctx, binding, move |bucket| {
        bucket.object_writer(length, checksum)
    })
    .await?;
    writer(ctx, body)
}

/// Resolve to a writer of a `length`-byte part body.
#[host_function]
async fn r2_part_writer(
    ctx: Ctx<'_>,
    binding: String,
    length: u64,
) -> rquickjs::Result<Class<'_, Writer>> {
    let body = in_bucket(&ctx, binding, move |bucket| bucket.part_writer(length)).await?;
    writer(ctx, body)
}

/// Append `chunk` to the body `writer` writes.
#[host_function]
async fn r2_write<'js>(
    ctx: Ctx<'js>,
    writer: Class<'js, Writer>,
    chunk: TypedArray<'js, u8>,
) -> rquickjs::Result<()> {
    let body = Arc::clone(&writer.borrow().body);
    let bytes = owned_bytes(&ctx, &chunk)?;
    blocking(&ctx, move || {
        lock(&body)
            .as_mut()
            .ok_or_else(|| WRITTEN.to_owned())?
            .write(&bytes)
            .map_err(text)
    })
    .await
}

/// Why a writer has no body.
const WRITTEN: &str = "The body is already recorded";

fn writer(ctx: Ctx<'_>, body: BodyWriter) -> rquickjs::Result<Class<'_, Writer>> {
    let body = Arc::new(Mutex::new(Some(body)));
    Class::instance(ctx, Writer { body })
}

/// The body `writer` wrote, which leaves the writer.
pub(super) fn written(ctx: &Ctx<'_>, writer: &Class<'_, Writer>) -> rquickjs::Result<BodyWriter> {
    lock(&writer.borrow().body)
        .take()
        .ok_or_else(|| crate::errors::throw_message(ctx, WRITTEN))
}
