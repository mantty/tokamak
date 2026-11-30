//! A Worker's service bindings: the calls it makes on another packaged Worker.

pub(crate) use super::lifetime::Scope;
pub(crate) use super::messages::{
    JsMessage, JsReply, Message, MessageCodec, Reply, StreamCodec, Streams,
};

use std::collections::BTreeMap;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use rquickjs::class::Trace;
use rquickjs::{Class, Ctx, Exception, IntoJs, JsLifetime};
use tokamak_macros::JsType;

use crate::js_interop::cancellation::Cancellation;
use crate::js_interop::typed::{JsFunction, JsPromise};
use crate::package::format::ServiceBinding;
use crate::request_model::handler::Lifetime;

/// Runs calls on the app's services. Whatever runs Workers implements it.
pub(crate) trait Services: std::fmt::Debug + Send + Sync {
    /// Calls `method` on the entrypoint `target` names with `arguments`,
    /// until `lifetime` ends. Resolves to the reply, or to why the call did
    /// not run.
    fn invoke(
        self: Arc<Self>,
        target: ServiceBinding,
        method: String,
        arguments: Message,
        lifetime: Lifetime,
    ) -> BoxFuture<'static, Result<Reply, String>>;
}

/// A Worker's service bindings: each binding's target, and what runs a call
/// on it.
#[derive(Clone, Debug)]
pub(crate) struct Bindings {
    services: Arc<dyn Services>,
    targets: BTreeMap<String, ServiceBinding>,
}

impl Bindings {
    pub(crate) fn new(
        services: Arc<dyn Services>,
        targets: BTreeMap<String, ServiceBinding>,
    ) -> Self {
        Self { services, targets }
    }
}

/// The Worker's service bindings, which `call` invokes.
#[derive(Trace, JsLifetime)]
#[rquickjs::class]
pub(crate) struct ServiceHost {
    #[qjs(skip_trace)]
    bindings: Bindings,
    #[qjs(skip_trace)]
    lifetime: Lifetime,
    #[qjs(skip_trace)]
    streams: Arc<Streams>,
}

#[tokamak_macros::js_methods]
#[rquickjs::methods]
impl ServiceHost {
    /// Calls `method` on the service bound as `name` with the arguments
    /// `message`, whose streams `codec` moves.
    #[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
    pub fn call<'js>(
        &self,
        ctx: Ctx<'js>,
        name: String,
        method: String,
        message: JsMessage<'js>,
        codec: StreamCodec<'js>,
    ) -> rquickjs::Result<ServiceCall<'js>> {
        let target = self
            .bindings
            .targets
            .get(&name)
            .cloned()
            .ok_or_else(|| Exception::throw_type(&ctx, "Unknown service binding"))?;
        let codec = MessageCodec::new(&ctx, codec, &self.streams);
        let message = Message::from_js(message, &codec)?;
        let services = Arc::clone(&self.bindings.services);
        let lifetime = Lifetime {
            caller: self.lifetime.caller.child_token(),
            ..self.lifetime.clone()
        };
        let cancellation = Cancellation::instance(&ctx, lifetime.caller.clone())?;
        let calling = ctx.clone();
        let reply = JsPromise::wrap_future(&ctx, async move {
            let result = services
                .invoke(target, method, message, lifetime)
                .await
                .map_err(|error| crate::js_interop::errors::throw_message(&calling, &error))?;
            result.into_js(&codec)
        })?;
        Ok(ServiceCall {
            reply,
            cancellation,
        })
    }
}

/// A service call's reply, and the handle that cancels the call.
#[derive(IntoJs, JsType)]
pub(crate) struct ServiceCall<'js> {
    reply: JsPromise<'js, JsReply<'js>>,
    cancellation: Class<'js, Cancellation>,
}

/// The runtime bootstrap's function that binds the named services in a
/// Worker's environment.
pub(crate) type InstallServices<'js> = JsFunction<'js, (Vec<String>, Class<'js, ServiceHost>)>;

/// The runtime bootstrap's function that calls a method of a service
/// entrypoint a Worker exports.
pub(crate) type InvokeService<'js> = JsFunction<
    'js,
    (rquickjs::Object<'js>, String, String, JsMessage<'js>),
    JsPromise<'js, JsReply<'js>>,
>;

/// Binds `bindings` in the Worker's environment through `install_services`,
/// the runtime bootstrap's function that binds services.
pub(crate) fn install<'js>(
    ctx: &Ctx<'js>,
    install_services: &InstallServices<'js>,
    bindings: &Bindings,
    scope: &Scope,
) -> rquickjs::Result<()> {
    let names: Vec<_> = bindings.targets.keys().cloned().collect();
    let host = ServiceHost {
        bindings: bindings.clone(),
        lifetime: scope.lifetime.clone(),
        streams: Arc::clone(&scope.streams),
    };
    install_services.call((names, Class::instance(ctx.clone(), host)?))
}

#[cfg(test)]
mod tests;
