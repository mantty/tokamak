//! A Worker's calls on another packaged Worker: the binding the caller holds,
//! and the values and streams that cross between the two.

pub(crate) mod bindings;
mod lifetime;
mod messages;
