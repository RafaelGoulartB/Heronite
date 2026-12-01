//! The sandbox: an extension's `source.js` in a one-shot session of
//! [`heronite_ext_runtime`] (QuickJS with no `eval`, no module loader and
//! nothing of the host but the `ctx` argument).
//!
//! Lifecycle: the script is compiled once, when the extension is loaded, to
//! QuickJS bytecode ([`Script`], shared by every call). Each lookup then
//! runs in a runtime of its own on a thread of its own ([`session`]), with
//! the memory, stack and time limits of [`crate::Limits`]; a call left
//! running past its time is left behind ([`Limit::Stuck`]), at most
//! [`MAX_STUCK_PER_EXTENSION`] of one extension and [`MAX_STUCK`] in all
//! (see [`heronite_ext_runtime::session`]). What `ctx` offers, and how an
//! error of the engine reads for a metadata source, is this module's own
//! ([`HostEnv`]).

mod host;
mod request;

pub use heronite_ext_runtime::{stuck, CallError, Calls, Limit, GRACE, MAX_STUCK, MAX_STUCK_PER_EXTENSION};
pub use host::HostEnv;

use host::Host;

use crate::ExtensionError;

/// A compiled `source.js`.
#[derive(Clone)]
pub struct Script(heronite_ext_runtime::Script);

impl Script {
    /// Compiles `source` (an ES module) and loads it once in the sandbox to
    /// see what it exports; `find` and `fetch` are required.
    pub fn compile(source: &str, env: &HostEnv) -> Result<Self, ExtensionError> {
        let fail = |m: String| ExtensionError::Script(m);
        let mut script = Self(heronite_ext_runtime::Script::compile("source.js", source).map_err(fail)?);
        let exports = session(&script, env, |calls| calls.exports()).map_err(|e| fail(e.to_string()))?;
        for required in ["find", "fetch"] {
            if !exports.iter().any(|e| e == required) {
                return Err(fail(format!("source.js does not export a function {required}")));
            }
        }
        script.0 = script.0.with_exports(exports);
        Ok(script)
    }

    pub fn exports(&self, name: &str) -> bool {
        self.0.exports(name)
    }
}

/// Runs `f` with the exported functions of `script`, in a fresh runtime on
/// a thread of its own, its `ctx` the one of `env`. Blocking, but never
/// longer than each call's time limit and [`GRACE`]: past that the thread
/// is left behind and this returns [`Limit::Stuck`].
pub fn session<T: Send + 'static>(
    script: &Script,
    env: &HostEnv,
    f: impl FnOnce(&mut dyn Calls) -> T + Send + 'static,
) -> Result<T, CallError> {
    let host_env = env.clone();
    heronite_ext_runtime::session(&script.0, &env.id, &env.limits, move |watch| Host::new(host_env, watch), f)
}
