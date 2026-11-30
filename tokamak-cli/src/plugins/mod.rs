//! The project's native plugins: finding and staging them, pinning their native
//! dependencies, and the `tok plugin` commands.

pub(crate) mod discovery;
pub(crate) mod lock;
pub(crate) mod plugin_api;
pub(crate) mod scaffold;
