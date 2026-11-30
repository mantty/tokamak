//! Signing and verifying with a key.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rquickjs::{ArrayBuffer, Ctx, FromJs, TypedArray};
use tokamak_macros::{JsType, host_function};

use super::common::{KeyError, bytes, message_digest, operation, required, unsupported_algorithm};
use super::curves;
use super::host_keys::{der_key, private_required};
use super::keys::KeyMaterial;
use super::private_key::PrivateKey;
use super::public_key::PublicKey;
use super::rsa;

/// A signature scheme, `kind`, whose kind of key the key must be; the key's
/// DER bytes in `format`; the message digest; and RSA-PSS's salt length.
#[derive(FromJs, JsType)]
#[qjs(rename_all = "camelCase")]
pub(crate) struct Signing<'js> {
    kind: String,
    key: TypedArray<'js, u8>,
    format: String,
    hash: String,
    salt_length: Option<u32>,
}

#[host_function]
pub(super) fn host_sign<'js>(
    ctx: Ctx<'js>,
    input: TypedArray<'js, u8>,
    options: Signing<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let input = bytes(&ctx, input)?;
    let output = sign_key(&ctx, &input, &options)?;
    ArrayBuffer::new_copy(ctx, &output)
}

#[host_function]
pub(super) fn host_verify<'js>(
    ctx: Ctx<'js>,
    signature: TypedArray<'js, u8>,
    message: TypedArray<'js, u8>,
    options: Signing<'js>,
) -> rquickjs::Result<bool> {
    let signature = bytes(&ctx, signature)?;
    let message = bytes(&ctx, message)?;
    verify_key(&ctx, &signature, &message, &options)
}

fn sign_key(ctx: &Ctx<'_>, message: &[u8], options: &Signing<'_>) -> rquickjs::Result<Vec<u8>> {
    let material = der_key(ctx, &options.key, &options.format, Some(&options.kind))?;
    let hash = || message_digest(ctx, &options.hash);
    let KeyMaterial::Private(key) = &material else {
        return Err(private_required(ctx));
    };
    let failed = |error: KeyError| operation(ctx, &error);
    match (options.kind.as_str(), key) {
        ("rsa", PrivateKey::Rsa(key)) => rsa::sign_pkcs1(key, hash()?, message).map_err(failed),
        ("rsa-pss", PrivateKey::Rsa(key)) => {
            let salt_length = required(ctx, options.salt_length, "saltLength")? as usize;
            rsa::sign_pss(key, hash()?, salt_length, message).map_err(failed)
        }
        ("ec" | "ecdsa", PrivateKey::Ec(key)) => {
            curves::sign(key, &hash()?.digest(message)).map_err(failed)
        }
        ("ed25519", PrivateKey::Ed25519(key)) => Ok(ed25519_sign(key, message)),
        _ => Err(unsupported_algorithm(ctx)),
    }
}

fn verify_key(
    ctx: &Ctx<'_>,
    signature: &[u8],
    message: &[u8],
    options: &Signing<'_>,
) -> rquickjs::Result<bool> {
    let key = der_key(ctx, &options.key, &options.format, Some(&options.kind))?.public();
    let hash = || message_digest(ctx, &options.hash);
    match (options.kind.as_str(), &key) {
        ("rsa", PublicKey::Rsa(key)) => Ok(rsa::verify_pkcs1(key, hash()?, message, signature)),
        ("rsa-pss", PublicKey::Rsa(key)) => {
            let salt_length = required(ctx, options.salt_length, "saltLength")? as usize;
            Ok(rsa::verify_pss(
                key,
                hash()?,
                salt_length,
                message,
                signature,
            ))
        }
        ("ec" | "ecdsa", PublicKey::Ec(key)) => {
            Ok(curves::verify(key, &hash()?.digest(message), signature))
        }
        ("ed25519", PublicKey::Ed25519(key)) => Ok(ed25519_verify(key, message, signature)),
        _ => Err(unsupported_algorithm(ctx)),
    }
}

fn ed25519_sign(key: &SigningKey, message: &[u8]) -> Vec<u8> {
    key.sign(message).to_bytes().to_vec()
}

fn ed25519_verify(key: &VerifyingKey, message: &[u8], signature: &[u8]) -> bool {
    Signature::from_slice(signature).is_ok_and(|signature| key.verify(message, &signature).is_ok())
}
