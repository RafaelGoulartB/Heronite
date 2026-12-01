//! What one call of a script may use. Going over any of them ends the call
//! (the source answers "not found" for that game, or "unreachable" when the
//! network failed) and counts as a failure of the extension.

pub use heronite_ext_runtime::Limits;
