//! Encrypting and decrypting with an RSA key: RSA-OAEP, and node:crypto's
//! private encryption and public decryption.

use rquickjs::{ArrayBuffer, Ctx, FromJs, TypedArray};
use tokamak_macros::{JsType, host_function};

use super::common::{bytes, message_digest, not_supported_error, operation};
use super::hash::Hash;
use super::host_keys::{der_key, rsa_private, rsa_public};
use super::keys::KeyMaterial;
use super::rsa;

/// An RSA-OAEP operation's key, its DER bytes in `format`; its digest; and
/// its label.
#[derive(FromJs, JsType)]
pub(crate) struct Oaep<'js> {
    key: TypedArray<'js, u8>,
    format: String,
    hash: String,
    label: TypedArray<'js, u8>,
}

#[host_function]
pub(super) fn host_encrypt<'js>(
    ctx: Ctx<'js>,
    input: TypedArray<'js, u8>,
    options: Oaep<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let plaintext = bytes(&ctx, input)?;
    let (material, hash, label) = oaep_operands(&ctx, options)?;
    let output = rsa_public(&ctx, &material.public()).and_then(|key| {
        rsa::encrypt_oaep(key, hash, &label, &plaintext).map_err(|error| operation(&ctx, &error))
    })?;
    ArrayBuffer::new_copy(ctx, &output)
}

#[host_function]
pub(super) fn host_decrypt<'js>(
    ctx: Ctx<'js>,
    input: TypedArray<'js, u8>,
    options: Oaep<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let ciphertext = bytes(&ctx, input)?;
    let (material, hash, label) = oaep_operands(&ctx, options)?;
    let key = rsa_private(&ctx, &material)?;
    let output = rsa::decrypt_oaep(key, hash, &label, &ciphertext)
        .map_err(|error| operation(&ctx, &error))?;
    ArrayBuffer::new_copy(ctx, &output)
}

fn oaep_operands(
    ctx: &Ctx<'_>,
    options: Oaep<'_>,
) -> rquickjs::Result<(KeyMaterial, Hash, Vec<u8>)> {
    let material = der_key(ctx, &options.key, &options.format, Some("rsa-oaep"))?;
    let hash = message_digest(ctx, &options.hash)?;
    let label = bytes(ctx, options.label)?;
    Ok((material, hash, label))
}

/// An RSA key for a raw operation: its DER bytes in `format`, which must be
/// of `kind`, and the padding, PKCS#1 when absent.
#[derive(FromJs, JsType)]
pub(crate) struct RsaLegacy<'js> {
    kind: String,
    format: String,
    key: TypedArray<'js, u8>,
    padding: Option<u32>,
}

impl RsaLegacy<'_> {
    fn key(&self, ctx: &Ctx<'_>) -> rquickjs::Result<KeyMaterial> {
        der_key(ctx, &self.key, &self.format, Some(&self.kind))
    }

    fn padding(&self, ctx: &Ctx<'_>) -> rquickjs::Result<rsa::Padding> {
        rsa::Padding::parse(self.padding).ok_or_else(|| {
            not_supported_error(ctx, "The requested RSA padding mode is not supported")
        })
    }
}

#[host_function]
pub(super) fn host_rsa_legacy_private_encrypt<'js>(
    ctx: Ctx<'js>,
    input: TypedArray<'js, u8>,
    options: RsaLegacy<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let plaintext = bytes(&ctx, input)?;
    let material = options.key(&ctx)?;
    let key = rsa_private(&ctx, &material)?;
    let padding = options.padding(&ctx)?;
    let output =
        rsa::private_encrypt(key, padding, &plaintext).map_err(|error| operation(&ctx, &error))?;
    ArrayBuffer::new_copy(ctx, &output)
}

#[host_function]
pub(super) fn host_rsa_legacy_public_decrypt<'js>(
    ctx: Ctx<'js>,
    input: TypedArray<'js, u8>,
    options: RsaLegacy<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let ciphertext = bytes(&ctx, input)?;
    let material = options.key(&ctx)?;
    let padding = options.padding(&ctx)?;
    let output = rsa_public(&ctx, &material.public()).and_then(|key| {
        rsa::public_decrypt(key, padding, &ciphertext).map_err(|error| operation(&ctx, &error))
    })?;
    ArrayBuffer::new_copy(ctx, &output)
}
