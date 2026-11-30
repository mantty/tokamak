//! The host functions of `CompressionStream` and `node:zlib`.

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use rquickjs::class::Trace;
use rquickjs::{Class, Ctx, Exception, IntoJs, JsLifetime, TypedArray};
use tokamak_macros::{JsType, host_function};
use zstd::zstd_safe::{self as z, CParameter as C, DParameter, InBuffer, OutBuffer};

use super::brotli::Brotli;
use super::codec::{CodecError, CodecOptions, Step};
use super::zlib::Zlib;
use crate::js_interop::typed::{JsFunction, Serde};

enum Codec {
    Compress(Compress),
    Decompress(Decompress),
}

impl Codec {
    // Codec counters advance by at most the supplied usize-sized slices.
    #[allow(clippy::cast_possible_truncation)]
    fn step(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        finish: bool,
    ) -> Result<(usize, usize, Status), String> {
        let (before_in, before_out) = self.totals();
        let (compress_flush, decompress_flush) = if finish {
            (FlushCompress::Finish, FlushDecompress::Finish)
        } else {
            (FlushCompress::None, FlushDecompress::None)
        };
        let status = match self {
            Self::Compress(codec) => codec
                .compress(input, output, compress_flush)
                .map_err(|error| error.to_string())?,
            Self::Decompress(codec) => codec
                .decompress(input, output, decompress_flush)
                .map_err(|error| error.to_string())?,
        };
        let (after_in, after_out) = self.totals();
        Ok((
            (after_in - before_in) as usize,
            (after_out - before_out) as usize,
            status,
        ))
    }

    fn totals(&self) -> (u64, u64) {
        match self {
            Self::Compress(codec) => (codec.total_in(), codec.total_out()),
            Self::Decompress(codec) => (codec.total_in(), codec.total_out()),
        }
    }
}

tokamak_macros::host_functions! {
    pub(crate),
    "createCompression" => create,
    "createNodeCompression" => create_node,
}

// rquickjs converts JavaScript string arguments to owned Rust strings.
#[allow(clippy::needless_pass_by_value)]
#[host_function]
pub(crate) fn create(
    ctx: Ctx<'_>,
    format: String,
    decode: bool,
) -> rquickjs::Result<Class<'_, CompressionCodec>> {
    let codec = match (format.as_str(), decode) {
        ("gzip", false) => Codec::Compress(Compress::new_gzip(Compression::default(), 15)),
        ("gzip", true) => Codec::Decompress(Decompress::new_gzip(15)),
        ("deflate", false) => Codec::Compress(Compress::new(Compression::default(), true)),
        ("deflate", true) => Codec::Decompress(Decompress::new(true)),
        ("deflate-raw", false) => Codec::Compress(Compress::new(Compression::default(), false)),
        ("deflate-raw", true) => Codec::Decompress(Decompress::new(false)),
        _ => {
            return Err(Exception::throw_type(
                &ctx,
                "The compression format must be either 'deflate', 'deflate-raw' or 'gzip'.",
            ));
        }
    };
    Class::instance(
        ctx,
        CompressionCodec {
            codec,
            ended: false,
        },
    )
}

/// A `CompressionStream`'s or `DecompressionStream`'s codec.
#[derive(Trace, JsLifetime)]
#[rquickjs::class]
pub(crate) struct CompressionCodec {
    #[qjs(skip_trace)]
    codec: Codec,
    ended: bool,
}

#[tokamak_macros::js_methods]
#[rquickjs::methods]
impl CompressionCodec {
    /// Passes `input` through the codec, finishing the stream when `finish`
    /// is set, and calls `emit` with each block of output.
    #[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
    pub fn write<'js>(
        &mut self,
        ctx: Ctx<'js>,
        input: TypedArray<'js, u8>,
        finish: bool,
        emit: JsFunction<'js, (TypedArray<'js, u8>,)>,
    ) -> rquickjs::Result<()> {
        let input = input
            .as_bytes()
            .ok_or_else(|| Exception::throw_type(&ctx, "Detached compression input"))?
            .to_vec();
        let mut remaining = input.as_slice();
        let mut output = [0; 16384];
        let mut stalled = false;
        while !self.ended && !stalled {
            let (consumed, written, status) = self
                .codec
                .step(remaining, &mut output, finish)
                .map_err(|error| Exception::throw_type(&ctx, &error))?;
            remaining = &remaining[consumed..];
            if written > 0 {
                emit.call((TypedArray::new(ctx.clone(), output[..written].to_vec())?,))?;
            }
            self.ended = status == Status::StreamEnd;
            stalled = !self.ended && consumed == 0 && written == 0;
        }
        if stalled && finish {
            return Err(Exception::throw_type(
                &ctx,
                "Called close() on a decompression stream with incomplete data",
            ));
        }
        if self.ended && !remaining.is_empty() {
            return Err(Exception::throw_type(
                &ctx,
                "Trailing bytes after end of compressed data",
            ));
        }
        Ok(())
    }
}

enum NodeAlgorithm {
    Zlib(Zlib),
    Brotli(Brotli),
    Zstd(Zstd),
}

impl NodeAlgorithm {
    fn new(mode: u8, options: &CodecOptions, dictionary: Vec<u8>) -> Result<Self, CodecError> {
        match mode {
            1..=7 => Zlib::new(
                mode,
                options.window_bits,
                options.level,
                options.mem_level,
                options.strategy,
                dictionary,
            )
            .map(Self::Zlib),
            8 | 9 => Brotli::new(mode == 9, &options.params).map(Self::Brotli),
            10 | 11 => Zstd::new(mode == 10, options)
                .map(Self::Zstd)
                .map_err(|error| CodecError::new("ERR_ZLIB_INITIALIZATION_FAILED", &error.message)),
            _ => Err(CodecError::new(
                "Z_STREAM_ERROR",
                "Invalid compression mode",
            )),
        }
    }

    fn step(&mut self, input: &[u8], output: &mut [u8], flush: i32) -> Result<Step, CodecError> {
        match self {
            Self::Zlib(codec) => codec.step(input, output, flush),
            Self::Brotli(codec) => codec.step(input, output, flush),
            Self::Zstd(codec) => codec.step(input, output, flush),
        }
    }
}

/// The codec of a node:zlib stream of `mode`, from 1 to 11 as the zlib
/// constants number them.
// Arguments are owned conversions from JavaScript.
#[allow(clippy::needless_pass_by_value)]
#[host_function]
fn create_node<'js>(
    ctx: Ctx<'js>,
    mode: u8,
    options: Serde<CodecOptions>,
    dictionary: TypedArray<'js, u8>,
) -> rquickjs::Result<Class<'js, NodeCodec>> {
    let Serde(options) = options;
    let dictionary = dictionary
        .as_bytes()
        .ok_or_else(|| Exception::throw_type(&ctx, "Detached compression dictionary"))?
        .to_vec();
    let codec = NodeAlgorithm::new(mode, &options, dictionary.clone())
        .map_err(|error| error.throw(&ctx))?;
    Class::instance(
        ctx,
        NodeCodec {
            codec: Some(codec),
            mode,
            options,
            dictionary,
        },
    )
}

/// A node:zlib stream's codec, with the settings that recreate it.
#[derive(Trace, JsLifetime)]
#[rquickjs::class]
pub(crate) struct NodeCodec {
    /// None once closed.
    #[qjs(skip_trace)]
    codec: Option<NodeAlgorithm>,
    #[qjs(skip_trace)]
    mode: u8,
    #[qjs(skip_trace)]
    options: CodecOptions,
    #[qjs(skip_trace)]
    dictionary: Vec<u8>,
}

/// The input a codec step consumed, whether the stream ended, and the output.
#[derive(IntoJs, JsType)]
pub(crate) struct CodecStep<'js> {
    consumed: usize,
    ended: bool,
    output: TypedArray<'js, u8>,
}

#[tokamak_macros::js_methods]
#[rquickjs::methods]
impl NodeCodec {
    /// Passes `input` through the codec with the zlib flush value `flush`,
    /// writing at most `capacity` bytes, clamped to 64 through 65536.
    #[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
    pub fn step<'js>(
        &mut self,
        ctx: Ctx<'js>,
        input: TypedArray<'js, u8>,
        flush: i32,
        capacity: usize,
    ) -> rquickjs::Result<CodecStep<'js>> {
        let input = input
            .as_bytes()
            .ok_or_else(|| Exception::throw_type(&ctx, "Detached compression input"))?;
        let mut output = vec![0; capacity.clamp(64, 65536)];
        let step = self
            .codec
            .as_mut()
            .ok_or_else(|| Exception::throw_type(&ctx, "Compression stream is closed"))?
            .step(input, &mut output, flush)
            .map_err(|error| error.throw(&ctx))?;
        output.truncate(step.written);
        Ok(CodecStep {
            consumed: step.consumed,
            ended: step.ended,
            output: TypedArray::new(ctx, output)?,
        })
    }

    /// Returns the codec to its initial state; a zlib codec resets in place,
    /// and others, or a closed codec, are recreated.
    #[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
    pub fn reset(&mut self, ctx: Ctx<'_>) -> rquickjs::Result<()> {
        if let Some(NodeAlgorithm::Zlib(codec)) = self.codec.as_mut() {
            return codec.reset().map_err(|error| error.throw(&ctx));
        }
        let codec = NodeAlgorithm::new(self.mode, &self.options, self.dictionary.clone())
            .map_err(|error| error.throw(&ctx))?;
        self.codec = Some(codec);
        Ok(())
    }

    /// Changes a zlib codec's level and strategy, returning the output that
    /// flushes; other codecs return no output.
    pub fn params<'js>(
        &mut self,
        ctx: Ctx<'js>,
        level: i32,
        strategy: i32,
    ) -> rquickjs::Result<TypedArray<'js, u8>> {
        let output = match self.codec.as_mut() {
            Some(NodeAlgorithm::Zlib(codec)) => codec
                .params(level, strategy)
                .map_err(|error| error.throw(&ctx))?,
            _ => Vec::new(),
        };
        TypedArray::new(ctx, output)
    }

    /// Releases the codec.
    pub fn close(&mut self) {
        self.codec = None;
    }
}

enum Zstd {
    Encoder(z::CCtx<'static>),
    Decoder {
        context: z::DCtx<'static>,
        frame_ended: bool,
    },
}

fn error(code: usize) -> CodecError {
    CodecError::new("ERR_ZSTD_COMPRESSION_FAILED", z::get_error_name(code))
}

fn decompression_error(code: usize) -> CodecError {
    CodecError::new("ERR_ZSTD_DECOMPRESSION_FAILED", z::get_error_name(code))
}

impl Zstd {
    pub(crate) fn new(encode: bool, options: &CodecOptions) -> Result<Self, CodecError> {
        if !encode {
            let mut decoder = z::DCtx::create();
            for (&key, &value) in &options.params {
                decoder
                    .set_parameter(decoder_parameter(key, value)?)
                    .map_err(error)?;
            }
            return Ok(Self::Decoder {
                context: decoder,
                frame_ended: false,
            });
        }
        let mut encoder = z::CCtx::create();
        for (&key, &value) in &options.params {
            encoder
                .set_parameter(parameter(key, value)?)
                .map_err(error)?;
        }
        encoder
            .set_pledged_src_size(options.pledged_src_size)
            .map_err(error)?;
        Ok(Self::Encoder(encoder))
    }

    pub(crate) fn step(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        flush: i32,
    ) -> Result<Step, CodecError> {
        let mut input = InBuffer::around(input);
        let mut output = OutBuffer::around(output);
        let remaining = match self {
            Self::Encoder(encoder) => {
                let operation = match flush {
                    0 => z::zstd_sys::ZSTD_EndDirective::ZSTD_e_continue,
                    1 => z::zstd_sys::ZSTD_EndDirective::ZSTD_e_flush,
                    2 => z::zstd_sys::ZSTD_EndDirective::ZSTD_e_end,
                    _ => return Err(CodecError::new("Z_STREAM_ERROR", "Invalid Zstd operation")),
                };
                encoder
                    .compress_stream2(&mut output, &mut input, operation)
                    .map_err(error)?
            }
            Self::Decoder {
                context,
                frame_ended,
            } => {
                if *frame_ended && input.src.is_empty() {
                    return Ok(Step {
                        consumed: 0,
                        written: 0,
                        ended: true,
                    });
                }
                let remaining = context
                    .decompress_stream(&mut output, &mut input)
                    .map_err(decompression_error)?;
                *frame_ended = remaining == 0;
                if flush == 2 && remaining != 0 && output.pos() < output.capacity() {
                    return Err(CodecError::new(
                        "ERR_ZSTD_DECOMPRESSION_FAILED",
                        "unexpected end of file",
                    ));
                }
                remaining
            }
        };
        Ok(Step {
            consumed: input.pos(),
            written: output.pos(),
            ended: remaining == 0 && flush == 2 && input.pos() == input.src.len(),
        })
    }
}

fn decoder_parameter(key: u32, value: i32) -> Result<DParameter, CodecError> {
    match key {
        100 => Ok(DParameter::WindowLogMax(value.cast_unsigned())),
        _ => Err(CodecError::new(
            "ERR_ZSTD_INVALID_PARAM",
            "Invalid Zstd decoder parameter",
        )),
    }
}

fn parameter(key: u32, value: i32) -> Result<C, CodecError> {
    let unsigned = value.cast_unsigned();
    Ok(match key {
        100 => C::CompressionLevel(value),
        101 => C::WindowLog(unsigned),
        102 => C::HashLog(unsigned),
        103 => C::ChainLog(unsigned),
        104 => C::SearchLog(unsigned),
        105 => C::MinMatch(unsigned),
        106 => C::TargetLength(unsigned),
        107 => C::Strategy(match value {
            1 => z::Strategy::ZSTD_fast,
            2 => z::Strategy::ZSTD_dfast,
            3 => z::Strategy::ZSTD_greedy,
            4 => z::Strategy::ZSTD_lazy,
            5 => z::Strategy::ZSTD_lazy2,
            6 => z::Strategy::ZSTD_btlazy2,
            7 => z::Strategy::ZSTD_btopt,
            8 => z::Strategy::ZSTD_btultra,
            9 => z::Strategy::ZSTD_btultra2,
            _ => {
                return Err(CodecError::new(
                    "ERR_ZSTD_COMPRESSION_FAILED",
                    "Invalid Zstd strategy",
                ));
            }
        }),
        160 => C::EnableLongDistanceMatching(value != 0),
        161 => C::LdmHashLog(unsigned),
        162 => C::LdmMinMatch(unsigned),
        163 => C::LdmBucketSizeLog(unsigned),
        164 => C::LdmHashRateLog(unsigned),
        200 => C::ContentSizeFlag(value != 0),
        201 => C::ChecksumFlag(value != 0),
        202 => C::DictIdFlag(value != 0),
        400 => C::NbWorkers(unsigned),
        401 => C::JobSize(unsigned),
        402 => C::OverlapSizeLog(unsigned),
        _ => {
            return Err(CodecError::new(
                "ERR_ZSTD_INVALID_PARAM",
                "Invalid Zstd parameter",
            ));
        }
    })
}
