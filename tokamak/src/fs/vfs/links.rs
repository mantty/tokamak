#![allow(clippy::missing_errors_doc)]

//! Renaming, copying and linking.

use super::error::{Error, ErrorKind, Result};
use super::nodes::{Directory, Node};
use super::path::{absolute_components, normalized_path};
use super::resolution::{missing_at, split_name};
use super::types::{CopyOptions, MAX_PATH_SEGMENTS};
use super::virtual_filesystem::VirtualFileSystem;

/// A copy of the file or symbolic link `node`, as workerd's `cp` makes one:
/// a file's content is copied, and a symbolic link is shared.
fn copied(node: &Node) -> Result<Node> {
    match node {
        Node::File(file) => Ok(Node::File(file.copied()?)),
        node => Ok(node.clone()),
    }
}

/// Creates the directories `names` name, each in the one before, in
/// `parent`, returning the last.
fn create_directories(parent: &Directory, names: &[String]) -> Result<Node> {
    if !parent.writable() {
        return Err(Error::new(ErrorKind::NotPermitted));
    }
    let mut current = parent.clone();
    for name in names {
        let child = Directory::memory();
        current.insert(name.clone(), Node::Directory(child.clone()))?;
        current = child;
    }
    Ok(Node::Directory(current))
}

/// Rejects replacing the directory `replaced` with a non-directory.
fn check_file_replacement(replaced: Option<&Node>) -> Result<()> {
    match replaced {
        Some(Node::Directory(_)) => Err(Error::new(ErrorKind::IsDirectory)),
        _ => Ok(()),
    }
}

/// Rejects replacing a non-directory or a non-empty directory `replaced`
/// with a directory.
fn check_directory_replacement(replaced: Option<&Node>) -> Result<()> {
    match replaced {
        Some(Node::Directory(directory)) if !directory.is_empty()? => {
            Err(Error::new(ErrorKind::NotEmpty))
        }
        Some(Node::File(_) | Node::Symlink(_)) => Err(Error::new(ErrorKind::NotDirectory)),
        _ => Ok(()),
    }
}

/// Puts `node` in `parent` under `name`, first removing the entry `name`
/// holds when `replaced`.
fn replace_entry(parent: &Directory, name: String, replaced: bool, node: Node) -> Result<()> {
    if !parent.writable() {
        return Err(Error::new(ErrorKind::NotPermitted));
    }
    if replaced {
        parent.remove(&name)?;
    }
    parent.insert(name, node)
}

impl VirtualFileSystem {
    /// Move the node `from` names, following symbolic links, to `to`,
    /// replacing what `to` names without following symbolic links. A
    /// directory replaces only an empty directory, and anything else only a
    /// non-directory.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        let replaced = self.root.node_without_links(to)?;
        let to_components = absolute_components(to)?;
        let from_components = absolute_components(from)?;
        if replaced.is_some() && to == from {
            return Ok(());
        }
        let (parent, name) = self.root.containing_directory(to)?;
        let (source_parent, source_name) = self.root.containing_directory(from)?;
        if !source_parent.writable() {
            return Err(Error::new(ErrorKind::NotPermitted));
        }
        let source = self
            .root
            .lookup(from)?
            .ok_or_else(|| Error::new(ErrorKind::NotFound).at(from))?;
        if matches!(source, Node::Directory(_)) {
            if to_components.len() > from_components.len()
                && to_components.starts_with(&from_components)
            {
                return Err(Error::new(ErrorKind::InvalidInput));
            }
            check_directory_replacement(replaced.as_ref())?;
        } else {
            check_file_replacement(replaced.as_ref())?;
        }
        replace_entry(&parent, name, replaced.is_some(), source)?;
        source_parent.remove(&source_name)?;
        Ok(())
    }

    /// Copy the file `from` names, following symbolic links, to `to`,
    /// replacing the non-directory `to` names without following symbolic
    /// links. A device copies as an empty file.
    pub fn copy_file(&mut self, from: &str, to: &str) -> Result<()> {
        let replaced = self.root.node_without_links(to)?;
        let (parent, name) = self.root.containing_directory(to)?;
        let source = self
            .root
            .lookup(from)?
            .ok_or_else(|| Error::new(ErrorKind::NotFound).at(from))?;
        let Node::File(file) = source else {
            return Err(Error::new(ErrorKind::IsDirectory));
        };
        check_file_replacement(replaced.as_ref())?;
        let copy = Node::File(file.copied()?);
        replace_entry(&parent, name, replaced.is_some(), copy)
    }

    /// Copy what `from` names to `to`, as workerd's `cp` does. With
    /// `options.dereference`, symbolic links `from` and `to` name are
    /// followed, but not those inside a copied directory. A directory is
    /// copied into an existing directory entry by entry, and missing parents
    /// of `to` are created.
    pub fn copy(&mut self, from: &str, to: &str, options: CopyOptions) -> Result<()> {
        check_copy_paths(from, to)?;
        let source = self
            .copy_lookup(from, options.dereference)?
            .ok_or_else(|| Error::new(ErrorKind::NotFound).at(from))?;
        let destination = self.copy_lookup(to, options.dereference)?;
        match (source, destination) {
            (Node::Directory(source), destination) => {
                self.copy_directory(&source, destination, to, options)
            }
            (Node::Symlink(_), Some(Node::Directory(_))) => {
                Err(Error::new(ErrorKind::NotDirectory))
            }
            (Node::File(_), Some(Node::Directory(_))) => {
                Err(Error::new(ErrorKind::CopyNonDirectoryToDirectory))
            }
            (_, Some(_)) if !options.force => {
                if options.error_on_exist {
                    return Err(Error::new(ErrorKind::CopyExists));
                }
                Ok(())
            }
            // workerd copies the destination link here, which leaves it as it
            // was.
            (Node::Symlink(_), Some(existing @ Node::Symlink(_))) => self.copy_entry(&existing, to),
            (node, _) => self.copy_entry(&node, to),
        }
    }

    /// Copies the directory `source` to `to`, which names `destination`.
    fn copy_directory(
        &self,
        source: &Directory,
        destination: Option<Node>,
        to: &str,
        options: CopyOptions,
    ) -> Result<()> {
        if !options.recursive {
            return Err(Error::new(ErrorKind::CopyDirectory));
        }
        let destination = match destination {
            Some(Node::File(_)) => return Err(Error::new(ErrorKind::CopyDirectoryToNonDirectory)),
            Some(Node::Symlink(_)) => return Err(Error::new(ErrorKind::NotDirectory)),
            Some(Node::Directory(destination)) => destination,
            None => match self.open_creating(&absolute_components(to)?)? {
                Some(Node::Directory(destination)) => destination,
                Some(_) => return Err(Error::new(ErrorKind::NotDirectory)),
                None => return Err(Error::new(ErrorKind::InvalidInput)),
            },
        };
        self.copy_entries(source, &destination, options, 0)
    }

    /// What `path` names for `cp`, following symbolic links when `follow`:
    /// `None` when nothing does, or, when not following, a symbolic link is
    /// on the way.
    pub(super) fn copy_lookup(&self, path: &str, follow: bool) -> Result<Option<Node>> {
        if follow {
            self.root.lookup(path)
        } else {
            self.root.node_without_links(path)
        }
    }

    /// Puts a copy of the file or symbolic link `node` at `path`, replacing
    /// what is there and creating missing parent directories.
    pub(super) fn copy_entry(&self, node: &Node, path: &str) -> Result<()> {
        let (base, name) = split_name(path)?;
        let parent = match self.open_creating(&base)? {
            Some(Node::Directory(parent)) => parent,
            Some(_) => return Err(Error::new(ErrorKind::NotDirectory)),
            None => return Err(Error::new(ErrorKind::InvalidInput)),
        };
        parent.remove(&name)?;
        parent.insert(name, copied(node)?)
    }

    /// Copies the entries of `source` into `destination`, as workerd copies a
    /// directory: an entry replaces an existing file or symbolic link only
    /// with `options.force`, and a directory is copied into an existing
    /// directory. Existing symbolic links are followed with
    /// `options.dereference`. `depth` counts the directories above; a
    /// directory holds itself once a symbolic link to it is renamed into
    /// it, and copying one ends at the path segment limit.
    pub(super) fn copy_entries(
        &self,
        source: &Directory,
        destination: &Directory,
        options: CopyOptions,
        depth: usize,
    ) -> Result<()> {
        check_copy_directories(source, destination, depth)?;
        let mut entries = Vec::new();
        for entry in source.entries()? {
            if let Some(node) = source.lookup(&entry.name)? {
                entries.push((entry.name, node));
            }
        }
        for (name, node) in entries {
            let existing = match destination.lookup(&name)? {
                Some(Node::Symlink(target)) if options.dereference => self.root.lookup(&target)?,
                existing => existing,
            };
            self.copy_child(destination, (name, node), existing, options, depth)?;
        }
        Ok(())
    }

    /// Copies `node` into `destination` under `name`, where `existing` is.
    fn copy_child(
        &self,
        destination: &Directory,
        (name, node): (String, Node),
        existing: Option<Node>,
        options: CopyOptions,
        depth: usize,
    ) -> Result<()> {
        let conflict =
            |kind, message: &str| Err(Error::with_message(kind, format!("{message}: {name}")));
        if let Some((kind, message)) = kind_conflict(&node, existing.as_ref()) {
            return conflict(kind, message);
        }
        match (node, existing) {
            (node @ (Node::File(_) | Node::Symlink(_)), Some(existing)) if node.same(&existing) => {
                Ok(())
            }
            (Node::Directory(directory), Some(Node::Directory(existing))) => {
                self.copy_entries(&directory, &existing, options, depth + 1)
            }
            (Node::Directory(directory), None) => {
                let child = Directory::memory();
                destination.insert(name, Node::Directory(child.clone()))?;
                self.copy_entries(&directory, &child, options, depth + 1)
            }
            (node, Some(_)) if options.force => {
                destination.remove(&name)?;
                destination.insert(name, copied(&node)?)
            }
            (_, Some(_)) if options.error_on_exist => {
                conflict(ErrorKind::AlreadyExists, "Destination already exists")
            }
            (_, Some(_)) => Ok(()),
            (node, None) => destination.insert(name, copied(&node)?),
        }
    }

    /// What `components` name, following symbolic links and creating missing
    /// directories, as workerd's `tryOpen` with `createAs` a directory does:
    /// `None` when a file or a symbolic link that leads nowhere is on the
    /// way, or a final symbolic link leads nowhere.
    pub(super) fn open_creating(&self, components: &[String]) -> Result<Option<Node>> {
        let mut directory = self.root.0.clone();
        for (index, name) in components.iter().enumerate() {
            let node = match directory.lookup(name)? {
                None => return create_directories(&directory, &components[index..]).map(Some),
                Some(Node::Symlink(_)) => {
                    match self.root.lookup_components(components[..=index].to_vec())? {
                        Some(node) => node,
                        None => return Ok(None),
                    }
                }
                Some(node) => node,
            };
            if index + 1 == components.len() {
                return Ok(Some(node));
            }
            let Node::Directory(child) = node else {
                return Ok(None);
            };
            directory = child;
        }
        Ok(Some(Node::Directory(directory)))
    }

    /// Create a hard link at `new` to what `existing` names without following
    /// a final symbolic link.
    pub fn link(&mut self, existing: &str, new: &str) -> Result<()> {
        let (parent, name) = self.link_parent(new, existing)?;
        let source = self
            .root
            .resolve(existing, false)
            .map_err(|error| match error.kind() {
                ErrorKind::NotFound => {
                    Error::with_message(ErrorKind::NotFound, "File not found").at(existing)
                }
                _ => error,
            })?;
        if matches!(source, Node::Directory(_)) {
            return Err(Error::with_message(
                ErrorKind::NotPermitted,
                "Cannot hardlink to a directory",
            ));
        }
        parent.insert(name, source)
    }

    /// The directory a link at `path` to `target` goes in, and its name,
    /// failing as workerd's `link` does when `path` already exists.
    pub(super) fn link_parent(&self, path: &str, target: &str) -> Result<(Directory, String)> {
        match self.root.resolve(path, true) {
            Ok(_) => {
                return Err(Error::with_message(
                    ErrorKind::AlreadyExists,
                    "File already exists",
                ));
            }
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            Err(_) => {}
        }
        let (base, name) = split_name(path)?;
        if name.is_empty() {
            return Err(Error::with_message(
                ErrorKind::InvalidInput,
                "Invalid filename",
            ));
        }
        let parent = self
            .root
            .directory(base)
            .map_err(|error| match error.kind() {
                ErrorKind::NotFound => {
                    Error::with_message(ErrorKind::NotFound, "Directory does not exist").at(target)
                }
                ErrorKind::NotDirectory => {
                    Error::with_message(ErrorKind::InvalidInput, "Not a directory")
                }
                _ => error,
            })?;
        Ok((parent, name))
    }

    /// Create a symbolic link.
    pub fn symlink(&mut self, target: &str, path: &str) -> Result<()> {
        if target.contains('\0') {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        let (parent, name) = self.link_parent(path, target)?;
        parent.insert(name, Node::Symlink(normalized_path(target)?.into()))
    }

    /// Read a symbolic link target.
    pub fn read_link(&self, path: &str) -> Result<String> {
        match self.symlink_target(path)? {
            Some(target) => Ok(target),
            None => Err(Error::new(ErrorKind::InvalidInput)),
        }
    }

    /// The target of the symbolic link `path` names, when it is one.
    pub(super) fn symlink_target(&self, path: &str) -> Result<Option<String>> {
        let node = self
            .root
            .resolve(path, false)
            .map_err(|error| missing_at(error, path))?;
        Ok(match node {
            Node::Symlink(target) => Some(target.to_string()),
            _ => None,
        })
    }

    /// The target of the symbolic link `path` names, or else `path`
    /// normalized, as workerd's `realpath` reports it: only a final symbolic
    /// link is read, and only once.
    pub fn realpath(&self, path: &str) -> Result<String> {
        match self.symlink_target(path)? {
            Some(target) => Ok(target),
            None => normalized_path(path),
        }
    }
}

/// Fails for paths `cp` cannot copy between: the same path, or a path into
/// itself.
fn check_copy_paths(from: &str, to: &str) -> Result<()> {
    if from == to {
        return Err(Error::with_message(
            ErrorKind::Internal,
            "Source and destination paths must not be the same",
        ));
    }
    let prefix = if from.ends_with('/') {
        from.to_owned()
    } else {
        format!("{from}/")
    };
    if to.len() > prefix.len() && to.starts_with(&prefix) {
        return Err(Error::with_message(
            ErrorKind::CopyIntoItself,
            format!("Cannot copy '{from}' to a subdirectory of itself, '{to}'"),
        ));
    }
    Ok(())
}

/// Fails unless the entries of `source`, `depth` directories down, can be
/// copied into `destination`.
fn check_copy_directories(source: &Directory, destination: &Directory, depth: usize) -> Result<()> {
    if !destination.writable() {
        return Err(Error::with_message(
            ErrorKind::NotPermitted,
            "Destination directory is not writable",
        ));
    }
    if source.same(destination) {
        return Err(Error::with_message(
            ErrorKind::InvalidInput,
            "Source and destination directories are the same",
        ));
    }
    if depth > MAX_PATH_SEGMENTS {
        return Err(Error::new(ErrorKind::InvalidPath));
    }
    Ok(())
}

/// The failure of copying `node` over `existing` when one is a directory and
/// the other is not.
fn kind_conflict(node: &Node, existing: Option<&Node>) -> Option<(ErrorKind, &'static str)> {
    match (node, existing?) {
        (Node::File(_), Node::Directory(_)) => {
            Some((ErrorKind::IsDirectory, "Cannot copy file to directory"))
        }
        (Node::Symlink(_), Node::Directory(_)) => {
            Some((ErrorKind::IsDirectory, "Cannot copy link to directory"))
        }
        (Node::Directory(_), Node::File(_)) => {
            Some((ErrorKind::NotDirectory, "Cannot copy directory to file"))
        }
        (Node::Directory(_), Node::Symlink(_)) => Some((
            ErrorKind::IsDirectory,
            "Cannot copy directory to symbolic link",
        )),
        _ => None,
    }
}
