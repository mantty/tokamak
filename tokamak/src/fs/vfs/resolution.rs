#![allow(clippy::missing_errors_doc)]

//! Resolving paths to the filesystem's nodes.

use super::error::{Error, ErrorKind, Result};
use super::nodes::{Directory, Node};
use super::path::{absolute_components, target_components};

/// The components of the directory holding the last component of `path`,
/// and that component's name, as workerd splits a path it creates or removes
/// an entry at: a path ending in `/` names an empty name in the directory the
/// path itself names.
pub(super) fn split_name(path: &str) -> Result<(Vec<String>, String)> {
    let mut components = absolute_components(path)?;
    if path.ends_with('/') {
        return Ok((components, String::new()));
    }
    let name = components
        .pop()
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput))?;
    Ok((components, name))
}

/// `error`, naming `path` when nothing exists there, as workerd reports a
/// missing path.
pub(super) fn missing_at(error: Error, path: &str) -> Error {
    match error.kind() {
        ErrorKind::NotFound => error.at(path),
        _ => error,
    }
}

/// The directory every path is resolved from.
pub(super) struct Root(pub(super) Directory);

impl Root {
    /// The directory `path` names without passing through a symbolic link.
    /// Failures name `path`.
    pub(super) fn listed_directory(&self, path: &str) -> Result<Directory> {
        self.listed_directory_components(path)
            .map_err(|error| error.at(path))
    }

    pub(super) fn listed_directory_components(&self, path: &str) -> Result<Directory> {
        let components = absolute_components(path)?;
        let mut directory = self.0.clone();
        for (index, name) in components.iter().enumerate() {
            let final_component = index + 1 == components.len();
            directory = match directory.lookup(name)? {
                Some(Node::Directory(child)) => child,
                Some(Node::Symlink(_)) if final_component => {
                    return Err(Error::new(ErrorKind::InvalidInput));
                }
                Some(Node::File(_)) if final_component => {
                    return Err(Error::new(ErrorKind::NotDirectory));
                }
                _ => return Err(Error::new(ErrorKind::NotFound)),
            };
        }
        Ok(directory)
    }

    /// The directory `components` name, following symbolic links.
    pub(super) fn directory(&self, components: Vec<String>) -> Result<Directory> {
        let (node, _) = self.resolve_components(components)?;
        node.as_directory()
            .ok_or_else(|| Error::new(ErrorKind::NotDirectory))
    }

    /// The directory holding the last component of `path`, and that
    /// component's name, as `split_name` splits them. A missing directory is
    /// reported under the name.
    pub(super) fn containing_directory(&self, path: &str) -> Result<(Directory, String)> {
        let (base, name) = split_name(path)?;
        match self.lookup_components(base)? {
            Some(Node::Directory(directory)) => Ok((directory, name)),
            Some(_) => Err(Error::new(ErrorKind::NotDirectory)),
            None => Err(Error::new(ErrorKind::NotFound).at(name)),
        }
    }

    /// The node `path` names, following symbolic links, or `None` when it,
    /// or a directory on the way to it, does not exist.
    pub(super) fn lookup(&self, path: &str) -> Result<Option<Node>> {
        self.lookup_components(absolute_components(path)?)
    }

    /// The node `path` names without following any symbolic link, or `None`
    /// when a component on the way to it is missing or is not a directory.
    pub(super) fn node_without_links(&self, path: &str) -> Result<Option<Node>> {
        let mut node = Node::Directory(self.0.clone());
        for name in absolute_components(path)? {
            let Node::Directory(directory) = node else {
                return Ok(None);
            };
            let Some(child) = directory.lookup(&name)? else {
                return Ok(None);
            };
            node = child;
        }
        Ok(Some(node))
    }

    pub(super) fn lookup_components(&self, components: Vec<String>) -> Result<Option<Node>> {
        match self.resolve_components(components) {
            Ok((node, _)) => Ok(Some(node)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The node `path` names, following symbolic links when `follow`. As
    /// with workerd's `tryOpen`, a lookup that does not follow symbolic links
    /// follows none on the way either, and a file on the way leaves nothing
    /// found.
    pub(super) fn resolve(&self, path: &str, follow: bool) -> Result<Node> {
        if follow {
            return self.resolve_with_path(path).map(|(node, _)| node);
        }
        self.node_without_links(path)?
            .ok_or_else(|| Error::new(ErrorKind::NotFound))
    }

    pub(super) fn resolve_with_path(&self, path: &str) -> Result<(Node, Vec<String>)> {
        self.resolve_components(absolute_components(path)?)
    }

    /// The node `pending` names, following symbolic links, and the
    /// components of its real path.
    pub(super) fn resolve_components(
        &self,
        mut pending: Vec<String>,
    ) -> Result<(Node, Vec<String>)> {
        let root = Node::Directory(self.0.clone());
        let mut current = root.clone();
        let mut resolved = Vec::new();
        let mut index = 0;
        let mut symlinks = 0;
        loop {
            if index == pending.len() {
                return Ok((current, resolved));
            }
            let name = pending[index].clone();
            let child = current
                .as_directory()
                .map(|directory| directory.lookup(&name))
                .transpose()?
                .flatten()
                .ok_or_else(|| Error::new(ErrorKind::NotFound))?;
            match child {
                Node::Symlink(_) if symlinks == 40 => {
                    return Err(Error::new(ErrorKind::SymlinkLoop));
                }
                Node::Symlink(target) => {
                    symlinks += 1;
                    let mut next = target_components(&resolved, &target)?;
                    next.extend_from_slice(&pending[index + 1..]);
                    pending = next;
                    current = root.clone();
                    resolved.clear();
                    index = 0;
                }
                child => {
                    current = child;
                    resolved.push(name);
                    index += 1;
                }
            }
        }
    }
}
