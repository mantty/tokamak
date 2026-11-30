//! Deriving keys from secrets, and comparing secrets in constant time.

use rquickjs::{ArrayBuffer, Ctx, Exception, FromJs, TypedArray};
use subtle::ConstantTimeEq;
use tokamak_macros::{JsType, host_function};

use super::common::{byte_slice, bytes, message_digest, operation_error};

#[host_function]
pub(super) fn timing_safe_equal<'js>(
    ctx: Ctx<'js>,
    left: TypedArray<'js, u8>,
    right: TypedArray<'js, u8>,
) -> rquickjs::Result<bool> {
    let left = byte_slice(&ctx, &left)?;
    let right = byte_slice(&ctx, &right)?;
    if left.len() != right.len() {
        return Err(Exception::throw_type(
            &ctx,
            "Input buffers must have the same byte length",
        ));
    }
    Ok(left.ct_eq(right).into())
}

#[host_function]
pub(super) fn pbkdf2<'js>(
    ctx: Ctx<'js>,
    algorithm: String,
    password: TypedArray<'js, u8>,
    salt: TypedArray<'js, u8>,
    iterations: u32,
    length: u32,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let hash = message_digest(&ctx, &algorithm)?;
    let password = bytes(&ctx, password)?;
    let salt = bytes(&ctx, salt)?;
    if iterations == 0 {
        return Err(operation_error(
            &ctx,
            "PBKDF2 requires at least one iteration",
        ));
    }
    let mut output = vec![0; length as usize];
    hash.pbkdf2(&password, &salt, iterations, &mut output);
    ArrayBuffer::new_copy(ctx, &output)
}

#[host_function]
pub(super) fn hkdf<'js>(
    ctx: Ctx<'js>,
    algorithm: String,
    key: TypedArray<'js, u8>,
    salt: TypedArray<'js, u8>,
    info: TypedArray<'js, u8>,
    length: u32,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let hash = message_digest(&ctx, &algorithm)?;
    let key = bytes(&ctx, key)?;
    let salt = bytes(&ctx, salt)?;
    let info = bytes(&ctx, info)?;
    let mut output = vec![0; length as usize];
    // RFC 5869: an absent salt is a hash-length string of zeros.
    let salt = (!salt.is_empty()).then_some(salt.as_slice());
    hash.hkdf(salt, &key, &info, &mut output)
        .map_err(|_| operation_error(&ctx, "HKDF output is too long"))?;
    ArrayBuffer::new_copy(ctx, &output)
}

/// scrypt's salt, its cost `n`, block size `r` and parallelism `p`, the
/// memory those may use, and the length of the derived key.
#[derive(FromJs, JsType)]
#[qjs(rename_all = "camelCase")]
pub(crate) struct ScryptParams<'js> {
    salt: TypedArray<'js, u8>,
    n: u64,
    r: u64,
    p: u64,
    maxmem: u64,
    key_length: u32,
}

#[host_function]
pub(super) fn host_scrypt<'js>(
    ctx: Ctx<'js>,
    password: TypedArray<'js, u8>,
    options: ScryptParams<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let password = bytes(&ctx, password)?;
    let ScryptParams {
        salt,
        n,
        r,
        p,
        maxmem,
        key_length,
    } = options;
    let salt = bytes(&ctx, salt)?;
    let invalid = |message: &str| Exception::throw_range(&ctx, message);
    if !n.is_power_of_two() || n < 2 {
        return Err(invalid("N must be a power of two greater than one"));
    }
    if r.checked_mul(128)
        .and_then(|value| value.checked_mul(n.saturating_add(p)))
        .is_none_or(|value| value > maxmem)
    {
        return Err(invalid("memory limit exceeded"));
    }
    let log_n = u8::try_from(n.trailing_zeros()).map_err(|_| invalid("N is too large"))?;
    let r = u32::try_from(r).map_err(|_| invalid("r is too large"))?;
    let p = u32::try_from(p).map_err(|_| invalid("p is too large"))?;
    let params = scrypt::Params::new(log_n, r, p).map_err(|error| invalid(&error.to_string()))?;
    let mut output = vec![0; key_length as usize];
    if key_length > 0 {
        scrypt::scrypt(&password, &salt, &params, &mut output)
            .map_err(|error| invalid(&error.to_string()))?;
    }
    ArrayBuffer::new_copy(ctx, &output)
}
