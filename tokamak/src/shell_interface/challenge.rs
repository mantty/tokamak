//! The TLS challenges a platform `WebView` raises, and how a shell answers
//! them.

/// A TLS authentication challenge raised by a platform `WebView`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Challenge<'a> {
    /// The platform is deciding whether to trust the gateway's certificate.
    ServerTrust {
        /// Host the connection was made to.
        host: &'a str,
    },
    /// The gateway asked the platform for a client certificate.
    ClientCertificate {
        /// Host the connection was made to.
        host: &'a str,
        /// How many times this challenge has already failed.
        previous_failures: usize,
    },
}

/// How a shell answers a [`Challenge`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Decision {
    /// Not a tokamak connection. Let the platform decide.
    PerformDefault,
    /// A tokamak connection that tokamak cannot authenticate. Refuse it.
    Cancel,
    /// Trust the certificate only where it chains to this authority, in DER.
    TrustAuthority(Vec<u8>),
    /// Present this client identity.
    PresentIdentity {
        /// Client certificate, in DER.
        certificate: Vec<u8>,
        /// Client private key, in PKCS#8 DER.
        private_key: Vec<u8>,
    },
}
