//! A packaged app, whose Workers the dispatcher runs.

use std::fmt::{self, Debug, Formatter};
use std::io;
use std::marker::PhantomData;
use std::sync::Arc;

use super::apis::Apis;
use super::packaged::{self, LoadedApp};
use super::packaged_worker::PackagedWorker;
use super::worker::{App, RecordedHandlers};
use crate::plugins::calls::PluginCalls;
use crate::services::bindings::Services;
use crate::shell_interface::config::Config;
use crate::worker::assets::Assets;
use crate::worker::quickjs::Error;

/// A packaged app whose Workers' contexts get the APIs `A`.
pub(crate) struct PackagedApp<A> {
    app: LoadedApp,
    apis: PhantomData<fn() -> A>,
}

impl<A> PackagedApp<A> {
    pub(crate) fn new(app: LoadedApp) -> Self {
        Self {
            app,
            apis: PhantomData,
        }
    }

    /// The packaged app `config` names, whose Workers reach the shell's
    /// plugins through `plugins`.
    ///
    /// # Errors
    ///
    /// Fails when the app cannot be read, or its bindings or stores are not
    /// usable.
    pub(crate) fn load<E>(config: &Config, plugins: &Arc<PluginCalls>) -> Result<Self, E>
    where
        E: From<io::Error> + From<Error> + From<crate::package::files::Error>,
    {
        match packaged::load(config, plugins) {
            Ok(app) => Ok(Self::new(app)),
            Err(error) => Err(error.into_error()),
        }
    }
}

impl<A> Debug for PackagedApp<A> {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        self.app.fmt(formatter)
    }
}

impl<A: Apis> App for PackagedApp<A> {
    type Worker = PackagedWorker<A>;

    fn worker(&self, name: &str, services: Arc<dyn Services>) -> Option<Self::Worker> {
        let service = self.app.services.get(name)?;
        Some(PackagedWorker::of_service(service, services))
    }

    fn assets(&self) -> Option<Arc<Assets>> {
        self.app.assets.clone()
    }

    fn native_handlers(&self) -> Option<RecordedHandlers> {
        self.app.native.clone()
    }
}
