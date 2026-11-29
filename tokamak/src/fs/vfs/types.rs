//! The values of the virtual filesystem: its limits, failures, node
//! descriptions and options.

use std::path::Path;
use std::sync::Arc;

/// Maximum size of one virtual file.
pub const MAX_FILE_SIZE: u64 = 128 * 1024 * 1024;

/// Maximum length of a virtual path in Unicode scalar values.
pub const MAX_PATH_LENGTH: usize = 4096;

/// Maximum number of non-empty path segments.
pub const MAX_PATH_SEGMENTS: usize = 48;

/// The kind of a virtual node.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NodeType {
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// A symbolic link.
    Symlink,
}

/// Metadata returned for a virtual node.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Stat {
    /// Node kind.
    pub kind: NodeType,
    /// File length in bytes.
    pub size: u64,
    /// Whether the node accepts ordinary writes.
    pub writable: bool,
    /// Whether the file is a synthetic device.
    pub device: bool,
}

/// One entry returned when reading a directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectoryEntry {
    /// Entry name, without its parent path.
    pub name: String,
    /// Entry kind.
    pub kind: NodeType,
    /// Whether the entry is a synthetic character device.
    pub device: bool,
}

/// The immutable bundle directory shared by virtual filesystem instances.
#[derive(Clone, Debug)]
pub struct Bundle {
    pub(super) root: Arc<Path>,
}

/// Options used when opening a virtual file.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpenOptions {
    /// Open for reading.
    pub read: bool,
    /// Open for writing.
    pub write: bool,
    /// Place writes at the end of the file.
    pub append: bool,
    /// Create a missing file.
    pub create: bool,
    /// Fail if the file already exists.
    pub exclusive: bool,
    /// Truncate an existing file after opening.
    pub truncate: bool,
}

/// Options used when copying a file or directory tree.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CopyOptions {
    /// Copy directories recursively.
    pub recursive: bool,
    /// Replace an existing destination.
    pub force: bool,
    /// Fail when the destination already exists.
    pub error_on_exist: bool,
    /// Follow symbolic links in the source.
    pub dereference: bool,
}
