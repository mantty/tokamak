//! The virtual filesystem's tree of nodes: files, directories and symbolic
//! links.

use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};

use indexmap::IndexMap;
use indexmap::map::Entry;

use super::error::{Error, ErrorKind, Result};
use super::file::FileNode;
use super::path::decoded_name;
use super::types::{Bundle, DirectoryEntry, NodeType, Stat};
use crate::sync::mutex::lock;

#[derive(Clone)]
pub(super) enum Node {
    File(FileNode),
    Directory(Directory),
    /// A symbolic link to an absolute path, shared by its hard links.
    Symlink(Arc<str>),
}

impl Node {
    /// The node at `relative` in `bundle`, or `None` when nothing exists there.
    fn bundled(bundle: &Bundle, relative: PathBuf) -> Result<Option<Self>> {
        let bundle = bundle.clone();
        Ok(bundle.kind(&relative)?.map(|kind| {
            if kind == NodeType::Directory {
                Self::Directory(Directory::Bundle { bundle, relative })
            } else {
                Self::File(FileNode::Bundle { bundle, relative })
            }
        }))
    }

    pub(super) fn kind(&self) -> NodeType {
        match self {
            Self::File(_) => NodeType::File,
            Self::Directory(_) => NodeType::Directory,
            Self::Symlink(_) => NodeType::Symlink,
        }
    }

    /// Whether `self` and `other` are one node, as hard links are.
    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File(file), Self::File(other)) => file.same(other),
            (Self::Directory(directory), Self::Directory(other)) => directory.same(other),
            (Self::Symlink(target), Self::Symlink(other)) => Arc::ptr_eq(target, other),
            _ => false,
        }
    }

    pub(super) fn as_directory(&self) -> Option<Directory> {
        match self {
            Self::Directory(directory) => Some(directory.clone()),
            _ => None,
        }
    }

    pub(super) fn stat(&self) -> Result<Stat> {
        match self {
            Self::File(file) => file.stat(),
            Self::Directory(directory) => Ok(Stat {
                kind: NodeType::Directory,
                size: 0,
                writable: directory.writable(),
                device: false,
            }),
            Self::Symlink(_) => Ok(Stat {
                kind: NodeType::Symlink,
                size: 0,
                writable: false,
                device: false,
            }),
        }
    }

    /// The file behind this node.
    pub(super) fn file(&self) -> Result<&FileNode> {
        match self {
            Self::File(file) => Ok(file),
            Self::Directory(_) => Err(Error::new(ErrorKind::IsDirectory)),
            Self::Symlink(_) => Err(Error::new(ErrorKind::Unsupported)),
        }
    }

    pub(super) fn is_device(&self) -> bool {
        matches!(self, Self::File(file) if file.is_device())
    }

    pub(super) fn size(&self) -> Result<u64> {
        Ok(self.stat()?.size)
    }
}

/// A directory. Memory and static directories list their entries in insertion
/// order, and removing an entry moves the last entry into its place, as
/// workerd's directories do.
#[derive(Clone)]
pub(super) enum Directory {
    Memory {
        entries: Arc<Mutex<IndexMap<String, Node>>>,
        writable: bool,
    },
    Bundle {
        bundle: Bundle,
        relative: PathBuf,
    },
    Static {
        entries: Arc<IndexMap<String, Node>>,
    },
}

impl Directory {
    /// The root of a filesystem: the read-only `bundle`, a fresh `/tmp` and
    /// the devices.
    pub(super) fn root(bundle: Bundle) -> Self {
        let entries = [
            ("bundle", Self::bundle(bundle, PathBuf::new())),
            ("tmp", Self::memory()),
            ("dev", shared_devices()),
        ];
        let entries = entries
            .into_iter()
            .map(|(name, directory)| (name.to_owned(), Node::Directory(directory)));
        Self::with_entries(false, entries.collect())
    }

    pub(super) fn memory() -> Self {
        Self::with_entries(true, IndexMap::new())
    }

    fn with_entries(writable: bool, entries: IndexMap<String, Node>) -> Self {
        Self::Memory {
            entries: Arc::new(Mutex::new(entries)),
            writable,
        }
    }

    fn bundle(bundle: Bundle, relative: PathBuf) -> Self {
        Self::Bundle { bundle, relative }
    }

    pub(super) fn lookup(&self, name: &str) -> Result<Option<Node>> {
        check_name(name)?;
        match self {
            Self::Memory { entries, .. } => Ok(lock(entries).get(name).cloned()),
            Self::Static { entries } => Ok(entries.get(name).cloned()),
            Self::Bundle { bundle, relative } => match decoded_name(name) {
                Some(name) => Node::bundled(bundle, relative.join(name)),
                None => Ok(None),
            },
        }
    }

    pub(super) fn entries(&self) -> Result<Vec<DirectoryEntry>> {
        match self {
            Self::Memory { entries, .. } => Ok(lock(entries).iter().map(directory_entry).collect()),
            Self::Static { entries } => Ok(entries.iter().map(directory_entry).collect()),
            Self::Bundle { bundle, relative } => bundle.entries(relative),
        }
    }

    pub(super) fn insert(&self, name: String, node: Node) -> Result<()> {
        let Self::Memory {
            entries,
            writable: true,
        } = self
        else {
            return Err(Error::new(ErrorKind::NotPermitted));
        };
        if name.is_empty() {
            return Err(Error::new(ErrorKind::InvalidPath));
        }
        match lock(entries).entry(name) {
            Entry::Occupied(_) => Err(Error::new(ErrorKind::AlreadyExists)),
            Entry::Vacant(entry) => {
                entry.insert(node);
                Ok(())
            }
        }
    }

    pub(super) fn remove(&self, name: &str) -> Result<Option<Node>> {
        check_name(name)?;
        match self {
            Self::Memory { entries, writable } if *writable => Ok(lock(entries).swap_remove(name)),
            _ => Err(Error::new(ErrorKind::NotPermitted)),
        }
    }

    pub(super) fn is_empty(&self) -> Result<bool> {
        Ok(self.entries()?.is_empty())
    }

    /// Whether `self` and `other` are one directory.
    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Memory { entries, .. }, Self::Memory { entries: other, .. }) => {
                Arc::ptr_eq(entries, other)
            }
            (Self::Static { entries }, Self::Static { entries: other }) => {
                Arc::ptr_eq(entries, other)
            }
            (
                Self::Bundle { relative, .. },
                Self::Bundle {
                    relative: other, ..
                },
            ) => relative == other,
            _ => false,
        }
    }

    pub(super) fn writable(&self) -> bool {
        match self {
            Self::Memory { writable, .. } => *writable,
            Self::Bundle { .. } | Self::Static { .. } => false,
        }
    }
}

pub(super) fn directory_entry((name, node): (&String, &Node)) -> DirectoryEntry {
    DirectoryEntry {
        name: name.clone(),
        kind: node.kind(),
        device: node.is_device(),
    }
}

fn shared_devices() -> Directory {
    static DEVICES: LazyLock<Directory> = LazyLock::new(|| Directory::Static {
        entries: Arc::new(
            FileNode::devices()
                .map(|(name, file)| (name.to_owned(), Node::File(file)))
                .collect(),
        ),
    });
    DEVICES.clone()
}

/// Fails for the empty name a trailing slash leaves, as workerd fails, without
/// a system error, to build a path from it.
fn check_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(Error::new(ErrorKind::Internal));
    }
    Ok(())
}
