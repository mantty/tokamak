//! Streaming HTML rewriting. `lol_html` borrows each token during its synchronous
//! callback; a parser thread preserves that borrow while JS awaits its handler.
//! Only owned data crosses the bounded channels. JavaScript stays on its runtime
//! thread. Cancellation closes the protocol and joins the parser, including when
//! the request's JS context is dropped.

use std::borrow::Cow;
use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

use flume::{Receiver, Sender};
use lol_html::html_content::{
    Comment, ContentType, Doctype, DocumentEnd, Element, EndTag, StreamingHandler,
    StreamingHandlerSink, TextChunk,
};
use lol_html::{
    AsciiCompatibleEncoding, CommentHandler, DoctypeHandler, DocumentContentHandlers,
    ElementContentHandlers, ElementHandler, EndHandler, HtmlRewriter, MemorySettings, Selector,
    Settings, TextHandler,
};
use rquickjs::class::Trace;
use rquickjs::{Class, Ctx, Exception, IntoJs, JsLifetime, Object, TypedArray, Value};
use serde::{Deserialize, Serialize};
use tokamak_macros::{JsType, host_function};

use crate::js_interop::typed::{JsPromise, Serde};

tokamak_macros::host_functions! {
    pub(crate),
    "htmlRewrite" => rewrite_html,
    "htmlValidateSelector" => validate_selector,
}

#[allow(clippy::needless_pass_by_value)]
#[host_function]
pub(crate) fn validate_selector(ctx: Ctx<'_>, selector: String) -> rquickjs::Result<()> {
    selector
        .parse::<lol_html::Selector>()
        .map(|_| ())
        .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))
}

struct Channels {
    events: Option<Receiver<Event>>,
    replies: Option<Sender<Reply>>,
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Channels {
    fn stop(&mut self) -> Result<(), String> {
        self.stop.take();
        self.replies.take();
        self.events.take();
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| "HTML parser thread panicked".to_owned())?;
        }
        Ok(())
    }
}

impl Drop for Channels {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("tokamak: {error}");
        }
    }
}

struct State {
    handlers: Option<Handlers>,
    encoding: AsciiCompatibleEncoding,
    channels: Option<Channels>,
    ended: bool,
    releases: Releases,
}

impl State {
    fn new(handlers: Handlers, encoding: AsciiCompatibleEncoding) -> Self {
        Self {
            handlers: Some(handlers),
            encoding,
            channels: None,
            ended: false,
            releases: Releases::default(),
        }
    }

    /// The registrations the parser released since the last call.
    fn take_releases(&self) -> Vec<HtmlRelease> {
        std::mem::take(&mut *self.releases.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Where replies to the running parser go.
    fn replies(&self) -> Option<&Sender<Reply>> {
        self.channels
            .as_ref()
            .and_then(|channels| channels.replies.as_ref())
    }

    fn events(&mut self) -> Result<Option<Receiver<Event>>, String> {
        if self.ended {
            return Ok(None);
        }
        if let Some(handlers) = self.handlers.take() {
            let (events, replies, stop, thread) = handlers
                .spawn(self.encoding, self.releases.clone())
                .map_err(|error| error.to_string())?;
            self.channels = Some(Channels {
                events: Some(events),
                replies: Some(replies),
                stop: Some(stop),
                thread: Some(thread),
            });
        }
        Ok(self
            .channels
            .as_ref()
            .and_then(|channels| channels.events.clone()))
    }

    fn stop(&mut self) -> Result<(), String> {
        self.ended = true;
        self.handlers.take();
        if let Some(mut channels) = self.channels.take() {
            channels.stop()?;
        }
        Ok(())
    }
}

/// Starts rewriting HTML with the callbacks `handlers` name, decoding it as
/// `content_type` says.
#[allow(clippy::needless_pass_by_value)]
#[host_function]
pub(crate) fn rewrite_html(
    ctx: Ctx<'_>,
    handlers: Serde<Vec<HandlerSpec>>,
    content_type: String,
) -> rquickjs::Result<Class<'_, HtmlParser>> {
    let handlers = Handlers::parse(handlers.0)
        .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))?;
    let encoding = parse_encoding(&ctx, &content_type)?;
    let state = Rc::new(RefCell::new(State::new(handlers, encoding)));
    Class::instance(ctx, HtmlParser { state })
}

/// A rewrite in progress, which the runtime drives: it answers each input
/// event with `input`, and each token event with `done` once the token's
/// handler settles.
#[derive(Trace, JsLifetime)]
#[rquickjs::class]
pub(crate) struct HtmlParser {
    #[qjs(skip_trace)]
    state: Rc<RefCell<State>>,
}

#[tokamak_macros::js_methods]
#[rquickjs::methods]
impl HtmlParser {
    /// Resolves to the parser's next event, or undefined once it finishes.
    pub fn next<'js>(
        &self,
        ctx: Ctx<'js>,
    ) -> rquickjs::Result<JsPromise<'js, Option<ParserEvent<'js>>>> {
        let state = Rc::clone(&self.state);
        JsPromise::wrap_future(&ctx.clone(), next_event(ctx, state))
    }

    /// Answers an input event with the source's next bytes, or undefined at
    /// its end.
    #[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
    pub fn input<'js>(
        &self,
        ctx: Ctx<'js>,
        bytes: Option<TypedArray<'js, u8>>,
    ) -> rquickjs::Result<()> {
        let bytes = bytes
            .map(|bytes| {
                bytes
                    .as_bytes()
                    .map(<[u8]>::to_vec)
                    .ok_or_else(|| Exception::throw_type(&ctx, "Detached HTML input"))
            })
            .transpose()?;
        self.reply(&ctx, Reply::Input(bytes))
    }

    /// Answers a token event once the token's handler has settled.
    #[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
    pub fn done(&self, ctx: Ctx<'_>) -> rquickjs::Result<()> {
        self.reply(&ctx, Reply::Done)
    }

    /// Applies `operation` to the current token, returning its properties
    /// after the change.
    #[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
    pub fn mutate(
        &self,
        ctx: Ctx<'_>,
        operation: Serde<HtmlOperation>,
    ) -> rquickjs::Result<Serde<TokenProperties>> {
        let (result, response) = flume::bounded(1);
        self.state
            .borrow()
            .replies()
            .ok_or_else(|| Exception::throw_type(&ctx, "HTML parser is not running"))?
            .try_send(Reply::Operation(operation.0, result))
            .map_err(|error| Exception::throw_internal(&ctx, &error.to_string()))?;
        let properties = response
            .recv()
            .map_err(|error| Exception::throw_internal(&ctx, &error.to_string()))?
            .map_err(|error| Exception::throw_type(&ctx, &error))?;
        Ok(Serde(properties))
    }

    /// The registrations the parser released since the last call.
    pub fn releases(&self) -> Serde<Vec<HtmlRelease>> {
        Serde(self.state.borrow().take_releases())
    }

    /// Stops the parser.
    #[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
    pub fn cancel(&self, ctx: Ctx<'_>) -> rquickjs::Result<()> {
        self.state
            .borrow_mut()
            .stop()
            .map_err(|error| Exception::throw_internal(&ctx, &error))
    }
}

impl HtmlParser {
    /// Sends `reply` to the parser unless it has ended.
    fn reply(&self, ctx: &Ctx<'_>, reply: Reply) -> rquickjs::Result<()> {
        let state = self.state.borrow();
        if state.ended {
            return Ok(());
        }
        state
            .replies()
            .ok_or_else(|| Exception::throw_internal(ctx, "HTML parser is not running"))?
            .try_send(reply)
            .map_err(|error| Exception::throw_internal(ctx, &error.to_string()))
    }
}

/// What the parser asks of the runtime: the next bytes of an input source,
/// a run of a token's handler, or the delivery of rewritten bytes.
pub(crate) enum ParserEvent<'js> {
    Input {
        source: usize,
    },
    Token {
        handler: usize,
        properties: Serde<TokenProperties>,
    },
    Output(TypedArray<'js, u8>),
}

impl<'js> IntoJs<'js> for ParserEvent<'js> {
    fn into_js(self, ctx: &Ctx<'js>) -> rquickjs::Result<Value<'js>> {
        let event = Object::new(ctx.clone())?;
        match self {
            Self::Input { source } => {
                event.set("kind", "input")?;
                event.set("source", source)?;
            }
            Self::Token {
                handler,
                properties,
            } => {
                event.set("kind", "token")?;
                event.set("handler", handler)?;
                event.set("properties", properties)?;
            }
            Self::Output(bytes) => {
                event.set("kind", "output")?;
                event.set("bytes", bytes)?;
            }
        }
        Ok(event.into_value())
    }
}

impl crate::typescript_types::JsType for ParserEvent<'_> {
    fn typescript(types: &mut crate::typescript_types::Types) -> String {
        types.named("ParserEvent", std::any::type_name::<Self>(), |types| {
            let kind = |name: &str| ("kind", false, format!("{name:?}"));
            let events = [
                crate::typescript_types::object(&[
                    kind("input"),
                    ("source", false, "number".to_owned()),
                ]),
                crate::typescript_types::object(&[
                    kind("token"),
                    ("handler", false, "number".to_owned()),
                    ("properties", false, TokenProperties::typescript(types)),
                ]),
                crate::typescript_types::object(&[
                    kind("output"),
                    ("bytes", false, "Uint8Array".to_owned()),
                ]),
            ];
            crate::typescript_types::alias("ParserEvent", &events.join(" | "))
        })
    }
}

fn parse_encoding(ctx: &Ctx<'_>, content_type: &str) -> rquickjs::Result<AsciiCompatibleEncoding> {
    let mime = content_type.parse::<mime::Mime>().ok();
    let label = mime.as_ref().and_then(|mime| mime.get_param("charset"));
    let label = label.map_or("utf-8", |label| label.as_str());
    encoding_rs::Encoding::for_label_no_replacement(label.as_bytes())
        .and_then(AsciiCompatibleEncoding::new)
        .ok_or_else(|| {
            Exception::throw_type(ctx, "HTMLRewriter requires an ASCII-compatible encoding")
        })
}

async fn next_event(
    ctx: Ctx<'_>,
    state: Rc<RefCell<State>>,
) -> rquickjs::Result<Option<ParserEvent<'_>>> {
    let receiver = state
        .borrow_mut()
        .events()
        .map_err(|error| Exception::throw_internal(&ctx, &error))?;
    let Some(receiver) = receiver else {
        return Ok(None);
    };
    let event = receiver
        .recv_async()
        .await
        .map_err(|error| Exception::throw_internal(&ctx, &error.to_string()))?;
    Ok(Some(match event {
        Event::Input(source) => ParserEvent::Input { source },
        Event::Token {
            handler,
            properties,
        } => ParserEvent::Token {
            handler,
            properties: Serde(properties),
        },
        Event::Output(bytes) => ParserEvent::Output(TypedArray::new(ctx, bytes)?),
        Event::Finished(result) => {
            state
                .borrow_mut()
                .stop()
                .map_err(|error| Exception::throw_internal(&ctx, &error))?;
            result.map_err(|error| Exception::throw_type(&ctx, &error))?;
            return Ok(None);
        }
    }))
}

type Failure = Box<dyn std::error::Error + Send + Sync>;
type ParseResult<T = ()> = std::result::Result<T, Failure>;

/// A registration the parser released: of an input source, or of a handler.
#[derive(Serialize, JsType)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum HtmlRelease {
    Source { id: usize },
    Handler { id: usize },
}

pub(crate) type Releases = Arc<Mutex<Vec<HtmlRelease>>>;

// Streaming content and end-tag handlers can be discarded by lol_html without
// invocation. Their owned JS registrations must be released at that point too.
struct Registration {
    release: Option<HtmlRelease>,
    queue: Releases,
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            self.queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(release);
        }
    }
}

fn invalid(message: &str) -> Failure {
    io::Error::other(message).into()
}

pub(crate) enum Event {
    Input(usize),
    Token {
        handler: usize,
        properties: TokenProperties,
    },
    Output(Vec<u8>),
    Finished(std::result::Result<(), String>),
}

pub(crate) enum Reply {
    Input(Option<Vec<u8>>),
    Operation(
        HtmlOperation,
        Sender<std::result::Result<TokenProperties, String>>,
    ),
    Done,
}

/// A token's properties, as its handler and its mutations see them.
#[derive(Serialize, JsType)]
#[serde(tag = "token", rename_all = "camelCase")]
pub(crate) enum TokenProperties {
    #[serde(rename_all = "camelCase")]
    Element {
        tag_name: String,
        #[serde(rename = "namespaceURI")]
        namespace_uri: String,
        removed: bool,
        attributes: Vec<ElementAttribute>,
    },
    #[serde(rename_all = "camelCase")]
    Text {
        text: String,
        last_in_text_node: bool,
        removed: bool,
    },
    Comment {
        text: String,
        removed: bool,
    },
    #[serde(rename_all = "camelCase")]
    Doctype {
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        public_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        system_id: Option<String>,
    },
    EndTag {
        name: String,
    },
    End,
}

/// An attribute of an element.
#[derive(Serialize, JsType)]
pub(crate) struct ElementAttribute {
    name: String,
    value: String,
}

#[derive(Clone)]
struct Port {
    events: Sender<Event>,
    replies: Receiver<Reply>,
    stop: Receiver<()>,
    releases: Releases,
}

impl Port {
    fn registration(&self, release: HtmlRelease) -> Registration {
        Registration {
            release: Some(release),
            queue: Arc::clone(&self.releases),
        }
    }

    fn send(&self, event: Event) -> ParseResult {
        if self.stop.is_disconnected() {
            return Err(invalid("HTML rewriting cancelled"));
        }
        flume::Selector::new()
            .send(&self.events, event, |sent| {
                sent.map_err(|_| invalid("HTML output closed"))
            })
            .recv(&self.stop, |_| Err(invalid("HTML rewriting cancelled")))
            .wait()
    }

    fn reply(&self) -> ParseResult<Reply> {
        flume::Selector::new()
            .recv(&self.replies, |reply| {
                reply.map_err(|_| invalid("HTML input closed"))
            })
            .recv(&self.stop, |_| Err(invalid("HTML rewriting cancelled")))
            .wait()
    }

    fn input(&self, source: usize) -> ParseResult<Option<Vec<u8>>> {
        self.send(Event::Input(source))?;
        match self.reply()? {
            Reply::Input(bytes) => Ok(bytes),
            _ => Err(invalid("Expected HTML input bytes")),
        }
    }

    /// Writes the chunks of the stream `source` to `sink` until it ends.
    fn write_input(
        &self,
        source: usize,
        sink: &mut StreamingHandlerSink<'_>,
        kind: ContentType,
    ) -> ParseResult {
        while let Some(bytes) = self.input(source)? {
            sink.write_utf8_chunk(&bytes, kind)?;
        }
        Ok(())
    }

    fn call(
        &self,
        handler: usize,
        properties: TokenProperties,
        mut mutate: impl FnMut(HtmlOperation) -> ParseResult<TokenProperties>,
    ) -> ParseResult {
        self.send(Event::Token {
            handler,
            properties,
        })?;
        loop {
            match self.reply()? {
                Reply::Done => return Ok(()),
                Reply::Operation(operation, result) => {
                    let value = mutate(operation).map_err(|error| error.to_string());
                    // The caller may have dropped its runtime during a mutation.
                    let _ = result.send(value);
                }
                Reply::Input(_) => return Err(invalid("Expected HTML token operation")),
            }
        }
    }
}

/// A registration of handlers: on the elements `selector` matches, or on the
/// document without one. Each handler is the ID of its callback.
#[derive(Deserialize, JsType)]
pub(crate) struct HandlerSpec {
    selector: Option<String>,
    element: Option<usize>,
    text: Option<usize>,
    comments: Option<usize>,
    doctype: Option<usize>,
    end: Option<usize>,
}

struct Handler {
    selector: Option<Selector>,
    spec: HandlerSpec,
}

/// The handlers of a rewrite, with their selectors parsed.
pub(crate) struct Handlers(Vec<Handler>);

/// The runtime's ends of the channels to a parser's thread: its events, the
/// answers to them, and what stops the parser once dropped; and the thread.
pub(crate) type Running = (Receiver<Event>, Sender<Reply>, Sender<()>, JoinHandle<()>);

impl Handlers {
    /// Fails when a selector of `specs` is invalid.
    pub(crate) fn parse(specs: Vec<HandlerSpec>) -> ParseResult<Self> {
        let handlers = specs.into_iter().map(|spec| {
            let selector = spec.selector.as_deref().map(str::parse).transpose()?;
            Ok(Handler { selector, spec })
        });
        handlers.collect::<ParseResult<_>>().map(Self)
    }

    /// Starts a thread that rewrites input in `encoding` as the handlers
    /// direct. Its last event is `Event::Finished`, and it queues the
    /// registrations it releases in `releases`.
    pub(crate) fn spawn(
        self,
        encoding: AsciiCompatibleEncoding,
        releases: Releases,
    ) -> io::Result<Running> {
        let (events, event_receiver) = flume::bounded(1);
        let (reply_sender, replies) = flume::bounded(1);
        let (stop_sender, stop) = flume::bounded(0);
        let port = Port {
            events,
            replies,
            stop,
            releases,
        };
        let parser = thread::Builder::new()
            .name("tokamak-html".to_owned())
            .spawn(move || {
                let result = run(self.0, encoding, &port).map_err(|error| error.to_string());
                let _ = port.send(Event::Finished(result));
            })?;
        Ok((event_receiver, reply_sender, stop_sender, parser))
    }
}

#[derive(Clone, Copy, Deserialize, JsType)]
#[serde(rename_all = "camelCase")]
pub(crate) enum HtmlOperationName {
    Before,
    After,
    Replace,
    Remove,
    SetText,
    SetAttribute,
    RemoveAttribute,
    SetTagName,
    SetInnerContent,
    Prepend,
    Append,
    RemoveAndKeepContent,
    OnEndTag,
}

/// Content an operation adds: a string, or the ID of an input source.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum HtmlContent {
    String(String),
    Stream { source: usize },
}

impl crate::typescript_types::JsType for HtmlContent {
    fn typescript(types: &mut crate::typescript_types::Types) -> String {
        types.named("HtmlContent", std::any::type_name::<Self>(), |_| {
            crate::typescript_types::alias("HtmlContent", "string | { source: number }")
        })
    }
}

#[derive(Default, Clone, Copy, Deserialize, JsType)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ContentKind {
    Html,
    #[default]
    Text,
}

impl From<ContentKind> for ContentType {
    fn from(kind: ContentKind) -> Self {
        match kind {
            ContentKind::Html => Self::Html,
            ContentKind::Text => Self::Text,
        }
    }
}

/// A change to the current token.
#[derive(Deserialize, JsType)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HtmlOperation {
    name: HtmlOperationName,
    value: Option<HtmlContent>,
    attribute: Option<String>,
    handler: Option<usize>,
    #[serde(default)]
    content_type: ContentKind,
}

impl HtmlOperation {
    fn string(&self) -> ParseResult<&str> {
        match &self.value {
            Some(HtmlContent::String(value)) => Ok(value),
            _ => Err(invalid("This HTML operation requires a string")),
        }
    }

    fn attribute_name(&self) -> ParseResult<&str> {
        self.attribute
            .as_deref()
            .ok_or_else(|| invalid("Missing attribute name"))
    }

    fn stream(self, port: &Port) -> ParseResult<Box<dyn StreamingHandler + Send + 'static>> {
        let content = self.value.ok_or_else(|| invalid("Missing HTML content"))?;
        let kind = self.content_type.into();
        let port = port.clone();
        let registration = match &content {
            HtmlContent::Stream { source } => {
                Some(port.registration(HtmlRelease::Source { id: *source }))
            }
            HtmlContent::String(_) => None,
        };
        Ok(Box::new(move |sink: &mut StreamingHandlerSink<'_>| {
            let _registration = registration;
            match content {
                HtmlContent::String(value) => sink.write_str(&value, kind),
                HtmlContent::Stream { source } => port.write_input(source, sink, kind)?,
            }
            Ok(())
        }))
    }
}

fn run(handlers: Vec<Handler>, encoding: AsciiCompatibleEncoding, port: &Port) -> ParseResult {
    let mut settings = Settings::new()
        .with_encoding(encoding)
        .with_memory_settings(MemorySettings::new().with_max_allowed_memory_usage(3 * 1024 * 1024));
    for Handler { selector, spec } in handlers {
        settings = match selector {
            Some(selector) => settings.append_element_content_handler((
                Cow::Owned(selector),
                element_handlers(&spec, port),
            )),
            None => settings.append_document_content_handler(document_handlers(&spec, port)),
        };
    }
    let mut rewriter = HtmlRewriter::new(settings, |bytes: &[u8]| {
        for bytes in bytes.chunks(16384) {
            if port.send(Event::Output(bytes.to_vec())).is_err() {
                break;
            }
        }
    });
    while let Some(bytes) = port.input(0)? {
        rewriter.write(&bytes)?;
    }
    rewriter.end()?;
    Ok(())
}

fn element_handlers<'h>(spec: &HandlerSpec, port: &'h Port) -> ElementContentHandlers<'h> {
    ElementContentHandlers {
        element: element_handler(spec, port),
        comments: comment_handler(spec, port),
        text: text_handler(spec, port),
    }
}

fn document_handlers<'h>(spec: &HandlerSpec, port: &'h Port) -> DocumentContentHandlers<'h> {
    DocumentContentHandlers {
        doctype: doctype_handler(spec, port),
        comments: comment_handler(spec, port),
        text: text_handler(spec, port),
        end: end_handler(spec, port),
    }
}

fn element_handler<'h>(spec: &HandlerSpec, port: &'h Port) -> Option<ElementHandler<'h>> {
    let handler = spec.element?;
    Some(Box::new(move |element: &mut Element<'_, '_>| {
        port.call(handler, element_properties(element), |operation| {
            apply_element(element, operation, port)?;
            Ok(element_properties(element))
        })
    }))
}

fn doctype_handler<'h>(spec: &HandlerSpec, port: &'h Port) -> Option<DoctypeHandler<'h>> {
    let handler = spec.doctype?;
    Some(Box::new(move |doctype: &mut Doctype<'_>| {
        let properties = TokenProperties::Doctype {
            name: doctype.name(),
            public_id: doctype.public_id(),
            system_id: doctype.system_id(),
        };
        port.call(handler, properties, |_| {
            Err(invalid("Doctype is read-only"))
        })
    }))
}

fn end_handler<'h>(spec: &HandlerSpec, port: &'h Port) -> Option<EndHandler<'h>> {
    let handler = spec.end?;
    Some(Box::new(move |end: &mut DocumentEnd<'_>| {
        port.call(handler, TokenProperties::End, |operation| {
            apply_end(end, &operation)?;
            Ok(TokenProperties::End)
        })
    }))
}

fn text_handler<'h>(spec: &HandlerSpec, port: &'h Port) -> Option<TextHandler<'h>> {
    let handler = spec.text?;
    Some(Box::new(move |text: &mut TextChunk<'_>| {
        port.call(handler, text_properties(text), |operation| {
            apply_text(text, operation, port)?;
            Ok(text_properties(text))
        })
    }))
}

fn comment_handler<'h>(spec: &HandlerSpec, port: &'h Port) -> Option<CommentHandler<'h>> {
    let handler = spec.comments?;
    Some(Box::new(move |comment: &mut Comment<'_>| {
        port.call(handler, comment_properties(comment), |operation| {
            apply_comment(comment, &operation)?;
            Ok(comment_properties(comment))
        })
    }))
}

fn text_properties(text: &TextChunk<'_>) -> TokenProperties {
    TokenProperties::Text {
        text: text.as_str().to_owned(),
        last_in_text_node: text.last_in_text_node(),
        removed: text.removed(),
    }
}

fn comment_properties(comment: &Comment<'_>) -> TokenProperties {
    TokenProperties::Comment {
        text: comment.text(),
        removed: comment.removed(),
    }
}

fn element_properties(element: &Element<'_, '_>) -> TokenProperties {
    let attributes = element
        .attributes()
        .iter()
        .map(|attribute| ElementAttribute {
            name: attribute.name(),
            value: attribute.value(),
        });
    TokenProperties::Element {
        tag_name: element.tag_name(),
        namespace_uri: element.namespace_uri().to_owned(),
        removed: element.removed(),
        attributes: attributes.collect(),
    }
}

fn apply_element(
    element: &mut Element<'_, '_>,
    operation: HtmlOperation,
    port: &Port,
) -> ParseResult {
    match operation.name {
        HtmlOperationName::SetAttribute => {
            element.set_attribute(operation.attribute_name()?, operation.string()?)?;
        }
        HtmlOperationName::RemoveAttribute => element.remove_attribute(operation.attribute_name()?),
        HtmlOperationName::SetTagName => element.set_tag_name(operation.string()?)?,
        HtmlOperationName::SetInnerContent => {
            element.streaming_set_inner_content(operation.stream(port)?);
        }
        HtmlOperationName::Before => element.streaming_before(operation.stream(port)?),
        HtmlOperationName::After => element.streaming_after(operation.stream(port)?),
        HtmlOperationName::Prepend => element.streaming_prepend(operation.stream(port)?),
        HtmlOperationName::Append => element.streaming_append(operation.stream(port)?),
        HtmlOperationName::Replace => element.streaming_replace(operation.stream(port)?),
        HtmlOperationName::Remove => element.remove(),
        HtmlOperationName::RemoveAndKeepContent => element.remove_and_keep_content(),
        HtmlOperationName::OnEndTag => {
            let handler = operation
                .handler
                .ok_or_else(|| invalid("Missing end-tag handler"))?;
            let port = port.clone();
            let registration = port.registration(HtmlRelease::Handler { id: handler });
            if let Some(handlers) = element.end_tag_handlers() {
                handlers.clear();
            }
            element.on_end_tag(Box::new(move |end_tag| {
                let _registration = registration;
                let name = end_tag.name();
                port.call(handler, TokenProperties::EndTag { name }, |operation| {
                    apply_end_tag(end_tag, operation, &port)?;
                    Ok(TokenProperties::EndTag {
                        name: end_tag.name(),
                    })
                })
            }))?;
        }
        HtmlOperationName::SetText => return Err(invalid("Element does not support setText")),
    }
    Ok(())
}

fn apply_text(text: &mut TextChunk<'_>, operation: HtmlOperation, port: &Port) -> ParseResult {
    match operation.name {
        HtmlOperationName::Before => text.streaming_before(operation.stream(port)?),
        HtmlOperationName::After => text.streaming_after(operation.stream(port)?),
        HtmlOperationName::Replace => text.streaming_replace(operation.stream(port)?),
        HtmlOperationName::Remove => text.remove(),
        _ => return Err(invalid("Invalid text operation")),
    }
    Ok(())
}

fn apply_comment(comment: &mut Comment<'_>, operation: &HtmlOperation) -> ParseResult {
    match operation.name {
        HtmlOperationName::SetText => comment.set_text(operation.string()?)?,
        HtmlOperationName::Before => {
            comment.before(operation.string()?, operation.content_type.into());
        }
        HtmlOperationName::After => {
            comment.after(operation.string()?, operation.content_type.into());
        }
        HtmlOperationName::Replace => {
            comment.replace(operation.string()?, operation.content_type.into());
        }
        HtmlOperationName::Remove => comment.remove(),
        _ => return Err(invalid("Invalid comment operation")),
    }
    Ok(())
}

fn apply_end_tag(end: &mut EndTag<'_>, operation: HtmlOperation, port: &Port) -> ParseResult {
    match operation.name {
        HtmlOperationName::Before => end.streaming_before(operation.stream(port)?),
        HtmlOperationName::After => end.streaming_after(operation.stream(port)?),
        HtmlOperationName::Remove => end.remove(),
        _ => return Err(invalid("Invalid end-tag operation")),
    }
    Ok(())
}

fn apply_end(end: &mut DocumentEnd<'_>, operation: &HtmlOperation) -> ParseResult {
    if !matches!(operation.name, HtmlOperationName::Append) {
        return Err(invalid("Invalid document-end operation"));
    }
    end.append(operation.string()?, operation.content_type.into());
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    /// The handlers the runtime keeps after registering `handler` on `tag`.
    fn expected_release(tag: &str, handler: i32) -> serde_json::Value {
        let kept = if tag == "br" {
            Some(handler)
        } else if handler > 1 {
            Some(handler - 1)
        } else {
            None
        };
        kept.map_or(json!([]), |id| json!([{"kind":"handler","id":id}]))
    }

    fn released(state: &State) -> serde_json::Value {
        serde_json::to_value(state.take_releases()).unwrap_or_default()
    }

    #[test]
    fn discarded_registrations_are_released_before_the_next_token() -> TestResult {
        for tag in ["p", "br"] {
            let mut state = State::new(
                Handlers::parse(serde_json::from_str(r#"[{"selector":"*","element":0}]"#)?)?,
                AsciiCompatibleEncoding::utf_8(),
            );
            let events = state.events()?.ok_or("event channel closed")?;
            let replies = state.replies().ok_or("replies missing")?;
            assert!(matches!(events.recv()?, Event::Input(0)));
            replies
                .send(Reply::Input(Some(format!("<{tag}>").into_bytes())))
                .map_err(|_| "input send failed")?;
            assert!(matches!(events.recv()?, Event::Token { .. }));
            for handler in 1..=1000 {
                let operation =
                    serde_json::from_value(json!({"name": "onEndTag", "handler": handler}))?;
                let (result, response) = flume::bounded(1);
                replies
                    .send(Reply::Operation(operation, result))
                    .map_err(|_| "operation send failed")?;
                let accepted = response.recv_timeout(Duration::from_secs(2))?.is_ok();
                assert_eq!(accepted, tag == "p");
                assert_eq!(released(&state), expected_release(tag, handler));
            }
            state.stop()?;
            assert_eq!(
                released(&state).as_array().map_or(0, Vec::len),
                usize::from(tag == "p")
            );
        }
        Ok(())
    }

    #[test]
    fn dropping_rewriter_joins_at_each_blocking_boundary() -> TestResult {
        for boundary in ["input", "token", "output"] {
            let (finished, completion) = flume::bounded(1);
            let check = thread::spawn(move || -> Result<(), String> {
                drop_blocked_rewriter(boundary)?;
                finished.send(()).map_err(|error| error.to_string())
            });
            completion
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| "HTML parser did not stop and join")?;
            check.join().map_err(|_| "check thread panicked")??;
        }
        Ok(())
    }

    /// Drops a rewriter blocked at `boundary` and checks that its parser stops.
    fn drop_blocked_rewriter(boundary: &str) -> Result<(), String> {
        let (handlers, input) = match boundary {
            "input" => ("[]", None),
            "token" => (
                r#"[{"selector":"p","element":0}]"#,
                Some(b"<p>hello</p>".to_vec()),
            ),
            _ => ("[]", Some(vec![b'x'; 65536])),
        };
        let mut state = State::new(
            serde_json::from_str(handlers)
                .map_err(|error| error.to_string())
                .and_then(|specs| Handlers::parse(specs).map_err(|error| error.to_string()))?,
            AsciiCompatibleEncoding::utf_8(),
        );
        let events = state
            .events()?
            .ok_or_else(|| "event channel closed".to_owned())?;
        let first = events
            .recv_timeout(Duration::from_secs(2))
            .map_err(|error| error.to_string())?;
        assert!(matches!(first, Event::Input(0)));
        if let Some(bytes) = input {
            state
                .replies()
                .ok_or_else(|| "replies missing".to_owned())?
                .send(Reply::Input(Some(bytes)))
                .map_err(|error| error.to_string())?;
            let event = events
                .recv_timeout(Duration::from_secs(2))
                .map_err(|error| error.to_string())?;
            assert!(
                matches!(
                    (boundary, event),
                    ("token", Event::Token { .. }) | ("output", Event::Output(_))
                ),
                "expected a {boundary} event"
            );
        }
        // Keep a receiver alive: merely dropping the output receiver must
        // not be necessary to interrupt a blocked send or handler reply.
        drop(state);
        while events.recv_timeout(Duration::from_secs(2)).is_ok() {}
        assert!(events.is_disconnected());
        Ok(())
    }
}
