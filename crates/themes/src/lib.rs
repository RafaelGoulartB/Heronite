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
pub mod translations;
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

// Built into this crate's own test program: a separate one would compile the
// library a second time and link again.
#[cfg(test)]
extern crate self as heronite_themes;
#[cfg(test)]
#[path = "../tests/showcase.rs"]
mod showcase;
