//! The R2 binding's host functions for objects.

use std::sync::{Arc, Mutex};

use rquickjs::{Class, Ctx, IntoJs};
use tokamak_macros::{JsType, host_function};

use super::r2::{Reader, Writer, written};
use super::{in_bucket, now_milliseconds};
use crate::storage::r2::{
    BodyReader, GetRequest, ListRequest, Listing, PutRequest, R2Object, Read,
};
use crate::typed::Serde;

tokamak_macros::host_functions! {
    pub(super),
    "r2Head" => Async(r2_head),
    "r2Get" => Async(r2_get),
    "r2Put" => Async(r2_put),
    "r2Delete" => Async(r2_delete),
    "r2List" => Async(r2_list),
}

/// Resolve to the metadata of the object `key`, or undefined.
#[host_function]
async fn r2_head(
    ctx: Ctx<'_>,
    binding: String,
    key: String,
) -> rquickjs::Result<Option<Serde<R2Object>>> {
    in_bucket(&ctx, binding, move |bucket| {
        Ok(bucket.head(&key)?.map(Serde))
    })
    .await
}

/// An object a read finds: its metadata, and its body unless the object
/// fails the read's conditions.
#[derive(IntoJs, JsType)]
pub(crate) struct ObjectRead<'js> {
    object: Serde<R2Object>,
    body: Option<ObjectBody<'js>>,
}

/// A reader of the range of an object's body that a read returns, and the
/// range's length.
#[derive(IntoJs, JsType)]
pub(crate) struct ObjectBody<'js> {
    reader: Class<'js, Reader>,
    length: u64,
}

impl<'js> ObjectBody<'js> {
    fn new(ctx: &Ctx<'js>, body: BodyReader) -> rquickjs::Result<Self> {
        let length = body.remaining();
        let body = Arc::new(Mutex::new(Some(body)));
        Ok(Self {
            reader: Class::instance(ctx.clone(), Reader { body })?,
            length,
        })
    }
}

/// Resolve to the object `key` and the range of its body `request` selects,
/// or to undefined when there is no object.
#[host_function]
async fn r2_get(
    ctx: Ctx<'_>,
    binding: String,
    key: String,
    request: Serde<GetRequest>,
) -> rquickjs::Result<Option<ObjectRead<'_>>> {
    let read = in_bucket(&ctx, binding, move |bucket| bucket.get(&key, &request.0)).await?;
    let (object, body) = match read {
        None => return Ok(None),
        Some(Read::Unmet(object)) => (object, None),
        Some(Read::Body(object, body)) => (object, Some(ObjectBody::new(&ctx, body)?)),
    };
    Ok(Some(ObjectRead {
        object: Serde(object),
        body,
    }))
}

/// Record the body `writer` wrote as the object `key`, resolving to the
/// object's metadata, or to undefined when the object it would replace fails
/// `request`'s conditions.
#[host_function]
async fn r2_put<'js>(
    ctx: Ctx<'js>,
    binding: String,
    key: String,
    writer: Class<'js, Writer>,
    request: Serde<PutRequest>,
) -> rquickjs::Result<Option<Serde<R2Object>>> {
    let body = written(&ctx, &writer)?;
    in_bucket(&ctx, binding, move |bucket| {
        let object = bucket.put(&key, body.finish()?, &request.0, now_milliseconds())?;
        Ok(object.map(Serde))
    })
    .await
}

#[host_function]
async fn r2_delete(ctx: Ctx<'_>, binding: String, keys: Vec<String>) -> rquickjs::Result<()> {
    in_bucket(&ctx, binding, move |bucket| bucket.delete(&keys)).await
}

/// Resolve to the page of the listing `request` asks for.
#[host_function]
async fn r2_list(
    ctx: Ctx<'_>,
    binding: String,
    request: Serde<ListRequest>,
) -> rquickjs::Result<Serde<Listing>> {
    in_bucket(&ctx, binding, move |bucket| {
        bucket.list(&request.0).map(Serde)
    })
    .await
}
