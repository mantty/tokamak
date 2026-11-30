//! A packaged Worker: how its contexts are filled.

use std::io;
use std::marker::PhantomData;
use std::sync::Arc;

use rquickjs::loader::{Loader, Resolver};
use rquickjs::{Ctx, Object};

use super::apis::Apis;
use super::bindings::install_bindings;
use super::environment::{initialize_worker_context, install_worker_globals};
use super::loader::{WorkerLoader, WorkerResolver, read_worker_module};
use super::worker::Worker;
use crate::services::bindings::{Bindings, Scope, Services};
use crate::worker::quickjs::Error;
use crate::worker::worker_bundle::{RuntimeConfig, Service, WorkerBundle};

/// A packaged Worker with what the runtime gives each of its invocations,
/// whose contexts get the APIs `A`.
pub(crate) struct PackagedWorker<A> {
    bundle: WorkerBundle,
    config: RuntimeConfig,
    apis: PhantomData<fn() -> A>,
}

impl<A> PackagedWorker<A> {
    pub(crate) fn new(bundle: WorkerBundle, config: RuntimeConfig) -> Self {
        Self {
            bundle,
            config,
            apis: PhantomData,
        }
    }

    /// The Worker of `service`, whose service calls `services` runs.
    pub(crate) fn of_service(service: &Service, services: Arc<dyn Services>) -> Self {
        let config = RuntimeConfig {
            services: Some(Bindings::new(services, service.bindings.clone())),
            ..service.config.clone()
        };
        Self::new(service.bundle.clone(), config)
    }
}

impl<A: Apis> Worker for PackagedWorker<A> {
    fn modules(&self) -> (impl Resolver + 'static, impl Loader + 'static) {
        let loader = WorkerLoader::<A>::new(self.bundle.clone(), self.config.storage.clone());
        (WorkerResolver, loader)
    }

    fn prepare<'js>(&self, ctx: &Ctx<'js>, services: &Scope) -> Result<Object<'js>, Error> {
        install_worker_globals(ctx, &self.config)?;
        let bootstrap = initialize_worker_context::<A>(ctx, &self.bundle)?;
        install_bindings(ctx, &bootstrap, &self.config, services)?;
        Ok(bootstrap)
    }

    fn entry_module(&self) -> io::Result<Vec<u8>> {
        read_worker_module(&self.bundle, &self.bundle.entry)
    }
}
