//! The KV binding's host functions.

use rquickjs::class::Trace;
use rquickjs::{Class, Ctx, IntoJs, JsLifetime, TypedArray};
use tokamak_macros::{JsType, host_function};

use super::module::{blocking, now, storage};
use crate::js_interop::typed::Serde;
use crate::storage::kv::{Entry, Page, PutOptions, Value};

tokamak_macros::host_functions! {
    pub(super),
    "kvGet" => Async(kv_get),
    "kvGetMany" => Async(kv_get_many),
    "kvValue" => kv_value,
    "kvWrite" => kv_write,
    "kvPut" => Async(kv_put),
    "kvDelete" => Async(kv_delete),
    "kvList" => Async(kv_list),
}

/// A value the KV binding writes, chunk by chunk, before storing it.
#[derive(Trace, JsLifetime, tokamak_macros::JsClass)]
#[rquickjs::class(rename = "KvValueWriter")]
pub(crate) struct ValueWriter {
    #[qjs(skip_trace)]
    value: Value,
}

/// A KV value and the JSON metadata stored with it.
#[derive(IntoJs, JsType)]
pub(crate) struct KvEntry<'js> {
    value: TypedArray<'js, u8>,
    metadata: Option<String>,
}

impl<'js> KvEntry<'js> {
    fn new(ctx: &Ctx<'js>, entry: Entry) -> rquickjs::Result<Self> {
        Ok(Self {
            value: TypedArray::new(ctx.clone(), entry.value)?,
            metadata: entry.metadata,
        })
    }
}

/// Resolve to the entry of an unexpired key, or undefined.
#[host_function]
async fn kv_get(
    ctx: Ctx<'_>,
    binding: String,
    key: String,
    cache_ttl: Option<i64>,
) -> rquickjs::Result<Option<KvEntry<'_>>> {
    let storage = storage(&ctx)?;
    let entry = blocking(&ctx, move || {
        storage.kv(&binding)?.get(&key, cache_ttl, now())
    })
    .await?;
    entry.map(|entry| KvEntry::new(&ctx, entry)).transpose()
}

/// Resolve to the entry, or undefined, for each key.
#[host_function]
async fn kv_get_many(
    ctx: Ctx<'_>,
    binding: String,
    keys: Vec<String>,
    cache_ttl: Option<i64>,
) -> rquickjs::Result<Vec<Option<KvEntry<'_>>>> {
    let storage = storage(&ctx)?;
    let entries = blocking(&ctx, move || {
        storage.kv(&binding)?.get_many(&keys, cache_ttl, now())
    })
    .await?;
    entries
        .into_iter()
        .map(|entry| entry.map(|entry| KvEntry::new(&ctx, entry)).transpose())
        .collect()
}

/// A new value for the KV binding to write.
#[host_function]
fn kv_value(ctx: Ctx<'_>) -> rquickjs::Result<Class<'_, ValueWriter>> {
    let value = Value::default();
    Class::instance(ctx, ValueWriter { value })
}

/// Append `chunk` to the value `writer` writes.
#[allow(clippy::needless_pass_by_value)]
#[host_function]
fn kv_write<'js>(writer: Class<'js, ValueWriter>, chunk: TypedArray<'js, u8>) {
    let bytes = chunk.as_bytes().unwrap_or_default();
    writer.borrow_mut().value.write(bytes);
}

/// Store the value `writer` wrote under `key`, as `options` ask.
#[host_function]
async fn kv_put<'js>(
    ctx: Ctx<'js>,
    binding: String,
    key: String,
    writer: Class<'js, ValueWriter>,
    options: Serde<PutOptions>,
) -> rquickjs::Result<()> {
    let storage = storage(&ctx)?;
    let value = std::mem::take(&mut writer.borrow_mut().value);
    blocking(&ctx, move || {
        storage.kv(&binding)?.put(&key, &value, &options.0, now())
    })
    .await
}

#[host_function]
async fn kv_delete(ctx: Ctx<'_>, binding: String, key: String) -> rquickjs::Result<()> {
    let storage = storage(&ctx)?;
    blocking(&ctx, move || storage.kv(&binding)?.delete(&key, now())).await
}

/// Resolve to a page of keys.
#[host_function]
async fn kv_list(
    ctx: Ctx<'_>,
    binding: String,
    prefix: String,
    cursor: String,
    limit: i64,
) -> rquickjs::Result<Serde<Page>> {
    let storage = storage(&ctx)?;
    blocking(&ctx, move || {
        storage
            .kv(&binding)?
            .list(&prefix, &cursor, limit, now())
            .map(Serde)
    })
    .await
}
