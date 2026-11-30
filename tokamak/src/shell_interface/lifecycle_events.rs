//! The shell's listener for lifecycle events.

use std::sync::Arc;

use super::event::Event;

/// Delivers events to the shell that started the runtime.
#[derive(Clone)]
pub(crate) struct Events(Arc<dyn Fn(Event) + Send + Sync>);

impl Events {
    pub(crate) fn new(listener: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Self(Arc::new(listener))
    }

    /// The listener of a runtime that is starting, told that it is.
    pub(crate) fn starting(listener: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let events = Self::new(listener);
        events.emit(Event::Starting);
        events
    }

    pub(crate) fn emit(&self, event: Event) {
        (self.0)(event);
    }
}
