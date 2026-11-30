#![allow(clippy::needless_pass_by_value)]

//! The host functions of the small web globals, and those that belong to no
//! larger API: text decoding, random bytes, standard output, timers, the async
//! context and object class names.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::io::Write;
use std::rc::Rc;
use std::time::Duration;

use encoding_rs::{Decoder, DecoderResult, Encoding};
use rquickjs::class::Trace;
use rquickjs::{
    ArrayBuffer, Class, Ctx, Exception, FromJs, Function, IntoJs, JsLifetime, TypedArray, Value,
    qjs,
};
use tokamak_macros::host_function;
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::js_interop::cancellation::Cancellation;
use crate::js_interop::errors::checked;
use crate::js_interop::typed::JsFunction;

tokamak_macros::host_functions! {
    pub(crate),
    "asyncContextGet" => async_context_get,
    "asyncContextSet" => async_context_set,
    "createDecoder" => create_decoder,
    "randomBytes" => random_bytes,
    "detachArrayBuffer" => detach_array_buffer,
    "objectClass" => class_name,
    "cloneArrayBuffer" => super::buffers::clone_array_buffer,
    "scheduleTimer" => schedule_timer,
    "arrayBufferView" => super::buffers::array_buffer_view,
    "cacheMatch" => super::cache::cache_match,
    "cachePut" => super::cache::cache_put,
    "cacheDelete" => super::cache::cache_delete,
    "writeStdout" => write_stdout,
    "writeStderr" => write_stderr,
    "registerDomException" => crate::js_interop::errors::register_dom_exception,
}

/// Prepares `ctx` for these host functions.
pub(crate) fn install(ctx: &Ctx<'_>) {
    super::buffers::install(ctx);
}

#[host_function]
fn write_stdout(text: String) {
    write_flushed(&mut std::io::stdout().lock(), &text);
}

#[host_function]
fn write_stderr(text: String) {
    write_flushed(&mut std::io::stderr().lock(), &text);
}

fn write_flushed(output: &mut dyn Write, text: &str) {
    let _ = output.write_all(text.as_bytes());
    let _ = output.flush();
}

#[host_function]
fn create_decoder(
    ctx: Ctx<'_>,
    label: String,
    fatal: bool,
    ignore_bom: bool,
) -> rquickjs::Result<Class<'_, TextDecoderState>> {
    let encoding = Encoding::for_label_no_replacement(label.as_bytes())
        .ok_or_else(|| Exception::throw_range(&ctx, "Unsupported encoding"))?;
    let state = TextDecoderState {
        encoding,
        fatal,
        ignore_bom,
        decoder: new_decoder(encoding, ignore_bom),
    };
    Class::instance(ctx, state)
}

fn new_decoder(encoding: &'static Encoding, ignore_bom: bool) -> Decoder {
    if ignore_bom {
        encoding.new_decoder_without_bom_handling()
    } else {
        encoding.new_decoder_with_bom_removal()
    }
}

/// A `TextDecoder`'s encoding and stream state.
#[derive(Trace, JsLifetime)]
#[rquickjs::class]
pub(crate) struct TextDecoderState {
    #[qjs(skip_trace)]
    encoding: &'static Encoding,
    fatal: bool,
    ignore_bom: bool,
    #[qjs(skip_trace)]
    decoder: Decoder,
}

#[tokamak_macros::js_methods]
#[rquickjs::methods]
impl TextDecoderState {
    #[qjs(get)]
    pub fn encoding(&self) -> String {
        self.encoding.name().to_ascii_lowercase()
    }

    pub fn decode(&mut self, input: TypedArray<'_, u8>, stream: bool) -> rquickjs::Result<String> {
        let ctx = input.ctx();
        let bytes = input
            .as_bytes()
            .ok_or_else(|| Exception::throw_type(ctx, "Detached buffer"))?;
        let capacity = self
            .decoder
            .max_utf8_buffer_length(bytes.len())
            .ok_or_else(|| Exception::throw_range(ctx, "Input is too large"))?;
        let mut output = String::with_capacity(capacity);
        let malformed = if self.fatal {
            let (status, _) =
                self.decoder
                    .decode_to_string_without_replacement(bytes, &mut output, !stream);
            matches!(status, DecoderResult::Malformed(_, _))
        } else {
            let _ = self.decoder.decode_to_string(bytes, &mut output, !stream);
            false
        };
        let unicode = [
            encoding_rs::UTF_8,
            encoding_rs::UTF_16LE,
            encoding_rs::UTF_16BE,
        ]
        .contains(&self.encoding);
        // Workerd preserves Unicode stream state after a fatal error.
        if !stream || (malformed && !unicode) {
            self.decoder = new_decoder(self.encoding, self.ignore_bom);
        }
        if malformed {
            return Err(Exception::throw_type(ctx, "Invalid encoded data"));
        }
        Ok(output)
    }
}

#[host_function]
fn random_bytes(ctx: Ctx<'_>, length: usize) -> rquickjs::Result<TypedArray<'_, u8>> {
    if length > 65_536 {
        return Err(Exception::throw_range(
            &ctx,
            "Random data exceeds 65536 bytes",
        ));
    }
    let mut bytes = vec![0; length];
    getrandom::fill(&mut bytes)
        .map_err(|error| Exception::throw_internal(&ctx, &error.to_string()))?;
    TypedArray::new(ctx, bytes)
}

#[host_function]
fn detach_array_buffer(mut buffer: ArrayBuffer<'_>) {
    buffer.detach();
}

// The class name comes from the engine, not a user-controlled toStringTag.
#[allow(clippy::needless_pass_by_value)]
#[host_function]
fn class_name<'js>(
    ctx: Ctx<'js>,
    value: Value<'js>,
) -> rquickjs::Result<Option<rquickjs::String<'js>>> {
    if value.is_proxy() {
        return rquickjs::String::from_str(ctx, "Proxy").map(Some);
    }
    if !value.is_object() {
        return Ok(None);
    }
    // SAFETY: The value belongs to this context. GetClassName returns an owned
    // atom, released after converting it to a separately owned string value.
    let name = unsafe {
        let raw_ctx = ctx.as_raw().as_ptr();
        let class = qjs::JS_GetClassID(value.as_raw());
        let atom = qjs::JS_GetClassName(qjs::JS_GetRuntime(raw_ctx), class);
        let name = qjs::JS_AtomToString(raw_ctx, atom);
        qjs::JS_FreeAtom(raw_ctx, atom);
        Value::from_raw(ctx, name)
    };
    Ok(checked(name)?.into_string())
}

unsafe extern "C" {
    fn JS_GetAsyncContext(ctx: *mut qjs::JSContext) -> qjs::JSValue;
    fn JS_SetAsyncContext(ctx: *mut qjs::JSContext, value: qjs::JSValue);
}

/// The async context the engine carries across promise jobs: a value the
/// runtime's TypeScript creates, whose type it declares, and Rust only holds.
pub(crate) struct AsyncContextFrame<'js>(Value<'js>);

impl<'js> FromJs<'js> for AsyncContextFrame<'js> {
    fn from_js(_: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<Self> {
        Ok(Self(value))
    }
}

impl<'js> IntoJs<'js> for AsyncContextFrame<'js> {
    fn into_js(self, _: &Ctx<'js>) -> rquickjs::Result<Value<'js>> {
        Ok(self.0)
    }
}

impl crate::typescript_types::JsType for AsyncContextFrame<'_> {
    fn typescript(_: &mut crate::typescript_types::Types) -> String {
        "AsyncContextFrame".to_owned()
    }
}

#[host_function]
fn async_context_get(ctx: Ctx<'_>) -> Option<AsyncContextFrame<'_>> {
    // The engine returns an owned reference belonging to this context.
    let value = unsafe { JS_GetAsyncContext(ctx.as_raw().as_ptr()) };
    let value = unsafe { Value::from_raw(ctx, value) };
    (!value.is_undefined()).then_some(AsyncContextFrame(value))
}

#[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
#[host_function]
fn async_context_set<'js>(ctx: Ctx<'js>, frame: Option<AsyncContextFrame<'js>>) {
    let value = frame.map_or_else(|| Value::new_undefined(ctx.clone()), |frame| frame.0);
    // The engine retains its own reference; the argument remains borrowed.
    unsafe { JS_SetAsyncContext(ctx.as_raw().as_ptr(), value.as_raw()) };
}

#[derive(Default)]
struct TimerQueue {
    next: Cell<u64>,
    pending: RefCell<BTreeSet<(Instant, u64)>>,
    changed: Notify,
}

struct PendingTimer {
    queue: Rc<TimerQueue>,
    key: (Instant, u64),
}

impl Drop for PendingTimer {
    fn drop(&mut self) {
        self.queue.pending.borrow_mut().remove(&self.key);
        self.queue.changed.notify_waiters();
    }
}

/// The context's timers, in the order they are due.
#[derive(JsLifetime)]
struct Timers(Rc<TimerQueue>);

/// Runs `callback` after `milliseconds`, after timers due earlier.
#[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
#[host_function]
fn schedule_timer<'js>(
    ctx: Ctx<'js>,
    callback: JsFunction<'js, ()>,
    milliseconds: u64,
) -> rquickjs::Result<Class<'js, Cancellation>> {
    let queue = timer_queue(&ctx)?;
    let cancelled = schedule(&ctx, &queue, callback.into_inner(), milliseconds);
    Cancellation::instance(&ctx, cancelled)
}

/// The context's timer queue, created when it schedules its first timer.
fn timer_queue(ctx: &Ctx<'_>) -> rquickjs::Result<Rc<TimerQueue>> {
    if let Some(timers) = ctx.userdata::<Timers>() {
        return Ok(Rc::clone(&timers.0));
    }
    let queue = Rc::new(TimerQueue::default());
    ctx.store_userdata(Timers(Rc::clone(&queue)))
        .map_err(|_| Exception::throw_internal(ctx, "The timer queue could not be stored"))?;
    Ok(queue)
}

/// Runs `callback` after `milliseconds`, unless the token it returns is
/// cancelled first.
fn schedule<'js>(
    ctx: &Ctx<'js>,
    queue: &Rc<TimerQueue>,
    callback: Function<'js>,
    milliseconds: u64,
) -> CancellationToken {
    let cancelled = CancellationToken::new();
    let cancelling = cancelled.clone();
    let deadline = Instant::now() + Duration::from_millis(milliseconds);
    let sequence = queue.next.get();
    queue.next.set(sequence + 1);
    let pending = PendingTimer {
        queue: Rc::clone(queue),
        key: (deadline, sequence),
    };
    queue.pending.borrow_mut().insert(pending.key);
    ctx.spawn(async move {
        tokio::select! {
            biased;
            () = cancelled.cancelled() => {},
            () = async {
                tokio::time::sleep_until(deadline).await;
                // Tokio may wake simultaneous timers in any order. Only the
                // earliest live timer may run a JS callback and its microtasks.
                loop {
                    let changed = pending.queue.changed.notified();
                    if pending.queue.pending.borrow().first() == Some(&pending.key) { break; }
                    changed.await;
                }
            } => crate::js_interop::tasks::run_task(&callback, (), &cancelled),
        }
        drop(pending);
    });
    cancelling
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use rquickjs::{AsyncContext, AsyncRuntime, Context, Function, Runtime};

    #[test]
    fn reports_engine_class_without_user_getters() -> rquickjs::Result<()> {
        let runtime = rquickjs::Runtime::new()?;
        let context = rquickjs::Context::full(&runtime)?;
        context.with(|ctx| {
            ctx.globals().set("className", rquickjs::Function::new(ctx.clone(), super::class_name)?)?;
            let names: Vec<String> = ctx.eval("[{}, [], new Date(), /a/, new Error(), new Uint8Array(), new ArrayBuffer(0)].map(className)")?;
            assert_eq!(names, ["Object", "Array", "Date", "RegExp", "Error", "Uint8Array", "ArrayBuffer"]);
            Ok(())
        })
    }

    /// A runtime and a context whose `setContext` global is installed.
    fn context_with_setter() -> Result<(Runtime, Context), Box<dyn std::error::Error>> {
        let runtime = Runtime::new()?;
        let context = Context::full(&runtime)?;
        context.with(|ctx| install_setter(&ctx))?;
        Ok((runtime, context))
    }

    /// Install the `setContext` global the runtime bootstrap provides.
    fn install_setter(ctx: &rquickjs::Ctx<'_>) -> rquickjs::Result<()> {
        ctx.globals().set(
            "setContext",
            Function::new(ctx.clone(), super::async_context_set)?,
        )
    }

    #[test]
    fn releases_abandoned_continuation_contexts() -> Result<(), Box<dyn std::error::Error>> {
        let (runtime, context) = context_with_setter()?;
        context.with(|ctx| -> rquickjs::Result<()> {
            ctx.eval::<(), _>(
                r"
                globalThis.makeCycles = () => {
                    for (let index = 0; index < 1000; index++) {
                        const frame = {};
                        setContext(frame);
                        const pending = new Promise(() => {});
                        frame.pending = pending;
                        pending.then(() => frame);
                    }
                    setContext(undefined);
                };
            ",
            )?;
            Ok(())
        })?;
        runtime.run_gc();
        let baseline = runtime.memory_usage().obj_count;
        for _ in 0..5 {
            context.with(|ctx| ctx.eval::<(), _>("makeCycles()"))?;
            runtime.run_gc();
            assert!(runtime.memory_usage().obj_count <= baseline + 2);
        }
        Ok(())
    }

    #[test]
    fn releases_queued_contexts_when_runtime_is_dropped() -> Result<(), Box<dyn std::error::Error>>
    {
        for _ in 0..10 {
            let (_runtime, context) = context_with_setter()?;
            context.with(|ctx| -> rquickjs::Result<()> {
                ctx.eval::<(), _>("setContext({}); queueMicrotask(() => {}); setContext(undefined)")
            })?;
        }
        Ok(())
    }

    struct Capture(Arc<AtomicUsize>);

    impl Drop for Capture {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// What a 0 ms timer that is due when first polled, and the microtask
    /// `microtask` queued before it, push to `order`. `clear` cancels the timer.
    fn order_with_a_due_timer(microtask: &str) -> Result<String, Box<dyn std::error::Error>> {
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        // Another thread turns the time driver, so the timer is due when it is first polled.
        executor.spawn(async {
            loop {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        });
        let order = executor.block_on(due_timer_order(microtask))?;
        Ok(order)
    }

    async fn due_timer_order(microtask: &str) -> rquickjs::Result<String> {
        let runtime = AsyncRuntime::new()?;
        let context = AsyncContext::full(&runtime).await?;
        context
            .async_with(async |ctx| {
                ctx.eval::<(), _>("globalThis.order = []")?;
                let callback: Function = ctx.eval("() => order.push('timeout')")?;
                let queue = std::rc::Rc::new(super::TimerQueue::default());
                let cancelled = super::schedule(&ctx, &queue, callback, 0);
                let clear = Function::new(ctx.clone(), move || cancelled.cancel())?;
                ctx.globals().set("clear", clear)?;
                ctx.eval::<(), _>(format!("Promise.resolve().then(() => {{ {microtask} }})"))?;
                std::thread::sleep(Duration::from_millis(5));
                // The timer leaves the queue once it has run or been cleared.
                while !queue.pending.borrow().is_empty() {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                ctx.eval::<String, _>("order.join()")
            })
            .await
    }

    #[test]
    fn runs_waiting_microtasks_before_a_timer_that_is_due() -> Result<(), Box<dyn std::error::Error>>
    {
        assert_eq!(
            order_with_a_due_timer("order.push('microtask')")?,
            "microtask,timeout"
        );
        Ok(())
    }

    #[test]
    fn skips_a_due_timer_that_a_waiting_microtask_clears() -> Result<(), Box<dyn std::error::Error>>
    {
        assert_eq!(
            order_with_a_due_timer("clear(); order.push('microtask')")?,
            "microtask"
        );
        Ok(())
    }

    #[test]
    fn releases_callbacks_when_timers_are_cancelled_or_the_request_ends()
    -> Result<(), Box<dyn std::error::Error>> {
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        for cancel in [false, true] {
            let drops = Arc::new(AtomicUsize::new(0));
            executor.block_on(schedule_hour_timer(&drops, cancel))?;
            assert_eq!(drops.load(Ordering::Relaxed), 1);
        }
        Ok(())
    }

    /// Schedules an hour-long timer whose callback counts its drop in `drops`,
    /// and checks that only clearing it, when `cancel` is set, releases the
    /// callback before the runtime ends.
    async fn schedule_hour_timer(
        drops: &Arc<AtomicUsize>,
        cancel: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let runtime = AsyncRuntime::new()?;
        let context = AsyncContext::full(&runtime).await?;
        context
            .async_with(async |ctx| {
                let capture = Capture(Arc::clone(drops));
                let callback = Function::new(ctx.clone(), move || {
                    std::hint::black_box(&capture);
                })?;
                let queue = std::rc::Rc::new(super::TimerQueue::default());
                let cancelled = super::schedule(&ctx, &queue, callback, 3_600_000);
                if cancel {
                    cancelled.cancel();
                }
                Ok::<_, rquickjs::Error>(())
            })
            .await?;
        assert_eq!(drops.load(Ordering::Relaxed), 0);
        if cancel {
            runtime
                .execute_pending_job()
                .await
                .map_err(|_| "timer cancellation job failed")?;
            assert_eq!(drops.load(Ordering::Relaxed), 1);
        }
        Ok(())
    }
}
