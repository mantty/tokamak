//! The shell's plugins as the runtime calls them: the interface a shell
//! implements, and the replies it gives.

use serde_json::json;

/// The shell's plugins, which run the Worker's calls and subscriptions.
///
/// The shell answers each with [`crate::Runtime::reply`]: once for a call,
/// and once per value for a subscription until a result is `done` or the
/// runtime cancels. The runtime calls these methods on its own threads,
/// and they must return promptly.
pub trait PluginHandler: Send + Sync {
    /// Whether the shell implements `method` of `plugin`. The runtime rejects
    /// calls and subscriptions to the methods it does not implement with
    /// `NotSupportedError`, without passing them to the shell.
    fn implements(&self, _plugin: &str, _method: &str) -> bool {
        true
    }

    /// Calls `method` of `plugin` with its encoded arguments.
    fn call(&self, id: u64, plugin: &str, method: &str, arguments: &[u8]);

    /// Calls `method` of `plugin` with its encoded arguments and a body of
    /// bytes, whose chunks the shell pulls one at a time with
    /// [`crate::Runtime::pull`].
    fn call_with_body(&self, id: u64, plugin: &str, method: &str, arguments: &[u8]);

    /// Passes the chunk of the call `id`'s body that the shell pulled.
    fn chunk(&self, id: u64, chunk: &PluginReply);

    /// Subscribes to `method` of `plugin` with its encoded arguments.
    fn subscribe(&self, id: u64, plugin: &str, method: &str, arguments: &[u8]);

    /// Cancels the pending call or subscription `id`, releasing its resources.
    fn cancel(&self, id: u64);
}

/// Encoded bytes or an encoded error, and whether they are the last.
///
/// A native endpoint's results, and the chunks of a call's body, travel as
/// these.
#[derive(Clone, Debug)]
pub struct PluginReply {
    /// Endpoint-owned encoding, passed through the host without interpretation.
    pub payload: Vec<u8>,
    /// Whether the payload encodes an error.
    pub failed: bool,
    /// Whether the call, subscription or body has finished.
    pub done: bool,
}

impl std::fmt::Debug for dyn PluginHandler {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PluginHandler")
    }
}

/// A failed result, which ends a subscription.
pub(crate) fn error(name: &str, message: &str) -> PluginReply {
    PluginReply {
        payload: json!({ "name": name, "message": message })
            .to_string()
            .into_bytes(),
        failed: true,
        done: true,
    }
}
