//! Resolve common launch commands without executing them. Shared programs need the arguments
//! that select a game, even when the Collection has only one game using that program.

use std::path::{Path, PathBuf};

use crate::{Probe, SystemProbe};

pub(super) fn at(folder: Option<&str>, program: &str) -> Option<PathBuf> {
    let program = program.trim().trim_matches('"');
    if program.is_empty() {
        return None;
    }
    let path = PathBuf::from(program.replace('\\', "/"));
    if path.is_absolute() {
        return Some(path);
    }
    let folder = Path::new(folder?);
    folder.is_absolute().then(|| folder.join(path))
}

#[cfg(target_os = "linux")]
pub(super) fn snap_id(name: &str) -> Option<String> {
    // An app-specific subcommand or alias doesn't identify the whole snap.
    if name.is_empty()
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || matches!(name, "steam" | "heroic" | "lutris" | "bottles" | "prismlauncher" | "snapd")
    {
        return None;
    }
    Some(format!("snap:{name}"))
}

#[cfg(target_os = "linux")]
fn flatpak_id(name: &str) -> Option<String> {
    let id = name.split('/').next()?.to_lowercase();
    if id.matches('.').count() < 2
        || matches!(
            id.as_str(),
            "com.valvesoftware.steam"
                | "com.heroicgameslauncher.hgl"
                | "net.lutris.lutris"
                | "com.usebottles.bottles"
                | "io.itch.itch"
                | "io.github.faugus.faugus-launcher"
                | "org.prismlauncher.prismlauncher"
        )
    {
        return None;
    }
    Some(id)
}

#[cfg(target_os = "linux")]
pub(super) fn exported(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let parent = path.parent()?;
    if parent.ends_with("flatpak/exports/bin") {
        flatpak_id(name)
    } else if matches!(parent.to_str(), Some("/snap/bin" | "/var/lib/snapd/snap/bin")) {
        snap_id(name)
    } else {
        None
    }
}

pub(super) enum Run<'a> {
    File(PathBuf, &'a [String]),
    Package(String, &'a [String]),
}

pub(super) fn parse<'a>(dir: Option<&str>, mut words: &'a [String]) -> Option<Run<'a>> {
    #[cfg(target_os = "linux")]
    let prefix = words.iter().find_map(|w| {
        w.strip_prefix("WINEPREFIX=")
            .map(PathBuf::from)
            .or_else(|| w.strip_prefix("STEAM_COMPAT_DATA_PATH=").map(|p| Path::new(p).join("pfx")))
            .filter(|p| p.is_absolute())
    });
    while let Some((program, rest)) = words.split_first() {
        words = rest;
        // An assignment can itself end in a wrapper's name, e.g. WINEPREFIX=/games/wine.
        if program.split_once('=').is_some_and(|(var, _)| !var.is_empty() && var.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')) {
            continue;
        }
        let name = Path::new(program).file_name()?.to_str()?.to_ascii_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        #[cfg(target_os = "linux")]
        if let Some(id) = exported(Path::new(program)) {
            return Some(Run::Package(id, words));
        }
        match name {
            #[cfg(target_os = "linux")]
            "snap" if words.first()?.as_str() == "run" => return Some(Run::Package(snap_id(words.get(1)?)?, &words[2..])),
            #[cfg(target_os = "linux")]
            "flatpak-spawn" if words.first()?.as_str() == "--host" => words = &words[1..],
            "env" | "gamemoderun" | "prime-run" | "mangohud" | "umu-run" | "umu-run.py" => {
                while words.first().is_some_and(|w| matches!(w.as_str(), "--" | "--dlsym")) {
                    words = &words[1..];
                }
            }
            "gamescope" => words = &words[words.iter().position(|w| w == "--")? + 1..],
            "explorer" => {
                let shell = words.first()?.to_ascii_lowercase();
                let app = shell.strip_prefix(r"shell:appsfolder\")?;
                return crate::xbox::valid_aumid(app).then(|| Run::Package(app.to_string(), &[]));
            }
            #[cfg(target_os = "linux")]
            "flatpak" => {
                if words.first()? != "run" {
                    return None;
                }
                let pos = words.iter().enumerate().skip(1).find(|(_, w)| !w.starts_with('-'))?.0;
                let mut args = &words[pos + 1..];
                // The empty file-forwarding pair in a desktop entry is consumed by Flatpak.
                if words[..pos].iter().any(|w| w == "--file-forwarding") {
                    if let [rest @ .., open, close] = args {
                        if matches!(open.as_str(), "@@" | "@@u") && close == "@@" {
                            args = rest;
                        }
                    }
                }
                return Some(Run::Package(flatpak_id(&words[pos])?, args));
            }
            #[cfg(target_os = "linux")]
            "wine" | "wine64" | "proton" => {
                if name == "proton" {
                    if !matches!(words.first()?.as_str(), "run" | "waitforexitandrun" | "runinprefix") {
                        return None;
                    }
                    words = &words[1..];
                }
                if let [start, unix, rest @ ..] = words {
                    if matches!(start.to_ascii_lowercase().as_str(), "start" | "start.exe") && unix.eq_ignore_ascii_case("/unix") {
                        words = rest;
                    }
                }
                let (file, args) = words.split_first()?;
                if file.starts_with('-') {
                    return None;
                }
                let path = if file.as_bytes().get(1) == Some(&b':') {
                    let folder = prefix
                        .as_deref()
                        .map(heronite_data::clients::wine_prefix)
                        .unwrap_or_else(|| PathBuf::from(SystemProbe.home()).join(".wine"));
                    heronite_platform::winpath::to_unix(&folder, file)?
                } else {
                    at(dir, file)?
                };
                return Some(Run::File(path, args));
            }
            "bash" | "sh" | "dash" | "zsh" | "python" | "pythonw" | "python3" | "perl" | "ruby" | "lua" | "mono" | "java" | "javaw"
            | "node" | "pwsh" | "powershell" | "cscript" | "wscript" | "cmd" => {
                let pos =
                    words.iter().position(|w| !matches!(w.to_ascii_lowercase().as_str(), "-jar" | "--" | "-file" | "/d" | "/s" | "/c"))?;
                let file = &words[pos];
                if file.starts_with('-') || (name == "cmd" && !words[..pos].iter().any(|w| w.eq_ignore_ascii_case("/c"))) {
                    return None;
                }
                return Some(Run::File(at(dir, file)?, &words[pos + 1..]));
            }
            _ if program.starts_with('-') => return None,
            _ => {
                let file = if program.contains('/') || program.contains('\\') {
                    at(dir, program)?
                } else {
                    SystemProbe.which(program).map(PathBuf::from).or_else(|| at(dir, program))?
                };
                return Some(Run::File(file, words));
            }
        }
    }
    None
}

/// Known shared runtimes cannot identify a game without the name of the game or a ROM.
pub(super) fn shared(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let name = name.strip_prefix("snap:").unwrap_or(name);
    matches!(
        name.rsplit('.').next(),
        Some("scummvm" | "retroarch" | "dosbox" | "dosbox-x" | "dosbox-staging" | "mame" | "rpcs3" | "pcsx2" | "dolphin-emu")
    )
}

#[derive(Default)]
pub(super) struct Arguments {
    pub(super) words: Vec<String>,
    pub(super) paths: Vec<PathBuf>,
}

impl Arguments {
    pub(super) fn new(words: &[String], mut resolve: impl FnMut(&str) -> Option<PathBuf>) -> Self {
        let paths = words
            .iter()
            .filter_map(|arg| {
                let arg = ["--rom=", "--game=", "--exec="].iter().find_map(|p| arg.strip_prefix(p)).unwrap_or(arg);
                if arg.is_empty() || arg.starts_with('-') {
                    return None;
                }
                resolve(arg.trim_matches('"'))
            })
            .collect();
        Self { words: words.to_vec(), paths }
    }
}
