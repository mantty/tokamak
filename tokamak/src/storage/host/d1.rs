//! The D1 binding's host functions.

use rquickjs::{Ctx, IntoJs};
use tokamak_macros::{JsType, host_function};

use super::module::{blocking, storage};

tokamak_macros::host_functions! {
    pub(super),
    "d1Query" => Async(d1_query),
}

/// A D1 service response: its JSON body, and the database's bookmark.
#[derive(IntoJs, JsType)]
pub(crate) struct D1Response {
    body: String,
    bookmark: String,
}

/// Resolve to a D1 service response for `binding`.
#[host_function]
async fn d1_query(
    ctx: Ctx<'_>,
    binding: String,
    format: String,
    body: String,
) -> rquickjs::Result<D1Response> {
    let storage = storage(&ctx)?;
    let (body, bookmark) =
        blocking(&ctx, move || Ok(storage.d1_query(&binding, &body, &format))).await?;
    Ok(D1Response { body, bookmark })
}
