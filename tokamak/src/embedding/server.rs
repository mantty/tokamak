//! Application lifecycle and packaged-worker startup.

pub use crate::shell_interface::config::{Config, DevelopmentConfig};

use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::gateway;
use crate::plugins::calls::PluginCalls;
use crate::request_model::handler::Handler;
use crate::shell_interface::event::Event;
use crate::shell_interface::lifecycle_events::Events;
use crate::tls::certificates::Certificates;
use crate::worker::linked_parts;

use super::error::{Error, Result};

/// A running tokamak service.
///
/// Dropping the runtime stops request handling and background renewal.
#[derive(Debug)]
pub struct Runtime {
    host: String,
    certificates: Arc<Certificates>,
    plugins: Arc<PluginCalls>,
    gateway: gateway::server::Runtime,
}

impl Runtime {
    /// Start a runtime that forwards requests to a host development server.
    ///
    /// The host connection is supplied by the development supervisor. The
    /// runtime does not start or inspect the host framework process.
    ///
    /// # Errors
    ///
    /// Returns an error when the app was linked without the development part,
    /// or when certificates, the proxy endpoint, or the gateway cannot start.
    pub fn start_development(
        config: DevelopmentConfig,
        listener: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self> {
        let development = linked_parts::development().ok_or_else(|| {
            io::Error::other(
                "the app starts in development, but its runtime was linked without development",
            )
        })?;
        let events = Events::starting(listener);
        let certificates = Arc::new(Certificates::start(config.state_dir, config.host.clone())?);
        let plugins = PluginCalls::new(config.plugins);
        let handler = development(&config.proxy, Arc::clone(&plugins))?;
        Self::new(events, config.host, certificates, handler, plugins)
    }

    /// Starts a runtime for the packaged app `config` names, served by the
    /// handler that `handler` makes for the app and its plugin calls. The
    /// app's stage is `background` until [`Runtime::deliver_start`].
    pub(crate) fn start_with(
        config: Config,
        listener: impl Fn(Event) + Send + Sync + 'static,
        handler: impl FnOnce(&Config, &Arc<PluginCalls>) -> Result<Arc<dyn Handler>>,
    ) -> Result<Self> {
        let events = Events::starting(listener);
        let certificates = Arc::new(Certificates::start(
            config.state_dir.clone(),
            config.host.clone(),
        )?);
        let plugins = PluginCalls::new(config.plugins.clone());
        let handler = handler(&config, &plugins)?;
        Self::new(events, config.host, certificates, handler, plugins)
    }

    /// A runtime whose gateway serves `handler` with `certificates`, which it
    /// renews, and reports to `events`.
    fn new(
        events: Events,
        host: String,
        certificates: Arc<Certificates>,
        handler: Arc<dyn Handler>,
        plugins: Arc<PluginCalls>,
    ) -> Result<Self> {
        let gateway = gateway::server::Runtime::start(
            handler,
            Arc::clone(&certificates),
            host.clone(),
            events,
        )?;
        Ok(Self {
            host,
            certificates,
            plugins,
            gateway,
        })
    }

    /// The host the `WebView` loads.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The loopback port the gateway bound.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.gateway.port()
    }

    /// Wait for the loopback gateway to respond and return its current port.
    ///
    /// # Errors
    ///
    /// Returns an error when the gateway does not recover within its timeout.
    pub fn restore_gateway(&self) -> Result<u16> {
        Ok(self.gateway.restore_gateway()?)
    }

    /// Wait up to `timeout` for the gateway's port to differ from `known`, and
    /// return its port. The gateway moves only when it loses its port; a shell
    /// then routes its `WebView` through the new port before loading again.
    /// The port is 0 once the gateway lost its port and could not bind another.
    #[must_use]
    pub fn wait_for_port_change(&self, known: u16, timeout: Duration) -> u16 {
        self.gateway.wait_for_port_change(known, timeout)
    }

    /// Record whether the app starts in the `foreground`, and deliver
    /// `_onStart` with it in the background. A shell calls it once, after the
    /// platform's launch.
    pub fn deliver_start(&self, foreground: bool) {
        self.plugins.set_foreground(foreground);
        self.gateway.deliver_start(foreground);
    }

    /// Deliver an event to the Tokamak worker's handler `name`, with the
    /// event's encoded data, and return the handler's encoded reply, which is
    /// empty when it returns nothing. A lifecycle handler is a member of the
    /// worker's class, such as `_onResume`; a plugin's is `<plugin>.<event>`,
    /// the function `<event>` in the class's `_<plugin>` property.
    ///
    /// Blocks until the handler and its `waitUntil` promises settle, or
    /// `timeout` passes. Events wait for `_onStart`, apart from `_beforeStart`,
    /// which a shell emits inside the platform's launch. `_onResume` and
    /// `_onSuspend` are delivered one at a time, so a shell emits them from
    /// one thread to keep their order, each after [`Runtime::set_foreground`]
    /// reports a change. No Worker runs for a handler the app's build did not
    /// record, or in an app without a Tokamak worker.
    ///
    /// # Errors
    ///
    /// Returns an error when `name` is `_onStart`, the Worker cannot run, or
    /// `timeout` passes before the handler returns.
    pub fn emit(&self, name: &str, event: &[u8], timeout: Duration) -> Result<Vec<u8>> {
        self.gateway
            .emit(name, event, timeout)
            .map_err(Error::Event)
    }

    /// What the app serves at `path`, as the `WebView` would load it: a
    /// packaged asset, the Worker's response, or in development the host
    /// server's. Plugins read the files an app ships through it.
    ///
    /// # Errors
    ///
    /// Returns an error when `path` does not start with `/`, the app answers
    /// with a status outside 200 to 299, or the body does not arrive within
    /// `timeout`.
    pub fn fetch(&self, path: &str, timeout: Duration) -> Result<Vec<u8>> {
        self.gateway
            .fetch(path, Instant::now() + timeout)
            .map_err(Error::Fetch)
    }

    /// Record whether the app is in the foreground, which the Worker's
    /// `getLifecycleStage()` reports from then on, and return whether that
    /// changed. A shell calls it as the platform reports each change, and
    /// emits `_onResume` or `_onSuspend` when it returns true.
    pub fn set_foreground(&self, foreground: bool) -> bool {
        self.plugins.set_foreground(foreground)
    }

    /// Whether the app is in the foreground, as last recorded. The shells'
    /// plugin hosts read it to decide whether a prompt can show.
    #[must_use]
    pub fn is_foreground(&self) -> bool {
        self.plugins.is_foreground()
    }

    /// Pass a plugin's encoded result to the Worker's call or subscription
    /// `id`, as the shell's [`crate::PluginHandler`] answers it. The runtime ignores
    /// results for calls and subscriptions that have ended.
    pub fn reply(&self, id: u64, result: crate::PluginReply) {
        self.plugins.reply(id, result);
    }

    /// Ask the Worker for the next chunk of the body of the call `id`, which
    /// arrives through [`crate::PluginHandler::chunk`]. A shell pulls one chunk at a
    /// time; the runtime ignores pulls for calls that have ended.
    pub fn pull(&self, id: u64) {
        self.plugins.pull(id);
    }

    /// Certificate material for the shell's TLS challenge callbacks.
    #[must_use]
    pub fn certificates(&self) -> Arc<Certificates> {
        Arc::clone(&self.certificates)
    }
}

#[cfg(test)]
mod tests {
    use crate::embedding::server::Runtime;
    use crate::shell_interface::config::{DevProxyConfig, DevelopmentConfig};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    // Unit test executables do not export the development part's entry point,
    // as an app built for release does not.
    #[test]
    fn refuses_development_when_linked_without_development() -> TestResult {
        let directory = tempfile::tempdir()?;

        let error = Runtime::start_development(
            DevelopmentConfig {
                state_dir: directory.path().join("state"),
                host: "example.tokamak.local".to_owned(),
                proxy: DevProxyConfig {
                    endpoint: "http://127.0.0.1:1".to_owned(),
                    session_token: "token".to_owned(),
                },
                plugins: None,
            },
            |_| {},
        )
        .err()
        .ok_or("the development runtime started")?;

        assert!(
            error.to_string().contains("linked without development"),
            "{error}"
        );
        assert!(!directory.path().join("state").exists());
        Ok(())
    }
}
