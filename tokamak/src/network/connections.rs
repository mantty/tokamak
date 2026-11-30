//! The connections a Worker makes: fetch, and TCP and TLS sockets.

use std::cell::Cell;
use std::io;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::future::{LocalBoxFuture, Shared};
use futures_util::{FutureExt, TryStreamExt};
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Body as _, Bytes, Frame, Incoming};
use hyper::header::{HeaderMap, HeaderValue};
use hyper::{Method, Response, StatusCode};
use rquickjs::class::Trace;
use rquickjs::function::This;
use rquickjs::{
    Class, Constructor, Ctx, Exception, FromJs, Function, IntoJs, JsLifetime, Object, Promise,
    TypedArray, Value,
};
use tokamak_macros::{JsType, host_function};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, ReadBuf, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_util::either::Either;
use tokio_util::io::StreamReader;
use tokio_util::sync::CancellationToken;
use tower::BoxError;
use url::Url;

use super::http_client::{Body, Client, client, full, reason_phrase};
use crate::compression::http::ContentDecoder;
use crate::gateway::transport::append_header;
use crate::js_interop::typed::{JsPromise, JsReadableStream, StringPairs};

tokamak_macros::host_functions! {
    pub(crate),
    "httpFetch" => http_fetch,
    "httpStatusText" => status_text,
    "socketConnect" => socket_connect,
    "ipVersion" => ip_version,
}

/// Prepares `ctx` for these host functions.
pub(crate) fn install(ctx: &Ctx<'_>) -> rquickjs::Result<()> {
    attach_client(ctx)
}

type Reader = Pin<Box<dyn AsyncRead>>;
type ResponseBody = Rc<Mutex<Option<Reader>>>;
type UploadCompletion = LocalBoxFuture<'static, Result<(), String>>;

const ONE_TIME_BODY_REDIRECT: &str = "A request with a one-time-use body (it was initialized from a stream, not a buffer) encountered a redirect requiring the body to be retransmitted. To avoid this error in the future, construct this request from a buffer-like body initializer.";

#[host_function]
pub(crate) fn status_text(status: u16) -> &'static str {
    if status == 203 {
        return "Non-Authoritative Information";
    }
    // Workerd's default phrases predate 425 Too Early; unknown statuses use
    // their class name rather than an empty string.
    if status != 425
        && let Ok(code) = StatusCode::from_u16(status)
        && let Some(reason) = code.canonical_reason()
    {
        return reason;
    }
    match status / 100 {
        1 => "Informational",
        2 => "Successful",
        3 => "Redirection",
        4 => "Client Error",
        5 => "Server Error",
        _ => "",
    }
}

struct Request {
    url: Url,
    method: Method,
    headers: HeaderMap,
    body: RequestBody,
    redirect: String,
}

struct FetchResponse {
    response: Response<Incoming>,
    url: Url,
    redirected: bool,
    bodyless: bool,
}

enum RequestBody {
    Bytes(Vec<u8>),
    Stream(Option<Body>),
}

impl RequestBody {
    fn take(&mut self) -> io::Result<Body> {
        match self {
            Self::Bytes(bytes) => Ok(full(bytes.clone())),
            Self::Stream(body) => body.take().ok_or_else(|| {
                io::Error::other("Cannot replay a streaming request body after a redirect")
            }),
        }
    }
}

/// The HTTP client the Worker's fetches share.
#[derive(JsLifetime)]
struct HttpClient(Client);

/// Gives `ctx` the HTTP client its fetches share.
fn attach_client(ctx: &Ctx<'_>) -> rquickjs::Result<()> {
    let client = client().map_err(|error| Exception::throw_internal(ctx, &error.to_string()))?;
    ctx.store_userdata(HttpClient(client))?;
    Ok(())
}

/// A request the Worker's `fetch` sends.
#[derive(FromJs, JsType)]
pub(crate) struct FetchRequest<'js> {
    url: String,
    method: String,
    headers: StringPairs,
    body: Option<FetchBody<'js>>,
    redirect: String,
}

/// A request body: its bytes, or a stream of them.
pub(crate) enum FetchBody<'js> {
    Bytes(TypedArray<'js, u8>),
    Stream(JsReadableStream<'js>),
}

impl<'js> FromJs<'js> for FetchBody<'js> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<Self> {
        match TypedArray::<u8>::from_value(value.clone()) {
            Ok(bytes) => Ok(Self::Bytes(bytes)),
            Err(_) => JsReadableStream::from_js(ctx, value).map(Self::Stream),
        }
    }
}

impl crate::typescript_types::JsType for FetchBody<'_> {
    fn typescript(types: &mut crate::typescript_types::Types) -> String {
        format!("Uint8Array | {}", JsReadableStream::typescript(types))
    }
}

/// A fetch in progress: its controls, the end of its request body's upload,
/// and its response.
#[derive(IntoJs, JsType)]
pub(crate) struct FetchTask<'js> {
    fetch: Class<'js, HttpFetch>,
    upload: JsPromise<'js, ()>,
    response: JsPromise<'js, FetchedResponse>,
}

/// A fetched response's status line, headers and URL, whether it followed a
/// redirect or has no body, and its body's length when known.
#[derive(IntoJs, JsType)]
#[qjs(rename_all = "camelCase")]
pub(crate) struct FetchedResponse {
    status: u16,
    status_text: String,
    headers: StringPairs,
    url: String,
    redirected: bool,
    bodyless: bool,
    length: Option<u64>,
}

/// Starts sending `request`.
#[host_function]
pub(crate) fn http_fetch<'js>(
    ctx: Ctx<'js>,
    request: FetchRequest<'js>,
) -> rquickjs::Result<FetchTask<'js>> {
    let client = ctx
        .userdata::<HttpClient>()
        .map(|client| client.0.clone())
        .ok_or_else(|| Exception::throw_internal(&ctx, "The HTTP client is not available"))?;
    // Cancelled when the fetch is aborted.
    let aborted = CancellationToken::new();
    // Cancelled when the fetch is aborted or its response body is cancelled.
    let cancelled = aborted.child_token();
    // Cancelled to stop sending the request body: when the fetch fails or redirects, or its
    // response ends.
    let upload_stopped = cancelled.child_token();
    let (body, upload) = request_body(&ctx, request.body, upload_stopped.clone(), aborted.clone())?;
    let outgoing = Request {
        url: Url::parse(&request.url).map_err(|error| fetch_failure(&ctx, error))?,
        method: Method::from_bytes(request.method.as_bytes())
            .map_err(|error| fetch_failure(&ctx, error))?,
        headers: request_headers(&ctx, request.headers)?,
        body,
        redirect: request.redirect,
    };
    let reader: ResponseBody = Rc::new(Mutex::new(None));
    let fetch = HttpFetch {
        aborted,
        cancelled: cancelled.clone(),
        upload_stopped: upload_stopped.clone(),
        reader: Rc::clone(&reader),
    };
    let upload_ctx = ctx.clone();
    let upload = JsPromise::wrap_future(&ctx, async move {
        upload
            .await
            .map_err(|error| fetch_failure(&upload_ctx, error))
    })?;
    let future_ctx = ctx.clone();
    let response = JsPromise::wrap_future(&ctx, async move {
        let response = tokio::select! {
            biased;
            () = cancelled.cancelled() => return Err(fetch_failure(&future_ctx, "Fetch was aborted")),
            response = send(&client, outgoing, &upload_stopped) => match response {
                Ok(response) => response,
                Err(error) => {
                    upload_stopped.cancel();
                    return Err(fetch_failure(&future_ctx, error));
                }
            },
        };
        if response.bodyless {
            upload_stopped.cancel();
        }
        fetched_response(&future_ctx, response, &reader)
    })?;
    Ok(FetchTask {
        fetch: Class::instance(ctx, fetch)?,
        upload,
        response,
    })
}

/// A fetch's controls and response body.
#[derive(Trace, JsLifetime)]
#[rquickjs::class]
pub(crate) struct HttpFetch {
    #[qjs(skip_trace)]
    aborted: CancellationToken,
    #[qjs(skip_trace)]
    cancelled: CancellationToken,
    #[qjs(skip_trace)]
    upload_stopped: CancellationToken,
    #[qjs(skip_trace)]
    reader: ResponseBody,
}

#[tokamak_macros::js_methods]
#[rquickjs::methods]
impl HttpFetch {
    /// Aborts the fetch and drops its response body.
    pub fn abort(&self) {
        self.aborted.cancel();
        self.drop_body();
    }

    /// Cancels the response body and drops it.
    pub fn cancel(&self) {
        self.cancelled.cancel();
        self.drop_body();
    }

    /// The response body's next chunk, or undefined at its end.
    pub fn read<'js>(
        &self,
        ctx: Ctx<'js>,
    ) -> rquickjs::Result<JsPromise<'js, Option<TypedArray<'js, u8>>>> {
        let reader = Rc::clone(&self.reader);
        let cancelled = self.cancelled.clone();
        let upload_stopped = self.upload_stopped.clone();
        let promise_ctx = ctx.clone();
        JsPromise::wrap_future(&promise_ctx, async move {
            let mut body = reader.lock().await;
            let Some(stream) = body.as_mut() else {
                return Ok(None);
            };
            let mut bytes = vec![0; 16384];
            let count = tokio::select! {
                biased;
                () = cancelled.cancelled() => Err(io::Error::other("Fetch was aborted")),
                count = stream.read(&mut bytes) => count,
            };
            match count {
                Ok(0) => {
                    body.take();
                    upload_stopped.cancel();
                    Ok(None)
                }
                Ok(count) => {
                    bytes.truncate(count);
                    TypedArray::new(ctx, bytes).map(Some)
                }
                Err(error) => {
                    body.take();
                    upload_stopped.cancel();
                    Err(fetch_failure(&ctx, error))
                }
            }
        })
    }
}

impl HttpFetch {
    fn drop_body(&self) {
        if let Ok(mut body) = self.reader.try_lock() {
            body.take();
        }
    }
}

fn request_headers(ctx: &Ctx<'_>, pairs: StringPairs) -> rquickjs::Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs.0 {
        append_header(&mut headers, &name, &value).map_err(|error| fetch_failure(ctx, error))?;
    }
    Ok(headers)
}

fn request_body<'js>(
    ctx: &Ctx<'js>,
    body: Option<FetchBody<'js>>,
    stopped: CancellationToken,
    aborted: CancellationToken,
) -> rquickjs::Result<(RequestBody, UploadCompletion)> {
    let ready = || futures_util::future::ready(Ok(())).boxed_local();
    let stream = match body {
        None => return Ok((RequestBody::Bytes(Vec::new()), ready())),
        Some(FetchBody::Bytes(bytes)) => {
            let bytes = bytes
                .as_bytes()
                .ok_or_else(|| fetch_failure(ctx, "Detached request body"))?;
            return Ok((RequestBody::Bytes(bytes.to_vec()), ready()));
        }
        Some(FetchBody::Stream(stream)) => stream.into_inner(),
    };
    let get_reader: Function = stream.get("getReader")?;
    let reader: Object = get_reader.call((This(stream),))?;
    let (sender, receiver) = flume::bounded::<io::Result<Vec<u8>>>(1);
    let (finished, completion) = tokio::sync::oneshot::channel();
    ctx.spawn(async move {
        let ended = tokio::select! {
            biased;
            () = stopped.cancelled() => Ok(false),
            ended = pump_upload(&reader, &sender) => ended,
        };
        if let Err(error) = &ended {
            let _ = sender
                .send_async(Err(io::Error::other(error.to_string())))
                .await;
        }
        // workerd cancels a body the request stops reading.
        if stopped.is_cancelled() || matches!(ended, Ok(false)) {
            let _ = cancel_source(&reader, aborted.is_cancelled());
        }
        if let Ok(release) = reader.get::<_, Function>("releaseLock") {
            let _ = release.call::<_, ()>((This(reader),));
        }
        let _ = finished.send(ended.map(|_| ()).map_err(|error| error.to_string()));
    });
    let completion =
        async move { completion.await.map_err(|error| error.to_string())? }.boxed_local();
    let body = StreamBody::new(
        receiver
            .into_stream()
            .map_ok(|bytes| Frame::data(Bytes::from(bytes))),
    );
    Ok((RequestBody::Stream(Some(body.boxed())), completion))
}

/// Cancels the request body's source as workerd does: with no reason when the
/// fetch is aborted, and otherwise with a lost connection's error.
fn cancel_source(reader: &Object<'_>, aborted: bool) -> rquickjs::Result<()> {
    let cancel: Function = reader.get("cancel")?;
    let reason = if aborted {
        None
    } else {
        let error = crate::js_interop::errors::new_error(reader.ctx(), "Network connection lost.")?;
        error.set("retryable", true)?;
        Some(error)
    };
    cancel.call::<_, Promise>((This(reader.clone()), reason))?;
    Ok(())
}

/// Sends the body's chunks to the request, returning whether the body ended
/// before the request stopped reading it.
async fn pump_upload(
    reader: &Object<'_>,
    sender: &flume::Sender<io::Result<Vec<u8>>>,
) -> rquickjs::Result<bool> {
    let read: Function = reader.get("read")?;
    loop {
        let result: Promise = read.call((This(reader.clone()),))?;
        let result: Object = result.into_future().await?;
        if result.get::<_, bool>("done")? {
            return Ok(true);
        }
        let bytes: TypedArray<u8> = result.get("value")?;
        let bytes = bytes
            .as_bytes()
            .ok_or_else(|| fetch_failure(reader.ctx(), "Detached request body"))?
            .to_vec();
        if sender.send_async(Ok(bytes)).await.is_err() {
            return Ok(false);
        }
    }
}

async fn send(
    client: &Client,
    mut request: Request,
    upload_stopped: &CancellationToken,
) -> Result<FetchResponse, BoxError> {
    let mut visited = Vec::new();
    for count in 0..=20 {
        visited.push(request.url.to_string());
        let mut outgoing = hyper::Request::builder()
            .method(request.method.clone())
            .uri(request.url.as_str())
            .body(request.body.take()?)?;
        *outgoing.headers_mut() = request.headers.clone();
        let mut response = client.request(outgoing).await?;
        let status = response.status().as_u16();
        let location = response.headers().get("location");
        let bodyless = request.method == Method::HEAD || matches!(status, 204 | 205 | 304);
        let follow = matches!(status, 301 | 302 | 303 | 307 | 308) && request.redirect != "manual";
        let Some(location) = location.filter(|_| follow) else {
            return Ok(FetchResponse {
                response,
                url: request.url,
                redirected: count > 0,
                bodyless,
            });
        };
        if count == 20 {
            return Err(format!("Too many redirects.{}", visited.join(", ")).into());
        }
        request.url = request.url.join(location.to_str()?)?;
        while response.body_mut().frame().await.transpose()?.is_some() {}
        upload_stopped.cancel();
        if status != 303 && matches!(request.body, RequestBody::Stream(_)) {
            return Err(ONE_TIME_BODY_REDIRECT.into());
        }
        redirect_as_get(&mut request, status);
    }
    unreachable!("redirect limit is checked before following a redirect")
}

/// Makes `request` a bodyless GET where fetch requires it after a `status` redirect.
fn redirect_as_get(request: &mut Request, status: u16) {
    if (matches!(status, 301 | 302) && request.method == Method::POST)
        || (status == 303 && request.method != Method::GET && request.method != Method::HEAD)
    {
        request.method = Method::GET;
        request.body = RequestBody::Bytes(Vec::new());
        // workerd keeps the body's other Content-* headers.
        request.headers.remove("content-length");
    }
}

fn fetched_response(
    ctx: &Ctx<'_>,
    fetched: FetchResponse,
    reader: &ResponseBody,
) -> rquickjs::Result<FetchedResponse> {
    let response = fetched.response;
    let status = response.status().as_u16();
    let status_text = reason_phrase(&response).into_owned();
    let headers = StringPairs::from(response.headers());
    let encoding = response.headers().get("content-encoding").cloned();
    let length = response.body().size_hint().exact();
    let body = StreamReader::new(
        response
            .into_body()
            .into_data_stream()
            .map_err(io::Error::other),
    );
    let (body, length) = decode_body(
        Box::pin(body),
        encoding.as_ref().map(HeaderValue::as_bytes),
        length,
    )
    .map_err(|error| fetch_failure(ctx, error))?;
    *reader
        .try_lock()
        .map_err(|error| fetch_failure(ctx, error))? = Some(body);
    Ok(FetchedResponse {
        status,
        status_text,
        headers,
        url: fetched.url.into(),
        redirected: fetched.redirected,
        bodyless: fetched.bodyless,
        length,
    })
}

/// The body decoded from `encoding`, and its `length` when decoding leaves
/// the body unchanged.
fn decode_body(
    body: Reader,
    encoding: Option<&[u8]>,
    length: Option<u64>,
) -> io::Result<(Reader, Option<u64>)> {
    let decoder = encoding.map(ContentDecoder::new).transpose()?.flatten();
    Ok(match decoder {
        Some(decoder) => (Box::pin(DecodedBody::new(body, decoder)), None),
        None => (body, length),
    })
}

/// Throws a `TypeError` with `error` as its whole message, which the `QuickJS`
/// throw functions cut at 255 bytes.
fn fetch_failure(ctx: &Ctx<'_>, error: impl std::fmt::Display) -> rquickjs::Error {
    let error = ctx
        .globals()
        .get::<_, Constructor>("TypeError")
        .and_then(|constructor| constructor.construct::<_, Value>((error.to_string(),)));
    match error {
        Ok(error) => ctx.throw(error),
        Err(error) => error,
    }
}

const INPUT_CAPACITY: usize = 16 * 1024;

// Streaming content decoding of fetch response bodies.

/// A response body decoded as it is read.
pub(crate) struct DecodedBody {
    body: Pin<Box<dyn AsyncRead>>,
    decoder: ContentDecoder,
    input: Vec<u8>,
    consumed: usize,
    ended: bool,
}

impl DecodedBody {
    pub(crate) fn new(body: Pin<Box<dyn AsyncRead>>, decoder: ContentDecoder) -> Self {
        Self {
            body,
            decoder,
            input: Vec::with_capacity(INPUT_CAPACITY),
            consumed: 0,
            ended: false,
        }
    }

    /// Decodes buffered input into `output`, reporting the bytes written.
    fn decode(&mut self, output: &mut [u8], finish: bool) -> io::Result<usize> {
        let step = self
            .decoder
            .step(&self.input[self.consumed..], output, finish)?;
        self.consumed += step.consumed;
        self.ended = step.ended;
        Ok(step.written)
    }

    fn fill(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<usize>> {
        self.input.clear();
        self.input.resize(INPUT_CAPACITY, 0);
        self.consumed = 0;
        let mut buffer = ReadBuf::new(&mut self.input);
        let result = self.body.as_mut().poll_read(cx, &mut buffer);
        let length = buffer.filled().len();
        self.input.truncate(length);
        result.map_ok(|()| length)
    }
}

impl AsyncRead for DecodedBody {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if this.ended || buf.remaining() == 0 {
                return Poll::Ready(Ok(()));
            }
            let finish = this.consumed >= this.input.len()
                && match this.fill(cx) {
                    Poll::Ready(Ok(length)) => length == 0,
                    Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                    Poll::Pending => return Poll::Pending,
                };
            let written = this.decode(buf.initialize_unfilled(), finish)?;
            buf.advance(written);
            if finish || written > 0 || this.ended {
                return Poll::Ready(Ok(()));
            }
        }
    }
}

type Connection = Either<TcpStream, TlsStream<TcpStream>>;
type Opening = Shared<LocalBoxFuture<'static, Result<Rc<Socket>, String>>>;

/// The version of the IP address `input` is, or 0 when it is none.
#[host_function]
#[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
pub(crate) fn ip_version(input: String) -> u8 {
    let input = input.as_str();
    let address = match input.split_once('%') {
        Some((address, zone))
            if !zone.is_empty()
                && zone.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b':')
                })
                && address.contains(':') =>
        {
            address
        }
        Some(_) => return 0,
        None => input,
    };
    let Ok(address) = address.parse::<std::net::IpAddr>() else {
        return 0;
    };
    match address {
        std::net::IpAddr::V4(_) => 4,
        std::net::IpAddr::V6(_) => 6,
    }
}

struct Socket {
    reader: Mutex<Option<ReadHalf<Connection>>>,
    writer: Mutex<Option<WriteHalf<Connection>>>,
    closed: CancellationToken,
    upgrading: Cell<bool>,
}

struct UpgradeGuard<'a>(&'a Socket);

impl Drop for UpgradeGuard<'_> {
    fn drop(&mut self) {
        self.0.upgrading.set(false);
        self.0.close();
    }
}

impl Socket {
    fn new(connection: Connection, closed: CancellationToken) -> Rc<Self> {
        let (reader, writer) = tokio::io::split(connection);
        Rc::new(Self {
            reader: Mutex::new(Some(reader)),
            writer: Mutex::new(Some(writer)),
            closed,
            upgrading: Cell::new(false),
        })
    }

    fn close(&self) {
        self.closed.cancel();
        if let Ok(mut reader) = self.reader.try_lock() {
            reader.take();
        }
        if let Ok(mut writer) = self.writer.try_lock() {
            writer.take();
        }
    }

    async fn read(&self) -> io::Result<Option<Vec<u8>>> {
        let mut reader = self.reader.lock().await;
        let Some(stream) = reader.as_mut() else {
            return Ok(None);
        };
        let mut bytes = vec![0; 16384];
        let count = tokio::select! {
            biased;
            () = self.closed.cancelled() => Err(closed_error()),
            count = stream.read(&mut bytes) => count,
        };
        let count = match count {
            Ok(count) => count,
            Err(error) => {
                if !self.upgrading.get() {
                    self.close();
                    reader.take();
                }
                return Err(error);
            }
        };
        if count == 0 {
            return Ok(None);
        }
        bytes.truncate(count);
        Ok(Some(bytes))
    }

    async fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut writer = self.writer.lock().await;
        let stream = writer.as_mut().ok_or_else(closed_error)?;
        let result = tokio::select! {
            biased;
            () = self.closed.cancelled() => Err(closed_error()),
            result = stream.write_all(bytes) => result,
        };
        if result.is_err() && !self.upgrading.get() {
            self.close();
            writer.take();
        }
        result
    }

    async fn shutdown(&self) -> io::Result<()> {
        let mut writer = self.writer.lock().await;
        let Some(stream) = writer.as_mut() else {
            return Ok(());
        };
        tokio::select! {
            biased;
            () = self.closed.cancelled() => return Err(closed_error()),
            result = stream.shutdown() => result?,
        }
        writer.take();
        Ok(())
    }

    async fn start_tls(&self, host: &str) -> io::Result<Connection> {
        self.upgrading.set(true);
        let _guard = UpgradeGuard(self);
        self.closed.cancel();
        let reader = self.reader.lock().await.take().ok_or_else(closed_error)?;
        let writer = self.writer.lock().await.take().ok_or_else(closed_error)?;
        let Either::Left(stream) = reader.unsplit(writer) else {
            return Err(io::Error::other("Socket is already secure"));
        };
        tls(stream, host).await.map(Either::Right)
    }
}

async fn tls(stream: TcpStream, host: &str) -> io::Result<TlsStream<TcpStream>> {
    let config = crate::tls::config::client_config().map_err(io::Error::other)?;
    let name = rustls_pki_types::ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
    TlsConnector::from(config).connect(name, stream).await
}

async fn connect(host: &str, port: u16, secure: bool) -> io::Result<Connection> {
    let stream = TcpStream::connect((host, port)).await?;
    if !secure {
        return Ok(Either::Left(stream));
    }
    tls(stream, host).await.map(Either::Right)
}

fn opening(
    operation: impl std::future::Future<Output = io::Result<Connection>> + 'static,
    cancelled: CancellationToken,
) -> Opening {
    async move {
        let connection = tokio::select! {
            biased;
            () = cancelled.cancelled() => return Err("Socket is closed".to_owned()),
            result = tokio::time::timeout(Duration::from_secs(15), operation) => result.map_err(|error| error.to_string())?.map_err(|error| error.to_string())?,
        };
        Ok(Socket::new(connection, cancelled))
    }.boxed_local().shared()
}

#[host_function]
pub(crate) fn socket_connect(
    ctx: Ctx<'_>,
    host: String,
    port: u16,
    secure: bool,
) -> rquickjs::Result<Class<'_, SocketConnection>> {
    let cancelled = CancellationToken::new();
    let pending = opening(
        async move { connect(&host, port, secure).await },
        cancelled.clone(),
    );
    Class::instance(ctx, SocketConnection { pending, cancelled })
}

/// A socket's connection, usable once `opened` resolves.
#[derive(Trace, JsLifetime)]
#[rquickjs::class]
pub(crate) struct SocketConnection {
    #[qjs(skip_trace)]
    pending: Opening,
    #[qjs(skip_trace)]
    cancelled: CancellationToken,
}

#[tokamak_macros::js_methods]
#[rquickjs::methods(rename_all = "camelCase")]
impl SocketConnection {
    pub async fn opened(&self, ctx: Ctx<'_>) -> rquickjs::Result<()> {
        self.socket(&ctx).await.map(|_| ())
    }

    pub fn close(&self) {
        self.cancelled.cancel();
        if let Some(Ok(socket)) = self.pending.peek() {
            socket.close();
        }
    }

    /// The next bytes read, or `undefined` once the peer ends the stream.
    pub async fn read<'js>(&self, ctx: Ctx<'js>) -> rquickjs::Result<Option<TypedArray<'js, u8>>> {
        let socket = self.socket(&ctx).await?;
        socket
            .read()
            .await
            .map_err(|error| socket_failure(&ctx, error))?
            .map(|bytes| TypedArray::new(ctx, bytes))
            .transpose()
    }

    pub async fn write<'js>(
        &self,
        ctx: Ctx<'js>,
        bytes: TypedArray<'js, u8>,
    ) -> rquickjs::Result<()> {
        let bytes = bytes
            .as_bytes()
            .ok_or_else(|| socket_failure(&ctx, "Detached socket data"))?
            .to_vec();
        let socket = self.socket(&ctx).await?;
        socket
            .write(&bytes)
            .await
            .map_err(|error| socket_failure(&ctx, error))
    }

    pub async fn shutdown(&self, ctx: Ctx<'_>) -> rquickjs::Result<()> {
        let socket = self.socket(&ctx).await?;
        socket
            .shutdown()
            .await
            .map_err(|error| socket_failure(&ctx, error))
    }

    /// A connection over this one, secured by TLS for `host`.
    pub fn start_tls<'js>(
        &self,
        ctx: Ctx<'js>,
        host: String,
    ) -> rquickjs::Result<Class<'js, Self>> {
        let previous = self.pending.clone();
        let cancelled = CancellationToken::new();
        let pending = opening(
            async move {
                let socket = previous.await.map_err(io::Error::other)?;
                socket.start_tls(&host).await
            },
            cancelled.clone(),
        );
        Class::instance(ctx, Self { pending, cancelled })
    }
}

impl SocketConnection {
    async fn socket(&self, ctx: &Ctx<'_>) -> rquickjs::Result<Rc<Socket>> {
        self.pending
            .clone()
            .await
            .map_err(|error| socket_failure(ctx, error))
    }
}

fn closed_error() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Socket is closed")
}

fn socket_failure(ctx: &Ctx<'_>, error: impl std::fmt::Display) -> rquickjs::Error {
    crate::js_interop::errors::throw_message(ctx, &error.to_string())
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::io::Write;
    use std::task::Poll;

    use tokio::io::AsyncReadExt;

    use super::*;

    // "hello, hello, hello" compressed with `brotli -q 5`.
    const BROTLI: &[u8] = &[
        0x1f, 0x12, 0x00, 0x00, 0xa4, 0x40, 0x58, 0x6a, 0x90, 0x68, 0x2a, 0xf1, 0x9c, 0x2e,
    ];

    fn gzip(text: &str) -> io::Result<Vec<u8>> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(text.as_bytes())?;
        encoder.finish()
    }

    /// `body` decoded from `encoding`, delivered one byte per read.
    async fn decode(encoding: &[u8], body: Vec<u8>) -> io::Result<Vec<u8>> {
        let decoder = ContentDecoder::new(encoding)?.ok_or(io::ErrorKind::Unsupported)?;
        let (mut writer, reader) = tokio::io::duplex(1);
        let producer = tokio::spawn(async move {
            for byte in body {
                tokio::io::AsyncWriteExt::write_all(&mut writer, &[byte]).await?;
            }
            Ok::<_, io::Error>(())
        });
        let mut output = Vec::new();
        let outcome = DecodedBody::new(Box::pin(reader), decoder)
            .read_to_end(&mut output)
            .await;
        // A body that fails to decode is no longer read, which fails its producer.
        let delivery = producer.await?;
        outcome?;
        delivery.map(|()| output)
    }

    fn kind<T>(result: io::Result<T>) -> Option<io::ErrorKind> {
        result.err().map(|error| error.kind())
    }

    #[tokio::test]
    async fn decodes_a_brotli_body_delivered_in_pieces() -> io::Result<()> {
        assert_eq!(
            decode(b"br", BROTLI.to_vec()).await?,
            b"hello, hello, hello"
        );
        Ok(())
    }

    #[tokio::test]
    async fn rejects_a_truncated_brotli_body() {
        let truncated = BROTLI[..BROTLI.len() - 3].to_vec();
        assert_eq!(
            kind(decode(b"br", truncated).await),
            Some(io::ErrorKind::InvalidData)
        );
    }

    #[tokio::test]
    async fn decodes_gzip_members_that_end_between_reads() -> io::Result<()> {
        let body = [gzip("hello, ")?, gzip("world")?].concat();
        assert_eq!(decode(b"gzip", body).await?, b"hello, world");
        Ok(())
    }

    #[tokio::test]
    async fn rejects_padding_after_a_gzip_member() -> io::Result<()> {
        let padded = [gzip("hello")?, vec![0, 0]].concat();
        assert_eq!(
            kind(decode(b"gzip", padded).await),
            Some(io::ErrorKind::InvalidData)
        );
        Ok(())
    }

    #[tokio::test]
    async fn rejects_truncated_and_empty_gzip_bodies() -> io::Result<()> {
        let body = gzip("hello")?;
        let truncated = body[..body.len() - 3].to_vec();
        assert_eq!(
            kind(decode(b"gzip", truncated).await),
            Some(io::ErrorKind::InvalidData)
        );
        assert_eq!(
            kind(decode(b"gzip", Vec::new()).await),
            Some(io::ErrorKind::InvalidData)
        );
        Ok(())
    }

    #[test]
    fn passes_other_encodings_through() -> io::Result<()> {
        for encoding in [&b"deflate"[..], b"zstd", b"identity", b"GZIP", b"x-gzip"] {
            assert!(ContentDecoder::new(encoding)?.is_none());
        }
        Ok(())
    }

    /// A socket over a connected loopback pair, with the peer's end.
    async fn plaintext_socket() -> io::Result<(Rc<Socket>, TcpStream)> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let connection = TcpStream::connect(listener.local_addr()?).await?;
        let (peer, _) = listener.accept().await?;
        let socket = Socket::new(Either::Left(connection), CancellationToken::new());
        Ok((socket, peer))
    }

    /// Assert that the socket released its connection, which `peer` sees close.
    async fn assert_released(socket: &Socket, peer: &mut TcpStream) -> io::Result<()> {
        let mut byte = [0];
        assert_eq!(
            tokio::time::timeout(Duration::from_millis(100), peer.read(&mut byte)).await??,
            0
        );
        assert!(socket.reader.lock().await.is_none());
        assert!(socket.writer.lock().await.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn cancelled_tls_upgrade_releases_the_plaintext_connection() -> io::Result<()> {
        let (socket, mut peer) = plaintext_socket().await?;
        let mut read = Box::pin(socket.read());
        let mut upgrade = Box::pin(socket.start_tls("localhost"));
        std::future::poll_fn(|cx| {
            assert!(read.as_mut().poll(cx).is_pending());
            assert!(upgrade.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        drop(upgrade);
        assert!(read.await.is_err());
        assert_released(&socket, &mut peer).await?;
        Ok(())
    }

    #[tokio::test]
    async fn close_releases_a_connection_with_a_pending_read() -> io::Result<()> {
        let (socket, mut peer) = plaintext_socket().await?;
        let (read, ()) = tokio::join!(socket.read(), async {
            tokio::task::yield_now().await;
            socket.close();
        });
        assert!(read.is_err());
        assert_released(&socket, &mut peer).await?;
        Ok(())
    }
}
