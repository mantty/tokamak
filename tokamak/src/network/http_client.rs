//! The HTTP client behind the runtime's outbound requests: its connections,
//! its TLS configuration and its request bodies.

use std::borrow::Cow;
use std::io;
use std::time::Duration;

use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::{
    Response, Uri,
    body::{Bytes, Incoming},
};
use hyper_rustls::{HttpsConnector, MaybeHttpsStream};
use hyper_util::client::legacy::{self, connect::HttpConnector};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use tokio::net::TcpStream;
use tower::{BoxError, timeout::Timeout, util::BoxCloneSyncService};

pub(crate) type Body = BoxBody<Bytes, io::Error>;
pub(crate) type Client = legacy::Client<Connector, Body>;
type Connector = BoxCloneSyncService<Uri, MaybeHttpsStream<TokioIo<TcpStream>>, BoxError>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const TCP_KEEPALIVE: Duration = Duration::from_secs(15);

/// The reason phrase `response` arrived with.
pub(crate) fn reason_phrase(response: &Response<Incoming>) -> Cow<'_, str> {
    response
        .extensions()
        .get::<hyper::ext::ReasonPhrase>()
        .map_or_else(
            || Cow::Borrowed(response.status().canonical_reason().unwrap_or("")),
            |reason| String::from_utf8_lossy(reason.as_bytes()),
        )
}

pub(crate) fn client() -> io::Result<Client> {
    let tls = crate::tls::config::client_config().map_err(io::Error::other)?;
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    http.set_nodelay(true);
    http.set_connect_timeout(Some(CONNECT_TIMEOUT));
    http.set_keepalive(Some(TCP_KEEPALIVE));
    http.set_keepalive_interval(Some(TCP_KEEPALIVE));
    http.set_keepalive_retries(Some(3));
    #[cfg(any(target_os = "android", target_os = "linux"))]
    http.set_tcp_user_timeout(Some(Duration::from_secs(30)));
    // The timeout also covers name resolution and the TLS handshake.
    let connector = Timeout::new(HttpsConnector::from((http, tls)), CONNECT_TIMEOUT);
    Ok(legacy::Client::builder(TokioExecutor::new())
        .pool_timer(TokioTimer::new())
        .build(BoxCloneSyncService::new(connector)))
}

/// A request body of `bytes`.
pub(crate) fn full(bytes: Vec<u8>) -> Body {
    Full::from(bytes).map_err(|never| match never {}).boxed()
}
