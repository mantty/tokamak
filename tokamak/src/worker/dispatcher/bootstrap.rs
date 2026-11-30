//! The functions of the runtime bootstrap that an invocation calls, and the
//! values the dispatcher exchanges with them. `builtins/runtime.ts` exports
//! the bootstrap as `bootstrap`.

use rquickjs::{Class, FromJs, IntoJs, Object, TypedArray, Value};
use tokamak_macros::JsType;

use super::invocation::WaitUntilObserver;
use super::response::ResponseParts;
use crate::js_interop::typed::{JsFunction, JsPromise, StringPairs};
use crate::request_model::http::HttpRequest;
use crate::services::bindings::{InvokeService, StreamCodec};

/// The runtime bootstrap's functions that an invocation calls: the
/// dispatcher's routes into the runtime.
#[derive(FromJs, JsType)]
#[qjs(rename_all = "camelCase")]
pub(crate) struct Bootstrap<'js> {
    /// The Worker's `Request` for the host's request and its body.
    pub(crate) host_request:
        JsFunction<'js, (RequestDescriptor, Option<TypedArray<'js, u8>>), Object<'js>>,
    /// The parts of the Worker's response that the host sends.
    pub(crate) host_response: JsFunction<'js, (Value<'js>,), ResponseParts<'js>>,
    /// Delivers an event's encoded data to the `TokamakEvents` the Worker's
    /// entry module exports, resolving to the handler's encoded reply.
    pub(crate) dispatch_event:
        JsFunction<'js, (Object<'js>, String, TypedArray<'js, u8>), JsPromise<'js, Value<'js>>>,
    /// Calls a method of a service entrypoint the Worker exports.
    pub(crate) invoke_service: InvokeService<'js>,
    /// Moves the streams in service messages.
    pub(crate) service_streams: StreamCodec<'js>,
    /// Tells the host as the Worker's `waitUntil` work starts and settles.
    pub(crate) track_wait_until: JsFunction<'js, (Class<'js, WaitUntilObserver>,)>,
}

/// The host's request, as `hostRequest` and `__tokamak_request` hold it.
#[derive(IntoJs, JsType)]
pub(crate) struct RequestDescriptor {
    method: String,
    url: String,
    headers: StringPairs,
}

impl RequestDescriptor {
    pub(super) fn new(request: &HttpRequest) -> Self {
        Self {
            method: request.method.clone(),
            url: request.url.clone(),
            headers: StringPairs::from(&request.headers),
        }
    }
}

#[cfg(test)]
mod tests {
    use hyper::header::{HeaderMap, HeaderValue};

    use super::RequestDescriptor;
    use crate::request_model::http::HttpRequest;

    #[test]
    fn describes_repeated_and_non_ascii_request_headers() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut headers = HeaderMap::new();
        headers.append("x-repeated", HeaderValue::from_static("one"));
        headers.append("x-repeated", HeaderValue::from_static("two"));
        headers.append("x-text", HeaderValue::from_bytes("東京".as_bytes())?);
        let request = HttpRequest {
            persistent: false,
            method: "GET".to_owned(),
            target: "/".to_owned(),
            url: "https://app.test/".to_owned(),
            headers,
            body: None,
        };
        let pairs = RequestDescriptor::new(&request).headers.0;
        let expected = [
            ("x-repeated", "one"),
            ("x-repeated", "two"),
            ("x-text", "東京"),
        ];
        let expected = expected.map(|(name, value)| (name.to_owned(), value.to_owned()));
        assert_eq!(pairs, expected);
        Ok(())
    }
}
