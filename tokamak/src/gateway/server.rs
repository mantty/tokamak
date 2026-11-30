//! The gateway: its loopback listener, the connections it serves over HTTP/1.1
//! and WebSocket, and the handle that delivers events to its handler.

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use flume::{Receiver, TryRecvError};
use hyper::header::HeaderMap;
use tokio::runtime::{Builder as TokioBuilder, Runtime as TokioRuntime};
use tokio_util::sync::CancellationToken;

use super::transport::{
    ResponseOutcome, TlsStream, append_header, client_disconnected, connection_ended, is_connect,
    read_header_block, read_request, tls_accept, tls_close, watch_disconnection,
    write_plain_response, write_response,
};
use crate::request_model::handler::{EventJob, Handler, Job, JobResponse};
use crate::request_model::http::{HttpRequest, HttpResponse};
use crate::request_model::readiness::Readiness;
use crate::request_model::websocket::{
    WebSocketBridge, WebSocketInbound, WebSocketJob, WebSocketOutbound, websocket_channels,
};
use crate::request_model::websocket_frames::{
    WEBSOCKET_WRITE_TIMEOUT, WebSocketFrame, encode_websocket_frame, invalid_data,
    parse_websocket_frame, queue_websocket_message, websocket_accept, websocket_close,
    websocket_close_payload,
};
use crate::shell_interface::event::Event;
use crate::shell_interface::lifecycle_events::Events;
use crate::sync::mutex::lock;
use crate::tls::certificates::{Certificates, Renewal};

/// How long an idle persistent connection waits for its next request.
const KEEP_ALIVE_IDLE_TIMEOUT: Duration = Duration::from_mins(1);
/// How long the gateway waits after an accept error before accepting again.
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);

pub(crate) struct Runtime {
    shared: Arc<Shared>,
    /// The Worker's events, delivered through this gateway.
    events: Arc<WorkerEvents>,
    /// The renewal of the gateway's certificates, which stops first.
    renewal: Option<Renewal>,
    gateway: Option<JoinHandle<()>>,
    tokio: Option<TokioRuntime>,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GatewayRuntime")
            .field("port", &self.port())
            .finish_non_exhaustive()
    }
}

struct Shared {
    handler: Arc<dyn Handler>,
    certificates: Arc<Certificates>,
    host: String,
    tokio: tokio::runtime::Handle,
    port: Port,
    /// Cancelled once the runtime stops. The handler gets child tokens of it,
    /// which see the gateway stop but cannot stop it.
    stopped: CancellationToken,
    connections: Mutex<Vec<Arc<Connection>>>,
    events: Events,
}

/// The port the gateway listens on, which a shell waits on to learn that it
/// moved, or 0 once the gateway lost its port and could not bind another.
struct Port {
    current: Mutex<u16>,
    changed: Condvar,
}

impl Port {
    fn new(port: u16) -> Self {
        Self {
            current: Mutex::new(port),
            changed: Condvar::new(),
        }
    }

    fn get(&self) -> u16 {
        *lock(&self.current)
    }

    fn set(&self, port: u16) {
        *lock(&self.current) = port;
        self.changed.notify_all();
    }

    /// The port once it differs from `known`, or after `timeout` the current port.
    fn wait_for_change(&self, known: u16, timeout: Duration) -> u16 {
        let (current, _) = self
            .changed
            .wait_timeout_while(lock(&self.current), timeout, |port| *port == known)
            .unwrap_or_else(PoisonError::into_inner);
        *current
    }
}

impl Runtime {
    /// Serves `handler` on a loopback port, terminating TLS for `host` with
    /// `certificates`, which it renews while it runs.
    pub(crate) fn start(
        handler: Arc<dyn Handler>,
        certificates: Arc<Certificates>,
        host: String,
        events: Events,
    ) -> io::Result<Self> {
        let listener = Listener::bind(0)?;
        let port = listener.port;
        let tokio_runtime = TokioBuilder::new_multi_thread()
            .thread_name("tokamak-tokio")
            .enable_all()
            .build()?;
        let shared = Arc::new(Shared {
            handler,
            certificates,
            host,
            tokio: tokio_runtime.handle().clone(),
            port: Port::new(port),
            stopped: CancellationToken::new(),
            connections: Mutex::new(Vec::new()),
            events,
        });
        shared
            .handler
            .start(&shared.tokio, &shared.stopped.child_token());
        let gateway_shared = Arc::clone(&shared);
        let gateway = thread::Builder::new()
            .name("tokamak-gateway".to_owned())
            .spawn(move || gateway_loop(&gateway_shared, listener))?;
        shared.events.emit(Event::Listening { port });
        let renewal = shared.certificates.start_renewal(shared.events.clone());
        Ok(Self {
            events: WorkerEvents::new(Handle(Arc::clone(&shared))),
            renewal: Some(renewal),
            shared,
            gateway: Some(gateway),
            tokio: Some(tokio_runtime),
        })
    }

    pub(crate) fn port(&self) -> u16 {
        self.shared.port.get()
    }

    pub(crate) fn wait_for_port_change(&self, known: u16, timeout: Duration) -> u16 {
        self.shared.port.wait_for_change(known, timeout)
    }

    pub(crate) fn restore_gateway(&self) -> io::Result<u16> {
        wait_for_gateway(|| self.port())
    }

    /// Delivers events and fetches paths through the gateway's handler.
    pub(crate) fn handle(&self) -> Handle {
        Handle(Arc::clone(&self.shared))
    }

    /// What the app serves at `path`, whose body arrives by `deadline`.
    pub(crate) fn fetch(&self, path: &str, deadline: Instant) -> Result<Vec<u8>, String> {
        self.handle().fetch(path, deadline)
    }

    /// Delivers `_onStart` to the Worker in the background, with whether the
    /// app is in the `foreground`.
    pub(crate) fn deliver_start(&self, foreground: bool) {
        self.events.start(foreground);
    }

    /// Delivers the event `name`, whose encoded data is `event`, to the
    /// Worker, and returns its handler's encoded reply within `timeout`.
    pub(crate) fn emit(
        &self,
        name: &str,
        event: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        self.events.emit(name, event, timeout)
    }
}

/// Delivers events and fetches paths through a running gateway's handler,
/// without being able to stop the gateway or change its port.
pub(crate) struct Handle(Arc<Shared>);

impl Handle {
    /// What the app serves at `path`, which the handler answers as it does
    /// the `WebView`'s requests, by `deadline`.
    pub(crate) fn fetch(&self, path: &str, deadline: Instant) -> Result<Vec<u8>, String> {
        let shared = &self.0;
        if !path.starts_with('/') {
            return Err(format!("{path} is not a path the app serves"));
        }
        let request = get_request(&shared.host, path).map_err(|error| error.to_string())?;
        let cancelled = shared.stopped.child_token();
        let _request = cancelled.clone().drop_guard();
        let response = match spawn_job(shared, request, None, cancelled, Some(deadline))
            .recv_deadline(deadline)
        {
            Ok(JobResponse::Http(response)) => response,
            Ok(JobResponse::WebSocket) => return Err(format!("GET {path} answered a WebSocket")),
            Err(_) => return Err(format!("GET {path} timed out")),
        };
        if !(200..300).contains(&response.status) {
            return Err(format!(
                "GET {path} answered {} {}",
                response.status, response.status_text
            ));
        }
        response.body.collect(deadline)
    }
}

impl Delivery for Handle {
    /// Delivers the event `name`, whose encoded data is `event`, to the handler on a
    /// blocking Tokio thread, as it does a request. The handler returns by
    /// `deadline`.
    fn deliver(&self, name: &str, event: &[u8], deadline: Instant) -> Result<Vec<u8>, String> {
        let (delivered, result) = flume::bounded(1);
        let job = EventJob {
            name: name.to_owned(),
            event: event.to_owned(),
            deadline,
            delivered,
        };
        let worker = Arc::clone(&self.0);
        drop(self.0.tokio.spawn_blocking(move || {
            if !worker.stopped.is_cancelled() {
                worker.handler.deliver(job, &worker.stopped.child_token());
            }
        }));
        match result.recv() {
            Ok(reply) => reply.map_err(|error| error.to_string()),
            Err(_) => Err(format!("the runtime stopped before {name} was delivered")),
        }
    }

    /// Reports `message` as a failure, unless the gateway has stopped.
    fn report_failure(&self, message: String) {
        if !self.0.stopped.is_cancelled() {
            self.0.events.emit(Event::Failed { message });
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.renewal.take();
        self.shared.stopped.cancel();
        close_connections(&self.shared);
        let _ = TcpStream::connect(("127.0.0.1", self.port()));
        if let Some(thread) = self.gateway.take() {
            let _ = thread.join();
        }
        if let Some(tokio) = self.tokio.take() {
            tokio.shutdown_timeout(Duration::from_secs(1));
        }
    }
}

fn gateway_loop(shared: &Arc<Shared>, mut listener: Listener) {
    let mut connection_threads = Vec::new();
    let mut listener_failed = false;
    loop {
        reap_finished_connections(&mut connection_threads);
        if shared.stopped.is_cancelled() {
            break;
        }
        let stream = match listener.socket.accept() {
            Ok((stream, _)) => stream,
            Err(error) if listener_was_lost(&listener, &error) => {
                let Some(replacement) = replace_lost_listener(shared, listener) else {
                    break;
                };
                listener = replacement;
                continue;
            }
            Err(error) => {
                if listener_failed {
                    thread::sleep(ACCEPT_RETRY_DELAY);
                } else {
                    shared.events.emit(Event::Failed {
                        message: format!("gateway listener failed: {error}"),
                    });
                    listener_failed = true;
                }
                continue;
            }
        };
        listener_failed = false;
        if shared.stopped.is_cancelled() {
            break;
        }
        if let Ok(thread) = spawn_connection(shared, stream) {
            connection_threads.push(thread);
        }
    }
    close_connections(shared);
    for thread in connection_threads {
        let _ = thread.join();
    }
}

/// The replacement listener, whose port the gateway reports as listening, or
/// `None` with port 0 reported once no port could be bound.
fn publish_replacement(shared: &Shared, replacement: io::Result<Listener>) -> Option<Listener> {
    match replacement {
        Ok(replacement) => {
            let port = replacement.port;
            shared.port.set(port);
            shared.events.emit(Event::Listening { port });
            Some(replacement)
        }
        Err(error) => {
            shared.port.set(0);
            shared.events.emit(Event::Failed {
                message: format!("gateway listener could not recover: {error}"),
            });
            None
        }
    }
}

fn spawn_connection(shared: &Arc<Shared>, stream: TcpStream) -> io::Result<JoinHandle<()>> {
    let shared = Arc::clone(shared);
    thread::Builder::new()
        .name("tokamak-connection".to_owned())
        .spawn(move || {
            // A client that disconnects has not failed.
            if let Err(error) = serve_connection(&shared, stream)
                && !connection_ended(&error)
            {
                shared.events.emit(Event::RequestFailed {
                    message: error.to_string(),
                });
            }
        })
}

/// The gateway's loopback listener and the port it holds.
struct Listener {
    socket: TcpListener,
    port: u16,
    /// A second socket on `port` that never listens. Linux lets sockets share
    /// a port through `SO_REUSEPORT` only when one user owns them all, and
    /// each Android app runs as its own user, so no other app can bind `port`
    /// while this is open, even after `socket` is lost.
    #[cfg(any(target_os = "android", target_os = "linux"))]
    _reservation: socket2::Socket,
}

impl Listener {
    /// A listener on loopback `port`, or on a free port for 0.
    fn bind(port: u16) -> io::Result<Self> {
        let socket = bind_loopback(port)?;
        let port = socket.local_addr()?.port();
        Ok(Self {
            socket,
            port,
            #[cfg(any(target_os = "android", target_os = "linux"))]
            _reservation: user_port_socket(port)?,
        })
    }
}

/// Whether `listener` stopped listening, after `accept` failed. Linux
/// `accept` also reports the network errors of the connection it was
/// accepting, so the socket itself is asked.
#[cfg(any(target_os = "android", target_os = "linux"))]
fn listener_was_lost(listener: &Listener, _: &io::Error) -> bool {
    !socket2::SockRef::from(&listener.socket)
        .is_listener()
        .unwrap_or(false)
}

/// Whether `listener` stopped listening, which `accept` reports with these
/// errors once its descriptor no longer holds a listening stream socket.
#[cfg(all(unix, not(any(target_os = "android", target_os = "linux"))))]
fn listener_was_lost(_: &Listener, error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::EBADF | libc::EINVAL | libc::ENOTSOCK | libc::EOPNOTSUPP)
    )
}

/// Whether `listener` stopped listening, which `accept` reports with these
/// errors once its handle no longer holds a listening stream socket.
#[cfg(windows)]
fn listener_was_lost(_: &Listener, error: &io::Error) -> bool {
    use windows_sys::Win32::Networking::WinSock::{WSAEINVAL, WSAENOTSOCK, WSAEOPNOTSUPP};

    matches!(
        error.raw_os_error(),
        Some(WSAENOTSOCK | WSAEINVAL | WSAEOPNOTSUPP)
    )
}

/// A loopback listener on `port`, or on a free port for 0, which no other
/// socket can bind while it is open.
#[cfg(windows)]
fn bind_loopback(port: u16) -> io::Result<TcpListener> {
    use socket2::{Domain, Socket, Type};
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{SO_EXCLUSIVEADDRUSE, SOL_SOCKET, setsockopt};

    let socket = Socket::new(Domain::IPV4, Type::STREAM, None)?;
    let raw = usize::try_from(socket.as_raw_socket()).map_err(io::Error::other)?;
    let enabled = 1_i32.to_ne_bytes();
    let length = i32::try_from(enabled.len()).map_err(io::Error::other)?;
    // SAFETY: `raw` is an open socket and `enabled` is `length` readable bytes.
    let result = unsafe {
        setsockopt(
            raw,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            enabled.as_ptr(),
            length,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    socket.bind(&SocketAddr::from(([127, 0, 0, 1], port)).into())?;
    socket.listen(128)?;
    Ok(socket.into())
}

/// A loopback listener on `port`, or on a free port for 0, which only
/// sockets of this user can share.
#[cfg(any(target_os = "android", target_os = "linux"))]
fn bind_loopback(port: u16) -> io::Result<TcpListener> {
    let socket = user_port_socket(port)?;
    socket.listen(128)?;
    Ok(socket.into())
}

/// A socket bound to loopback `port` with `SO_REUSEPORT`, which Linux lets
/// only sockets of the same user share. It leaves out `SO_REUSEADDR`, which
/// lets any user bind a port that no socket listens on.
#[cfg(any(target_os = "android", target_os = "linux"))]
fn user_port_socket(port: u16) -> io::Result<socket2::Socket> {
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None)?;
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddr::from(([127, 0, 0, 1], port)).into())?;
    Ok(socket)
}

/// A loopback listener on `port`, or on a free port for 0.
#[cfg(not(any(windows, target_os = "android", target_os = "linux")))]
fn bind_loopback(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind(("127.0.0.1", port))
}

/// The listener replacing `lost`, whose descriptor may have been closed and
/// its number reused for another file, published by `publish_replacement`.
/// The lost listener's reservation keeps the port until the replacement holds
/// it.
fn replace_lost_listener(shared: &Shared, lost: Listener) -> Option<Listener> {
    std::mem::forget(lost.socket);
    let replacement = Listener::bind(lost.port).or_else(|error| bind_free_port(lost.port, &error));
    publish_replacement(shared, replacement)
}

/// A listener on a free port once the gateway cannot bind `port` again.
fn bind_free_port(port: u16, error: &io::Error) -> io::Result<Listener> {
    Listener::bind(0).map_err(|random_error| {
        io::Error::new(
            random_error.kind(),
            format!("port {port} is unavailable ({error}); random port failed: {random_error}"),
        )
    })
}

struct Connection {
    stream: TcpStream,
    cancelled: AtomicBool,
}

struct ConnectionGuard {
    shared: Arc<Shared>,
    connection: Arc<Connection>,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        lock(&self.shared.connections)
            .retain(|connection| !Arc::ptr_eq(connection, &self.connection));
    }
}

fn close_connections(shared: &Shared) {
    for connection in lock(&shared.connections).iter() {
        connection.cancelled.store(true, Ordering::Release);
        let _ = connection.stream.shutdown(Shutdown::Both);
        #[cfg(windows)]
        cancel_pending_io(&connection.stream);
    }
}

/// Ends the reads and writes other threads are blocked in on `stream`'s
/// socket, which a Windows `shutdown` leaves waiting for the peer.
#[cfg(windows)]
fn cancel_pending_io(stream: &TcpStream) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::IO::CancelIoEx;

    let Ok(socket) = usize::try_from(stream.as_raw_socket()) else {
        return;
    };
    // SAFETY: `stream` keeps the socket open, and `CancelIoEx` only cancels
    // the operations pending on it.
    unsafe { CancelIoEx(socket as HANDLE, std::ptr::null()) };
}

fn probe_gateway(port: u16) -> io::Result<()> {
    let timeout = Duration::from_millis(100);
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream =
        TcpStream::connect_timeout(&address, timeout).map_err(describe("TCP connect failed"))?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(describe("setting read timeout failed"))?;
    stream
        .write_all(b"CONNECT tokamak-probe.invalid:443 HTTP/1.1\r\n\r\n")
        .map_err(describe("CONNECT write failed"))?;
    let response = io::read_to_string(stream).map_err(describe("CONNECT read failed"))?;
    if response.starts_with("HTTP/1.1 400") && response.ends_with("\r\n\r\nBad CONNECT request") {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "unexpected CONNECT response: {}",
            response.lines().next().unwrap_or("empty response")
        )))
    }
}

fn describe(context: &'static str) -> impl FnOnce(io::Error) -> io::Error {
    move |error| io::Error::new(error.kind(), format!("{context}: {error}"))
}

fn wait_for_gateway(mut port: impl FnMut() -> u16) -> io::Result<u16> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let current = port();
        match probe_gateway(current) {
            Ok(()) => return Ok(current),
            Err(error) if Instant::now() >= deadline => {
                return Err(io::Error::other(format!(
                    "gateway did not recover: {error}"
                )));
            }
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn reap_finished_connections(connections: &mut Vec<JoinHandle<()>>) {
    for thread in connections.extract_if(.., |thread| thread.is_finished()) {
        let _ = thread.join();
    }
}

fn serve_connection(shared: &Arc<Shared>, stream: TcpStream) -> io::Result<()> {
    let connection = Arc::new(Connection {
        stream: stream.try_clone()?,
        cancelled: AtomicBool::new(false),
    });
    lock(&shared.connections).push(Arc::clone(&connection));
    let _guard = ConnectionGuard {
        shared: Arc::clone(shared),
        connection: Arc::clone(&connection),
    };
    if shared.stopped.is_cancelled() {
        return Ok(());
    }
    let served = match open_tunnel(shared, stream, &connection) {
        Ok(Some(mut tls)) => serve_requests(shared, &mut tls, &connection),
        Ok(None) => Ok(()),
        Err(error) => Err(error),
    };
    // A connection the gateway closed has not failed.
    if connection.cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    served
}

/// The mutually authenticated TLS session a client opens through a CONNECT
/// tunnel, or `None` once the client was refused.
fn open_tunnel(
    shared: &Shared,
    mut stream: TcpStream,
    connection: &Connection,
) -> io::Result<Option<TlsStream>> {
    let connect = read_header_block(&mut stream, "HTTP headers")?;
    if !is_connect(&connect, &shared.host) {
        write_plain_response(&mut stream, HttpResponse::text(400, "Bad CONNECT request"))?;
        return Ok(None);
    }
    stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
    stream.flush()?;
    let tls_config = shared
        .certificates
        .server_config()
        .map_err(io::Error::other)?;
    let mut tls = tls_accept(tls_config, stream)?;
    if tls.conn.peer_certificates().is_some() {
        return Ok(Some(tls));
    }
    write_response(
        &mut tls,
        HttpResponse::text(403, "Client certificate required"),
        "GET",
        &connection.cancelled,
        false,
    )?;
    tls_close(&mut tls)?;
    Ok(None)
}

/// Answers the requests a TLS session carries until it closes or upgrades to
/// a WebSocket.
fn serve_requests(
    shared: &Arc<Shared>,
    tls: &mut TlsStream,
    connection: &Connection,
) -> io::Result<()> {
    loop {
        tls.get_ref()
            .set_read_timeout(Some(KEEP_ALIVE_IDLE_TIMEOUT))?;
        let Some(request) = read_request(tls, &shared.host)? else {
            return finish_connection(tls, connection);
        };
        let persistent = request.persistent;
        let method = request.method.clone();
        let websocket_key = request
            .headers
            .get("sec-websocket-key")
            .map(|value| value.to_str().map(str::to_owned))
            .transpose()
            .map_err(io::Error::other)?;
        let cancelled = shared.stopped.child_token();
        let _request = cancelled.clone().drop_guard();
        let response = match dispatch(shared, request, cancelled, tls)? {
            (JobResponse::WebSocket, bridge) => {
                let bridge = bridge.ok_or_else(|| {
                    io::Error::other("a plain request was answered as a WebSocket")
                })?;
                return websocket_session(tls, websocket_key.as_deref(), bridge);
            }
            (JobResponse::Http(response), _) => response,
        };
        let outcome = write_response(tls, response, &method, &connection.cancelled, persistent)?;
        if outcome == ResponseOutcome::Interrupted {
            return Ok(());
        }
        if !persistent {
            return finish_connection(tls, connection);
        }
    }
}

/// Hands a request to its handler and waits for the response.
fn dispatch(
    shared: &Arc<Shared>,
    request: HttpRequest,
    cancelled: CancellationToken,
    tls: &mut TlsStream,
) -> io::Result<(JobResponse, Option<WebSocketBridge>)> {
    let (websocket_job, websocket_bridge) = is_websocket(&request)
        .then(websocket_channels)
        .transpose()?
        .unzip();
    let result = spawn_job(shared, request, websocket_job, cancelled, None);
    let response = wait_for_response(&result, tls)?;
    Ok((response, websocket_bridge))
}

fn wait_for_response(
    result: &Receiver<JobResponse>,
    tls: &mut TlsStream,
) -> io::Result<JobResponse> {
    let timeout = tls.get_ref().read_timeout()?;
    let mut readiness = watch_disconnection(tls)?;
    loop {
        match result.recv_timeout(Duration::from_millis(100)) {
            Ok(response) => {
                tls.get_ref().set_read_timeout(timeout)?;
                return Ok(response);
            }
            Err(flume::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("the request ended without a response"));
            }
            Err(flume::RecvTimeoutError::Timeout) => {}
        }
        if client_disconnected(tls, &mut readiness)? {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
    }
}

/// A request for what the app at `host` serves at `path`.
fn get_request(host: &str, path: &str) -> io::Result<HttpRequest> {
    let mut headers = HeaderMap::new();
    append_header(&mut headers, "host", host)?;
    Ok(HttpRequest {
        persistent: false,
        method: "GET".to_owned(),
        target: path.to_owned(),
        url: format!("https://{host}{path}"),
        headers,
        body: None,
    })
}

/// Runs `request` on a blocking Tokio thread and returns where its response arrives.
fn spawn_job(
    shared: &Arc<Shared>,
    request: HttpRequest,
    websocket: Option<WebSocketJob>,
    cancelled: CancellationToken,
    deadline: Option<Instant>,
) -> Receiver<JobResponse> {
    let (response, result) = flume::bounded(1);
    let job = Job {
        cancelled,
        deadline,
        request,
        response,
        websocket,
    };
    let execution_shared = Arc::clone(shared);
    drop(
        shared
            .tokio
            .spawn_blocking(move || execute_job(&execution_shared, job)),
    );
    result
}

/// Closes the TLS session unless the runtime already shut the connection down.
fn finish_connection(tls: &mut TlsStream, connection: &Connection) -> io::Result<()> {
    if connection.cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    tls_close(tls)
}

fn execute_job(shared: &Shared, job: Job) {
    if shared.stopped.is_cancelled() {
        return;
    }
    let response = job.response.clone();
    if let Err(error) = shared.handler.handle(job, &shared.stopped.child_token()) {
        let message = format!("Worker error: {error}");
        let _ = response.send(JobResponse::Http(HttpResponse::text(500, &message)));
        shared.events.emit(Event::RequestFailed { message });
    }
}

#[cfg(test)]
mod tests;

// Events delivered to the Worker, each named by the handler it calls.

/// The handler of the event delivered inside the platform's launch.
const BEFORE_START: &str = "_beforeStart";
/// The handler of the event every later event waits for.
const START: &str = "_onStart";
/// How long the Worker has for `_onStart`.
const START_DEADLINE: Duration = Duration::from_secs(10);

/// Where the Worker's events go.
pub(crate) trait Delivery: Send + Sync {
    /// Delivers the event `name`, whose encoded data is `event`, and returns
    /// the handler's encoded reply. The handler returns by `deadline`.
    fn deliver(&self, name: &str, event: &[u8], deadline: Instant) -> Result<Vec<u8>, String>;

    /// Reports `message` as a failure.
    fn report_failure(&self, message: String);
}

/// Delivers events to the Worker: `_beforeStart` at once, `_onStart` when the
/// shell asks, and other events after it, with `_onResume` and `_onSuspend`
/// one at a time.
pub(crate) struct WorkerEvents {
    gateway: Box<dyn Delivery>,
    /// Whether `_onStart` has been delivered, or failed.
    started: Mutex<bool>,
    start_finished: Condvar,
    /// Held while a lifecycle event is delivered.
    lifecycle: Mutex<()>,
}

impl WorkerEvents {
    /// The events of the Worker `gateway` delivers to.
    pub(crate) fn new(gateway: impl Delivery + 'static) -> Arc<Self> {
        Arc::new(Self {
            gateway: Box::new(gateway),
            started: Mutex::new(false),
            start_finished: Condvar::new(),
            lifecycle: Mutex::new(()),
        })
    }

    /// Delivers `_onStart` in the background, with whether the app is in the
    /// `foreground`, and lets other events through once its handler returns.
    pub(crate) fn start(self: &Arc<Self>, foreground: bool) {
        let events = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("tokamak-start".to_owned())
            .spawn(move || {
                let event = format!(r#"{{"foreground":{foreground}}}"#);
                let deadline = Instant::now() + START_DEADLINE;
                let delivered = events.gateway.deliver(START, event.as_bytes(), deadline);
                events.finish_start(delivered.err());
            });
        if let Err(error) = spawned {
            self.finish_start(Some(error.to_string()));
        }
    }

    /// Delivers the event `name`, whose encoded data is `event`, and returns
    /// the handler's encoded reply, which is empty when it replies nothing.
    /// Every event but `_beforeStart` waits for `_onStart`.
    pub(crate) fn emit(
        &self,
        name: &str,
        event: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        let deadline = Instant::now() + timeout;
        if [START, ""].contains(&name) {
            return Err(format!("{name:?} cannot be emitted"));
        }
        if name != BEFORE_START {
            self.wait_for_start(name, deadline)?;
        }
        let lifecycle = matches!(name, "_onResume" | "_onSuspend");
        let _turn = lifecycle.then(|| lock(&self.lifecycle));
        self.gateway.deliver(name, event, deadline)
    }

    /// Lets events through after `_onStart`, reporting why it failed.
    fn finish_start(&self, failure: Option<String>) {
        if let Some(message) = failure {
            self.gateway
                .report_failure(format!("{START} failed: {message}"));
        }
        *lock(&self.started) = true;
        self.start_finished.notify_all();
    }

    fn wait_for_start(&self, name: &str, deadline: Instant) -> Result<(), String> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let (_started, waited) = self
            .start_finished
            .wait_timeout_while(lock(&self.started), remaining, |started| !*started)
            .unwrap_or_else(PoisonError::into_inner);
        if waited.timed_out() {
            return Err(format!("{name} timed out waiting for {START}"));
        }
        Ok(())
    }
}

impl std::fmt::Debug for WorkerEvents {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WorkerEvents")
            .finish_non_exhaustive()
    }
}

// WebSocket frames: reading and writing them, and carrying a connection's
// messages to and from a handler.

pub(crate) fn is_websocket(request: &HttpRequest) -> bool {
    request
        .headers
        .get("upgrade")
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"websocket"))
}

pub(crate) fn websocket_session(
    stream: &mut TlsStream,
    key: Option<&str>,
    bridge: WebSocketBridge,
) -> io::Result<()> {
    let key = key.ok_or_else(|| invalid_data("WebSocket key is missing"))?;
    let accept = websocket_accept(key);
    write!(
        stream,
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    )?;
    stream.flush()?;
    let WebSocketBridge {
        incoming,
        outgoing,
        mut readiness,
    } = bridge;
    readiness.watch(stream.get_ref())?;
    let mut codec = WebSocketCodec::new(ReadySocket { stream, readiness });
    wait_for_websocket_ready(&mut codec, &outgoing)?;

    // After the handler's close frame, the session reads until the client's
    // close frame answers it.
    let mut fragmented: Option<(u8, Vec<u8>)> = None;
    loop {
        flush_websocket_outbound(&mut codec, &outgoing)?;
        match codec.read_frame()? {
            WebSocketRead::Closed => return Ok(()),
            WebSocketRead::Pending => codec.stream.readiness.wait(None)?,
            WebSocketRead::Frame(frame) => match frame.opcode {
                0x8 => {
                    let (code, reason) = websocket_close(&frame.payload)?;
                    codec.write_frame(frame.opcode, &frame.payload)?;
                    let _ = incoming.send(WebSocketInbound::Close { code, reason });
                    return Ok(());
                }
                0x9 => codec.write_frame(0xA, &frame.payload)?,
                0xA => {}
                0x0..=0x2 => queue_websocket_message(
                    &incoming,
                    &mut fragmented,
                    frame.final_frame,
                    frame.opcode,
                    frame.payload,
                )?,
                _ => return Err(invalid_data("invalid WebSocket opcode")),
            },
        }
    }
}

/// Non-blocking socket whose writes wait for readiness instead of failing.
struct ReadySocket<S> {
    stream: S,
    readiness: Readiness,
}

impl<S: Write> ReadySocket<S> {
    // rustls buffers the written record, so only flushing it to the socket can block.
    fn until_ready<T>(
        &mut self,
        mut operation: impl FnMut(&mut S) -> io::Result<T>,
    ) -> io::Result<T> {
        let deadline = Instant::now() + WEBSOCKET_WRITE_TIMEOUT;
        loop {
            match operation(&mut self.stream) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.readiness.wait_writable(deadline)?;
                }
                result => return result,
            }
        }
    }
}

impl<S: Read> Read for ReadySocket<S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.read(buffer)
    }
}

impl<S: Write> Write for ReadySocket<S> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.until_ready(|stream| stream.write(buffer))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.until_ready(Write::flush)
    }
}

enum WebSocketRead {
    Frame(WebSocketFrame),
    Pending,
    Closed,
}

/// The server side of a WebSocket connection to the `WebView`.
struct WebSocketCodec<S> {
    stream: S,
    buffer: Vec<u8>,
    closed: bool,
    close_sent: bool,
}

impl<S: Read + Write> WebSocketCodec<S> {
    fn new(stream: S) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
            closed: false,
            close_sent: false,
        }
    }

    fn read_frame(&mut self) -> io::Result<WebSocketRead> {
        if self.closed {
            return Ok(WebSocketRead::Closed);
        }
        loop {
            if let Some(frame) = parse_websocket_frame(&mut self.buffer, true)? {
                return Ok(WebSocketRead::Frame(frame));
            }
            let mut bytes = [0; 8192];
            match self.stream.read(&mut bytes) {
                Ok(0) => {
                    self.closed = true;
                    return Ok(WebSocketRead::Closed);
                }
                Ok(count) => self.buffer.extend_from_slice(&bytes[..count]),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) =>
                {
                    return Ok(WebSocketRead::Pending);
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Writes a frame, or nothing once the session has sent its close frame.
    fn write_frame(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        if self.close_sent {
            return Ok(());
        }
        self.close_sent = opcode == 0x8;
        self.stream
            .write_all(&encode_websocket_frame(opcode, payload, false)?)?;
        self.stream.flush()
    }
}

/// Writes the handler's queued frames. A handler that ends without closing the
/// connection has failed.
fn flush_websocket_outbound<S: Read + Write>(
    codec: &mut WebSocketCodec<S>,
    outgoing: &Receiver<WebSocketOutbound>,
) -> io::Result<()> {
    loop {
        let frame = match outgoing.try_recv() {
            Ok(frame) => frame,
            Err(TryRecvError::Empty) => return Ok(()),
            Err(TryRecvError::Disconnected) if codec.close_sent => return Ok(()),
            Err(TryRecvError::Disconnected) => {
                return Err(io::Error::other("WebSocket worker closed"));
            }
        };
        write_outbound(codec, frame)?;
    }
}

/// Writes the frames the handler queues until it is ready to receive.
fn wait_for_websocket_ready<S: Read + Write>(
    codec: &mut WebSocketCodec<S>,
    outgoing: &Receiver<WebSocketOutbound>,
) -> io::Result<()> {
    loop {
        match outgoing.recv_timeout(Duration::from_secs(30)) {
            Ok(WebSocketOutbound::Ready) => return Ok(()),
            Ok(frame) => write_outbound(codec, frame)?,
            Err(_) => return Err(io::Error::other("WebSocket worker did not become ready")),
        }
    }
}

/// Writes a frame the handler queued.
fn write_outbound<S: Read + Write>(
    codec: &mut WebSocketCodec<S>,
    frame: WebSocketOutbound,
) -> io::Result<()> {
    let (opcode, payload) = match frame {
        WebSocketOutbound::Message { binary, payload } => (if binary { 0x2 } else { 0x1 }, payload),
        WebSocketOutbound::Close { code, reason } => (0x8, websocket_close_payload(code, &reason)?),
        WebSocketOutbound::Ready => return Ok(()),
    };
    codec.write_frame(opcode, &payload)
}
