//! The sandbox every kind of extension's scripts run in: QuickJS
//! (`rquickjs`) with no `eval`, no `Function` constructor, no `WeakRef`,
//! no `performance`, no network and no files.

mod arrays;
pub mod convert;
pub mod html;
mod limits;
pub mod loader;
mod persistent;
pub mod proto;
mod session;
pub mod xml;

use rquickjs::context::intrinsic;
use rquickjs::{qjs, Ctx, Exception, Object, Value};

pub use limits::Limits;
pub use persistent::{PersistentEngine, TurnClock, ACTIVATE_BUDGET, DEFAULT_TURN_BUDGET, MAX_TIMERS, MIN_TIMER_DELAY};
pub use session::{session, stuck, CallError, Calls, Limit, Script, SessionHost, Watch, GRACE, MAX_STUCK, MAX_STUCK_PER_EXTENSION};

type Intrinsics = (
    intrinsic::Date,
    intrinsic::RegExpCompiler,
    intrinsic::RegExp,
    intrinsic::Json,
    intrinsic::MapSet,
    intrinsic::TypedArrays,
    intrinsic::Promise,
    intrinsic::Proxy,
);

/// Run at most one job so callers can check deadlines and promise state
/// between jobs. A script can keep `Ctx::drain_jobs` busy indefinitely.
fn run_one_job<'js>(ctx: &Ctx<'js>) -> Result<bool, Value<'js>> {
    let mut job_ctx = std::ptr::null_mut();
    // SAFETY: Context::with holds the runtime lock for the lifetime of
    // `ctx`. QuickJS writes the job's borrowed context to `job_ctx`.
    let status = unsafe { qjs::JS_ExecutePendingJob(qjs::JS_GetRuntime(ctx.as_raw().as_ptr()), &mut job_ctx) };
    if status < 0 {
        // An ordinary microtask exception belongs to that job. An
        // uncatchable error (e.g. out of memory) can leave an awaited
        // promise pending forever, so the host must end the call.
        let error = ctx.catch();
        if error.is_uncatchable_error() {
            return Err(error);
        }
    }
    Ok(status != 0)
}

/// The text of the exception `e` left in `ctx`: its message and stack.
pub fn describe(ctx: &Ctx<'_>, e: rquickjs::Error) -> String {
    if !matches!(e, rquickjs::Error::Exception) {
        return e.to_string();
    }
    exception_text(&ctx.catch())
}

pub(crate) fn exception_text(v: &Value<'_>) -> String {
    let text = |o: &Object<'_>, k: &str| o.get::<_, Option<rquickjs::Coerced<String>>>(k).ok().flatten().map(|s| s.0);
    let out = match v.as_object() {
        Some(o) => {
            let message = text(o, "message").unwrap_or_else(|| "error".to_owned());
            let name = text(o, "name").filter(|n| !n.is_empty());
            let stack = text(o, "stack").filter(|s| !s.trim().is_empty());
            let head = match name {
                Some(n) => format!("{n}: {message}"),
                None => message,
            };
            match stack {
                Some(s) => format!("{head}\n{}", s.trim_end()),
                None => head,
            }
        }
        None => v.get::<rquickjs::Coerced<String>>().map(|s| s.0).unwrap_or_else(|_| "error".to_owned()),
    };
    out.chars().take(2000).collect()
}

/// Throws a `TypeError` with `message`.
pub fn type_error(ctx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    Exception::throw_type(ctx, message)
}
