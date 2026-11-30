//! Reading the read-only packaged bundle from the host's filesystem.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use super::error::{Error, ErrorKind, Result};
use super::path::encoded_name;
use super::types::{Bundle, DirectoryEntry, NodeType};

impl Bundle {
    /// Create a bundle view over a tokamak `bundle` directory.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            root: Arc::from(root),
        }
    }

    /// Whether `relative` names a file or a directory, or `None` when nothing
    /// exists there.
    pub(super) fn kind(&self, relative: &Path) -> Result<Option<NodeType>> {
        match fs::symlink_metadata(self.root.join(relative)) {
            Ok(metadata) => entry_kind(metadata.file_type()).map(Some),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::from_io(&error)),
        }
    }

    pub(super) fn metadata(&self, relative: &Path) -> Result<fs::Metadata> {
        let metadata = fs::symlink_metadata(self.root.join(relative))
            .map_err(|error| Error::from_io(&error))?;
        if !metadata.file_type().is_file() {
            return Err(Error::new(ErrorKind::IsDirectory));
        }
        Ok(metadata)
    }

    pub(super) fn read(&self, relative: &Path) -> Result<Vec<u8>> {
        self.metadata(relative)?;
        fs::read(self.root.join(relative)).map_err(|error| Error::from_io(&error))
    }

    pub(super) fn entries(&self, relative: &Path) -> Result<Vec<DirectoryEntry>> {
        let root = self.root.join(relative);
        let metadata = match fs::symlink_metadata(&root) {
            Ok(metadata) => metadata,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && relative.as_os_str().is_empty() =>
            {
                return Ok(Vec::new());
            }
            Err(error) => return Err(Error::from_io(&error)),
        };
        if !metadata.file_type().is_dir() {
            return Err(Error::new(ErrorKind::NotDirectory));
        }
        let mut entries = Vec::new();
        for entry in fs::read_dir(root).map_err(|error| Error::from_io(&error))? {
            let entry = entry.map_err(|error| Error::from_io(&error))?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::new(ErrorKind::InvalidPath))?;
            let file_type = entry.file_type().map_err(|error| Error::from_io(&error))?;
            let kind = entry_kind(file_type)?;
            entries.push(DirectoryEntry {
                name: encoded_name(&name),
                kind,
                device: false,
            });
        }
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(entries)
    }
}

/// The kind of a bundle entry, which is a file or a directory.
fn entry_kind(file_type: fs::FileType) -> Result<NodeType> {
    if file_type.is_file() {
        Ok(NodeType::File)
    } else if file_type.is_dir() {
        Ok(NodeType::Directory)
    } else {
        Err(Error::new(ErrorKind::Unsupported))
    }
}
