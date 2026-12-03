//! The sandbox every kind of extension's scripts run in: QuickJS
//! (`rquickjs`) with no `eval`, no `Function` constructor, no `WeakRef`,
//! no `performance`, no network and no files. What a script may reach is
//! only what its host hands it.
//!
//! - [`session`]: one-shot sessions, a fresh runtime on a thread of its
//!   own per lookup, with the limits of [`Limits`] (metadata sources).
//! - [`PersistentEngine`]: one runtime kept for the life of an extension
//!   process, its package's modules loaded from memory ([`loader`]),
//!   handlers invoked and events delivered within a turn budget, and host
//!   calls answered asynchronously ([`proto`]).
//! - [`html`] and [`xml`]: read-only documents a script asks with
//!   selectors or paths; the documents stay on the host side.
//! - [`convert`]: values between the script and the host, as JSON, capped.
//!
//! Bytecode is compiled in memory from the text of the package the host
//! checked, and never read from disk.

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
use rquickjs::{Ctx, Exception, Object, Value};

pub use limits::Limits;
pub use persistent::{PersistentEngine, TurnClock, ACTIVATE_BUDGET, DEFAULT_TURN_BUDGET, MAX_TIMERS, MIN_TIMER_DELAY};
pub use session::{session, stuck, CallError, Calls, Limit, Script, SessionHost, Watch, GRACE, MAX_STUCK, MAX_STUCK_PER_EXTENSION};

/// What a context offers besides the base objects: no `eval` (nor the
/// `Function` constructor, which needs it), no `performance`, no `WeakRef`.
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

/// The text of the exception `e` left in `ctx`: its message and stack.
pub fn describe(ctx: &Ctx<'_>, e: rquickjs::Error) -> String {
    if !matches!(e, rquickjs::Error::Exception) {
        return e.to_string();
    }
    exception_text(&ctx.catch())
}

/// The text of a thrown value: `Name: message` and its stack, at most 2000
/// characters.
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
