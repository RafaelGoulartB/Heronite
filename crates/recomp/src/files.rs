//! What the file names of a release tell: whether Heronite can install the file on a system.

use heronite_emulation::install::download::is_archive;

use crate::Os;

/// How a release's file is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The program itself: an AppImage, a Linux executable or a portable `.exe`.
    Program,
    Archive,
}

/// Formats that are not a program to keep in a folder: packages of a package manager, installers
/// and what comes beside a build.
const OTHER_ENDS: [&str; 24] = [
    ".flatpak",
    ".deb",
    ".rpm",
    ".run",
    ".pkg.tar.zst",
    ".msi",
    ".msix",
    ".msixbundle",
    ".dmg",
    ".pkg",
    ".apk",
    ".ipa",
    ".zsync",
    ".sha256",
    ".sha512",
    ".sig",
    ".asc",
    ".txt",
    ".json",
    ".pdb",
    ".debug",
    ".version",
    ".cer",
    ".py",
];

/// Words of a file that is not a build for a PC. A 32-bit one is: it runs on a 64-bit system.
const OTHER_BUILDS: [&str; 13] =
    ["arm64", "aarch64", "arm", "armv7", "armhf", "riscv64", "macos", "darwin", "android", "flatpak", "symbols", "debugsymbols", "src"];

/// Whether `name` can be a file in a folder of Heronite's: the catalogues' names are not trusted
/// to be one.
pub(crate) fn is_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && name != "."
        && name != ".."
        && !name.contains(|c: char| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// How the file `name` is installed on `os`; `None` when Heronite cannot.
pub(crate) fn kind(name: &str, os: Os) -> Option<Kind> {
    let lower = name.to_ascii_lowercase();
    if !is_file_name(name) || OTHER_ENDS.iter().any(|e| lower.ends_with(e)) {
        return None;
    }
    if lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| OTHER_BUILDS.contains(&word)) {
        return None;
    }
    if is_archive(name) {
        return Some(Kind::Archive);
    }
    match os {
        // An installer puts the program somewhere Heronite does not know and cannot update.
        Os::Windows => (lower.ends_with(".exe") && !lower.contains("setup") && !lower.contains("install")).then_some(Kind::Program),
        // A program without an extension; versions have dots too (`Recomp-0.1.6-linux-x86_64`).
        Os::Linux => {
            let end = lower.rsplit_once('.').map_or("", |(_, end)| end);
            let plain = lower.contains("linux") && !matches!(end, "exe" | "sh" | "gz" | "xz" | "z" | "bz2");
            (end == "appimage" || end == "x86_64" || plain).then_some(Kind::Program)
        }
    }
}

/// Whether `name` fits `pattern`, a name where `*` stands for anything, letter case aside.
pub(crate) fn fits(pattern: &str, name: &str) -> bool {
    let (pattern, name) = (pattern.to_lowercase(), name.to_lowercase());
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else { return false };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else { return rest.is_empty() };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_this_pc_are_told_from_the_others() {
        for (name, want) in [
            ("SoH-Dewey-Delta.appimage", Some(Kind::Program)),
            ("Zelda64Recompiled-v1.2.2-Linux-X64.zip", Some(Kind::Archive)),
            ("armored-core-recomp-0.2.18-linux-x64.tar.gz", Some(Kind::Archive)),
            ("WakfuRecomp-0.1.6-linux-x86_64", Some(Kind::Program)),
            ("Gemcraft-CS-Remastered-Linux", Some(Kind::Program)),
            ("AlbaRecomp-v22-linux-arm64.tar.gz", None),
            ("iortcw-1.51c-linux-x86.zip", Some(Kind::Archive)),
            ("Armored-Core-Portable-x86_64.AppImage", Some(Kind::Program)),
            ("UnleashedRecomp-Flatpak.zip", None),
            ("Firestaff-steamdeck-x86_64.pkg.tar.zst", None),
            ("power-dozer-v0.85-linux-x86_64.run", None),
            ("FreeSerf-0.5.0-Linux.tar.Z", None),
            ("../../evil-linux", None),
        ] {
            assert_eq!(kind(name, Os::Linux), want, "{name}");
        }
        for (name, want) in [
            ("SoH-Dewey-Delta-Win64.zip", Some(Kind::Archive)),
            ("Dusklight-v2.0.3-win32-x86_64.zip", Some(Kind::Archive)),
            ("opencross.exe", Some(Kind::Program)),
            ("ReStreet-2.1.5-Setup.exe", None),
            ("Burnout_Revenge_Installer-win-amd64.exe", None),
            ("game.msi", None),
            ("C:evil.exe", None),
        ] {
            assert_eq!(kind(name, Os::Windows), want, "{name}");
        }
    }

    #[test]
    fn a_pattern_stands_for_the_version() {
        assert!(fits("SoH-*-Win64.zip", "SoH-Dewey-Delta-Win64.zip"));
        assert!(fits("soh.exe", "SOH.exe"));
        assert!(fits("a*b*c", "a1b2b3c") && fits("*", ""));
        assert!(!fits("SoH-*-Win64.zip", "SoH-Dewey-Delta-Mac.zip"));
        assert!(!fits("a*b", "ab-c") && !fits("ab*b", "ab"));
    }
}
