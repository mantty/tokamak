use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rquickjs::class::Trace;
use rquickjs::{AsyncContext, AsyncRuntime, Class, Ctx, Function, JsLifetime, Promise};

use super::failure::{finish_promise, global, js_error, js_exception};
use crate::js_interop::typed::JsFunction;
use crate::request_model::handler::Lifetime;
use crate::services::bindings::{Scope, Streams};
use crate::worker::event_loop::AwaitedPromise;
use crate::worker::quickjs::Error;

/// An invocation's registered work and execution deadline.
pub(super) struct Invocation {
    pub(super) lifetime: Lifetime,
    retained: AtomicUsize,
    background: OnceLock<Instant>,
    caller_interrupted: AtomicBool,
    streams: Arc<Streams>,
}

impl Invocation {
    /// An invocation that lasts for `lifetime`, and the scope of the service
    /// calls it makes.
    pub(super) fn start(lifetime: &Lifetime) -> (Scope, Arc<Self>) {
        let services = Scope::within(lifetime);
        let invocation = Arc::new(Self {
            lifetime: lifetime.clone(),
            retained: AtomicUsize::new(0),
            background: OnceLock::new(),
            caller_interrupted: AtomicBool::new(false),
            streams: Arc::clone(&services.streams),
        });
        (services, invocation)
    }

    pub(super) fn interrupted(&self) -> bool {
        if self.lifetime.expired() {
            return true;
        }
        if let Some(deadline) = self.background.get() {
            return Instant::now() >= *deadline;
        }
        if self.lifetime.caller.is_cancelled() {
            if self.retained.load(Ordering::Acquire) == 0 && !self.streams.active() {
                self.caller_interrupted.store(true, Ordering::Release);
                return true;
            }
            return self.background_deadline() <= Instant::now();
        }
        false
    }

    pub(super) fn caller_interrupted(&self) -> bool {
        self.caller_interrupted.load(Ordering::Acquire)
    }

    pub(super) fn background_deadline(&self) -> Instant {
        *self
            .background
            .get_or_init(|| self.lifetime.background_deadline())
    }

    pub(super) fn track_wait_until<'js>(
        self: &Arc<Self>,
        ctx: &Ctx<'js>,
        track: &JsFunction<'js, (Class<'js, WaitUntilObserver>,)>,
    ) -> Result<(), Error> {
        let observer = WaitUntilObserver {
            invocation: Arc::clone(self),
        };
        Class::instance(ctx.clone(), observer)
            .and_then(|observer| track.call((observer,)))
            .map_err(|error| js_exception(ctx, "waitUntil observer", error))
    }

    pub(super) async fn finish(
        &self,
        runtime: &AsyncRuntime,
        context: &AsyncContext,
        awaited: &AwaitedPromise,
        cleanup: impl Future<Output = ()> + Send,
    ) -> Result<(), Error> {
        let deadline = self.background_deadline();
        let drain = context.async_with(async |ctx| {
            cleanup.await;
            drain_wait_until(&ctx).await
        });
        tokio::select! {
            result = crate::worker::event_loop::run(runtime, awaited, drain) => result,
            () = tokio::time::sleep_until(deadline.into()) => Err(Error::Engine("Worker waitUntil deadline exceeded".into())),
            () = self.lifetime.stopped.cancelled() => Ok(()),
        }
    }
}

async fn drain_wait_until(ctx: &Ctx<'_>) -> Result<(), Error> {
    let drain: Function = global(ctx, "__tokamak_drain_wait_until")?;
    let pending: Promise = drain
        .call(())
        .map_err(|error| js_error("waitUntil", error))?;
    finish_promise(ctx, pending, "waitUntil").await
}

/// Counts an invocation's `waitUntil` work that has not settled.
#[derive(Trace, JsLifetime)]
#[rquickjs::class]
pub(crate) struct WaitUntilObserver {
    #[qjs(skip_trace)]
    invocation: Arc<Invocation>,
}

#[tokamak_macros::js_methods]
#[rquickjs::methods]
impl WaitUntilObserver {
    /// Counts work that starts when `pending`, else work that settles.
    pub fn observe(&self, pending: bool) {
        if pending {
            self.invocation.retained.fetch_add(1, Ordering::AcqRel);
        } else {
            self.invocation.retained.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// How an invocation's lifetime ends.
impl Lifetime {
    pub(crate) fn background_deadline(&self) -> Instant {
        let maximum = Instant::now() + Duration::from_secs(30);
        self.deadline
            .map_or(maximum, |deadline| deadline.min(maximum))
    }

    pub(crate) fn expired(&self) -> bool {
        self.stopped.is_cancelled()
            || self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
    }

    pub(crate) async fn cancelled(&self) {
        tokio::select! {
            () = self.caller.cancelled() => {},
            () = self.terminated() => {},
        }
    }

    pub(crate) async fn terminated(&self) {
        let expiry = async {
            match self.deadline {
                Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = self.stopped.cancelled() => {},
            () = expiry => {},
        }
    }
}
