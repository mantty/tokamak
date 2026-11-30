//! What the crypto modules share: the entropy source, key failures, input
//! bytes and the exceptions they throw.

use rquickjs::{Ctx, Exception, TypedArray};

use super::hash::Hash;
use crate::js_interop::errors::throw_dom_exception;

/// The process entropy source, infallible for every cryptographic API.
pub(super) fn rng() -> rand_core::UnwrapErr<getrandom::SysRng> {
    rand_core::UnwrapErr(getrandom::SysRng)
}

pub(super) fn message_digest(ctx: &Ctx<'_>, algorithm: &str) -> rquickjs::Result<Hash> {
    Hash::parse(algorithm).ok_or_else(|| unsupported_algorithm(ctx))
}

/// `value`, which the option `name` must give.
pub(super) fn required<T>(ctx: &Ctx<'_>, value: Option<T>, name: &str) -> rquickjs::Result<T> {
    value.ok_or_else(|| Exception::throw_type(ctx, &format!("{name} is required")))
}

pub(super) fn optional_bytes(
    ctx: &Ctx<'_>,
    value: Option<TypedArray<'_, u8>>,
) -> rquickjs::Result<Vec<u8>> {
    Ok(option_bytes(ctx, value)?.unwrap_or_default())
}

pub(super) fn option_bytes(
    ctx: &Ctx<'_>,
    value: Option<TypedArray<'_, u8>>,
) -> rquickjs::Result<Option<Vec<u8>>> {
    value.map(|value| bytes(ctx, value)).transpose()
}

pub(super) fn bytes(ctx: &Ctx<'_>, input: TypedArray<'_, u8>) -> rquickjs::Result<Vec<u8>> {
    byte_slice(ctx, &input).map(ToOwned::to_owned)
}

pub(super) fn byte_slice<'a>(
    ctx: &Ctx<'_>,
    input: &'a TypedArray<'_, u8>,
) -> rquickjs::Result<&'a [u8]> {
    input
        .as_bytes()
        .ok_or_else(|| Exception::throw_type(ctx, "Detached buffer"))
}

pub(super) fn operation(ctx: &Ctx<'_>, error: &KeyError) -> rquickjs::Error {
    operation_error(ctx, error.message())
}

pub(super) fn operation_error(ctx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    throw_dom_exception(ctx, "OperationError", message)
}

pub(super) fn data_error(ctx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    throw_dom_exception(ctx, "DataError", message)
}

pub(super) fn not_supported_error(ctx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    throw_dom_exception(ctx, "NotSupportedError", message)
}

pub(super) fn unsupported_algorithm(ctx: &Ctx<'_>) -> rquickjs::Error {
    not_supported_error(
        ctx,
        "The requested cryptographic algorithm is not supported",
    )
}

pub(super) fn unsupported_format(ctx: &Ctx<'_>) -> rquickjs::Error {
    not_supported_error(ctx, "The requested key format is not supported")
}

/// A key could not be decoded or encoded (`Data`), or an operation on a
/// well-formed key failed (`Operation`), matching the `DOMException` names.
#[derive(Debug)]
pub(super) enum KeyError {
    Data(String),
    Operation(String),
}

impl KeyError {
    pub(super) fn data(message: &str) -> Self {
        Self::Data(message.to_owned())
    }

    pub(super) fn operation(message: &str) -> Self {
        Self::Operation(message.to_owned())
    }

    pub(super) fn message(&self) -> &str {
        match self {
            Self::Data(message) | Self::Operation(message) => message,
        }
    }
}

impl<E: std::fmt::Display> From<E> for KeyError {
    fn from(error: E) -> Self {
        Self::Data(error.to_string())
    }
}

pub(super) type Result<T> = std::result::Result<T, KeyError>;

/// Big-endian `value` zero-extended to `size` bytes, or `None` when it is longer.
pub(super) fn left_pad(value: &[u8], size: usize) -> Option<Vec<u8>> {
    let start = size.checked_sub(value.len())?;
    let mut padded = vec![0; size];
    padded[start..].copy_from_slice(value);
    Some(padded)
}

/// What the crypto modules' tests share.
#[cfg(test)]
pub(super) mod testutil {
    /// The bytes the hexadecimal `text` spells.
    pub(crate) fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16))
            .collect::<Result<_, _>>()
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::left_pad;

    #[test]
    fn left_pad_fills_leading_zeros_up_to_the_size() {
        assert_eq!(left_pad(&[1, 2], 4), Some(vec![0, 0, 1, 2]));
        assert_eq!(left_pad(&[1, 2], 2), Some(vec![1, 2]));
        assert_eq!(left_pad(&[1, 2, 3], 2), None);
    }
}
