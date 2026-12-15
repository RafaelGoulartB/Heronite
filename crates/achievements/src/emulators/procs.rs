//! Which emulators are running now: Toolhelp on Windows, `/proc` on Linux.

use super::Emulator;

/// One process: its `comm` and its command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proc {
    pub comm: String,
    pub args: Vec<String>,
}

fn prefixes(emulator: Emulator) -> &'static [&'static str] {
    match emulator {
        Emulator::RetroArch => &["retroarch"],
        Emulator::DuckStation => &["duckstation"],
        Emulator::Pcsx2 => &["pcsx2"],
        Emulator::Ppsspp => &["ppsspp"],
        Emulator::Dolphin => &["dolphin-emu"],
        Emulator::Flycast => &["flycast"],
    }
}

pub fn flatpak_id(emulator: Emulator) -> &'static str {
    match emulator {
        Emulator::RetroArch => "org.libretro.RetroArch",
        Emulator::DuckStation => "org.duckstation.DuckStation",
        Emulator::Pcsx2 => "net.pcsx2.PCSX2",
        Emulator::Ppsspp => "org.ppsspp.PPSSPP",
        Emulator::Dolphin => "org.DolphinEmu.dolphin-emu",
        Emulator::Flycast => "org.flycast.Flycast",
    }
}

fn file_name(arg: &str) -> &str {
    arg.rsplit(['/', '\\']).next().unwrap_or(arg)
}

/// Whether `process` is `emulator`: its `comm` or the file name of its
/// program starts with one of the binary names, or the Flatpak id is an
/// argument (`flatpak run <id>`).
pub fn matches(emulator: Emulator, process: &Proc) -> bool {
    let named = |name: &str| {
        let name = name.to_ascii_lowercase();
        prefixes(emulator).iter().any(|p| name.starts_with(p))
    };
    named(&process.comm)
        || process.args.first().is_some_and(|a| named(file_name(a)))
        || process.args.iter().any(|a| a == flatpak_id(emulator))
}

/// Every process under `proc_root` (`/proc`).
#[cfg(any(not(windows), test))]
pub fn list(proc_root: &std::path::Path) -> Vec<Proc> {
    let Ok(entries) = std::fs::read_dir(proc_root) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|e| {
            let dir = e.path();
            let comm = std::fs::read_to_string(dir.join("comm")).ok()?.trim().to_string();
            let cmdline = std::fs::read(dir.join("cmdline")).unwrap_or_default();
            let args = cmdline.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
            Some(Proc { comm, args })
        })
        .collect()
}

#[cfg(not(windows))]
fn running_from_proc() -> impl Fn(Emulator) -> bool {
    let procs = std::cell::OnceCell::new();
    move |emulator| procs.get_or_init(|| list(std::path::Path::new("/proc"))).iter().any(|p| matches(emulator, p))
}

pub fn running(retroarch_programs: &[std::path::PathBuf]) -> impl Fn(Emulator) -> bool {
    #[cfg(windows)]
    {
        let names: Vec<_> = retroarch_programs.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
        let procs = std::cell::OnceCell::new();
        move |emulator| {
            let processes = procs.get_or_init(|| {
                let entries = heronite_platform::process::snapshot();
                if entries.is_empty() {
                    log::warn!("could not inspect running emulators; leaving their configurations unchanged");
                }
                entries.into_iter().map(|p| Proc { comm: p.name, args: Vec::new() }).collect::<Vec<_>>()
            });
            windows_running(emulator, processes, &names)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = retroarch_programs;
        running_from_proc()
    }
}

#[cfg(windows)]
fn windows_running(emulator: Emulator, processes: &[Proc], retroarch_names: &[String]) -> bool {
    processes.is_empty()
        || processes.iter().any(|p| {
            matches(emulator, p)
                || (emulator == Emulator::RetroArch && retroarch_names.iter().any(|name| name.eq_ignore_ascii_case(&p.comm)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(comm: &str, args: &[&str]) -> Proc {
        Proc { comm: comm.into(), args: args.iter().map(|a| a.to_string()).collect() }
    }

    #[test]
    fn binaries_appimages_and_flatpak_ids_match_and_other_programs_do_not() {
        let flatpak = ["flatpak", "run", "org.libretro.RetroArch"];
        let cases: &[(Emulator, &str, &[&str], bool)] = &[
            (Emulator::Pcsx2, "pcsx2-qt", &[], true),
            (Emulator::Pcsx2, "AppRun.wrapped", &["/opt/pcsx2-v2.4.0-linux-appimage-x64-Qt.AppImage"], true),
            (Emulator::Ppsspp, "PPSSPPSDL", &[], true),
            (Emulator::DuckStation, "duckstation-qt", &["duckstation-qt", "game.chd"], true),
            (Emulator::Dolphin, "dolphin-emu", &[], true),
            (Emulator::Flycast, "flycast", &[], true),
            (Emulator::RetroArch, "retroarch", &[], true),
            (Emulator::RetroArch, "RETROARCH.EXE", &[], true),
            (Emulator::RetroArch, "", &[r"C:\Emulators\RetroArch\retroarch.exe"], true),
            (Emulator::RetroArch, "flatpak", &flatpak, true),
            (Emulator::Dolphin, "flatpak", &flatpak, false),
            (Emulator::Dolphin, "dolphin", &["/usr/bin/dolphin"], false),
            (Emulator::Pcsx2, "zsh", &["zsh", "-c", "echo pcsx2"], false),
            (Emulator::Flycast, "heronite", &["heronite"], false),
        ];
        for &(emulator, comm, args, expected) in cases {
            assert_eq!(matches(emulator, &proc(comm, args)), expected, "{emulator:?}: {comm} {args:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_guard_sees_a_real_renamed_process() {
        use std::process::{Child, Command, Stdio};
        struct Reap(Child);
        impl Drop for Reap {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("fixture-emulator.exe");
        std::fs::copy(std::env::var_os("ComSpec").expect("Windows command interpreter"), &program).unwrap();
        let mut command = Command::new(&program);
        command.args(["/d", "/c", "set /p value="]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        heronite_platform::process::new_helper_group(&mut command);
        let child = Reap(command.spawn().unwrap());
        let snapshot = heronite_platform::process::snapshot();
        let pid = child.0.id();
        assert!(
            snapshot.iter().any(|p| p.pid == pid && p.name.eq_ignore_ascii_case("fixture-emulator.exe")),
            "the snapshot lists the fixture"
        );
        let programs = vec![program];
        assert!(running(&programs)(Emulator::RetroArch));
    }
}
