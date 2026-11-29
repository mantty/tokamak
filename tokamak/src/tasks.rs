//! Running JavaScript callbacks from Rust as tasks.

use rquickjs::function::IntoArgs;
use rquickjs::{Ctx, Function};
use tokio_util::sync::CancellationToken;

/// Runs `callback` with `args` as a task: first the microtasks waiting before
/// it, which rquickjs runs only after polling spawned futures such as this
/// task's, then, unless they cancelled it, the callback and the microtasks it
/// queues. Callbacks report their own errors; this clears any that escape.
pub(crate) fn run_task<'js>(
    callback: &Function<'js>,
    args: impl IntoArgs<'js>,
    cancelled: &CancellationToken,
) {
    let ctx = callback.ctx();
    drain_pending_jobs(ctx);
    if cancelled.is_cancelled() {
        return;
    }
    if callback.call::<_, ()>(args).is_err() {
        let _ = ctx.catch();
    }
    drain_pending_jobs(ctx);
}

/// Runs the microtasks waiting in `ctx`.
fn drain_pending_jobs(ctx: &Ctx<'_>) {
    while ctx.execute_pending_job() {}
}
