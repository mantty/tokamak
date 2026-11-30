//! The failures of the virtual filesystem.

use std::fmt::{self, Display, Formatter};

/// A filesystem error category.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    /// The path or descriptor does not exist.
    NotFound,
    /// A path component is not a directory.
    NotDirectory,
    /// A directory was used as a file.
    IsDirectory,
    /// An entry already exists.
    AlreadyExists,
    /// A directory is not empty.
    NotEmpty,
    /// The operation is not permitted.
    NotPermitted,
    /// The operation would exceed the file-size limit, reported as `EPERM`
    /// as workerd reports it.
    FileTooLarge,
    /// The operation would exceed the available virtual space.
    NoSpace,
    /// The path is invalid or escapes the virtual root.
    InvalidPath,
    /// The input is invalid for the requested operation.
    InvalidInput,
    /// A descriptor is invalid or already closed.
    InvalidDescriptor,
    /// Too many symbolic links were followed.
    SymlinkLoop,
    /// The operation is not implemented by this filesystem.
    Unsupported,
    /// The host bundle could not be read.
    Host,
    /// The random source failed.
    Entropy,
    /// The operation failed without a more specific cause.
    Failed,
    /// A failure workerd reports as a plain `Error` without a code, such as
    /// an internal one.
    Internal,
    /// `cp` met an existing destination it may not replace.
    CopyExists,
    /// `cp` was asked to copy a directory into itself.
    CopyIntoItself,
    /// `cp` was asked to copy a non-directory onto a directory.
    CopyNonDirectoryToDirectory,
    /// `cp` was asked to copy a directory onto a non-directory.
    CopyDirectoryToNonDirectory,
    /// `cp` was asked to copy a directory without `recursive`.
    CopyDirectory,
}

/// How workerd names a failure in the `code` of its error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Code {
    /// The name of a failed system call's error. The error also carries
    /// `syscall` and, when the failure names one, `path`.
    System(&'static str),
    /// A Node.js error code, on a plain error.
    Plain(&'static str),
    /// No code, on a plain error.
    None,
}

impl Code {
    /// The code as text, which is empty for no code.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::System(name) | Self::Plain(name) => name,
            Self::None => "",
        }
    }
}

impl ErrorKind {
    /// Return the Node-style error code.
    #[must_use]
    pub const fn code(self) -> Code {
        match self {
            Self::NotFound => Code::System("ENOENT"),
            Self::NotDirectory => Code::System("ENOTDIR"),
            Self::IsDirectory => Code::System("EISDIR"),
            Self::AlreadyExists => Code::System("EEXIST"),
            Self::NotEmpty => Code::System("ENOTEMPTY"),
            Self::NotPermitted | Self::FileTooLarge => Code::System("EPERM"),
            Self::NoSpace => Code::System("ENOSPC"),
            Self::InvalidPath | Self::InvalidInput => Code::System("EINVAL"),
            Self::InvalidDescriptor => Code::System("EBADF"),
            Self::SymlinkLoop => Code::System("ELOOP"),
            Self::Unsupported => Code::System("ENOSYS"),
            Self::Host | Self::Entropy | Self::Failed => Code::System("EIO"),
            Self::Internal => Code::None,
            Self::CopyExists => Code::Plain("ERR_FS_CP_EEXIST"),
            Self::CopyIntoItself => Code::Plain("ERR_FS_CP_EINVAL"),
            Self::CopyNonDirectoryToDirectory => Code::Plain("ERR_FS_CP_NON_DIR_TO_DIR"),
            Self::CopyDirectoryToNonDirectory => Code::Plain("ERR_FS_CP_DIR_TO_NON_DIR"),
            Self::CopyDirectory => Code::Plain("ERR_FS_EISDIR"),
        }
    }
}

/// A virtual filesystem failure, as workerd's `node:fs` reports it.
#[derive(Debug)]
pub struct Error {
    kind: ErrorKind,
    /// The path workerd reports with the failure, or empty for none.
    pub(crate) path: String,
    /// A message in place of the kind's.
    message: Option<String>,
}

impl Error {
    pub(crate) const fn new(kind: ErrorKind) -> Self {
        Self {
            kind,
            path: String::new(),
            message: None,
        }
    }

    pub(super) fn with_message(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            path: String::new(),
            message: Some(message.into()),
        }
    }

    pub(super) fn from_io(error: &std::io::Error) -> Self {
        let kind = match error.kind() {
            std::io::ErrorKind::NotFound => ErrorKind::NotFound,
            std::io::ErrorKind::PermissionDenied => ErrorKind::NotPermitted,
            std::io::ErrorKind::AlreadyExists => ErrorKind::AlreadyExists,
            std::io::ErrorKind::InvalidInput => ErrorKind::InvalidInput,
            _ => ErrorKind::Host,
        };
        Self::with_message(kind, error.to_string())
    }

    /// This error reported with `path`, as workerd reports some failures.
    #[must_use]
    pub(crate) fn at(self, path: impl Display) -> Self {
        Self {
            path: path.to_string(),
            ..self
        }
    }

    /// Return the error category.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Return the Node-style error code.
    #[must_use]
    pub const fn code(&self) -> Code {
        self.kind.code()
    }

    /// The message of this failure in the system call `syscall`.
    #[must_use]
    pub fn message(&self, syscall: &str) -> String {
        if let Some(message) = &self.message {
            return message.clone();
        }
        // Whether the system call and path follow the message, as they follow
        // libuv's messages; workerd gives some kinds its own message.
        let (message, followed) = match self.kind {
            ErrorKind::NotFound => ("no such file or directory", true),
            ErrorKind::NotDirectory => ("not a directory", true),
            ErrorKind::IsDirectory => ("illegal operation on a directory", true),
            ErrorKind::AlreadyExists => ("file already exists", true),
            ErrorKind::NotEmpty => ("directory not empty", true),
            ErrorKind::NotPermitted => ("operation not permitted", true),
            ErrorKind::FileTooLarge => ("File size limit exceeded", false),
            ErrorKind::NoSpace => ("no space left on device", true),
            ErrorKind::InvalidPath => ("Invalid path", false),
            ErrorKind::InvalidInput => ("invalid argument", true),
            ErrorKind::InvalidDescriptor => ("bad file descriptor", true),
            ErrorKind::SymlinkLoop => ("symlink depth exceeded", false),
            ErrorKind::Unsupported => ("function not implemented", true),
            ErrorKind::Host | ErrorKind::Entropy | ErrorKind::Failed => {
                ("input/output error", true)
            }
            ErrorKind::Internal => ("internal error", false),
            ErrorKind::CopyExists => ("File already exists", false),
            ErrorKind::CopyIntoItself => ("Cannot copy a directory into itself", false),
            ErrorKind::CopyNonDirectoryToDirectory => {
                ("Cannot copy non-directory to directory", false)
            }
            ErrorKind::CopyDirectoryToNonDirectory => {
                ("Cannot copy directory to non-directory", false)
            }
            ErrorKind::CopyDirectory => ("Expected a file but found a directory", false),
        };
        if followed && !self.path.is_empty() {
            return format!("{message}, {syscall} '{}'", self.path);
        }
        message.to_owned()
    }
}

impl Display for Error {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code().name(), self.message("vfs"))
    }
}

impl std::error::Error for Error {}

/// Result type used by the virtual filesystem.
pub type Result<T> = std::result::Result<T, Error>;
