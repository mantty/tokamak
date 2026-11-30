//! What every store shares: where it keeps its data, and how it is opened.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Files of a store kept in one SQLite database.
pub(super) const SQLITE_FILES: [&str; 4] =
    [".sqlite", ".sqlite-wal", ".sqlite-shm", ".sqlite-journal"];

/// A store opened from its location.
pub(super) trait Open: Sized {
    /// The suffix that follows a store's ID in the name of its location.
    const SUFFIX: &'static str;
    /// The suffixes that follow a store's ID in the names of its entries in
    /// its kind's directory.
    const FILES: &'static [&'static str];

    fn open(location: &Location) -> Result<Self, String>;
}

/// Where a store keeps its data, and a directory for its temporary files,
/// which device backups leave out.
#[derive(Debug)]
pub(super) struct Location {
    pub(super) path: PathBuf,
    pub(super) scratch: PathBuf,
}

pub(super) fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Delete every entry of `directory` whose name `keep` rejects.
pub(super) fn remove_entries(directory: &Path, keep: impl Fn(&str) -> bool) -> io::Result<()> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(&keep) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            fs::remove_dir_all(path)?;
        } else {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}
