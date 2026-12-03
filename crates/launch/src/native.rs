//! Executable kind detection and Linux/Windows choice (port of the pure
//! parts of `native-launch.ts`).

use heronite_data::models::{GameInfo, LocalGameMeta};

use crate::probe::Probe;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutableKind {
    Linux,
    Windows,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
}

const WINDOWS_EXTENSIONS: &[&str] = &[".exe", ".bat", ".cmd", ".com", ".msi", ".lnk"];
const LINUX_EXTENSIONS: &[&str] = &[".sh", ".appimage", ".x86_64", ".x86", ".run"];

/// Windows extension wins; then the file header (ELF or `#!` -> Linux,
/// `MZ` -> Windows); then Linux-looking extensions.
pub fn detect_executable_kind(path: &str, probe: &dyn Probe) -> ExecutableKind {
    if path.is_empty() {
        return ExecutableKind::Unknown;
    }
    let lower = path.to_lowercase();
    if WINDOWS_EXTENSIONS.iter().any(|e| lower.ends_with(e)) {
        return ExecutableKind::Windows;
    }
    if let Some(head) = probe.read_head(path, 4) {
        if head.len() >= 2 {
            if head.len() == 4 && head == b"\x7fELF" {
                return ExecutableKind::Linux;
            }
            if head[0] == 0x23 && head[1] == 0x21 {
                return ExecutableKind::Linux;
            }
            if head[0] == 0x4d && head[1] == 0x5a {
                return ExecutableKind::Windows;
            }
        }
    }
    if LINUX_EXTENSIONS.iter().any(|e| lower.ends_with(e)) {
        return ExecutableKind::Linux;
    }
    ExecutableKind::Unknown
}

/// The program a game's command starts: the first word that is not `env`
/// or a `NAME=value` assignment.
pub fn command_program(command: &str) -> Option<String> {
    let words = shlex::split(command).unwrap_or_else(|| command.split_whitespace().map(str::to_string).collect());
    words.into_iter().find(|w| w != "env" && !w.contains('='))
}

/// Checks a command before it is saved or run in `folder`: the folder exists
/// and so does the program it starts. A program with a `/` is a file (`./x`
/// inside the folder, or a full path); a bare name must be installed. Returns
/// the program's file when it is one (it may need the executable bit).
pub fn check_command(command: &str, folder: &str, probe: &dyn Probe) -> Result<Option<String>, String> {
    let folder = folder.trim().trim_end_matches('/');
    if folder.is_empty() || !probe.exists(folder) {
        return Err(heronite_i18n::tr!("Game folder not found: {folder}", folder));
    }
    let Some(program) = command_program(command) else {
        return Err(heronite_i18n::tr!("Type the command that starts the game").into());
    };
    if program.contains('/') {
        let path = if program.starts_with('/') { program.clone() } else { format!("{folder}/{}", program.trim_start_matches("./")) };
        if probe.exists(&path) {
            return Ok(Some(path));
        }
        // "./" + a full path: the user meant the full path.
        if let Some(full) = program.strip_prefix('.').filter(|rest| rest.starts_with('/') && probe.exists(rest)) {
            return Err(heronite_i18n::tr!(
                "{program} is not in the game folder. Did you mean {full}? (./ means \"inside the game folder\")",
                program,
                full
            ));
        }
        return Err(heronite_i18n::tr!("{program} is not in the game folder", program));
    }
    if probe.which(&program).is_some() {
        return Ok(None);
    }
    if probe.exists(&format!("{folder}/{program}")) {
        return Err(heronite_i18n::tr!("To run {program} from the game folder, write ./{program}", program));
    }
    Err(heronite_i18n::tr!("{program} was not found: it is not installed", program))
}

/// Local executables only: emulators, Steam URIs and packages launch their own way.
pub fn is_executable_game(game: &GameInfo, meta: Option<&LocalGameMeta>) -> bool {
    if game.runner != "sideload" {
        return false;
    }
    !matches!(
        meta.map(|m| m.launch_kind.as_str()),
        Some("emulator" | "steam-uri" | heronite_data::launchers::LAUNCH_KIND | heronite_data::xbox::LAUNCH_KIND)
    )
}

/// `runAs` from the Collection, else detection, else the stored platform.
pub fn effective_platform(game: &GameInfo, meta: Option<&LocalGameMeta>, executable: &str, probe: &dyn Probe) -> Platform {
    match meta.and_then(|m| m.run_as.as_deref()) {
        Some("linux") => return Platform::Linux,
        Some("windows") => return Platform::Windows,
        _ => {}
    }
    match detect_executable_kind(executable, probe) {
        ExecutableKind::Linux => Platform::Linux,
        ExecutableKind::Windows => Platform::Windows,
        ExecutableKind::Unknown => {
            if game.install.platform.as_deref().map(|p| p.eq_ignore_ascii_case("linux")).unwrap_or(false) {
                Platform::Linux
            } else {
                Platform::Windows
            }
        }
    }
}

/// What a `.lnk` shortcut starts. Windows cannot start a shortcut as a
/// program: Heronite starts what it names instead, which the session then
/// follows by its own name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    /// The program, its `%VARIABLES%` expanded.
    pub program: String,
    /// The arguments the shortcut gives it.
    pub args: Vec<String>,
    /// The folder it starts in ("Start in"), when it names one that is there.
    pub folder: Option<String>,
}

/// Whether `path` is a `.lnk` shortcut, by its name.
pub fn is_shortcut(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
}

/// The program the shortcut `path` starts. `None` off Windows, or when it
/// names no program that is there (a shortcut to a document or a folder, or
/// the "advertised" kind installers make): only the shell can open those.
pub fn read_shortcut(path: &str, probe: &dyn Probe) -> Option<Shortcut> {
    #[cfg(windows)]
    {
        let link = heronite_platform::shortcut::read(std::path::Path::new(path)).ok()?;
        let folder = link.working_dir.as_deref().map(|d| d.to_string_lossy().into_owned());
        shortcut_of(&link.target.to_string_lossy(), &link.arguments, folder.as_deref(), probe)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, probe);
        None
    }
}

/// [`read_shortcut`] once the file is read: its target, arguments and folder.
#[cfg_attr(not(windows), allow(dead_code))]
fn shortcut_of(target: &str, arguments: &str, folder: Option<&str>, probe: &dyn Probe) -> Option<Shortcut> {
    const PROGRAMS: [&str; 4] = ["exe", "com", "bat", "cmd"];
    let program = expand_vars(target.trim(), probe);
    let named = std::path::Path::new(&program).extension().is_some_and(|e| PROGRAMS.iter().any(|p| e.eq_ignore_ascii_case(p)));
    // An installer's "advertised" shortcut names the icon it keeps in
    // Windows Installer's folder, not its program.
    let installer = probe.env_var("SystemRoot").is_some_and(|root| {
        let root = format!("{}\\installer\\", root.trim_end_matches(['\\', '/']).to_lowercase());
        program.to_lowercase().replace('/', "\\").starts_with(&root)
    });
    if !named || installer || !probe.exists(&program) {
        return None;
    }
    let folder = folder.map(|d| expand_vars(d.trim(), probe)).filter(|d| !d.is_empty() && probe.exists(d));
    Some(Shortcut { program, args: crate::args::split_windows_args(arguments), folder })
}

/// `%NAME%` replaced by the variable's value, as Windows reads a shortcut's
/// paths (`ExpandEnvironmentStrings`): a name it does not know stays as it
/// is written, and its closing `%` may open the next name.
#[cfg_attr(not(windows), allow(dead_code))]
fn expand_vars(text: &str, probe: &dyn Probe) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else { break };
        let name = &after[..end];
        match probe.env_var(name).filter(|_| !name.is_empty()) {
            Some(value) => {
                out.push_str(&rest[..start]);
                out.push_str(&value);
            }
            None => {
                out.push_str(&rest[..start + 1 + end]);
                rest = &after[end..];
                continue;
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;

    #[test]
    fn a_shortcut_starts_the_program_it_names() {
        let probe = FakeProbe::new(r"C:\Users\u")
            .with_env("ProgramFiles", r"C:\Program Files")
            .with_path(r"C:\Program Files\Mods\mods.exe")
            .with_path(r"C:\Program Files\Mods");
        let s = shortcut_of(r"%ProgramFiles%\Mods\mods.exe", r#"-profile "My mods" C:\cfg"#, Some(r"%ProgramFiles%\Mods"), &probe).unwrap();
        assert_eq!(s.program, r"C:\Program Files\Mods\mods.exe");
        assert_eq!(s.args, ["-profile", "My mods", r"C:\cfg"]);
        assert_eq!(s.folder.as_deref(), Some(r"C:\Program Files\Mods"));
        // A folder that is not there is left out.
        assert_eq!(shortcut_of(r"%ProgramFiles%\Mods\mods.exe", "", Some(r"D:\gone"), &probe).unwrap().folder, None);
        // A document, a program that is not there, an installer's shortcut: the shell's.
        assert!(shortcut_of(r"C:\Docs\manual.pdf", "", None, &probe).is_none());
        assert!(shortcut_of(r"C:\Gone\game.exe", "", None, &probe).is_none());
        assert!(shortcut_of("", "", None, &probe).is_none());
        // An installer's advertised shortcut names its icon, not its program.
        let probe = probe.with_env("SystemRoot", r"C:\Windows").with_path(r"C:\Windows\Installer\{1A2B}\icon.exe");
        assert!(shortcut_of(r"%SystemRoot%\Installer\{1A2B}\icon.exe", "", None, &probe).is_none());
        assert!(is_shortcut(r"C:\Users\u\Desktop\Game.LNK") && !is_shortcut(r"C:\Games\game.exe"));
    }

    #[test]
    fn shortcut_paths_expand_the_variables_windows_knows() {
        let probe = FakeProbe::new("/h").with_env("A", "x").with_env("WINDIR", r"C:\Windows");
        assert_eq!(expand_vars(r"%WINDIR%\a %A%%A% 100% %UNKNOWN%\b %", &probe), r"C:\Windows\a xx 100% %UNKNOWN%\b %");
        assert_eq!(expand_vars("%A%-%NOPE%-%A%", &probe), "x-%NOPE%-x");
        // The `%` closing a name it does not know opens the next one.
        assert_eq!(expand_vars("%NOPE%A%", &probe), "%NOPEx");
        assert_eq!(expand_vars(r"50% %WINDIR%\x", &probe), r"50% C:\Windows\x");
        assert_eq!(expand_vars("plain", &probe), "plain");
    }

    #[test]
    fn detects_by_extension_then_header_then_extension() {
        let probe = FakeProbe::new("/h")
            .with_file("/g/elf", b"\x7fELF\x02\x01")
            .with_file("/g/script", b"#!/bin/sh\n")
            .with_file("/g/pe", b"MZ\x90\x00")
            .with_file("/g/blob", b"\x00\x01\x02\x03")
            .with_file("/g/Game.AppImage", b"\x00\x00\x00\x00");
        assert_eq!(detect_executable_kind("/g/elf", &probe), ExecutableKind::Linux);
        assert_eq!(detect_executable_kind("/g/script", &probe), ExecutableKind::Linux);
        assert_eq!(detect_executable_kind("/g/pe", &probe), ExecutableKind::Windows);
        assert_eq!(detect_executable_kind("/g/blob", &probe), ExecutableKind::Unknown);
        assert_eq!(detect_executable_kind("/g/Game.AppImage", &probe), ExecutableKind::Linux);
        // A Windows extension wins even over an ELF header.
        let probe2 = FakeProbe::new("/h").with_file("/g/x.exe", b"\x7fELF");
        assert_eq!(detect_executable_kind("/g/x.exe", &probe2), ExecutableKind::Windows);
        assert_eq!(detect_executable_kind("", &probe), ExecutableKind::Unknown);
    }

    #[test]
    fn run_as_overrides_detection() {
        let probe = FakeProbe::new("/h").with_file("/g/elf", b"\x7fELF");
        let mut game = GameInfo { runner: "sideload".into(), app_name: "a".into(), ..Default::default() };
        let mut meta = LocalGameMeta { app_name: "a".into(), ..Default::default() };
        assert_eq!(effective_platform(&game, Some(&meta), "/g/elf", &probe), Platform::Linux);
        meta.run_as = Some("windows".into());
        assert_eq!(effective_platform(&game, Some(&meta), "/g/elf", &probe), Platform::Windows);
        meta.run_as = Some("auto".into());
        game.install.platform = Some("linux".into());
        assert_eq!(effective_platform(&game, Some(&meta), "/unknown", &probe), Platform::Linux);
        game.install.platform = Some("Windows".into());
        assert_eq!(effective_platform(&game, None, "/unknown", &probe), Platform::Windows);
    }

    #[test]
    fn commands_are_checked_against_the_folder() {
        use crate::probe::FakeProbe;
        let probe = FakeProbe::new("/h")
            .with_file("/g/gow3", b"")
            .with_file("/g/gow3/game.AppImage", b"\x7fELF")
            .with_bin("python3", "/usr/bin/python3");
        assert_eq!(check_command("./game.AppImage --play", "/g/gow3", &probe), Ok(Some("/g/gow3/game.AppImage".into())));
        assert_eq!(check_command("env A=1 /g/gow3/game.AppImage", "/g/gow3/", &probe), Ok(Some("/g/gow3/game.AppImage".into())));
        assert_eq!(check_command("python3 run.py", "/g/gow3", &probe), Ok(None));
        let err = check_command("./g/gow3/game.AppImage --play", "/g/gow3", &probe).unwrap_err();
        assert!(err.contains("Did you mean /g/gow3/game.AppImage"), "{err}");
        assert!(check_command("./missing", "/g/gow3", &probe).unwrap_err().contains("not in the game folder"));
        assert!(check_command("game.AppImage", "/g/gow3", &probe).unwrap_err().contains("./game.AppImage"));
        assert!(check_command("nope --x", "/g/gow3", &probe).unwrap_err().contains("not installed"));
        assert!(check_command("./game.AppImage", "/g/none", &probe).unwrap_err().contains("Game folder not found"));
        assert!(check_command("  ", "/g/gow3", &probe).is_err());
    }
}
