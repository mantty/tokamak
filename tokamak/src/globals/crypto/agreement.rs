//! Key agreement: Web Crypto's derivation from a key pair, and node:crypto's
//! ECDH.

use rquickjs::{ArrayBuffer, Ctx, Exception, FromJs, TypedArray};
use tokamak_macros::{JsType, host_function};

use super::common::{byte_slice, bytes, operation, operation_error};
use super::curves::{self, Curve};
use super::host_keys::{der_key, parse_curve, private_required};
use super::keys::KeyMaterial;
use super::private_key::PrivateKey;
use super::public_key::PublicKey;

/// A key agreement's private key, its DER bytes in `format`, which must be
/// of `kind`; and the peer's public key in SPKI.
#[derive(FromJs, JsType)]
pub(crate) struct Agreement<'js> {
    key: TypedArray<'js, u8>,
    format: String,
    kind: String,
    peer: TypedArray<'js, u8>,
}

#[host_function]
pub(super) fn host_derive<'js>(
    ctx: Ctx<'js>,
    options: Agreement<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let material = der_key(&ctx, &options.key, &options.format, Some(&options.kind))?;
    let peer = bytes(&ctx, options.peer)?;
    let peer = PublicKey::from_spki(&peer).map_err(|error| operation(&ctx, &error))?;
    let KeyMaterial::Private(private) = material else {
        return Err(private_required(&ctx));
    };
    let output = match (&private, &peer) {
        (PrivateKey::Ec(key), PublicKey::Ec(peer)) => {
            curves::agree(key, peer).map_err(|error| operation(&ctx, &error))?
        }
        (PrivateKey::X25519(key), PublicKey::X25519(peer)) => {
            key.diffie_hellman(peer).as_bytes().to_vec()
        }
        _ => return Err(operation_error(&ctx, "The keys do not share an algorithm")),
    };
    ArrayBuffer::new_copy(ctx, &output)
}

fn point_format(ctx: &Ctx<'_>, format: &str) -> rquickjs::Result<bool> {
    match format {
        "compressed" => Ok(true),
        "uncompressed" => Ok(false),
        _ => Err(Exception::throw_type(
            ctx,
            "The point format must be \"compressed\" or \"uncompressed\"",
        )),
    }
}

/// An ECDH private key: its curve, as `WebCrypto` names it, and its scalar.
#[derive(FromJs, JsType)]
pub(crate) struct EcdhKey<'js> {
    curve: String,
    private: TypedArray<'js, u8>,
}

impl EcdhKey<'_> {
    fn secret(&self, ctx: &Ctx<'_>) -> rquickjs::Result<(Curve, curves::EcSecret)> {
        let curve = parse_curve(ctx, &self.curve)?;
        let private = byte_slice(ctx, &self.private)?;
        let key =
            curves::secret_from_scalar(curve, private).map_err(|error| operation(ctx, &error))?;
        Ok((curve, key))
    }
}

#[host_function]
pub(super) fn host_ecdh_public<'js>(
    ctx: Ctx<'js>,
    key: EcdhKey<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let (_, key) = key.secret(&ctx)?;
    ArrayBuffer::new_copy(ctx, curves::encode_point(&curves::public_of(&key), false))
}

#[host_function]
pub(super) fn host_ecdh_compute<'js>(
    ctx: Ctx<'js>,
    key: EcdhKey<'js>,
    peer: TypedArray<'js, u8>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let (curve, key) = key.secret(&ctx)?;
    let peer = bytes(&ctx, peer)?;
    let peer = curves::decode_point(curve, &peer).map_err(|error| operation(&ctx, &error))?;
    let output = curves::agree(&key, &peer).map_err(|error| operation(&ctx, &error))?;
    ArrayBuffer::new_copy(ctx, &output)
}

/// An EC point encoding: the curve, as `WebCrypto` names it, and whether the
/// point is `compressed` or `uncompressed`.
#[derive(FromJs, JsType)]
pub(crate) struct PointEncoding {
    curve: String,
    format: String,
}

#[host_function]
pub(super) fn host_ecdh_convert<'js>(
    ctx: Ctx<'js>,
    input: TypedArray<'js, u8>,
    options: PointEncoding,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let input = bytes(&ctx, input)?;
    let curve = parse_curve(&ctx, &options.curve)?;
    let point = curves::decode_point(curve, &input).map_err(|error| operation(&ctx, &error))?;
    let compressed = point_format(&ctx, &options.format)?;
    ArrayBuffer::new_copy(ctx, curves::encode_point(&point, compressed))
}
