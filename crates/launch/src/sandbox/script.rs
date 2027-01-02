//! The `sh` program that starts a command in the sandbox.

use super::mounts::{Access, Mounts, SHADER_CACHES, SYSTEM};
use super::{Bwrap, Sandbox};
use crate::probe::Probe;

/// `$0` of the program: names it in `ps` and marks a wrapped command.
pub(super) const NAME: &str = "heronite-sandbox";

const WAIT_ALL: &str = r#""$@"; rc=$?; while :; do n=; for p in /proc/[0-9]*; do case ${p#/proc/} in 1|$$) ;; *) n=1; break;; esac; done; [ -z "$n" ] && exit $rc; sleep 1; done"#;

const SESSION: &str = r#"r=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}; w=/nonexistent; case ${WAYLAND_DISPLAY-} in '') ;; /*) w=$WAYLAND_DISPLAY;; *) w=$r/$WAYLAND_DISPLAY;; esac; x=${XAUTHORITY:-/nonexistent}; "#;

const ROOT_LINKS: &str = r#"o=; for l in bin sbin lib lib32 lib64 libx32; do if [ -L "/$l" ]; then o="$o --symlink $(readlink "/$l") /$l"; elif [ -d "/$l" ]; then o="$o --ro-bind /$l /$l"; fi; done; "#;

const DEVICES: &str = r#"v=; for f in /dev/nvidia*; do [ -e "$f" ] && v="$v --dev-bind $f $f"; done; for f in /dev/input/event*; do [ -r "$f" ] || continue; m=$(stat -c %T "$f" 2>/dev/null) || continue; grep -qs '^E:ID_INPUT_JOYSTICK=1' "/run/udev/data/c13:$((0x$m))" && v="$v --dev-bind $f $f"; done; for f in /dev/input/js*; do [ -r "$f" ] && v="$v --dev-bind $f $f"; done; for f in /dev/hidraw*; do [ -r "$f" ] && [ -w "$f" ] && v="$v --dev-bind $f $f"; done; "#;

const RESOLVER: &str = r#"n=; c=$(readlink -f /etc/resolv.conf); case $c in /run/*) n="--ro-bind-try ${c%/*} ${c%/*}";; esac; "#;

/// Variables naming what the sandbox hides (the session bus, the SSH and keyring agents) or folders
/// outside it.
pub(super) const UNSET: [&str; 13] = [
    "DBUS_SESSION_BUS_ADDRESS",
    "DBUS_SYSTEM_BUS_ADDRESS",
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
    "GPG_AGENT_INFO",
    "GNOME_KEYRING_CONTROL",
    "SESSION_MANAGER",
    "KRB5CCNAME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "TMPDIR",
];

/// The session bus inside, which is hidden: an address that leads nowhere, not even to a file a
/// program could make (nothing can be under `/dev/null`). With no address at all libdbus (SDL in
/// Wine's `winebus`) starts a bus of its own with `dbus-launch`, whose daemon stays after the
/// program and so keeps [`WAIT_ALL`] and the launch waiting forever.
pub(super) const NO_SESSION_BUS: [&str; 2] = ["DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null/bus"];

fn q(s: &str) -> String {
    shlex::try_quote(s).map(|c| c.into_owned()).unwrap_or_else(|_| "''".into())
}

/// Dash only accepts single-digit file descriptors. Resolve Bash before
/// applying the game's environment when using pinned paths. Privileged
/// mode skips startup files and imported functions in the outer shell.
pub(super) fn prelude(probe: &dyn Probe, bwrap: &Bwrap, sandbox: &Sandbox, m: &Mounts) -> Result<Vec<String>, String> {
    let (shell, flags) = if m.binds.iter().any(|b| b.pinned.is_some()) {
        let bash = probe
            .which("bash")
            .filter(|p| p.starts_with('/'))
            .ok_or_else(|| heronite_i18n::tr!("Executable not found: {executable}", executable = "bash"))?;
        (bash, "-pc")
    } else {
        ("/bin/sh".into(), "-c")
    };
    Ok(vec![shell, flags.into(), program(bwrap, sandbox, m), NAME.into()])
}

/// How many of a wrapped command's arguments are the prelude's (`-c`, the program, `NAME`): the
/// command's own follow.
pub(super) const ARGS: usize = 3;

/// Whether `program` and `args` start as [`prelude`] makes them.
pub(super) fn starts_with_prelude(program: &str, args: &[String]) -> bool {
    args.len() >= ARGS
        && args[ARGS - 1] == NAME
        && ((program == "/bin/sh" && args[0] == "-c") || (program.ends_with("/bash") && args[0] == "-pc"))
}

fn program(bwrap: &Bwrap, sandbox: &Sandbox, m: &Mounts) -> String {
    let mut s = String::new();
    for b in &m.binds {
        if let Some((fd, dev, ino)) = b.pinned {
            let source = q(b.source.as_deref().unwrap_or(&b.path));
            s += &format!("exec {fd}<{source} || exit 126; [ \"$(stat -Lc '%d:%i' /proc/$$/fd/{fd})\" = '{dev}:{ino}' ] || exit 126; ");
            // A denial masks the destination without passing this fd to bwrap.
            if b.access == Access::Denied {
                s += &format!("exec {fd}<&-; ");
            }
        }
    }
    if !m.make.is_empty() {
        let dirs: Vec<String> = m.make.iter().map(|d| q(d)).collect();
        s += &format!("for d in {}; do mkdir -p -- \"$d\" || exit 126; done; ", dirs.join(" "));
    }
    s += SESSION;
    s += ROOT_LINKS;
    if !sandbox.devices {
        s += DEVICES;
    }
    if sandbox.network {
        s += RESOLVER;
    }
    if !m.home.is_empty() && m.home_access != Access::Denied {
        for (i, (var, dir)) in SHADER_CACHES.iter().enumerate() {
            s += &format!("k{i}=${{{var}:-{}}}; ", q(&format!("{}/{dir}", m.home)));
        }
    }
    let mut a: Vec<String> = vec![q(&bwrap.path), "--unshare-user".into(), "--unshare-pid".into(), "--unshare-uts".into()];
    a.push("--unshare-cgroup-try".into());
    if !sandbox.network {
        a.push("--unshare-net".into());
    }
    // A program could type into the terminal the app was started from.
    a.push("--new-session".into());
    a.extend(["--ro-bind".into(), "/usr".into(), "/usr".into(), "$o".into()]);
    for d in SYSTEM.iter().skip(1) {
        let bind = if *d == "/etc" { "--ro-bind" } else { "--ro-bind-try" };
        a.extend([bind.into(), (*d).into(), (*d).into()]);
    }
    a.extend(["--ro-bind".into(), "/sys".into(), "/sys".into(), "--proc".into(), "/proc".into()]);
    if sandbox.devices {
        a.extend(["--dev-bind".into(), "/dev".into(), "/dev".into()]);
    } else {
        a.extend(["--dev".into(), "/dev".into(), "--dev-bind-try".into(), "/dev/dri".into(), "/dev/dri".into(), "$v".into()]);
    }
    if m.temporary != Access::Denied {
        a.extend(["--tmpfs".into(), "/tmp".into()]);
        a.extend(["--ro-bind-try".into(), "/tmp/.X11-unix".into(), "/tmp/.X11-unix".into()]);
        if m.temporary == Access::ReadOnly {
            a.extend(["--remount-ro".into(), "/tmp".into()]);
        }
    }
    a.extend(["--tmpfs".into(), "/run".into()]);
    // NixOS keeps its graphics drivers (32-bit ones for Wine and DXVK too) and the system's
    // programs (`sleep` and `env` of the commands here) under `/run`.
    for d in ["/run/udev", "/run/opengl-driver", "/run/opengl-driver-32", "/run/current-system/sw"] {
        a.extend(["--ro-bind-try".into(), d.into(), d.into()]);
    }
    if sandbox.network {
        a.push("$n".into());
    }
    a.extend(["--perms".into(), "0700".into(), "--dir".into(), "\"$r\"".into()]);
    for sock in ["\"$w\"", "\"$r/pipewire-0\"", "\"$r/pulse/native\"", "\"$r/heronite/mangohud\""] {
        a.extend(["--ro-bind-try".into(), sock.into(), sock.into()]);
    }
    a.extend(["--setenv".into(), "XDG_RUNTIME_DIR".into(), "\"$r\"".into()]);
    if !m.home.is_empty() && m.home_access != Access::Denied {
        match m.home_access {
            Access::Denied => {}
            Access::ReadOnly => a.extend(["--ro-bind".into(), q(&m.private_home), q(&m.home)]),
            Access::ReadWrite => a.extend(["--bind".into(), q(&m.private_home), q(&m.home)]),
            Access::Throwaway => unreachable!("home cannot use a throwaway mount"),
        }
        if let Some(alias) = &m.home_alias {
            a.extend(["--symlink".into(), q(&m.home), q(alias)]);
        }
        a.extend(["--setenv".into(), "HOME".into(), q(&m.home)]);
        // `k<n>`: the user's own path, else the folder in the home (looked
        // at when the program runs, see below).
        for (i, (var, _)) in SHADER_CACHES.iter().enumerate() {
            a.extend(["--setenv".into(), (*var).into(), format!("\"$k{i}\"")]);
        }
    }
    // The X11 cookie after the home: it may be anywhere in it.
    a.extend(["--ro-bind-try".into(), "\"$x\"".into(), "\"$x\"".into()]);
    for b in &m.binds {
        let (src, dest) = (q(b.source.as_deref().unwrap_or(&b.path)), q(&b.path));
        if let Some((fd, _, _)) = b.pinned {
            match b.access {
                Access::Denied if b.directory => a.extend(["--tmpfs".into(), dest]),
                Access::Denied => a.extend(["--ro-bind".into(), "/dev/null".into(), dest]),
                Access::ReadOnly => a.extend(["--ro-bind-fd".into(), fd.to_string(), dest]),
                Access::ReadWrite => a.extend(["--bind-fd".into(), fd.to_string(), dest]),
                Access::Throwaway => unreachable!("custom paths cannot use throwaway mounts"),
            }
            continue;
        }
        match (b.access, b.required) {
            (Access::Denied, _) if b.directory => a.extend(["--tmpfs".into(), dest]),
            (Access::Denied, _) => a.extend(["--ro-bind".into(), "/dev/null".into(), dest]),
            (Access::Throwaway, _) => a.extend(["--overlay-src".into(), src, "--tmp-overlay".into(), dest]),
            (Access::ReadWrite, true) => a.extend(["--bind".into(), src, dest]),
            (Access::ReadWrite, false) => a.extend(["--bind-try".into(), src, dest]),
            (Access::ReadOnly, _) => a.extend(["--ro-bind-try".into(), src, dest]),
        }
    }
    let unset: std::collections::BTreeSet<&str> = UNSET.into_iter().chain(m.unset_env.iter().map(String::as_str)).collect();
    // The PID 1 bubblewrap supervisor retains its initial environment
    // in /proc. Strip sensitive variables before that process starts.
    s += "exec env ";
    for var in unset {
        s += &format!("-u {} ", q(var));
    }
    a.extend(["--setenv".into(), super::ENV_INSIDE.into(), "1".into()]);
    a.push("--setenv".into());
    a.extend(NO_SESSION_BUS.map(String::from));
    a.extend(["--".into(), "/bin/sh".into(), "-c".into(), q(WAIT_ALL), "sh".into(), "\"$@\"".into()]);
    s += &a.join(" ");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::mounts::Bind;

    fn mounts() -> Mounts {
        Mounts {
            home: "/home/u".into(),
            home_alias: None,
            private_home: "/home/u/.local/share/heronite/sandbox/prefix-My Game-0000abcd".into(),
            home_access: Access::ReadWrite,
            temporary: Access::ReadWrite,
            unset_env: vec!["MY_API_TOKEN".into()],
            binds: vec![
                Bind {
                    path: "/home/u/.cache/winetricks".into(),
                    access: Access::Throwaway,
                    required: false,
                    source: None,
                    directory: true,
                    pinned: None,
                },
                Bind {
                    path: "/home/u/Games/My Game".into(),
                    access: Access::ReadOnly,
                    required: false,
                    source: None,
                    directory: true,
                    pinned: None,
                },
                Bind {
                    path: "/home/u/Games/My Game/pfx".into(),
                    access: Access::ReadWrite,
                    required: true,
                    source: None,
                    directory: true,
                    pinned: None,
                },
            ],
            make: vec!["/home/u/.local/share/heronite/sandbox/prefix-My Game-0000abcd".into(), "/home/u/Games/My Game/pfx".into()],
        }
    }

    fn bwrap() -> Bwrap {
        Bwrap { path: "/usr/bin/bwrap".into(), version: (0, 11, 0), error: None, overlay: true }
    }

    #[test]
    fn the_program_is_one_line_that_runs_bwrap_with_the_command() {
        let p = prelude(&crate::SystemProbe, &bwrap(), &Sandbox { enabled: true, ..Default::default() }, &mounts()).unwrap();
        assert_eq!(p[..2], ["/bin/sh", "-c"]);
        assert_eq!(p[3], NAME);
        let s = &p[2];
        assert!(!s.contains('\n'));
        assert!(s.starts_with(
            "for d in '/home/u/.local/share/heronite/sandbox/prefix-My Game-0000abcd' '/home/u/Games/My Game/pfx'; do mkdir -p"
        ));
        assert!(s.contains("exec env -u "));
        assert!(s.contains(" /usr/bin/bwrap --unshare-user --unshare-pid"));
        assert!(s.contains("--unshare-net --new-session"));
        assert!(s.contains("--bind '/home/u/.local/share/heronite/sandbox/prefix-My Game-0000abcd' /home/u"));
        assert!(s.contains("--overlay-src /home/u/.cache/winetricks --tmp-overlay /home/u/.cache/winetricks"));
        assert!(s.contains("--ro-bind-try '/home/u/Games/My Game' '/home/u/Games/My Game'"));
        assert!(s.contains("--bind '/home/u/Games/My Game/pfx' '/home/u/Games/My Game/pfx'"));
        assert!(s.contains("-u DBUS_SESSION_BUS_ADDRESS"));
        assert!(s.contains("--setenv DBUS_SESSION_BUS_ADDRESS unix:path=/dev/null/bus"), "unset, libdbus would start a daemon");
        assert!(s.contains("-u MY_API_TOKEN"));
        assert!(s.contains("--dev /dev --dev-bind-try /dev/dri /dev/dri $v"));
        assert!(s.contains("--tmpfs /run --ro-bind-try /run/udev /run/udev --ro-bind-try /run/opengl-driver /run/opengl-driver --ro-bind-try /run/opengl-driver-32 /run/opengl-driver-32 --ro-bind-try /run/current-system/sw /run/current-system/sw"));
        assert!(s.ends_with(r#"sh "$@""#));
        assert!(!s.contains("resolv.conf"));
    }

    #[cfg(unix)]
    #[test]
    fn the_program_is_valid_shell() {
        let open = Sandbox { enabled: true, network: true, ..Default::default() };
        for sb in [Sandbox { enabled: true, ..Default::default() }, open] {
            let p = prelude(&crate::SystemProbe, &bwrap(), &sb, &mounts()).unwrap();
            let out = std::process::Command::new("/bin/sh").arg("-n").arg("-c").arg(&p[2]).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[cfg(unix)]
    #[test]
    fn additional_paths_are_opened_and_identity_checked_before_bubblewrap_mounts_them() {
        use std::os::unix::fs::MetadataExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom folder");
        std::fs::create_dir(&path).unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        let path = path.to_string_lossy().into_owned();
        let m = Mounts {
            binds: vec![Bind {
                path: path.clone(),
                access: Access::ReadOnly,
                required: true,
                source: Some(path.clone()),
                directory: true,
                pinned: Some((120, metadata.dev(), metadata.ino())),
            }],
            ..Default::default()
        };
        let p = prelude(&crate::SystemProbe, &bwrap(), &Sandbox { enabled: true, ..Default::default() }, &m).unwrap();
        let program = &p[2];
        assert!(program.contains(&format!("exec 120<'{path}' || exit 126")));
        assert!(program.contains("stat -Lc '%d:%i' /proc/$$/fd/120"));
        assert!(program.contains(&format!("'{:}:{:}'", metadata.dev(), metadata.ino())));
        assert!(program.contains(&format!("--ro-bind-fd 120 '{path}'")));
        assert!(starts_with_prelude(&p[0], &p[1..]));
        let check = program.split_once(SESSION).unwrap().0;
        let out = std::process::Command::new(&p[0]).arg(&p[1]).arg(check).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
}
