//! The failures of the API a shell drives.

use thiserror::Error as Fail;

use crate::package::files::Error as BundleError;
use crate::tls::certificates::Error as CertificateError;
use crate::worker::quickjs::Error as QuickJsError;

/// Runtime result type.
pub type Result<T> = std::result::Result<T, Error>;

/// Runtime failures.
#[derive(Debug, Fail)]
pub enum Error {
    /// Operating-system IO failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The app's certificates were not created, stored or loaded.
    #[error(transparent)]
    Certificates(#[from] CertificateError),
    /// The JavaScript runtime failed to start.
    #[error(transparent)]
    QuickJs(#[from] QuickJsError),
    /// The packaged app contents are invalid.
    #[error(transparent)]
    Bundle(#[from] BundleError),
    /// An event was not delivered to the Worker's listeners.
    #[error("{0}")]
    Event(String),
    /// The app did not serve a path.
    #[error("{0}")]
    Fetch(String),
}
