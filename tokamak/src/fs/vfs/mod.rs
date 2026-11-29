//! The request-scoped virtual filesystem exposed to Workers.

mod bundle;
mod error;
mod file;
mod links;
mod nodes;
mod open_files;
mod path;
mod resolution;
#[cfg(test)]
mod tests;
mod types;
mod virtual_filesystem;

pub use error::{Code, Error, ErrorKind, Result};
#[cfg(test)]
use path::join_child;
pub(super) use path::{escape_at, escaped_in_names, normalized_path, push_escape};
pub use types::{
    Bundle, CopyOptions, DirectoryEntry, MAX_PATH_LENGTH, MAX_PATH_SEGMENTS, NodeType, OpenOptions,
    Stat,
};
pub use virtual_filesystem::VirtualFileSystem;
