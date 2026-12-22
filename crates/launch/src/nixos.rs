//! Programs built for other distributions, on NixOS: it has neither their loader
//! (`/lib64/ld-linux-x86-64.so.2`), nor `/bin/bash`, nor their libraries in the usual places. The
//! Nix package brings a program that starts another one where they all are (`nativeRun` in
//! packaging/nix/package.nix), used for those programs alone: what Nix built, and everything on
//! any other system, starts as it is.

use crate::plan::Command;
use crate::probe::Probe;
use crate::settings::GameSettings;
use crate::store_tools::{elf_interpreter, missing_interpreter};

pub(crate) const MARKER: &str = "/etc/NIXOS";
/// The package's program. Empty, here or in the game's own environment variables: nothing goes
/// through it.
const RUN_VAR: &str = "HERONITE_NATIVE_RUN";
const HEAD: usize = 64 * 1024;
/// Programs that get more rights than the user's: bubblewrap, which the runner is made with,
/// keeps every program from it.
const NEED_RIGHTS: [&str; 5] = ["sudo", "doas", "pkexec", "gamescope", "/run/wrappers"];

/// What a script that starts by itself is taken for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    /// The user's own, for this system.
    Own,
    /// A game's: it starts the prebuilt program, unless it needs more rights.
    Game,
    /// Proton's.
    Proton,
}

/// What `program` starts through, when it cannot start as it is.
pub fn runner(probe: &dyn Probe, settings: Option<&GameSettings>, program: &str) -> Option<String> {
    runner_for(probe, settings, program, Script::Own)
}

/// [`runner`] for a game or an emulator, which may be a script that starts by itself.
pub fn game_runner(probe: &dyn Probe, settings: &GameSettings, program: &str) -> Option<String> {
    runner_for(probe, Some(settings), program, Script::Game)
}

/// [`runner`] for a Wine or Proton (or its `wineserver`) not run through umu, which brings an
/// environment of its own.
pub fn wine_runner(probe: &dyn Probe, settings: &GameSettings, program: &str) -> Option<String> {
    runner_for(probe, Some(settings), program, Script::Proton)
}

/// `cmd` through [`runner`].
pub fn wrap(probe: &dyn Probe, settings: Option<&GameSettings>, cmd: Command) -> Command {
    let runner = runner(probe, settings, &cmd.program);
    cmd.through(runner)
}

fn runner_for(probe: &dyn Probe, settings: Option<&GameSettings>, program: &str, script: Script) -> Option<String> {
    if !probe.exists(MARKER) {
        return None;
    }
    let own = settings.and_then(|s| s.env_options.iter().rev().find(|(k, _)| k == RUN_VAR)).map(|(_, v)| v.clone());
    let run = own.or_else(|| probe.env_var(RUN_VAR)).filter(|p| !p.is_empty() && probe.exists(p))?;
    let real = probe.real_path(program);
    if ["/nix/store/", "/run/wrappers/"].iter().any(|dir| real.starts_with(dir)) {
        return None;
    }
    let head = probe.read_head(program, HEAD)?;
    if head.starts_with(b"#!") {
        let own = script == Script::Own || (script == Script::Game && needs_rights(&head));
        let starts_a_prebuilt = || !own && !nix_ld_runs_games(probe);
        return (missing_interpreter(&head, probe).is_some() || starts_a_prebuilt()).then_some(run);
    }
    if !head.starts_with(b"\x7fELF") {
        return None;
    }
    if let Some(kind) = appimage_type(&head) {
        if nix_ld_runs_games(probe) || probe.exists(&format!("/proc/sys/fs/binfmt_misc/appimage_type_{kind}")) {
            return None;
        }
        return Some(probe.which("appimage-run").unwrap_or(run));
    }
    let loader = elf_interpreter(&head)?;
    let runs_here = loader.starts_with("/nix/") || (loader.contains("x86-64") && nix_ld_runs_games(probe));
    (!runs_here).then_some(run)
}

fn needs_rights(script: &[u8]) -> bool {
    let text = String::from_utf8_lossy(script);
    NEED_RIGHTS.iter().any(|word| text.contains(word))
}

/// `1` or `2`: an AppImage, whose program is a prebuilt one even when its own start is static.
fn appimage_type(head: &[u8]) -> Option<u8> {
    let kind = head.get(8..11)?.strip_prefix(b"AI")?[0];
    [1, 2].contains(&kind).then_some(kind)
}

/// The user set `programs.nix-ld` up with the libraries games need: prebuilt programs start and
/// run as they are. Its own default has no OpenGL, and NixOS puts a loader that only explains the
/// problem where nix-ld's goes.
fn nix_ld_runs_games(probe: &dyn Probe) -> bool {
    let dirs = probe.env_var("NIX_LD_LIBRARY_PATH").unwrap_or_default();
    dirs.split(':').any(|dir| !dir.is_empty() && probe.exists(&format!("{}/libGL.so.1", dir.trim_end_matches('/'))))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;
    use serde_json::json;

    const RUN: &str = "/nix/store/r-heronite-native-run/bin/heronite-native-run";
    const PREBUILT: &[u8] = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0/lib64/ld-linux-x86-64.so.2\0";
    const PREBUILT_32: &[u8] = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0/lib/ld-linux.so.2\0";
    const BUILT_HERE: &[u8] = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0/nix/store/g-glibc/lib/ld-linux-x86-64.so.2\0";
    const APPIMAGE: &[u8] = b"\x7fELF\x02\x01\x01\0AI\x02\0\0\0";

    /// NixOS with the package, and what it has at the usual places.
    fn nixos() -> FakeProbe {
        FakeProbe::new("/home/u")
            .with_path(MARKER)
            .with_path(RUN)
            .with_env(RUN_VAR, RUN)
            .with_path("/usr/bin/env")
            .with_path("/bin/sh")
            // NixOS's own, which only explains the problem.
            .with_path("/lib64/ld-linux-x86-64.so.2")
            .with_bin("bash", "/run/current-system/sw/bin/bash")
    }

    fn settings(v: serde_json::Value) -> GameSettings {
        GameSettings::from_map(v.as_object().unwrap(), "/home/u")
    }

    /// (a program or a tool, a game) through the runner.
    fn runs(probe: &FakeProbe, head: &[u8]) -> (bool, bool) {
        let probe = probe.clone().with_file("/g/run", head);
        let s = settings(json!({}));
        (runner(&probe, Some(&s), "/g/run").is_some(), game_runner(&probe, &s, "/g/run").is_some())
    }

    #[test]
    fn prebuilt_programs_go_through_the_runner() {
        assert_eq!(runs(&nixos(), PREBUILT), (true, true));
        assert_eq!(runs(&nixos(), PREBUILT_32), (true, true));
        assert_eq!(runs(&nixos(), APPIMAGE), (true, true));
        assert_eq!(runs(&nixos(), b"#!/bin/bash\n./game"), (true, true), "no /bin/bash");
        assert_eq!(runs(&nixos(), b"#!/usr/bin/env python3\n"), (true, true), "no python3");
        // A script that starts by itself: only a game's starts a prebuilt program.
        assert_eq!(runs(&nixos(), b"#!/bin/sh\n./game"), (false, true));
        assert_eq!(runs(&nixos(), b"#!/usr/bin/env bash\n./game"), (false, true));
    }

    #[test]
    fn what_starts_on_nixos_starts_as_it_is() {
        assert_eq!(runs(&nixos(), BUILT_HERE), (false, false));
        assert_eq!(runs(&nixos(), b"not a program"), (false, false));
        // The runner would keep these from the rights they need.
        assert_eq!(runs(&nixos(), b"#!/bin/sh\nsudo cpupower && ./game"), (false, false));
        assert_eq!(runs(&nixos(), b"#!/bin/sh\ngamescope -f -- ./game"), (false, false));
        let s = settings(json!({}));
        for store in ["/nix/store/x-game/bin/game", "/run/wrappers/bin/gamescope"] {
            assert_eq!(game_runner(&nixos().with_file(store, b"#!/bin/bash\n"), &s, store), None);
        }
        assert_eq!(game_runner(&nixos(), &s, "retroarch"), None, "a name on PATH");
        let proton = nixos().with_bin("python3", "/sw/python3").with_file("/p/proton", b"#!/usr/bin/env python3\n# gamescope");
        assert_eq!(wine_runner(&proton, &s, "/p/proton").as_deref(), Some(RUN), "Proton's script starts a prebuilt Wine");
    }

    #[test]
    fn a_system_set_up_for_prebuilt_games_is_left_alone() {
        let nix_ld = nixos().with_env("NIX_LD_LIBRARY_PATH", "/x/lib:/sw/nix-ld/lib");
        assert_eq!(runs(&nix_ld, PREBUILT), (true, true), "nix-ld's default has no OpenGL");
        let nix_ld = nix_ld.with_path("/sw/nix-ld/lib/libGL.so.1");
        assert_eq!(runs(&nix_ld, PREBUILT), (false, false));
        assert_eq!(runs(&nix_ld, APPIMAGE), (false, false));
        assert_eq!(runs(&nix_ld, b"#!/bin/sh\n./game"), (false, false));
        assert_eq!(runs(&nix_ld, PREBUILT_32), (true, true), "nix-ld is 64-bit");
        assert_eq!(runs(&nix_ld, b"#!/bin/bash\n./game"), (true, true), "still no /bin/bash");

        assert_eq!(runs(&nixos().with_path("/proc/sys/fs/binfmt_misc/appimage_type_2"), APPIMAGE), (false, false));
        let own = nixos().with_bin("appimage-run", "/run/current-system/sw/bin/appimage-run").with_file("/g/x", APPIMAGE);
        assert_eq!(runner(&own, None, "/g/x").as_deref(), Some("/run/current-system/sw/bin/appimage-run"));
    }

    #[test]
    fn nothing_changes_elsewhere_or_when_it_is_turned_off() {
        let mut other = nixos();
        other.paths.remove(MARKER);
        for head in [PREBUILT, PREBUILT_32, APPIMAGE, b"#!/bin/bash\n./game"] {
            assert_eq!(runs(&other, head), (false, false), "another distribution");
            assert_eq!(runs(&nixos().with_env(RUN_VAR, ""), head), (false, false));
        }
        let off = settings(json!({"enviromentOptions": [{"key": RUN_VAR, "value": ""}]}));
        assert_eq!(game_runner(&nixos().with_file("/g/run", PREBUILT), &off, "/g/run"), None, "for one game");
    }
}
