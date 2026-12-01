//! Desktop themes, with no interface code: a theme is a folder (shared as a
//! `.heronite-theme` zip of it) with a manifest (`theme.toml`), layouts
//! (`layouts/*.xml`), icons, pictures and fonts. Nothing in a theme runs: a
//! layout only arranges widgets the app draws.
//!
//! - [`manifest`]: `theme.toml`, read strictly.
//! - [`tokens`]: colours and the stable public tokens a theme may set.
//! - [`layout`]: the layouts' tree, its values and `<when>` conditions.
//! - [`validate`]: pictures, fonts, icons and contrast, checked.
//! - [`package`]: reading a folder or a zip safely, packing, a starter theme.
//! - [`resolve`]: a theme as drawn, for the variant and options picked.
//! - [`store`]: what is installed under the data folder, and the guard
//!   against a theme that crashes the app.
//! - [`index`] and [`lists`]: lists of themes, kept offline, their updates
//!   and installing an entry.
//! - [`repo`]: a theme taken from a Git repository's address.
//! - [`console`]: console mode's themes as packages, installed and listed.

pub mod console;
pub mod error;
pub mod index;
pub mod layout;
pub mod lists;
pub mod manifest;
pub mod package;
pub mod repo;
pub mod resolve;
pub mod store;
pub mod tokens;
pub mod validate;

pub use error::ThemeError;
pub use index::{ThemeIndex, ThemeIndexEntry};
pub use layout::{inject_ext_widgets, resolve_ext_templates, ExtThemeData, ExtWidgetPlacement, LayoutNode, LayoutTarget, LayoutTree};
pub use lists::{PreparedTheme, ThemeListCopy, ThemeLists, HERONITE_THEMES_LIST};
pub use manifest::{BaseScheme, ThemeExtensionsConfig, ThemeGridConfig, ThemeManifest, API_VERSION};
pub use package::ThemePackage;
pub use resolve::{resolve, ResolvedScheme, ResolvedTheme};
pub use store::{InstallOutcome, InstalledTheme, ThemeInfo, ThemeInstallRecord};
pub use tokens::{Rgba8, TokenId};
