//! Keys as the JavaScript layers hold them: generating, importing and
//! exporting them, and reading the keys that operations are given.

use ::rsa::traits::{PrivateKeyParts, PublicKeyParts};
use ::rsa::{RsaPrivateKey, RsaPublicKey};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{SigningKey, VerifyingKey};
use rquickjs::{ArrayBuffer, Ctx, Exception, FromJs, IntoJs, TypedArray};
use serde_json::{Value as JsonValue, json};
use tokamak_macros::{JsType, host_function};
use x25519_dalek::StaticSecret;

use super::bignum;
use super::common::{
    KeyError, Result, byte_slice, bytes, data_error, left_pad, not_supported_error, operation,
    operation_error, optional_bytes, required, rng, unsupported_algorithm, unsupported_format,
};
use super::curves::{self, Curve, EcPublic};
use super::keys::{KeyMaterial, Kind};
use super::private_key::PrivateKey;
use super::public_key::PublicKey;
use super::rsa;
use crate::js_interop::errors::throw_dom_exception;

/// The key `cryptoGenerateKey` makes: its kind, with an RSA key's modulus
/// length and public exponent, or an EC key's curve.
#[derive(FromJs, JsType)]
#[qjs(rename_all = "camelCase")]
pub(crate) struct KeyGeneration<'js> {
    kind: String,
    modulus_length: Option<u32>,
    public_exponent: Option<TypedArray<'js, u8>>,
    curve: Option<String>,
}

#[host_function]
pub(super) fn host_generate_key<'js>(
    ctx: Ctx<'js>,
    options: KeyGeneration<'js>,
) -> rquickjs::Result<HostKey<'js>> {
    let key = generate_key(&ctx, options)?;
    HostKey::new(&ctx, &KeyMaterial::Private(key))
}

/// A key to import: its bytes in `format`, or the text of a JSON Web Key,
/// which must be of `kind` when one is given. A raw EC key names its curve.
#[derive(FromJs, JsType)]
pub(crate) struct KeyImport<'js> {
    format: String,
    kind: Option<String>,
    curve: Option<String>,
    key: Option<TypedArray<'js, u8>>,
    jwk: Option<String>,
}

#[host_function]
pub(super) fn host_import_key<'js>(
    ctx: Ctx<'js>,
    options: KeyImport<'js>,
) -> rquickjs::Result<HostKey<'js>> {
    let input = optional_bytes(&ctx, options.key)?;
    let kind = options.kind.as_deref();
    let material = match options.format.as_str() {
        "raw" => raw_key(&ctx, &input, kind, options.curve.as_deref())?,
        "jwk" => jwk_key(&ctx, kind, options.jwk)?,
        format => parse_der(&ctx, &input, format)?,
    };
    HostKey::new(&ctx, &of_kind(&ctx, material, kind)?)
}

/// A key as the JavaScript layers hold it: its kind, its SPKI and, when private,
/// its PKCS#8, with an RSA key's modulus length and exponent or an EC key's curve.
#[derive(IntoJs, JsType)]
#[qjs(rename_all = "camelCase")]
pub(crate) struct HostKey<'js> {
    kind: &'static str,
    public: TypedArray<'js, u8>,
    private: Option<TypedArray<'js, u8>>,
    modulus_length: Option<u32>,
    public_exponent: Option<TypedArray<'js, u8>>,
    named_curve: Option<&'static str>,
}

impl<'js> HostKey<'js> {
    fn new(ctx: &Ctx<'js>, material: &KeyMaterial) -> rquickjs::Result<Self> {
        let public = material.public();
        let spki = TypedArray::new(ctx.clone(), public_der(ctx, &public)?)?;
        let private = match material {
            KeyMaterial::Private(key) => {
                let pkcs8 = key.to_pkcs8().map_err(|error| operation(ctx, &error))?;
                Some(TypedArray::new(ctx.clone(), pkcs8)?)
            }
            KeyMaterial::Public(_) => None,
        };
        let (modulus_length, public_exponent, named_curve) = match &public {
            PublicKey::Rsa(key) => {
                let exponent = TypedArray::new(ctx.clone(), bignum::bytes(key.e()))?;
                (Some(key.n().bits()), Some(exponent), None)
            }
            PublicKey::Ec(key) => (None, None, Some(curves::curve_name(key))),
            PublicKey::Ed25519(_) | PublicKey::X25519(_) => (None, None, None),
        };
        Ok(Self {
            kind: material.kind().name(),
            public: spki,
            private,
            modulus_length,
            public_exponent,
            named_curve,
        })
    }
}

/// A key to export in `format`: its DER bytes in `keyFormat`, which must be
/// of `kind` when one is given.
#[derive(FromJs, JsType)]
#[qjs(rename_all = "camelCase")]
pub(crate) struct KeyExport<'js> {
    format: String,
    key_format: String,
    key: TypedArray<'js, u8>,
    kind: Option<String>,
}

#[host_function]
pub(super) fn host_export_key<'js>(
    ctx: Ctx<'js>,
    options: KeyExport<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let material = der_key(
        &ctx,
        &options.key,
        &options.key_format,
        options.kind.as_deref(),
    )?;
    let output = match options.format.as_str() {
        "spki" => public_der(&ctx, &material.public())?,
        "pkcs8" => private_der(&ctx, &material)?,
        "raw" => material.public().to_raw().ok_or_else(|| {
            not_supported_error(&ctx, "Raw export is not supported for this algorithm")
        })?,
        "jwk" => {
            let jwk = jwk_export(&material).map_err(|error| operation(&ctx, &error))?;
            serde_json::to_vec(&jwk)
                .map_err(|error| Exception::throw_internal(&ctx, &error.to_string()))?
        }
        _ => return Err(unsupported_format(&ctx)),
    };
    ArrayBuffer::new_copy(ctx, &output)
}

/// The curve `WebCrypto` calls `name`.
pub(super) fn parse_curve(ctx: &Ctx<'_>, name: &str) -> rquickjs::Result<Curve> {
    Curve::parse(name)
        .ok_or_else(|| not_supported_error(ctx, "The requested elliptic curve is not supported"))
}

fn generate_key(ctx: &Ctx<'_>, options: KeyGeneration<'_>) -> rquickjs::Result<PrivateKey> {
    Ok(match options.kind.as_str() {
        "rsa" | "rsa-pss" | "rsa-oaep" => {
            let modulus_length = required(ctx, options.modulus_length, "modulusLength")?;
            let exponent = required(ctx, options.public_exponent, "publicExponent")?;
            PrivateKey::Rsa(
                rsa::generate(modulus_length as usize, &bytes(ctx, exponent)?)
                    .map_err(|error| operation(ctx, &error))?,
            )
        }
        "ec" => {
            let curve = required(ctx, options.curve, "curve")?;
            PrivateKey::Ec(curves::generate(parse_curve(ctx, &curve)?))
        }
        "ed25519" => PrivateKey::Ed25519(ed25519_dalek::SigningKey::generate(&mut rng())),
        "x25519" => PrivateKey::X25519(x25519_dalek::StaticSecret::random_from_rng(&mut rng())),
        _ => return Err(unsupported_algorithm(ctx)),
    })
}

/// The key DER-encoded in `key` as `format`, which must be of `kind` when one
/// is given.
pub(super) fn der_key(
    ctx: &Ctx<'_>,
    key: &TypedArray<'_, u8>,
    format: &str,
    kind: Option<&str>,
) -> rquickjs::Result<KeyMaterial> {
    of_kind(ctx, parse_der(ctx, byte_slice(ctx, key)?, format)?, kind)
}

/// The key DER-encoded in `input` as `format`: SPKI, PKCS#8, or `der` for
/// whichever of them `input` is.
fn parse_der(ctx: &Ctx<'_>, input: &[u8], format: &str) -> rquickjs::Result<KeyMaterial> {
    let material = match format {
        "spki" => PublicKey::from_spki(input).map(KeyMaterial::Public),
        "pkcs8" => PrivateKey::from_pkcs8(input).map(KeyMaterial::Private),
        "der" => PrivateKey::from_pkcs8(input)
            .map(KeyMaterial::Private)
            .or_else(|_| PublicKey::from_spki(input).map(KeyMaterial::Public)),
        _ => return Err(unsupported_format(ctx)),
    };
    material.map_err(|error| key_error(ctx, error))
}

/// The raw public key `input`, of the kind `kind` names; an EC key's `curve`
/// names its curve.
fn raw_key(
    ctx: &Ctx<'_>,
    input: &[u8],
    kind: Option<&str>,
    curve: Option<&str>,
) -> rquickjs::Result<KeyMaterial> {
    let Some(kind) = kind.and_then(Kind::parse).filter(|kind| *kind != Kind::Rsa) else {
        return Err(not_supported_error(
            ctx,
            "Raw import is not supported for this algorithm",
        ));
    };
    let curve = curve.and_then(Curve::parse);
    KeyMaterial::from_raw(kind, curve, input).map_err(|error| key_error(ctx, error))
}

/// The key in the JSON Web Key `text`, of the kind `kind` names.
fn jwk_key(
    ctx: &Ctx<'_>,
    kind: Option<&str>,
    text: Option<String>,
) -> rquickjs::Result<KeyMaterial> {
    let text = required(ctx, text, "jwk")?;
    let jwk: JsonValue =
        serde_json::from_str(&text).map_err(|error| data_error(ctx, &error.to_string()))?;
    let kind = kind
        .and_then(Kind::parse)
        .ok_or_else(|| data_error(ctx, "The JWK does not match the requested algorithm"))?;
    jwk_import(kind, &jwk).map_err(|error| key_error(ctx, error))
}

/// `material`, which must be of the kind `kind` names when one is given.
fn of_kind(
    ctx: &Ctx<'_>,
    material: KeyMaterial,
    kind: Option<&str>,
) -> rquickjs::Result<KeyMaterial> {
    if kind.is_some_and(|name| Kind::parse(name) != Some(material.kind())) {
        return Err(data_error(
            ctx,
            "The key does not match the requested algorithm",
        ));
    }
    Ok(material)
}

fn key_error(ctx: &Ctx<'_>, error: KeyError) -> rquickjs::Error {
    match error {
        KeyError::Data(message) => data_error(ctx, &message),
        KeyError::Operation(message) => operation_error(ctx, &message),
    }
}

fn public_der(ctx: &Ctx<'_>, key: &PublicKey) -> rquickjs::Result<Vec<u8>> {
    key.to_spki().map_err(|error| operation(ctx, &error))
}

fn private_der(ctx: &Ctx<'_>, material: &KeyMaterial) -> rquickjs::Result<Vec<u8>> {
    match material {
        KeyMaterial::Private(key) => key.to_pkcs8().map_err(|error| operation(ctx, &error)),
        KeyMaterial::Public(_) => Err(throw_dom_exception(
            ctx,
            "InvalidAccessError",
            "The key is not private",
        )),
    }
}

pub(super) fn rsa_private<'a>(
    ctx: &Ctx<'_>,
    material: &'a KeyMaterial,
) -> rquickjs::Result<&'a ::rsa::RsaPrivateKey> {
    match material {
        KeyMaterial::Private(PrivateKey::Rsa(key)) => Ok(key),
        KeyMaterial::Private(_) => Err(operation_error(ctx, "An RSA key is required")),
        KeyMaterial::Public(_) => Err(private_required(ctx)),
    }
}

pub(super) fn rsa_public<'a>(
    ctx: &Ctx<'_>,
    key: &'a PublicKey,
) -> rquickjs::Result<&'a ::rsa::RsaPublicKey> {
    match key {
        PublicKey::Rsa(key) => Ok(key),
        _ => Err(operation_error(ctx, "An RSA key is required")),
    }
}

pub(super) fn private_required(ctx: &Ctx<'_>) -> rquickjs::Error {
    throw_dom_exception(ctx, "InvalidAccessError", "A private key is required")
}

// Keys as JSON Web Keys.

/// The key in `jwk`, which must be of `kind`.
fn jwk_import(kind: Kind, jwk: &JsonValue) -> Result<KeyMaterial> {
    let key_type = jwk
        .get("kty")
        .and_then(JsonValue::as_str)
        .unwrap_or_default();
    match (kind, key_type) {
        (Kind::Rsa, "RSA") => rsa_from_jwk(jwk),
        (Kind::Ec, "EC") => ec_from_jwk(jwk),
        (Kind::Ed25519, "OKP") => {
            let (public, secret) = okp_from_jwk(jwk, "Ed25519")?;
            Ok(match secret {
                Some(secret) => {
                    KeyMaterial::Private(PrivateKey::Ed25519(SigningKey::from_bytes(&secret)))
                }
                None => KeyMaterial::Public(PublicKey::Ed25519(VerifyingKey::from_bytes(&public)?)),
            })
        }
        (Kind::X25519, "OKP") => {
            let (public, secret) = okp_from_jwk(jwk, "X25519")?;
            Ok(match secret {
                Some(secret) => {
                    KeyMaterial::Private(PrivateKey::X25519(StaticSecret::from(secret)))
                }
                None => {
                    KeyMaterial::Public(PublicKey::X25519(x25519_dalek::PublicKey::from(public)))
                }
            })
        }
        _ => Err(KeyError::data(
            "The JWK does not match the requested algorithm",
        )),
    }
}

#[allow(clippy::many_single_char_names)] // Names follow the RSA JWK fields.
fn rsa_from_jwk(jwk: &JsonValue) -> Result<KeyMaterial> {
    let n = bignum::integer(&jwk_bytes(jwk, "n")?);
    let e = bignum::integer(&jwk_bytes(jwk, "e")?);
    if jwk.get("d").is_none() {
        return Ok(KeyMaterial::Public(PublicKey::Rsa(RsaPublicKey::new(
            n, e,
        )?)));
    }
    let d = bignum::integer(&jwk_bytes(jwk, "d")?);
    let p = bignum::integer(&jwk_bytes(jwk, "p")?);
    let q = bignum::integer(&jwk_bytes(jwk, "q")?);
    for field in ["dp", "dq", "qi"] {
        jwk_bytes(jwk, field)?;
    }
    let key = RsaPrivateKey::from_components(n, e, d, vec![p, q])?;
    Ok(KeyMaterial::Private(PrivateKey::Rsa(key)))
}

fn ec_from_jwk(jwk: &JsonValue) -> Result<KeyMaterial> {
    let curve = Curve::parse(&jwk_string(jwk, "crv")?)
        .ok_or_else(|| KeyError::data("The JWK curve is not supported"))?;
    let too_long = || KeyError::data("The JWK coordinate is too long");
    let x = left_pad(&jwk_bytes(jwk, "x")?, curve.size()).ok_or_else(too_long)?;
    let y = left_pad(&jwk_bytes(jwk, "y")?, curve.size()).ok_or_else(too_long)?;
    let mut point = vec![4];
    point.extend(x);
    point.extend(y);
    let public = curves::decode_point(curve, &point)
        .map_err(|error| KeyError::operation(error.message()))?;
    if jwk.get("d").is_none() {
        return Ok(KeyMaterial::Public(PublicKey::Ec(public)));
    }
    let secret = curves::secret_from_scalar(curve, &jwk_bytes(jwk, "d")?)?;
    if curves::public_of(&secret) != public {
        return Err(KeyError::operation(
            "The JWK private key does not match its public key",
        ));
    }
    Ok(KeyMaterial::Private(PrivateKey::Ec(secret)))
}

fn okp_from_jwk(jwk: &JsonValue, curve: &str) -> Result<([u8; 32], Option<[u8; 32]>)> {
    if jwk_string(jwk, "crv")? != curve {
        return Err(KeyError::data(
            "The JWK curve does not match the requested algorithm",
        ));
    }
    let public = <[u8; 32]>::try_from(jwk_bytes(jwk, "x")?.as_slice())?;
    let secret = match jwk.get("d") {
        Some(_) => Some(<[u8; 32]>::try_from(jwk_bytes(jwk, "d")?.as_slice())?),
        None => None,
    };
    Ok((public, secret))
}

/// `material` as a JSON Web Key.
fn jwk_export(material: &KeyMaterial) -> Result<JsonValue> {
    match material {
        KeyMaterial::Private(key) => private_jwk(key),
        KeyMaterial::Public(key) => Ok(public_jwk(key)),
    }
}

fn private_jwk(key: &PrivateKey) -> Result<JsonValue> {
    Ok(match key {
        PrivateKey::Rsa(key) => rsa_private_jwk(key)?,
        PrivateKey::Ec(key) => {
            let mut jwk = ec_public_jwk(&curves::public_of(key));
            jwk["d"] = json!(URL_SAFE_NO_PAD.encode(curves::secret_bytes(key)));
            jwk
        }
        PrivateKey::Ed25519(key) => okp_jwk(
            "Ed25519",
            key.verifying_key().as_bytes(),
            Some(&key.to_bytes()),
        ),
        PrivateKey::X25519(key) => okp_jwk(
            "X25519",
            x25519_dalek::PublicKey::from(key).as_bytes(),
            Some(&key.to_bytes()),
        ),
    })
}

fn public_jwk(key: &PublicKey) -> JsonValue {
    match key {
        PublicKey::Rsa(key) => rsa_public_jwk(key),
        PublicKey::Ec(key) => ec_public_jwk(key),
        PublicKey::Ed25519(key) => okp_jwk("Ed25519", key.as_bytes(), None),
        PublicKey::X25519(key) => okp_jwk("X25519", key.as_bytes(), None),
    }
}

fn rsa_public_jwk(key: &RsaPublicKey) -> JsonValue {
    json!({
        "kty": "RSA",
        "n": URL_SAFE_NO_PAD.encode(bignum::bytes(key.n())),
        "e": URL_SAFE_NO_PAD.encode(bignum::bytes(key.e())),
    })
}

fn rsa_private_jwk(key: &RsaPrivateKey) -> Result<JsonValue> {
    let incomplete = || KeyError::operation("RSA private key is incomplete");
    let [p, q] = key.primes() else {
        return Err(incomplete());
    };
    Ok(json!({
        "kty": "RSA",
        "n": URL_SAFE_NO_PAD.encode(bignum::bytes(key.n())),
        "e": URL_SAFE_NO_PAD.encode(bignum::bytes(key.e())),
        "d": URL_SAFE_NO_PAD.encode(bignum::bytes(key.d())),
        "p": URL_SAFE_NO_PAD.encode(bignum::bytes(p)),
        "q": URL_SAFE_NO_PAD.encode(bignum::bytes(q)),
        "dp": URL_SAFE_NO_PAD.encode(bignum::bytes(key.dp().ok_or_else(incomplete)?)),
        "dq": URL_SAFE_NO_PAD.encode(bignum::bytes(key.dq().ok_or_else(incomplete)?)),
        "qi": URL_SAFE_NO_PAD.encode(bignum::bytes(&key.qinv().ok_or_else(incomplete)?.retrieve())),
    }))
}

fn ec_public_jwk(key: &EcPublic) -> JsonValue {
    let (x, y) = curves::coordinates(key);
    json!({
        "kty": "EC",
        "crv": curves::curve_name(key),
        "x": URL_SAFE_NO_PAD.encode(x),
        "y": URL_SAFE_NO_PAD.encode(y),
    })
}

fn okp_jwk(curve: &str, public: &[u8], secret: Option<&[u8]>) -> JsonValue {
    let mut jwk = json!({
        "kty": "OKP",
        "crv": curve,
        "x": URL_SAFE_NO_PAD.encode(public),
    });
    if let Some(secret) = secret {
        jwk["d"] = json!(URL_SAFE_NO_PAD.encode(secret));
    }
    jwk
}

fn jwk_string(jwk: &JsonValue, name: &str) -> Result<String> {
    jwk.get(name)
        .and_then(JsonValue::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| KeyError::Data(format!("JWK field {name} is required")))
}

fn jwk_bytes(jwk: &JsonValue, name: &str) -> Result<Vec<u8>> {
    Ok(URL_SAFE_NO_PAD.decode(jwk_string(jwk, name)?)?)
}
