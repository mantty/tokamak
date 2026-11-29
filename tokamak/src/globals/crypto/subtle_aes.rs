//! The AES operations of Web Crypto: GCM, CBC, CTR and key wrapping.

use rquickjs::{ArrayBuffer, Ctx, Exception, FromJs, TypedArray};
use tokamak_macros::{JsType, host_function};

use super::aes::{self, Mode, Stream};
use super::common::{bytes, operation_error, optional_bytes, unsupported_algorithm};

/// An AES operation's mode, GCM's tag length or CTR's counter length in bits,
/// and the data GCM authenticates with the input.
#[derive(FromJs, JsType)]
#[qjs(rename_all = "camelCase")]
pub(crate) struct AesParams<'js> {
    tag_length: u32,
    mode: String,
    additional_data: Option<TypedArray<'js, u8>>,
}

#[host_function]
pub(super) fn aes_gcm<'js>(
    ctx: Ctx<'js>,
    encrypt: bool,
    key: TypedArray<'js, u8>,
    iv: TypedArray<'js, u8>,
    input: TypedArray<'js, u8>,
    options: AesParams<'js>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let key = bytes(&ctx, key)?;
    let iv = bytes(&ctx, iv)?;
    let input = bytes(&ctx, input)?;
    let AesParams {
        tag_length,
        mode,
        additional_data,
    } = options;
    let additional_data = optional_bytes(&ctx, additional_data)?;
    let output = match mode.as_str() {
        "AES-GCM" => aes_gcm_operation(
            &ctx,
            encrypt,
            &key,
            GcmParams {
                iv: &iv,
                additional_data: &additional_data,
                tag_length,
            },
            &input,
        ),
        "AES-CBC" => aes_one_shot(&ctx, Mode::Cbc, encrypt, &key, &iv, &input),
        "AES-CTR" => aes_ctr_operation(&ctx, &key, &iv, &input, tag_length),
        "AES-KW" => aes_kw_operation(&ctx, encrypt, &key, &input),
        _ => Err(unsupported_algorithm(&ctx)),
    }?;
    ArrayBuffer::new_copy(ctx, &output)
}

struct GcmParams<'a> {
    iv: &'a [u8],
    additional_data: &'a [u8],
    tag_length: u32,
}

fn aes_gcm_operation(
    ctx: &Ctx<'_>,
    encrypt: bool,
    key: &[u8],
    params: GcmParams<'_>,
    input: &[u8],
) -> rquickjs::Result<Vec<u8>> {
    let GcmParams {
        iv,
        additional_data,
        tag_length,
    } = params;
    let tag_bytes = usize::try_from(tag_length / 8)
        .map_err(|_| operation_error(ctx, "Invalid AES-GCM tag length"))?;
    let failed = |error: aes::Failure| operation_error(ctx, error.0);
    let mut stream = aes::stream(Mode::Gcm, encrypt, key, iv, tag_bytes).map_err(failed)?;
    stream.set_aad(additional_data).map_err(failed)?;
    let text = if encrypt {
        input
    } else {
        let Some(split) = input.len().checked_sub(tag_bytes) else {
            return Err(operation_error(ctx, "The ciphertext is too short"));
        };
        let (text, tag) = input.split_at(split);
        stream.set_tag(tag).map_err(failed)?;
        text
    };
    aes_output(ctx, stream, text)
}

fn aes_one_shot(
    ctx: &Ctx<'_>,
    mode: Mode,
    encrypt: bool,
    key: &[u8],
    iv: &[u8],
    input: &[u8],
) -> rquickjs::Result<Vec<u8>> {
    let stream =
        aes::stream(mode, encrypt, key, iv, 16).map_err(|error| operation_error(ctx, error.0))?;
    aes_output(ctx, stream, input)
}

/// Everything `stream` produces for `input`, followed by any tag.
fn aes_output(
    ctx: &Ctx<'_>,
    mut stream: Box<dyn Stream>,
    input: &[u8],
) -> rquickjs::Result<Vec<u8>> {
    let failed = |error: aes::Failure| operation_error(ctx, error.0);
    let mut output = stream.update(input).map_err(failed)?;
    let finished = stream.finish().map_err(failed)?;
    output.extend(finished.output);
    output.extend(finished.tag.unwrap_or_default());
    Ok(output)
}

fn aes_ctr_operation(
    ctx: &Ctx<'_>,
    key: &[u8],
    counter: &[u8],
    input: &[u8],
    length: u32,
) -> rquickjs::Result<Vec<u8>> {
    let invalid = || operation_error(ctx, "Invalid AES-CTR counter or length");
    let Ok(counter) = <[u8; 16]>::try_from(counter) else {
        return Err(invalid());
    };
    if !(1..=128).contains(&length) {
        return Err(invalid());
    }
    let ctr =
        |counter: &[u8], input: &[u8]| aes_one_shot(ctx, Mode::Ctr, true, key, counter, input);
    // The counter wraps within its rightmost `length` bits; a repeated counter
    // block is an error. The stream increments the full block, which is
    // identical until a wrap, so the input is split at the wrap point.
    if length == 128 {
        return ctr(&counter, input);
    }
    let blocks = input.len().div_ceil(16) as u128;
    let capacity = 1u128 << length;
    if blocks > capacity {
        return Err(operation_error(ctx, "The AES-CTR counter block repeats"));
    }
    let value = u128::from_be_bytes(counter);
    let until_wrap = capacity - (value & (capacity - 1));
    if blocks <= until_wrap {
        return ctr(&counter, input);
    }
    let split = usize::try_from(until_wrap)
        .map_err(|_| Exception::throw_internal(ctx, "AES-CTR split out of range"))?
        * 16;
    let mut output = ctr(&counter, &input[..split])?;
    let wrapped = (value & !(capacity - 1)).to_be_bytes();
    output.extend(ctr(&wrapped, &input[split..])?);
    Ok(output)
}

fn aes_kw_operation(
    ctx: &Ctx<'_>,
    encrypt: bool,
    key: &[u8],
    input: &[u8],
) -> rquickjs::Result<Vec<u8>> {
    if input.len() < if encrypt { 16 } else { 24 } || !input.len().is_multiple_of(8) {
        return Err(operation_error(
            ctx,
            "AES-KW data must be at least 16 bytes and a multiple of 8",
        ));
    }
    let output = if encrypt {
        aes::wrap_key(key, input)
    } else {
        aes::unwrap_key(key, input)
    };
    output.map_err(|error| operation_error(ctx, error.0))
}
