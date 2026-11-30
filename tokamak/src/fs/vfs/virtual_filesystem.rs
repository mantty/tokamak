#![allow(clippy::missing_errors_doc)]

//! A small in-memory filesystem for the tokamak Worker contract.

use super::error::{Error, ErrorKind, Result};
use super::file::FileNode;
use super::nodes::{Directory, Node};
use super::open_files::OpenFiles;
use super::path::{
    absolute_components, join_child, normalized_path, path_from_components, random_suffix,
};
use super::resolution::{Root, missing_at, split_name};
use super::types::{Bundle, DirectoryEntry, OpenOptions, Stat};

/// A request-owned virtual filesystem.
pub struct VirtualFileSystem {
    pub(super) root: Root,
    /// The open files.
    pub files: OpenFiles,
    working_directory: String,
}

impl VirtualFileSystem {
    /// Create a filesystem with a shared readonly bundle and fresh `/tmp`.
    #[must_use]
    pub fn new(bundle: Bundle) -> Self {
        Self {
            root: Root(Directory::root(bundle)),
            files: OpenFiles::new(),
            working_directory: "/bundle".to_owned(),
        }
    }

    /// The directory relative paths resolve against.
    #[must_use]
    pub fn working_directory(&self) -> &str {
        &self.working_directory
    }

    /// Make the directory `path` names, relative to the working directory,
    /// the working directory. Errors name the directory without its leading
    /// slash.
    pub fn change_directory(&mut self, path: &str) -> Result<()> {
        if path.is_empty() {
            return Err(Error::new(ErrorKind::NotFound));
        }
        let mut components = if path.starts_with('/') {
            Vec::new()
        } else {
            absolute_components(&self.working_directory)?
        };
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." => components
                    .pop()
                    .map(drop)
                    .ok_or_else(|| Error::new(ErrorKind::Internal))?,
                part => components.push(part.to_owned()),
            }
        }
        let named = components.join("/");
        match self.root.resolve(&path_from_components(&components), true) {
            Ok(Node::Directory(_)) => {
                self.working_directory = path_from_components(&components);
                Ok(())
            }
            Ok(_) => Err(Error::new(ErrorKind::NotDirectory).at(named)),
            Err(error) => Err(error.at(named)),
        }
    }

    /// Read a file completely.
    pub fn read_file(&self, path: &str) -> Result<Vec<u8>> {
        self.root
            .resolve(path, true)
            .map_err(|error| missing_at(error, path))?
            .file()?
            .read_all()
    }

    /// Return metadata, following the final symbolic link.
    pub fn stat(&self, path: &str) -> Result<Stat> {
        self.root.resolve(path, true)?.stat()
    }

    /// Open a file and return its descriptor. Failures name `path`.
    pub fn open(&mut self, path: &str, options: OpenOptions) -> Result<u32> {
        self.opened_node(path, options)
            .and_then(|node| self.files.open(node, options))
            .map_err(|error| error.at(path))
    }

    /// The node `path` names for opening, as workerd's `openFd` finds it: its
    /// parent must be a directory, and a missing file is created with
    /// `options.create`.
    fn opened_node(&self, path: &str, options: OpenOptions) -> Result<Node> {
        if !options.read && !options.write {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        let mut components = absolute_components(path)?;
        let name = components.pop();
        let parent = self.root.directory(components)?;
        match self.root.lookup(path)? {
            Some(_) if options.create && options.exclusive => {
                Err(Error::new(ErrorKind::AlreadyExists))
            }
            Some(node) => Ok(node),
            None if !options.create => Err(Error::new(ErrorKind::NotFound)),
            None => {
                let name = name.ok_or_else(|| Error::new(ErrorKind::InvalidInput))?;
                if parent.lookup(&name)?.is_some() {
                    // A symbolic link that leads nowhere is not replaced.
                    return Err(Error::new(ErrorKind::Failed));
                }
                let node = Node::File(FileNode::memory());
                parent.insert(name, node.clone())?;
                Ok(node)
            }
        }
    }

    /// Return metadata without following the final symbolic link.
    pub fn lstat(&self, path: &str) -> Result<Stat> {
        self.root.resolve(path, false)?.stat()
    }

    /// List a directory in the order its entries are stored.
    pub fn read_dir(&self, path: &str) -> Result<Vec<DirectoryEntry>> {
        self.root.listed_directory(path)?.entries()
    }

    /// List a directory tree depth first, each directory in its stored order,
    /// descending into symbolic links to directories under the link's path.
    /// Entries are named below `path` normalized.
    pub fn walk(&self, path: &str) -> Result<Vec<(String, DirectoryEntry)>> {
        let directory = self.root.listed_directory(path)?;
        let base = normalized_path(path)?;
        let mut entries = Vec::new();
        self.walk_directory(&base, &directory, &mut vec![base.clone()], &mut entries)?;
        Ok(entries)
    }

    /// Check whether a path satisfies the requested access mode.
    pub fn access(&self, path: &str, mode: u32) -> Result<()> {
        if mode & !7 != 0 {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        if mode & 1 != 0 {
            return Err(Error::new(ErrorKind::NotFound));
        }
        let stat = self.stat(path)?;
        if mode & 2 != 0 && !stat.writable {
            return Err(Error::new(ErrorKind::NotFound));
        }
        Ok(())
    }

    /// Create a directory, leaving an existing directory alone. A recursive
    /// call also creates missing parents and, as workerd's does, returns the
    /// first parent it created.
    pub fn mkdir(&mut self, path: &str, recursive: bool) -> Result<Option<String>> {
        let components = absolute_components(path)?;
        if self.is_existing_directory(path)? {
            return Ok(None);
        }
        if recursive {
            return self.mkdir_recursive(&components);
        }
        let (base, name) = split_name(path)?;
        let parent = self
            .root
            .directory(base)
            .map_err(|error| match error.kind() {
                ErrorKind::NotDirectory => error,
                _ => error.at(&name),
            })?;
        parent.insert(name, Node::Directory(Directory::memory()))?;
        Ok(None)
    }

    /// Write `data` as the content of the file `path` names, creating the file
    /// when it is missing, as workerd's `writeAll` does: `append` writes after
    /// the existing content, and `exclusive` fails when the file exists.
    /// Returns the number of bytes written.
    pub fn write_file(
        &mut self,
        path: &str,
        data: &[u8],
        append: bool,
        exclusive: bool,
    ) -> Result<usize> {
        let node = match self.root.resolve(path, true) {
            Ok(_) if exclusive => return Err(Error::new(ErrorKind::AlreadyExists)),
            Ok(node) => node,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let (base, name) = split_name(path)?;
                let parent = self
                    .root
                    .directory(base)
                    .map_err(|error| missing_at(error, path))?;
                if !parent.writable() {
                    return Err(Error::new(ErrorKind::NotPermitted));
                }
                let file = FileNode::memory();
                let written = file.write(0, data, false)?;
                parent.insert(name, Node::File(file))?;
                return Ok(written);
            }
            Err(error) => return Err(error),
        };
        let file = node.file()?;
        if !file.writable() {
            return Err(Error::new(ErrorKind::NotPermitted));
        }
        if !append {
            file.resize(0)?;
        }
        file.write(0, data, append)
    }

    /// Remove the entry `path` names without following a final symbolic
    /// link, as workerd's `rm` does: a missing entry is left alone unless
    /// `directory_only`, and a directory that is not empty needs `recursive`.
    pub fn remove(&mut self, path: &str, recursive: bool, directory_only: bool) -> Result<()> {
        let (base, name) = split_name(path)?;
        let parent = self.root.directory(base).map_err(|error| error.at(&name))?;
        if !parent.writable() {
            return Err(Error::new(ErrorKind::NotPermitted));
        }
        let node = parent.lookup(&name)?;
        if directory_only {
            match node {
                None => return Err(Error::new(ErrorKind::NotFound).at(&name)),
                Some(Node::Directory(_)) => {}
                Some(_) => return Err(Error::new(ErrorKind::NotDirectory)),
            }
        }
        match node {
            Some(Node::Directory(directory)) if !recursive && !directory.is_empty()? => {
                Err(Error::new(ErrorKind::NotEmpty).at(&name))
            }
            Some(_) => parent.remove(&name).map(drop),
            None => Ok(()),
        }
    }

    /// Remove a regular file or symbolic link.
    pub fn remove_file(&mut self, path: &str) -> Result<()> {
        let not_found =
            |name: &str| Error::with_message(ErrorKind::NotFound, "File not found").at(name);
        let (base, name) = split_name(path)?;
        let parent = self
            .root
            .directory(base)
            .map_err(|error| match error.kind() {
                ErrorKind::NotFound => not_found(&name),
                ErrorKind::NotDirectory => {
                    Error::with_message(ErrorKind::NotDirectory, "Parent path is not a directory")
                }
                _ => error,
            })?;
        match parent.lookup(&name)? {
            None => Err(not_found(&name)),
            Some(Node::Directory(_)) => Err(Error::with_message(
                ErrorKind::IsDirectory,
                "Cannot unlink a directory",
            )),
            Some(_) => parent.remove(&name).map(drop),
        }
    }

    /// Whether `path` names a directory, without following symbolic links,
    /// as workerd's `mkdir` checks first: anything else there already exists.
    fn is_existing_directory(&self, path: &str) -> Result<bool> {
        match self.root.resolve(path, false) {
            Ok(Node::Directory(_)) => Ok(true),
            Ok(_) => Err(Error::new(ErrorKind::AlreadyExists)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Create a unique temporary directory below an existing parent, named
    /// `prefix` and a suffix, as workerd's `mkdir` does for `mkdtemp`. `None`
    /// when `prefix` names a directory, which that `mkdir` leaves alone.
    pub fn make_temp_dir(&mut self, prefix: &str) -> Result<Option<String>> {
        if self.is_existing_directory(prefix)? {
            return Ok(None);
        }
        let (mut components, name) = split_name(prefix)?;
        let parent = self
            .root
            .directory(components.clone())
            .map_err(|error| missing_at(error, &name))?;
        let mut suffix = [0_u8; 6];
        for _ in 0..100 {
            getrandom::fill(&mut suffix)
                .map_err(|error| Error::with_message(ErrorKind::Entropy, error.to_string()))?;
            let candidate = format!("{name}{}", random_suffix(&suffix));
            if parent.lookup(&candidate)?.is_none() {
                parent.insert(candidate.clone(), Node::Directory(Directory::memory()))?;
                components.push(candidate);
                return Ok(Some(path_from_components(&components)));
            }
        }
        Err(Error::new(ErrorKind::AlreadyExists))
    }

    /// Truncate a path.
    pub fn truncate(&mut self, path: &str, size: u64) -> Result<()> {
        self.root
            .resolve(path, true)
            .map_err(|error| missing_at(error, path))?
            .file()?
            .resize(size)
    }

    fn mkdir_recursive(&mut self, components: &[String]) -> Result<Option<String>> {
        let Some((name, parents)) = components.split_last() else {
            return Ok(None);
        };
        let mut current = self.root.0.clone();
        let mut created = None;
        for (index, component) in parents.iter().enumerate() {
            let node = match current.lookup(component)? {
                Some(Node::Symlink(_)) => {
                    self.root.lookup_components(components[..=index].to_vec())?
                }
                node => node,
            };
            current = match node {
                Some(Node::Directory(directory)) => directory,
                Some(_) => return Err(Error::new(ErrorKind::NotDirectory)),
                None => {
                    let child = Directory::memory();
                    current.insert(component.clone(), Node::Directory(child.clone()))?;
                    created.get_or_insert_with(|| path_from_components(&components[..=index]));
                    child
                }
            };
        }
        current.insert(name.clone(), Node::Directory(Directory::memory()))?;
        Ok(created)
    }

    /// Appends the tree below `directory`, reached at `path`, to `entries`.
    /// `ancestors` holds the real paths of the directories being walked, which
    /// a symbolic link may not lead back to.
    fn walk_directory(
        &self,
        path: &str,
        directory: &Directory,
        ancestors: &mut Vec<String>,
        entries: &mut Vec<(String, DirectoryEntry)>,
    ) -> Result<()> {
        for entry in directory.entries()? {
            let child = join_child(path, &entry.name);
            entries.push((child.clone(), entry));
            let Ok(Node::Directory(child_directory)) = self.root.resolve(&child, true) else {
                continue;
            };
            let real_path = path_from_components(&self.root.resolve_with_path(&child)?.1);
            if ancestors.contains(&real_path) {
                return Err(Error::new(ErrorKind::SymlinkLoop));
            }
            ancestors.push(real_path);
            self.walk_directory(&child, &child_directory, ancestors, entries)?;
            ancestors.pop();
        }
        Ok(())
    }
}
