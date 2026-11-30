//! Primes and Diffie-Hellman groups, keys and agreements.

use rquickjs::{ArrayBuffer, Ctx, Exception, FromJs, IntoJs, TypedArray};
use tokamak_macros::{JsType, host_function};

use super::bignum;
use super::common::{bytes, operation_error, option_bytes};

/// The number of checks a primality test makes.
#[derive(FromJs, JsType)]
pub(crate) struct PrimeCheck {
    checks: u32,
}

#[host_function]
pub(super) fn host_check_prime<'js>(
    ctx: Ctx<'js>,
    candidate: TypedArray<'js, u8>,
    options: PrimeCheck,
) -> rquickjs::Result<bool> {
    let candidate = bytes(&ctx, candidate)?;
    if i32::try_from(options.checks).is_err() {
        return Err(Exception::throw_range(
            &ctx,
            "The value of \"checks\" is out of range",
        ));
    }
    Ok(bignum::check_prime(&candidate))
}

/// A prime to generate: its length in bits, whether it is a safe prime, and
/// the remainder `rem` it leaves when divided by `add`.
#[derive(FromJs, JsType)]
pub(crate) struct PrimeGeneration<'js> {
    bits: u32,
    safe: bool,
    add: Option<TypedArray<'js, u8>>,
    rem: Option<TypedArray<'js, u8>>,
}

#[host_function]
pub(super) fn host_generate_prime<'js>(
    ctx: Ctx<'js>,
    options: PrimeGeneration<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let bits = options.bits;
    if bits < 2 || i32::try_from(bits).is_err() {
        return Err(Exception::throw_range(
            &ctx,
            "The value of \"bits\" is out of range",
        ));
    }
    let add = option_bytes(&ctx, options.add)?;
    let rem = option_bytes(&ctx, options.rem)?;
    let output = bignum::generate_prime(bits, options.safe, add.as_deref(), rem.as_deref())
        .map_err(|error| operation_error(&ctx, error))?;
    ArrayBuffer::new_copy(ctx, &output)
}

/// The Diffie-Hellman group to generate: its prime's length in bits, and its
/// generator.
#[derive(FromJs, JsType)]
pub(crate) struct DhGroup {
    bits: u32,
    generator: u32,
}

/// A Diffie-Hellman group's prime and generator, big-endian.
#[derive(IntoJs, JsType)]
pub(crate) struct DhParams<'js> {
    prime: TypedArray<'js, u8>,
    generator: TypedArray<'js, u8>,
}

#[host_function]
pub(super) fn host_dh_params(ctx: Ctx<'_>, options: DhGroup) -> rquickjs::Result<DhParams<'_>> {
    let (prime, generator) = bignum::dh_parameters(options.bits, options.generator)
        .map_err(|error| operation_error(&ctx, error))?;
    Ok(DhParams {
        prime: TypedArray::new(ctx.clone(), prime)?,
        generator: TypedArray::new(ctx, generator)?,
    })
}

/// A Diffie-Hellman key pair to make in the group of `prime` and
/// `generator`, from `private` when one is given.
#[derive(FromJs, JsType)]
pub(crate) struct DhGeneration<'js> {
    prime: TypedArray<'js, u8>,
    generator: TypedArray<'js, u8>,
    private: Option<TypedArray<'js, u8>>,
}

/// A Diffie-Hellman key pair, big-endian.
#[derive(IntoJs, JsType)]
pub(crate) struct DhKeys<'js> {
    public: TypedArray<'js, u8>,
    private: TypedArray<'js, u8>,
}

#[host_function]
pub(super) fn host_dh_generate<'js>(
    ctx: Ctx<'js>,
    options: DhGeneration<'js>,
) -> rquickjs::Result<DhKeys<'js>> {
    let prime = bytes(&ctx, options.prime)?;
    let generator = bytes(&ctx, options.generator)?;
    let failed = |error| operation_error(&ctx, error);
    let private = match option_bytes(&ctx, options.private)? {
        Some(private) => private,
        None => bignum::random_below(&prime).map_err(failed)?,
    };
    let public = bignum::mod_pow(&generator, &private, &prime).map_err(failed)?;
    Ok(DhKeys {
        public: TypedArray::new(ctx.clone(), public)?,
        private: TypedArray::new(ctx, private)?,
    })
}

/// A Diffie-Hellman agreement in the group of `prime`, between `private` and
/// the peer's public key.
#[derive(FromJs, JsType)]
pub(crate) struct DhAgreement<'js> {
    prime: TypedArray<'js, u8>,
    private: TypedArray<'js, u8>,
    peer: TypedArray<'js, u8>,
}

#[host_function]
pub(super) fn host_dh_compute<'js>(
    ctx: Ctx<'js>,
    options: DhAgreement<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let prime = bytes(&ctx, options.prime)?;
    let private = bytes(&ctx, options.private)?;
    let peer = bytes(&ctx, options.peer)?;
    let secret =
        bignum::mod_pow(&peer, &private, &prime).map_err(|error| operation_error(&ctx, error))?;
    ArrayBuffer::new_copy(ctx, &secret)
}
