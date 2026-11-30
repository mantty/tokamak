//! Private keys and their PKCS#8 encoding.

use der::asn1::OctetStringRef;
use der::{Decode, Encode};
use ed25519_dalek::SigningKey;
use pkcs8::{DecodePrivateKey, EncodePrivateKey, ObjectIdentifier, PrivateKeyInfoRef};
use rsa::RsaPrivateKey;
use spki::AlgorithmIdentifierRef;
use x25519_dalek::StaticSecret;

use super::common::{KeyError, Result};
use super::curves::{self, Curve, EcSecret};
use super::public_key::{EC_OID, ED25519_OID, PublicKey, RSA_OID, X25519_OID};

pub(super) enum PrivateKey {
    Rsa(RsaPrivateKey),
    Ec(EcSecret),
    Ed25519(SigningKey),
    X25519(StaticSecret),
}

impl PrivateKey {
    pub(super) fn public(&self) -> PublicKey {
        match self {
            Self::Rsa(key) => PublicKey::Rsa(key.to_public_key()),
            Self::Ec(key) => PublicKey::Ec(curves::public_of(key)),
            Self::Ed25519(key) => PublicKey::Ed25519(key.verifying_key()),
            Self::X25519(key) => PublicKey::X25519(x25519_dalek::PublicKey::from(key)),
        }
    }

    pub(super) fn from_pkcs8(der: &[u8]) -> Result<Self> {
        let info = PrivateKeyInfoRef::try_from(der)?;
        let key = match info.algorithm.oid {
            RSA_OID => Self::Rsa(RsaPrivateKey::from_pkcs8_der(der)?),
            EC_OID => {
                let curve = Curve::from_oid(info.algorithm.parameters_oid()?)?;
                Self::Ec(curves::secret_from_pkcs8(curve, der)?)
            }
            ED25519_OID => Self::Ed25519(SigningKey::try_from(info)?),
            X25519_OID => {
                let inner = <&OctetStringRef as Decode>::from_der(info.private_key.as_bytes())?;
                Self::X25519(StaticSecret::from(<[u8; 32]>::try_from(inner.as_bytes())?))
            }
            _ => return Err(KeyError::data("Unsupported private key algorithm")),
        };
        Ok(key)
    }

    pub(super) fn to_pkcs8(&self) -> Result<Vec<u8>> {
        Ok(match self {
            Self::Rsa(key) => key.to_pkcs8_der()?.as_bytes().to_vec(),
            Self::Ec(key) => curves::secret_to_pkcs8(key)?,
            Self::Ed25519(key) => okp_pkcs8(ED25519_OID, key.as_bytes())?,
            Self::X25519(key) => okp_pkcs8(X25519_OID, key.as_bytes())?,
        })
    }
}

/// PKCS#8 v1 for an Edwards or Montgomery key: the bare secret as a nested
/// OCTET STRING, the form OpenSSL and workerd emit.
fn okp_pkcs8(oid: ObjectIdentifier, secret: &[u8]) -> Result<Vec<u8>> {
    let inner = OctetStringRef::new(secret)?.to_der()?;
    let algorithm = AlgorithmIdentifierRef {
        oid,
        parameters: None,
    };
    Ok(PrivateKeyInfoRef::new(algorithm, OctetStringRef::new(&inner)?).to_der()?)
}
