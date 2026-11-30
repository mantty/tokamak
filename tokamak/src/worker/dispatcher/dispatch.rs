//! The dispatcher: an app's requests go to its assets or its Worker, and its
//! events to its Tokamak worker.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::event::execute_event;
use super::failure::receiver_closed;
use super::request::execute_request;
use super::worker::{RecordedHandlers, Worker};

use crate::native_protocol::NATIVE_ROUTE_PREFIX;
use crate::package::files;
use crate::request_model::handler::{EventJob, Handler, HandlerError, Job, JobResponse};
use crate::worker::assets::Assets;

/// An app's Tokamak worker, which answers the native routes and handles the
/// events its build recorded handlers for.
pub(super) struct Native<W> {
    pub(super) worker: W,
    pub(super) handlers: RecordedHandlers,
}

/// Dispatches an app's requests to its assets or, through `QuickJS`, its
/// Worker, and its events to its Tokamak worker.
pub(crate) struct Dispatcher<W> {
    worker: W,
    /// The app's static assets, which answer before the Worker.
    assets: Option<Arc<Assets>>,
    native: Option<Native<W>>,
}

impl<W> Dispatcher<W> {
    pub(super) fn new(
        worker: W,
        assets: Option<Arc<Assets>>,
        native: Option<Native<W>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            worker,
            assets,
            native,
        })
    }
}

impl<W: Worker + Send + Sync> Handler for Dispatcher<W> {
    fn handle(&self, job: Job, stopped: &CancellationToken) -> Result<(), HandlerError> {
        if let Some(native) = &self.native
            && job.request.target.starts_with(NATIVE_ROUTE_PREFIX)
        {
            return execute_request(&native.worker, job, stopped).map_err(Into::into);
        }
        if let Some(assets) = &self.assets
            && let Some(asset) = assets.route(&job.request)?
        {
            job.response
                .send(JobResponse::Http(asset))
                .map_err(|_| receiver_closed("HTTP response receiver closed"))?;
            return Ok(());
        }
        execute_request(&self.worker, job, stopped).map_err(Into::into)
    }

    /// Delivers `event` to the Tokamak worker when its build recorded the
    /// event's handler. No Worker runs for another event, or without one.
    fn deliver(&self, event: EventJob, stopped: &CancellationToken) {
        let native = self
            .native
            .as_ref()
            .filter(|native| files::handles(native.handlers.as_deref(), &event.name));
        let Some(native) = native else {
            let _ = event.delivered.send(Ok(Vec::new()));
            return;
        };
        match tokio::runtime::Handle::try_current() {
            Ok(tokio) => tokio.block_on(execute_event(&native.worker, event, stopped)),
            Err(error) => {
                let _ = event.delivered.send(Err(error.into()));
            }
        }
    }
}

/// What tests reach inside the dispatcher for.
#[cfg(test)]
pub(crate) mod testutil {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use rquickjs::{Ctx, Module, Object};

    use super::super::app::Registry;
    pub(crate) use super::super::bindings::BindingInstallers;
    use super::super::bootstrap::Bootstrap;
    pub(crate) use super::super::entry::load_worker;
    pub(crate) use super::super::loader::{WorkerLoader, WorkerResolver};
    use super::super::packaged::LoadedApp;
    use super::super::packaged_app::PackagedApp;
    use super::super::packaged_worker::PackagedWorker;
    pub(crate) use super::super::request::execute_request;
    pub(crate) use super::super::service_call::execute_service;
    pub(crate) use super::super::service_entry::Call;
    use super::{Dispatcher, Native};
    use crate::embedding::assembly::RuntimeApis;
    use crate::worker::worker_bundle::{RuntimeConfig, Service, WorkerBundle};

    /// A packaged Worker whose contexts get the runtime's APIs.
    pub(crate) type TestWorker = PackagedWorker<RuntimeApis>;

    /// The loader of `worker`'s modules, set on `runtime`.
    pub(crate) fn configure_worker_loader(runtime: &rquickjs::Runtime, worker: &WorkerBundle) {
        let loader = WorkerLoader::<RuntimeApis>::new(worker.clone(), None);
        runtime.set_loader(WorkerResolver, loader);
    }

    /// `bundle` as a Worker whose invocations get `config`.
    pub(crate) fn worker(bundle: WorkerBundle, config: RuntimeConfig) -> TestWorker {
        PackagedWorker::new(bundle, config)
    }

    /// The registry of an app whose Workers are `services`.
    pub(crate) fn registry(
        services: BTreeMap<String, Service>,
    ) -> Arc<Registry<PackagedApp<RuntimeApis>>> {
        let app = LoadedApp {
            services,
            assets: None,
            native: None,
        };
        Arc::new(Registry::new(PackagedApp::new(app)))
    }

    /// Evaluates the runtime bootstrap in `ctx`.
    pub(crate) fn initialize(ctx: &Ctx<'_>) -> rquickjs::Result<()> {
        let exports: Object = Module::import(ctx, super::super::loader::BOOTSTRAP)?.finish()?;
        exports.get::<_, Bootstrap>("bootstrap").map(drop)
    }

    /// A dispatcher of the Worker `bundle` alone.
    pub(crate) fn dispatcher(
        bundle: WorkerBundle,
        config: RuntimeConfig,
    ) -> Arc<Dispatcher<TestWorker>> {
        let assets = config.assets.clone();
        Dispatcher::new(worker(bundle, config), assets, None)
    }

    /// A dispatcher of the Worker `main` and the Tokamak worker `native`.
    pub(crate) fn dispatcher_with_native(
        main: (WorkerBundle, RuntimeConfig),
        native: (WorkerBundle, RuntimeConfig),
    ) -> Arc<Dispatcher<TestWorker>> {
        let assets = main.1.assets.clone();
        let native = Native {
            handlers: native.0.handlers.clone(),
            worker: worker(native.0, native.1),
        };
        Dispatcher::new(worker(main.0, main.1), assets, Some(native))
    }
}
