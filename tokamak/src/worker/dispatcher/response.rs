//! The Worker's response, as the runtime bootstrap gives it to the host.

use super::failure::js_exception;
use super::websocket::NativeSocket;
use crate::compression::http::ResponseEncoder;
use crate::gateway::transport::append_header;
use crate::js_interop::typed::{JsFunction, JsPromise, StringPairs};
use crate::worker::quickjs::Error;
use hyper::header::HeaderMap;
use rquickjs::{Ctx, FromJs, TypedArray, Value};
use tokamak_macros::JsType;

pub(super) struct JsResponse<'js> {
    pub(super) status: u16,
    pub(super) status_text: String,
    pub(super) headers: HeaderMap,
    pub(super) encoder: Option<ResponseEncoder>,
    pub(super) body: JsResponseBody<'js>,
    /// The runtime's end of the response's WebSocket.
    pub(super) web_socket: Option<NativeSocket<'js>>,
}

pub(super) enum JsResponseBody<'js> {
    Buffered(Vec<u8>),
    Stream(BodyReader<'js>),
}

/// The parts of the Worker's `response` the runtime's `hostResponse` gives the host.
pub(super) fn response_from_js<'js>(
    ctx: &Ctx<'js>,
    host_response: &JsFunction<'js, (Value<'js>,), ResponseParts<'js>>,
    response: Value<'js>,
) -> Result<JsResponse<'js>, Error> {
    let ResponseParts {
        status,
        status_text,
        headers: entries,
        encode_body,
        body,
        web_socket,
    } = host_response
        .call((response,))
        .map_err(|error| js_exception(ctx, "response", error))?;
    let mut headers = HeaderMap::new();
    for (name, value) in entries.0 {
        append_header(&mut headers, &name, &value)?;
    }
    let encoder = if encode_body == "manual" {
        None
    } else {
        headers
            .get("content-encoding")
            .and_then(|value| value.to_str().ok())
            .map(ResponseEncoder::new)
            .transpose()?
            .flatten()
    };
    let body = match body {
        ResponseBody::Buffered(bytes) => JsResponseBody::Buffered(
            bytes
                .as_bytes()
                .ok_or_else(|| Error::Engine("response body was detached".to_owned()))?
                .to_vec(),
        ),
        ResponseBody::Stream(reader) => JsResponseBody::Stream(reader),
    };
    Ok(JsResponse {
        status,
        status_text,
        headers,
        encoder,
        body,
        web_socket,
    })
}

/// The status line, headers, encoding, body and native WebSocket end the host
/// sends for a Worker's response.
#[derive(FromJs, JsType)]
#[qjs(rename_all = "camelCase")]
pub(crate) struct ResponseParts<'js> {
    pub(super) status: u16,
    pub(super) status_text: String,
    pub(super) headers: StringPairs,
    pub(super) encode_body: String,
    pub(super) body: ResponseBody<'js>,
    pub(super) web_socket: Option<NativeSocket<'js>>,
}

/// A response's body: its bytes, or the runtime's reader of its stream.
pub(crate) enum ResponseBody<'js> {
    Buffered(TypedArray<'js, u8>),
    Stream(BodyReader<'js>),
}

impl<'js> FromJs<'js> for ResponseBody<'js> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<Self> {
        match TypedArray::<u8>::from_value(value.clone()) {
            Ok(bytes) => Ok(Self::Buffered(bytes)),
            Err(_) => BodyReader::from_js(ctx, value).map(Self::Stream),
        }
    }
}

impl crate::typescript_types::JsType for ResponseBody<'_> {
    fn typescript(types: &mut crate::typescript_types::Types) -> String {
        format!("Uint8Array | {}", BodyReader::typescript(types))
    }
}

/// The runtime's reader of a response body stream.
#[derive(FromJs, JsType)]
pub(crate) struct BodyReader<'js> {
    /// Resolves to the stream's next chunk, or undefined at its end.
    pub(super) read: JsFunction<'js, (), JsPromise<'js, Option<TypedArray<'js, u8>>>>,
    pub(super) cancel: JsFunction<'js, (), JsPromise<'js, ()>>,
}
