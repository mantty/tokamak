//! Asymmetric key material: a key's family, and a private or public key.

use ed25519_dalek::VerifyingKey;

use super::common::{KeyError, Result};
use super::curves::{self, Curve};
use super::private_key::PrivateKey;
use super::public_key::PublicKey;

/// Key families as named by the JavaScript layer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Rsa,
    Ec,
    Ed25519,
    X25519,
}

impl Kind {
    pub(super) fn parse(name: &str) -> Option<Self> {
        match name {
            "rsa" | "rsa-pss" | "rsa-oaep" => Some(Self::Rsa),
            "ec" | "ecdsa" => Some(Self::Ec),
            "ed25519" => Some(Self::Ed25519),
            "x25519" => Some(Self::X25519),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Rsa => "rsa",
            Self::Ec => "ec",
            Self::Ed25519 => "ed25519",
            Self::X25519 => "x25519",
        }
    }
}

pub(super) enum KeyMaterial {
    Private(PrivateKey),
    Public(PublicKey),
}

impl KeyMaterial {
    pub(super) fn kind(&self) -> Kind {
        match self {
            Self::Private(PrivateKey::Rsa(_)) | Self::Public(PublicKey::Rsa(_)) => Kind::Rsa,
            Self::Private(PrivateKey::Ec(_)) | Self::Public(PublicKey::Ec(_)) => Kind::Ec,
            Self::Private(PrivateKey::Ed25519(_)) | Self::Public(PublicKey::Ed25519(_)) => {
                Kind::Ed25519
            }
            Self::Private(PrivateKey::X25519(_)) | Self::Public(PublicKey::X25519(_)) => {
                Kind::X25519
            }
        }
    }

    pub(super) fn public(&self) -> PublicKey {
        match self {
            Self::Private(key) => key.public(),
            Self::Public(key) => key.clone(),
        }
    }

    /// The raw public key `raw` of `kind`: an EC point on `curve`, or the OKP
    /// bytes.
    pub(super) fn from_raw(kind: Kind, curve: Option<Curve>, raw: &[u8]) -> Result<Self> {
        let key = match kind {
            Kind::Ec => {
                let curve = curve.ok_or_else(|| KeyError::data("curve is required"))?;
                PublicKey::Ec(curves::decode_point(curve, raw)?)
            }
            Kind::Ed25519 => {
                PublicKey::Ed25519(VerifyingKey::from_bytes(&<[u8; 32]>::try_from(raw)?)?)
            }
            Kind::X25519 => {
                PublicKey::X25519(x25519_dalek::PublicKey::from(<[u8; 32]>::try_from(raw)?))
            }
            Kind::Rsa => return Err(KeyError::data("Raw import is not supported for RSA")),
        };
        Ok(Self::Public(key))
    }
}
