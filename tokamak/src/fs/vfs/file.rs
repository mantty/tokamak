//! The virtual filesystem's files: in memory, in the read-only packaged
//! bundle, and character devices.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::error::{Error, ErrorKind, Result};
use super::path::{checked_size, read_bytes, read_memory, write_memory};
use super::types::{Bundle, NodeType, Stat};
use crate::sync::mutex::lock;

#[derive(Clone)]
pub(super) enum FileNode {
    Memory(Arc<Mutex<Vec<u8>>>),
    Bundle { bundle: Bundle, relative: PathBuf },
    Device(Device),
}

impl FileNode {
    pub(super) fn memory() -> Self {
        Self::Memory(Arc::new(Mutex::new(Vec::new())))
    }

    /// The character devices, by name.
    pub(super) fn devices() -> impl Iterator<Item = (&'static str, Self)> {
        [
            ("null", Device::Null),
            ("zero", Device::Zero),
            ("full", Device::Full),
            ("random", Device::Random),
        ]
        .into_iter()
        .map(|(name, device)| (name, Self::Device(device)))
    }

    pub(super) fn stat(&self) -> Result<Stat> {
        let size = match self {
            Self::Memory(data) => lock(data).len() as u64,
            Self::Bundle { bundle, relative } => bundle.metadata(relative)?.len(),
            Self::Device(_) => 0,
        };
        Ok(Stat {
            kind: NodeType::File,
            size,
            writable: self.writable(),
            device: self.is_device(),
        })
    }

    pub(super) fn size(&self) -> Result<u64> {
        Ok(self.stat()?.size)
    }

    /// Whether `self` and `other` are one file, as hard links are.
    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Memory(data), Self::Memory(other)) => Arc::ptr_eq(data, other),
            (
                Self::Bundle { relative, .. },
                Self::Bundle {
                    relative: other, ..
                },
            ) => relative == other,
            (Self::Device(device), Self::Device(other)) => device == other,
            _ => false,
        }
    }

    /// An independent in-memory copy of this file, which `path` names in
    /// errors. A device copies as an empty file.
    pub(super) fn copied(&self) -> Result<Self> {
        let bytes = match self {
            Self::Device(_) => Vec::new(),
            _ => self.read(0, checked_size(self.size()?)?)?,
        };
        Ok(Self::Memory(Arc::new(Mutex::new(bytes))))
    }

    pub(super) fn writable(&self) -> bool {
        !matches!(self, Self::Bundle { .. })
    }

    pub(super) fn is_device(&self) -> bool {
        matches!(self, Self::Device(_))
    }

    pub(super) fn read(&self, offset: u64, length: usize) -> Result<Vec<u8>> {
        match self {
            Self::Memory(data) => Ok(read_memory(data, offset, length)),
            Self::Bundle { bundle, relative } => {
                let data = bundle.read(relative)?;
                Ok(read_bytes(&data, offset, length))
            }
            Self::Device(device) => device.read(length),
        }
    }

    pub(super) fn read_all(&self) -> Result<Vec<u8>> {
        let length =
            usize::try_from(self.size()?).map_err(|_| Error::new(ErrorKind::FileTooLarge))?;
        self.read(0, length)
    }

    pub(super) fn write(&self, offset: u64, data: &[u8], append: bool) -> Result<usize> {
        match self {
            Self::Memory(bytes) => write_memory(bytes, offset, data, append),
            Self::Bundle { .. } => Err(Error::new(ErrorKind::NotPermitted)),
            Self::Device(device) => device.write(data),
        }
    }

    pub(super) fn resize(&self, size: u64) -> Result<()> {
        match self {
            Self::Memory(data) => {
                let size = checked_size(size)?;
                lock(data).resize(size, 0);
                Ok(())
            }
            Self::Device(Device::Null | Device::Zero) => Ok(()),
            Self::Bundle { .. } | Self::Device(Device::Full | Device::Random) => {
                Err(Error::new(ErrorKind::NotPermitted))
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Device {
    Null,
    Zero,
    Full,
    Random,
}

impl Device {
    fn read(self, length: usize) -> Result<Vec<u8>> {
        match self {
            Self::Null => Ok(Vec::new()),
            Self::Zero | Self::Full => Ok(vec![0; length]),
            Self::Random => {
                let mut data = vec![0; length];
                getrandom::fill(&mut data)
                    .map_err(|error| Error::with_message(ErrorKind::Entropy, error.to_string()))?;
                Ok(data)
            }
        }
    }

    fn write(self, data: &[u8]) -> Result<usize> {
        match self {
            Self::Null | Self::Zero => Ok(data.len()),
            Self::Full => Err(Error::new(ErrorKind::NoSpace)),
            Self::Random => Err(Error::new(ErrorKind::NotPermitted)),
        }
    }
}
