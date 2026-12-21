//! Where each emulator of the catalog can be installed from. Data only: what this computer can
//! use of it (which package manager it has, what is recommended) is decided elsewhere.

/// One emulator's sources. `None`: not there, so not offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sources {
    /// Its id in the catalog (`crate::catalog`).
    pub id: &'static str,
    /// Flathub application id. May differ from the catalog's, which is the one looked for on
    /// this computer: an app that moved keeps its old id there.
    pub flatpak: Option<&'static str>,
    /// Arch's official repositories (`core`, `extra`, `multilib`).
    pub pacman: Option<&'static str>,
    /// AUR package, a `-bin` one where there is one: nothing to compile.
    pub aur: Option<&'static str>,
    /// Debian's and Ubuntu's own repositories (`main`, `universe`).
    pub apt: Option<&'static str>,
    /// Fedora's own repositories (not RPM Fusion, not a COPR).
    pub dnf: Option<&'static str>,
    /// openSUSE Tumbleweed's own repository.
    pub zypper: Option<&'static str>,
    /// winget package identifier (`PCSX2Team.PCSX2`).
    pub winget: Option<&'static str>,
    pub scoop: Option<Scoop>,
    /// The project's own Linux x86_64 build.
    pub linux: Option<Download>,
    /// The project's own Windows x64 build.
    pub windows: Option<Download>,
}

/// A Scoop app and the bucket it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scoop {
    /// `extras`, `games` or `main`.
    pub bucket: &'static str,
    pub app: &'static str,
}

/// A build the project publishes in its GitHub releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Download {
    /// `owner/repository` on GitHub.
    pub repo: &'static str,
    pub channel: Channel,
    pub asset: Asset,
    pub package: Package,
}

/// Which release of the repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// The newest release that is not a pre-release (`/releases/latest`).
    Latest,
    /// The newest release, pre-releases too: for projects that publish nothing else.
    Newest,
    /// A tag whose release is replaced in place (`continuous`).
    Tag(&'static str),
}

/// Which file of the release: its name ends with `suffix`, has every word of `all` and none of
/// `none`, letter case aside. It must match one file only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asset {
    pub suffix: &'static str,
    pub all: &'static [&'static str],
    pub none: &'static [&'static str],
}

impl Asset {
    pub fn matches(&self, file_name: &str) -> bool {
        let name = file_name.to_ascii_lowercase();
        let has = |word: &&str| name.contains(&word.to_ascii_lowercase());
        name.ends_with(&self.suffix.to_ascii_lowercase()) && self.all.iter().all(has) && !self.none.iter().any(has)
    }
}

/// What the file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Package {
    /// The program itself: an AppImage, a single executable.
    File,
    /// An archive (zip, 7z, tar.gz, tar.xz: by the file's name) to unpack. `exe` names the
    /// program inside it, wherever it is: a file name, or `*` and how the name ends
    /// (`*.AppImage`), letter case aside.
    Archive { exe: &'static str },
}

impl Download {
    /// The program it brings is an AppImage.
    pub fn is_appimage(&self) -> bool {
        let ends = |name: &str| name.to_ascii_lowercase().ends_with(".appimage");
        match self.package {
            Package::File => ends(self.asset.suffix),
            Package::Archive { exe } => ends(exe),
        }
    }
}

const fn none(id: &'static str) -> Sources {
    Sources {
        id,
        flatpak: None,
        pacman: None,
        aur: None,
        apt: None,
        dnf: None,
        zypper: None,
        winget: None,
        scoop: None,
        linux: None,
        windows: None,
    }
}

static TABLE: &[Sources] = &[Sources {
    flatpak: Some("net.pcsx2.PCSX2"),
    linux: Some(Download {
        repo: "PCSX2/pcsx2",
        channel: Channel::Latest,
        asset: Asset { suffix: ".AppImage", all: &["linux", "x64"], none: &[] },
        package: Package::File,
    }),
    ..none("pcsx2")
}];

/// The sources of the catalog emulator `id`.
pub fn sources(id: &str) -> Option<&'static Sources> {
    TABLE.iter().find(|s| s.id == id)
}

/// Every emulator that has sources.
pub fn all() -> &'static [Sources] {
    TABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_rules_pick_one_file_by_name() {
        let rule = Asset { suffix: ".AppImage", all: &["linux", "x64"], none: &["debug"] };
        assert!(rule.matches("pcsx2-v2.4.0-linux-appimage-x64-Qt.AppImage"));
        assert!(!rule.matches("pcsx2-v2.4.0-linux-appimage-x64-Qt.AppImage.zsync"));
        assert!(!rule.matches("pcsx2-v2.4.0-windows-x64-Qt.7z"));
        assert!(!rule.matches("pcsx2-v2.4.0-linux-x64-debug.AppImage"));
    }

    #[test]
    fn every_entry_is_a_catalog_emulator() {
        for s in all() {
            assert!(crate::catalog::emulator_definition(s.id).is_some(), "{} is not in the catalog", s.id);
            assert_eq!(all().iter().filter(|o| o.id == s.id).count(), 1, "{} twice", s.id);
        }
    }
}
