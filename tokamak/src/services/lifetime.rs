use super::messages::Streams;
use crate::request_model::handler::Lifetime;
use std::sync::Arc;

/// Outbound calls belong to their invoking worker, including its waitUntil work.
pub(crate) struct Scope {
    pub(crate) lifetime: Lifetime,
    pub(crate) streams: Arc<Streams>,
}

impl Scope {
    pub(crate) fn within(lifetime: &Lifetime) -> Self {
        Self {
            lifetime: Lifetime {
                caller: lifetime.stopped.child_token(),
                ..lifetime.clone()
            },
            streams: Arc::new(Streams::default()),
        }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        self.streams.cancel();
        self.lifetime.caller.cancel();
    }
}
