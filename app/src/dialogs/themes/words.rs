//! How the theme screens word things: every error of the themes engine and
//! of the lists as a sentence (the engine's text stays as a detail for the
//! theme's author), where a theme came from and what that guarantees, and
//! what a theme changes.
//!
//! The trust words say only what the code checks: an entry of a list is
//! installed when its package is the one the list names (SHA-256); nobody
//! reviews a file the user picks. Nothing in a theme runs: a layout only
//! arranges what the app draws.

use heronite_i18n::tr;
use heronite_themes::index::IndexError;
use heronite_themes::lists::{host_of, is_local, ListError, Origin};
use heronite_themes::repo::{RepoAddress, RepoError};
use heronite_themes::{BaseScheme, LayoutTarget, ThemeError, HERONITE_THEMES_LIST};

/// What went wrong with a theme package, in a sentence.
pub fn error(e: &ThemeError) -> String {
    match e {
        ThemeError::NotAPackage(_) => tr!("This is not a theme. Choose its .heronite-theme file, or the theme.toml in its folder.").into(),
        ThemeError::TooLarge(_) => tr!("The theme is larger than a theme may be.").into(),
        ThemeError::UnexpectedFile(_) => tr!("The package holds a file a theme may not have, so it was refused.").into(),
        ThemeError::UnsafePath(_) => tr!("A file of the package points outside of it, so the package was refused.").into(),
        ThemeError::MissingFile(_) => tr!("A file the theme names is not in the package.").into(),
        ThemeError::Manifest(_) => tr!("Its theme.toml has a mistake, so it cannot be used.").into(),
        ThemeError::Layout(_) => tr!("One of its layouts has a mistake, so it cannot be used.").into(),
        ThemeError::Asset(_) => tr!("One of its pictures, fonts or icons cannot be used.").into(),
        ThemeError::NewerApi(_) => tr!("It was made for a newer Heronite. Update Heronite to use it.").into(),
        ThemeError::NeedsConfirmation { .. } => tr!("This version or a newer one is installed already.").into(),
        ThemeError::NotInstalled(_) => tr!("This theme is not installed any more.").into(),
        ThemeError::Io(_) => tr!("It could not be saved in the data folder.").into(),
        ThemeError::Download(_) => tr!("The theme could not be downloaded. Check your connection and try again.").into(),
        ThemeError::Checksum(_) => tr!("The theme's files are not the ones the list names, so nothing was installed.").into(),
        ThemeError::NotAsListed(_) => tr!("It is not what the list says it is, so nothing was installed.").into(),
        ThemeError::Changed => tr!("The package changed after it was shown, so nothing was installed. Open it again.").into(),
    }
}

/// The engine's own words, for the details under [`error`] (English, for
/// the theme's author).
pub fn detail(e: &ThemeError) -> Option<String> {
    match e {
        ThemeError::NewerApi(_) | ThemeError::NotInstalled(_) | ThemeError::NeedsConfirmation { .. } => None,
        other => Some(other.to_string()),
    }
}

/// Why a list of themes could not be read or added, in a sentence.
pub fn list_error(e: &ListError) -> String {
    match e {
        ListError::NotHttps => tr!("Only https addresses can be added.").into(),
        ListError::Unreachable(_) => tr!("Could not reach the list. Check your connection.").into(),
        ListError::Status(404) => tr!("There is no list at this address.").into(),
        ListError::Status(status) => tr!("The list's server answered with an error ({status}).", status),
        ListError::TooLarge => tr!("The list is larger than a list may be (1 MB).").into(),
        ListError::Invalid(IndexError::NewerFormat(_)) => tr!("This list was made for a newer Heronite.").into(),
        ListError::Invalid(IndexError::NotJson(_)) => tr!("This address does not hold a list of themes.").into(),
        ListError::Invalid(IndexError::WrongType(_)) => tr!("This list is not a list of themes.").into(),
        ListError::Invalid(IndexError::Invalid(_)) => tr!("The list has mistakes, so it is not used.").into(),
        ListError::AlreadyAdded => tr!("This list is in use already.").into(),
        ListError::TooMany => tr!("No more lists can be added. Remove one first.").into(),
        ListError::Io(_) => tr!("The list could not be saved.").into(),
        ListError::NoFile(_) => tr!("The list's file could not be opened.").into(),
    }
}

/// The technical words of a list's error worth showing (a list's mistake).
pub fn list_detail(e: &ListError) -> Option<String> {
    match e {
        ListError::Invalid(IndexError::Invalid(m)) | ListError::NoFile(m) => Some(m.clone()),
        _ => None,
    }
}

/// The origin of a list's entry: the Heronite list only at its address.
pub fn list_origin(url: &str, builtin: bool) -> Origin {
    if is_local(url) {
        Origin::Local(url.to_owned())
    } else if builtin && url == HERONITE_THEMES_LIST {
        Origin::Heronite
    } else {
        Origin::List(url.to_owned())
    }
}

/// Why a theme could not be taken from a repository, in a sentence.
pub fn repo_error(e: &RepoError) -> String {
    match e {
        RepoError::NotAnAddress => {
            tr!("This is not the address of a repository. Paste the address of its page, like https://github.com/someone/theme.").into()
        }
        RepoError::Unreachable(_) => tr!("Could not reach the repository. Check your connection.").into(),
        RepoError::NotFound => tr!("There is no public repository at this address.").into(),
        RepoError::Status(status) => tr!("The repository's server answered with an error ({status}).", status),
        RepoError::TooLarge => tr!("The repository is larger than 32 MB. Ask its author for the theme's file instead.").into(),
        RepoError::NotAnArchive(_) => tr!("The server did not send the repository's files.").into(),
        RepoError::NoTheme(Some(folder)) => tr!("There is no theme.toml in the folder {folder}.", folder = folder.clone()),
        RepoError::NoTheme(None) => tr!("There is no theme in this repository (no theme.toml).").into(),
        RepoError::SeveralThemes(folders) => tr!(
            "This repository holds several themes ({folders}). Paste the address of the folder of the one you want.",
            folders = folders.join(", ")
        ),
        RepoError::Theme(e) => error(e),
        RepoError::Io(_) => tr!("It could not be saved in the data folder.").into(),
    }
}

/// The engine's words under [`repo_error`], for the theme's author.
pub fn repo_detail(e: &RepoError) -> Option<String> {
    match e {
        RepoError::Theme(e) => detail(e),
        RepoError::Unreachable(m) | RepoError::NotAnArchive(m) | RepoError::Io(m) => Some(m.clone()),
        _ => None,
    }
}

/// Where an installed theme came from, when it was taken from a
/// repository: `from` is the page its record keeps.
pub fn repo_origin(from: &str) -> Option<String> {
    if !from.starts_with("https://") {
        return None;
    }
    RepoAddress::parse(from).ok().map(|a| tr!("From {host}", host = a.display()))
}

/// Where a theme comes from, in a few words. `checkout`: a list on this
/// computer that is this repository's own.
pub fn origin(o: &Origin, checkout: bool) -> String {
    match o {
        Origin::Heronite => tr!("From the Heronite list").into(),
        Origin::List(url) => tr!("From {host}", host = host_of(url)),
        Origin::GoneList(url) => tr!("From {host}, a list you removed", host = host_of(url)),
        Origin::File => tr!("Installed from a file").into(),
        Origin::Local(_) if checkout => tr!("From this copy of the repository").into(),
        Origin::Local(_) => tr!("From a list on this computer").into(),
    }
}

/// What that origin guarantees.
pub fn guarantee(o: &Origin) -> String {
    match o {
        Origin::Heronite => tr!("Its package is checked against the Heronite list (SHA-256) before anything is installed.").into(),
        Origin::List(_) | Origin::GoneList(_) => {
            tr!("Its package is checked against this list (SHA-256), but Heronite does not know who keeps the list.").into()
        }
        Origin::File => tr!("Nobody checked this file. A theme only changes how Heronite looks: nothing in it runs.").into(),
        Origin::Local(_) => tr!("Its files are read from the folder of this list and checked against it (SHA-256).").into(),
    }
}

/// Whether the origin deserves the caution colour.
pub fn cautious(o: &Origin) -> bool {
    !matches!(o, Origin::Heronite | Origin::Local(_))
}

/// What a list is called: "The Heronite list", its host, or a list on this
/// computer.
pub fn list_name(url: &str, builtin: bool, checkout: bool) -> String {
    match list_origin(url, builtin) {
        Origin::Local(_) if checkout => tr!("This copy of the repository").into(),
        Origin::Local(_) => tr!("A list on this computer").into(),
        Origin::Heronite => tr!("The Heronite list").into(),
        _ => host_of(url),
    }
}

/// A scheme's name.
pub fn scheme(s: BaseScheme) -> &'static str {
    match s {
        BaseScheme::Dark => tr!("Dark"),
        BaseScheme::Light => tr!("Light"),
    }
}

/// A part of the app a layout replaces.
pub fn layout(t: LayoutTarget) -> &'static str {
    match t {
        LayoutTarget::Shell => tr!("Window layout"),
        LayoutTarget::Focus => tr!("Focus view"),
        LayoutTarget::Card => tr!("Game cards"),
        LayoutTarget::Drawer => tr!("Game details"),
    }
}
