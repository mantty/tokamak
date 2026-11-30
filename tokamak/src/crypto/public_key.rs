//! Public keys and their SPKI and raw encodings.

use der::Encode;
use der::asn1::BitStringRef;
use ed25519_dalek::VerifyingKey;
use pkcs8::ObjectIdentifier;
use rsa::RsaPublicKey;
use spki::{AlgorithmIdentifierRef, DecodePublicKey, EncodePublicKey, SubjectPublicKeyInfoRef};

use super::common::{KeyError, Result};
use super::curves::{self, Curve, EcPublic};

pub(super) const RSA_OID: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
pub(super) const EC_OID: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");
pub(super) const ED25519_OID: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.101.112");
pub(super) const X25519_OID: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.101.110");

#[derive(Clone)]
pub(super) enum PublicKey {
    Rsa(RsaPublicKey),
    Ec(EcPublic),
    Ed25519(VerifyingKey),
    X25519(x25519_dalek::PublicKey),
}

impl PublicKey {
    pub(super) fn from_spki(der: &[u8]) -> Result<Self> {
        let info = SubjectPublicKeyInfoRef::try_from(der)?;
        let raw = || {
            info.subject_public_key
                .as_bytes()
                .ok_or_else(|| KeyError::data("Malformed public key"))
        };
        let key = match info.algorithm.oid {
            RSA_OID => Self::Rsa(RsaPublicKey::from_public_key_der(der)?),
            EC_OID => {
                let curve = Curve::from_oid(info.algorithm.parameters_oid()?)?;
                Self::Ec(curves::decode_point(curve, raw()?)?)
            }
            ED25519_OID => Self::Ed25519(VerifyingKey::try_from(info)?),
            X25519_OID => {
                Self::X25519(x25519_dalek::PublicKey::from(<[u8; 32]>::try_from(raw()?)?))
            }
            _ => return Err(KeyError::data("Unsupported public key algorithm")),
        };
        Ok(key)
    }

    pub(super) fn to_spki(&self) -> Result<Vec<u8>> {
        Ok(match self {
            Self::Rsa(key) => key.to_public_key_der()?.into_vec(),
            Self::Ec(key) => curves::public_to_spki(key)?,
            Self::Ed25519(key) => key.to_public_key_der()?.into_vec(),
            Self::X25519(key) => SubjectPublicKeyInfoRef {
                algorithm: AlgorithmIdentifierRef {
                    oid: X25519_OID,
                    parameters: None,
                },
                subject_public_key: BitStringRef::from_bytes(key.as_bytes())?,
            }
            .to_der()?,
        })
    }

    /// The raw encoding `WebCrypto` defines: an uncompressed point or the OKP bytes.
    pub(super) fn to_raw(&self) -> Option<Vec<u8>> {
        match self {
            Self::Rsa(_) => None,
            Self::Ec(key) => Some(curves::encode_point(key, false)),
            Self::Ed25519(key) => Some(key.as_bytes().to_vec()),
            Self::X25519(key) => Some(key.as_bytes().to_vec()),
        }
    }
}
