//! A Worker and an app, as running their invocations needs them.

use std::collections::BTreeSet;
use std::fmt::Debug;
use std::io;
use std::sync::Arc;

use rquickjs::loader::{Loader, Resolver};
use rquickjs::{Ctx, Object};

use crate::services::bindings::{Scope, Services};
use crate::worker::assets::Assets;
use crate::worker::quickjs::Error;

/// A Worker whose invocations can be run. Each invocation runs in a runtime
/// and context of its own, which the Worker fills.
pub(crate) trait Worker {
    /// The resolver and the loader of the modules the Worker's code imports.
    fn modules(&self) -> (impl Resolver + 'static, impl Loader + 'static);

    /// Gives `ctx` the Worker's globals and bindings, with its service calls
    /// in `services`, and returns the runtime bootstrap, whose functions are
    /// the routes into the runtime.
    fn prepare<'js>(&self, ctx: &Ctx<'js>, services: &Scope) -> Result<Object<'js>, Error>;

    /// The bytes of the Worker's entry module.
    fn entry_module(&self) -> io::Result<Vec<u8>>;
}

/// An app whose requests and events can be dispatched.
pub(crate) trait App: Debug + Send + Sync + 'static {
    /// A Worker of the app.
    type Worker: Worker + Send + Sync + 'static;

    /// The Worker of the service `name`, whose own service calls `services`
    /// runs.
    fn worker(&self, name: &str, services: Arc<dyn Services>) -> Option<Self::Worker>;

    /// The app's static assets, which answer a request before its Worker.
    fn assets(&self) -> Option<Arc<Assets>>;

    /// The handlers recorded for the app's Tokamak worker, when it has one.
    fn native_handlers(&self) -> Option<RecordedHandlers>;
}

/// The handlers an app's build recorded for a Worker. A Worker whose build
/// recorded none runs for every event.
pub(crate) type RecordedHandlers = Option<Arc<BTreeSet<String>>>;
