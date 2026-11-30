//! Compression codecs, the host functions of `CompressionStream` and
//! `node:zlib` over them, and the content codings of HTTP bodies.

mod brotli;
mod codec;
pub(crate) mod host_functions;
pub(crate) mod http;
mod zlib;
