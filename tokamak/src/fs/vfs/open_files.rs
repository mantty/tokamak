#![allow(clippy::missing_errors_doc)]

//! The filesystem's open files, by descriptor.

use super::error::{Error, ErrorKind, Result};
use std::collections::BTreeMap;

use super::nodes::Node;
use super::types::{OpenOptions, Stat};

/// Largest explicit position a non-appending write accepts: `u32::MAX`.
const MAX_WRITE_POSITION: u64 = 0xFFFF_FFFF;

/// A file open under a descriptor.
struct OpenFile {
    node: Node,
    position: u64,
    read: bool,
    write: bool,
    append: bool,
}

/// The filesystem's open files, by descriptor.
pub struct OpenFiles {
    descriptors: BTreeMap<u32, OpenFile>,
    next_descriptor: u32,
}

impl OpenFiles {
    pub(super) const fn new() -> Self {
        Self {
            descriptors: BTreeMap::new(),
            next_descriptor: 3,
        }
    }

    /// Opens `node` as workerd's `openFd` does, and returns its descriptor: a
    /// directory opens only for reading, and a file opened for writing must
    /// be writable.
    pub(super) fn open(&mut self, node: Node, options: OpenOptions) -> Result<u32> {
        match &node {
            Node::Directory(_) if options.write => return Err(Error::new(ErrorKind::IsDirectory)),
            Node::File(file) if options.write => {
                if !file.writable() {
                    return Err(Error::new(ErrorKind::NotPermitted));
                }
                if options.truncate && file.size()? > 0 {
                    file.resize(0)?;
                }
            }
            _ => {}
        }
        let descriptor = self.next_descriptor;
        self.next_descriptor = self
            .next_descriptor
            .checked_add(1)
            .ok_or_else(|| Error::new(ErrorKind::InvalidDescriptor))?;
        self.descriptors.insert(
            descriptor,
            OpenFile {
                node,
                position: 0,
                read: options.read,
                write: options.write,
                append: options.append,
            },
        );
        Ok(descriptor)
    }

    /// Close a descriptor; closing one that is not open does nothing.
    pub fn close(&mut self, descriptor: u32) {
        self.descriptors.remove(&descriptor);
    }

    /// Return descriptor metadata.
    pub fn fstat(&self, descriptor: u32) -> Result<Stat> {
        self.descriptor(descriptor)?.node.stat()
    }

    /// Read from a descriptor. `position` does not move the descriptor cursor.
    pub fn read(
        &mut self,
        descriptor: u32,
        length: usize,
        position: Option<u64>,
    ) -> Result<Vec<u8>> {
        let open = self.descriptor_mut(descriptor)?;
        if !open.read {
            return Err(Error::new(ErrorKind::InvalidDescriptor));
        }
        let offset = position.unwrap_or(open.position);
        let bytes = open.node.file()?.read(offset, length)?;
        if position.is_none() {
            open.position = offset.saturating_add(bytes.len() as u64);
        }
        Ok(bytes)
    }

    /// Write to a descriptor. `position` does not move the descriptor cursor.
    /// As in workerd, a descriptor opened without write access writes too.
    pub fn write(&mut self, descriptor: u32, data: &[u8], position: Option<u64>) -> Result<usize> {
        let open = self.descriptor_mut(descriptor)?;
        if !open.append && position.is_some_and(|position| position > MAX_WRITE_POSITION) {
            return Err(Error::with_message(
                ErrorKind::InvalidInput,
                "position out of range",
            ));
        }
        let offset = position.unwrap_or(open.position);
        let written = open.node.file()?.write(offset, data, open.append)?;
        if position.is_none() {
            open.position = if open.append {
                open.node.size()?
            } else {
                offset.saturating_add(written as u64)
            };
        }
        Ok(written)
    }

    /// Whether writing a whole file to `descriptor` appends to it, failing as
    /// workerd's `writeAll` does for a descriptor it cannot write a file to.
    pub fn whole_write_appends(&self, descriptor: u32) -> Result<bool> {
        let open = self.descriptor(descriptor)?;
        if !open.write {
            return Err(Error::new(ErrorKind::InvalidDescriptor));
        }
        let file = open
            .node
            .file()
            .map_err(|_| Error::new(ErrorKind::InvalidDescriptor))?;
        if !file.writable() {
            return Err(Error::new(ErrorKind::NotPermitted));
        }
        Ok(open.append)
    }

    /// The size of the file `descriptor` names, failing as workerd's
    /// `readAll` does for a descriptor it cannot read a whole file from.
    pub fn whole_read_size(&self, descriptor: u32) -> Result<u64> {
        let open = self.descriptor(descriptor)?;
        if !open.read {
            return Err(Error::new(ErrorKind::InvalidDescriptor));
        }
        open.node
            .file()
            .map_err(|_| Error::new(ErrorKind::InvalidDescriptor))?
            .size()
    }

    /// Moves `descriptor` to the end of its file.
    pub fn seek_end(&mut self, descriptor: u32) -> Result<()> {
        let open = self.descriptor_mut(descriptor)?;
        open.position = open.node.size()?;
        Ok(())
    }

    /// Read from a descriptor into multiple buffers.
    pub fn readv(
        &mut self,
        descriptor: u32,
        lengths: &[usize],
        position: Option<u64>,
    ) -> Result<Vec<Vec<u8>>> {
        self.descriptor(descriptor)?;
        let mut offset = position;
        let mut result = Vec::with_capacity(lengths.len());
        for &length in lengths {
            let bytes = self.read(descriptor, length, offset)?;
            if let Some(value) = &mut offset {
                *value = value.saturating_add(bytes.len() as u64);
            }
            result.push(bytes);
        }
        Ok(result)
    }

    /// Write multiple buffers to a descriptor.
    pub fn writev(
        &mut self,
        descriptor: u32,
        buffers: &[Vec<u8>],
        position: Option<u64>,
    ) -> Result<usize> {
        self.descriptor(descriptor)?;
        let mut offset = position;
        let mut written = 0;
        for buffer in buffers {
            let count = self.write(descriptor, buffer, offset)?;
            written += count;
            if let Some(value) = &mut offset {
                *value = value.saturating_add(count as u64);
            }
        }
        Ok(written)
    }

    /// Truncate a descriptor. As in workerd, a descriptor opened without
    /// write access truncates too.
    pub fn ftruncate(&mut self, descriptor: u32, size: u64) -> Result<()> {
        self.descriptor(descriptor)?.node.file()?.resize(size)
    }

    fn descriptor(&self, descriptor: u32) -> Result<&OpenFile> {
        self.descriptors
            .get(&descriptor)
            .ok_or_else(|| Error::new(ErrorKind::InvalidDescriptor))
    }

    fn descriptor_mut(&mut self, descriptor: u32) -> Result<&mut OpenFile> {
        self.descriptors
            .get_mut(&descriptor)
            .ok_or_else(|| Error::new(ErrorKind::InvalidDescriptor))
    }
}
