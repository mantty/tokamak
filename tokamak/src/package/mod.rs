//! The format of a packaged app, the reading and writing of its files, and the
//! compiling of a Worker's modules to bytecode.

pub(crate) mod compiler;
pub mod entry_points;
pub(crate) mod files;
pub(crate) mod format;
