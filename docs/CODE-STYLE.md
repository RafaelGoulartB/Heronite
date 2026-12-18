# Code style (Rust)

Rules for structuring, commenting, and linting Rust code in Heronite. See [ARCHITECTURE.md](ARCHITECTURE.md) for the crate map and [UI-CONVENTIONS.md](UI-CONVENTIONS.md) for UI guidelines.

## Modules and file size

- Aim for up to ~500 lines of non-test code per file. Past ~600 lines, split along a natural seam. Keep a cohesive file (one parser, one lookup table) intact: never split just to hit a line count.
- Split by responsibility: state/data, rendering, actions/events, background work, debug hooks.
- Turn a large GPUI view `Foo` into a directory: `foo/mod.rs` holds the struct, `new`, and `impl Render`; sibling modules (`actions.rs`, `render_list.rs`, etc.) add `impl Foo` blocks. Siblings are child modules, so they already see private fields without widening visibility.
- Split `render` methods longer than ~120 lines into `render_*` helpers, one per visual area.
- Use the narrowest visibility that works: private, `pub(super)`, then `pub(crate)`. Inside `app`, `pub` means "used by another top-level module".
- When moving code, keep callers unchanged by re-exporting from the parent (`pub use`).
- Keep unit tests next to the code they test; move them when a function moves.

## Comments

Comments explain what the code cannot express on its own.

**Keep:**
- **Why:** constraints, trade-offs, and what breaks if something changes.
- **Format compatibility:** file layouts, key names, or behaviour inherited from Heroic/Electron formats (note that Heronite keeps its own data folder and never writes to Heroic's files).
- **Invariants and safety:** `// SAFETY:`, locking/borrowing rules, thread boundaries, and "no I/O in render".
- **Units, ranges, and sentinels** when the type does not make them obvious (`0..=100`, `None` = unknown).
- **`///` doc comments** on items used outside their module when the name and signature are not self-explanatory.

**Avoid:**
- Comments that restate the code (`// Save the file` above `save()`, `/// The id.` on `id`).
- Redundant section headers (`// Buttons`, `// History`): use `// ------` rulers only in long files that cannot be split.
- Change history ("was X", "moved from Y", "legacy name"). Git holds history.
- References to external mockups or briefs not in the repository.
- Commented-out code.

Write comments in concise, present-tense English. One line is usually enough.

## Cross-platform (Linux and Windows)

- Keep OS-specific code behind `heronite-platform` (`Feature::*`, platform modules) or explicit `cfg` gates.
- Code shared by both platforms is checked by both Linux and Windows CI jobs; both must build and pass tests cleanly.

## Environment switches

Read `HERONITE_*` variables inside `app` only through `crate::env::{flag, value, parse}`. Document each variable once, where it is read. A flag is considered on when set to anything other than `""` or `"0"`.

## Behaviour-preserving refactors

A refactor commit must not change behaviour: user-visible strings, written files, JSON keys/formats, and side-effect ordering stay identical. Keep refactors separate from feature or bug-fix commits.

## Lints

Run `cargo clippy --workspace --all-targets -- -D warnings`. It must report zero warnings.

The workspace allows `type_complexity` and `too_many_arguments` (for GPUI callbacks and render helpers). Do not add `#[allow(...)]` for other lints without a comment explaining why.
