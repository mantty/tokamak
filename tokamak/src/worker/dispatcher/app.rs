//! The handler of an app's requests and events, and the registry that runs
//! the calls its Workers make on one another.

use std::sync::Arc;

use futures_util::future::BoxFuture;

use super::dispatch::{Dispatcher, Native};
use super::service_call::execute_service;
use super::service_entry::Call;
use super::worker::App;
use crate::package::format::ServiceBinding;
use crate::request_model::handler::{Handler, Lifetime};
use crate::services::bindings::{Message, Reply, Services};
use crate::worker::quickjs::Error;

/// The handler of `app`: a dispatcher of its main Worker and, when it has
/// one, its Tokamak worker.
///
/// # Errors
///
/// Fails when the app lacks either Worker.
pub(crate) fn handler(app: impl App) -> Result<Arc<dyn Handler>, Error> {
    let assets = app.assets();
    let handlers = app.native_handlers();
    let registry = Arc::new(Registry::new(app));
    let native = match handlers {
        Some(handlers) => Some(Native {
            worker: registry.worker("tokamak")?,
            handlers,
        }),
        None => None,
    };
    Ok(Dispatcher::new(registry.worker("main")?, assets, native))
}

/// The app's services, by name.
#[derive(Debug)]
pub(crate) struct Registry<P> {
    app: P,
}

impl<P: App> Registry<P> {
    pub(crate) fn new(app: P) -> Self {
        Self { app }
    }

    /// The Worker of the service `name`, whose service calls this registry
    /// runs.
    ///
    /// # Errors
    ///
    /// Fails when the app has no service `name`.
    pub(crate) fn worker(self: &Arc<Self>, name: &str) -> Result<P::Worker, Error> {
        self.bound(name)
            .ok_or_else(|| Error::Startup(format!("Missing service {name}")))
    }

    fn bound(self: &Arc<Self>, name: &str) -> Option<P::Worker> {
        self.app.worker(name, Arc::<Self>::clone(self))
    }

    /// The reply to `method` of the entrypoint `target` names, run in a
    /// runtime of its own until `lifetime` ends.
    pub(crate) async fn run(
        self: &Arc<Self>,
        target: ServiceBinding,
        method: String,
        arguments: Message,
        lifetime: Lifetime,
    ) -> Result<Reply, Error> {
        let registry = Arc::clone(self);
        let (sender, receiver) = flume::bounded(1);
        let cancellation = lifetime.clone();
        tokio::task::spawn_blocking(move || {
            let execution = async {
                let worker = registry
                    .bound(&target.service)
                    .ok_or_else(|| Error::Engine(format!("Unknown service {}", target.service)))?;
                let call = Call {
                    entrypoint: target.entrypoint,
                    method,
                    arguments,
                };
                execute_service(&worker, call, &lifetime, &sender).await
            };
            let result = tokio::runtime::Handle::current().block_on(execution);
            if let Err(error) = result {
                let _ = sender.send(Err(error));
            }
        });
        tokio::select! {
            result = receiver.recv_async() => result.map_err(|error| Error::Engine(error.to_string()))?,
            () = cancellation.cancelled() => Err(Error::Engine("Service invocation was cancelled".into())),
        }
    }
}

impl<P: App> Services for Registry<P> {
    fn invoke(
        self: Arc<Self>,
        target: ServiceBinding,
        method: String,
        arguments: Message,
        lifetime: Lifetime,
    ) -> BoxFuture<'static, Result<Reply, String>> {
        Box::pin(async move {
            let reply = self.run(target, method, arguments, lifetime).await;
            reply.map_err(|error| error.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::Arc;

    use rquickjs::loader::{BuiltinLoader, BuiltinResolver, Loader, Resolver};
    use rquickjs::{Ctx, Object};

    use super::handler;
    use crate::services::bindings::{Scope, Services};
    use crate::worker::assets::Assets;
    use crate::worker::dispatcher::worker::{App, RecordedHandlers, Worker};
    use crate::worker::quickjs::Error;

    /// A Worker that is never run.
    struct Idle;

    impl Worker for Idle {
        fn modules(&self) -> (impl Resolver + 'static, impl Loader + 'static) {
            (BuiltinResolver::default(), BuiltinLoader::default())
        }

        fn prepare<'js>(&self, _: &Ctx<'js>, _: &Scope) -> Result<Object<'js>, Error> {
            Err(Error::Engine("the Worker is never run".into()))
        }

        fn entry_module(&self) -> io::Result<Vec<u8>> {
            Err(io::Error::other("the Worker is never run"))
        }
    }

    /// An app with a Worker for each of `services`, and a record of its
    /// Tokamak worker's handlers when `native`.
    #[derive(Debug)]
    struct Fixture {
        services: &'static [&'static str],
        native: bool,
    }

    impl App for Fixture {
        type Worker = Idle;

        fn worker(&self, name: &str, _: Arc<dyn Services>) -> Option<Idle> {
            self.services.contains(&name).then_some(Idle)
        }

        fn assets(&self) -> Option<Arc<Assets>> {
            None
        }

        fn native_handlers(&self) -> Option<RecordedHandlers> {
            self.native.then_some(None)
        }
    }

    /// Why `handler` fails for an app, or nothing when it does not.
    fn failure(services: &'static [&'static str], native: bool) -> Option<String> {
        let app = Fixture { services, native };
        handler(app).err().map(|error| error.to_string())
    }

    #[test]
    fn serves_an_app_with_only_a_main_worker() {
        assert_eq!(failure(&["main"], false), None);
    }

    #[test]
    fn serves_an_app_with_a_tokamak_worker() {
        assert_eq!(failure(&["main", "tokamak"], true), None);
    }

    #[test]
    fn fails_without_a_main_worker() {
        let failure = failure(&[], false).unwrap_or_default();
        assert!(failure.contains("Missing service main"), "{failure}");
    }

    #[test]
    fn fails_when_recorded_handlers_have_no_tokamak_worker() {
        let failure = failure(&["main"], true).unwrap_or_default();
        assert!(failure.contains("Missing service tokamak"), "{failure}");
    }
}
