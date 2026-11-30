//! Giving a Worker its bindings: the app's assets, the shell's plugins and
//! the app's services.

use std::sync::Arc;

use rquickjs::class::Trace;
use rquickjs::{Class, Ctx, FromJs, IntoJs, JsLifetime, Object, TypedArray};
use tokamak_macros::JsType;

use super::failure::js_exception;
use crate::js_interop::typed::JsFunction;
use crate::plugins::bindings::{NativeHost, Platform};
use crate::services::bindings::{InstallServices, Scope};
use crate::worker::assets::{AssetResponse, Assets};
use crate::worker::quickjs::Error;
use crate::worker::worker_bundle::RuntimeConfig;
use crate::{plugins, services};

/// The functions of the runtime bootstrap that bind what an app gives its
/// Worker.
#[derive(FromJs, JsType)]
pub(crate) struct BindingInstallers<'js> {
    /// Binds the app's assets in the Worker's environment by name.
    #[qjs(rename = "installAssets")]
    assets: JsFunction<'js, (String, Class<'js, AssetFetcher>)>,
    /// Connects the Worker to the shell's plugins on the named platform.
    #[qjs(rename = "installPlugins")]
    plugins: JsFunction<'js, (Class<'js, NativeHost>, Platform)>,
    /// Binds the named services in the Worker's environment.
    #[qjs(rename = "installServices")]
    services: InstallServices<'js>,
}

/// Bind the app's `assets` in the Worker's environment through the runtime's
/// `installAssets`.
fn install_assets<'js>(
    ctx: &Ctx<'js>,
    installers: &BindingInstallers<'js>,
    assets: &Arc<Assets>,
) -> rquickjs::Result<()> {
    let fetcher = Class::instance(ctx.clone(), AssetFetcher::new(Arc::clone(assets)))?;
    installers
        .assets
        .call((assets.binding().to_owned(), fetcher))
}

/// Binds what `config` gives the Worker through the runtime `bootstrap`.
pub(super) fn install_bindings<'js>(
    ctx: &Ctx<'js>,
    bootstrap: &Object<'js>,
    config: &RuntimeConfig,
    scope: &Scope,
) -> Result<(), Error> {
    let installers = BindingInstallers::from_js(ctx, bootstrap.clone().into_value())
        .map_err(|error| js_exception(ctx, "runtime initialization", error))?;
    if let Some(assets) = &config.assets {
        install_assets(ctx, &installers, assets)
            .map_err(|error| js_exception(ctx, "assets", error))?;
    }
    if let Some(calls) = &config.plugins {
        plugins::bindings::install(ctx, &installers.plugins, calls)
            .map_err(|error| js_exception(ctx, "plugins", error))?;
    }
    if let Some(bindings) = &config.services {
        services::bindings::install(ctx, &installers.services, bindings, scope)
            .map_err(|error| js_exception(ctx, "service bindings", error))?;
    }
    Ok(())
}

// The app's assets, as the Worker's assets binding fetches them.

/// The app's assets, which the Worker's assets binding fetches from.
#[derive(Trace, JsLifetime)]
#[rquickjs::class]
pub(crate) struct AssetFetcher {
    #[qjs(skip_trace)]
    assets: Arc<Assets>,
}

#[tokamak_macros::js_methods]
#[rquickjs::methods]
impl AssetFetcher {
    #[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
    pub fn fetch<'js>(
        &self,
        ctx: Ctx<'js>,
        method: String,
        path: String,
    ) -> rquickjs::Result<AssetReply<'js>> {
        AssetReply::new(&ctx, self.assets.fetch(&method, &path))
    }
}

impl AssetFetcher {
    pub(super) fn new(assets: Arc<Assets>) -> Self {
        Self { assets }
    }
}

/// An asset response, which the assets binding builds its `Response` from.
#[derive(IntoJs, JsType)]
#[qjs(rename_all = "camelCase")]
pub(crate) struct AssetReply<'js> {
    status: u16,
    status_text: Option<&'static str>,
    content_type: Option<String>,
    body: Option<TypedArray<'js, u8>>,
}

impl<'js> AssetReply<'js> {
    fn new(ctx: &Ctx<'js>, response: AssetResponse) -> rquickjs::Result<Self> {
        let body = response.body.map(|body| TypedArray::new(ctx.clone(), body));
        Ok(Self {
            status: response.status.as_u16(),
            status_text: response.status.canonical_reason(),
            content_type: response.content_type,
            body: body.transpose()?,
        })
    }
}
