//! The game's processes, from `/proc`.

use std::collections::HashMap;

/// Caches `/proc/<pid>/stat` and reaper checks across multiple lookups so a
/// batch of PIDs never re-reads the same ancestor chain.
#[derive(Default)]
pub(crate) struct ProcCache {
    stats: HashMap<u32, Option<(u32, u32)>>,
    reapers: HashMap<u32, bool>,
}

impl ProcCache {
    fn stat(&mut self, pid: u32) -> Option<(u32, u32)> {
        *self.stats.entry(pid).or_insert_with(|| proc_stat(pid))
    }

    pub(crate) fn belongs_to(&mut self, pid: u32, game_pid: u32) -> bool {
        let mut current = pid;
        for _ in 0..64 {
            if current == game_pid {
                return true;
            }
            let Some((ppid, pgrp)) = self.stat(current) else { return false };
            if pgrp == game_pid {
                return true;
            }
            if ppid <= 1 || ppid == current {
                return false;
            }
            current = ppid;
        }
        false
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn is_reaper(&mut self, pid: u32, app_id: &str) -> bool {
        *self.reapers.entry(pid).or_insert_with(|| std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| is_steam_reaper(&c, app_id)))
    }

    /// Whether `pid` belongs to `game_pid` or to the Steam game `steam_app_id`:
    /// walks only `pid`'s own ancestors instead of scanning all of `/proc`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn belongs_to_game(&mut self, pid: u32, game_pid: Option<u32>, steam_app_id: Option<&str>) -> bool {
        let steam = steam_app_id.filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
        if game_pid.is_none() && steam.is_none() {
            return false;
        }
        let mut current = pid;
        for _ in 0..64 {
            if Some(current) == game_pid {
                return true;
            }
            if let Some(id) = steam {
                if self.is_reaper(current, id) {
                    return true;
                }
            }
            let Some((ppid, pgrp)) = self.stat(current) else { break };
            if Some(pgrp) == game_pid {
                return true;
            }
            if let Some(id) = steam {
                if pgrp > 1 && pgrp != current && self.is_reaper(pgrp, id) {
                    return true;
                }
            }
            if ppid <= 1 || ppid == current {
                break;
            }
            current = ppid;
        }
        steam.is_some_and(|id| is_flatpak_steam_game(pid, id))
    }
}

pub(crate) fn belongs_to(pid: u32, game_pid: u32) -> bool {
    ProcCache::default().belongs_to(pid, game_pid)
}

fn proc_stat(pid: u32) -> Option<(u32, u32)> {
    parse_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

fn parse_stat(text: &str) -> Option<(u32, u32)> {
    let rest = &text[text.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    let ppid = fields.next()?.parse().ok()?;
    let pgrp = fields.next()?.parse().ok()?;
    Some((ppid, pgrp))
}

pub(crate) fn game_processes(game_pid: u32) -> Vec<u32> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    let mut cache = ProcCache::default();
    dir.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).filter(|p| cache.belongs_to(*p, game_pid)).collect()
}

/// [`game_processes`], and those of the Steam game `steam_app_id` (the pid Steam names is its
/// runtime's launch client, apart from the game).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn with_steam(game_pid: u32, steam_app_id: Option<&str>) -> Vec<u32> {
    let mut procs = game_processes(game_pid);
    if let Some(id) = steam_app_id.filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())) {
        for p in steam_game_processes(id) {
            if !procs.contains(&p) {
                procs.push(p);
            }
        }
    }
    procs
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn steam_game_processes(app_id: &str) -> Vec<u32> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    let pids: Vec<u32> = dir.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).collect();
    let reapers: Vec<u32> =
        pids.iter().copied().filter(|p| std::fs::read(format!("/proc/{p}/cmdline")).is_ok_and(|c| is_steam_reaper(&c, app_id))).collect();
    let mut cache = ProcCache::default();
    pids.into_iter().filter(|p| reapers.iter().any(|r| cache.belongs_to(*p, *r)) || is_flatpak_steam_game(*p, app_id)).collect()
}

/// Whether a Flatpak Steam started `pid` as `app_id`: its games run in a sandbox beside Steam's, so
/// they are no children of the `reaper`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_flatpak_steam_game(pid: u32, app_id: &str) -> bool {
    use heronite_data::steam_roots::{kind_of_cgroup, SteamKind};
    std::fs::read_to_string(format!("/proc/{pid}/cgroup")).is_ok_and(|c| kind_of_cgroup(&c) == SteamKind::Flatpak)
        && env_of(pid, "SteamAppId").as_deref() == Some(app_id)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_steam_reaper(cmdline: &[u8], app_id: &str) -> bool {
    let mut args = cmdline.split(|b| *b == 0);
    let program_is_reaper = args.next().is_some_and(|p| p.rsplit(|b| *b == b'/').next() == Some(b"reaper"));
    let app = format!("AppId={app_id}");
    // Before `--`: the game's own command follows it.
    let ours: Vec<&[u8]> = args.take_while(|a| *a != b"--").collect();
    program_is_reaper && ours.contains(&b"SteamLaunch".as_slice()) && ours.contains(&app.as_bytes())
}

pub(crate) fn env_of(pid: u32, key: &str) -> Option<String> {
    let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    environ_value(&raw, key)
}

pub(crate) fn environ_value(raw: &[u8], key: &str) -> Option<String> {
    raw.split(|b| *b == 0).find_map(|entry| {
        let entry = std::str::from_utf8(entry).ok()?;
        entry.strip_prefix(key)?.strip_prefix('=').map(str::to_string)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_and_environ() {
        assert_eq!(parse_stat("1234 (Game (x64).exe) S 1200 1100 1100 0 -1"), Some((1200, 1100)));
        assert_eq!(parse_stat("garbage"), None);
        let env = b"PATH=/usr/bin\0DISPLAY=:1\0DISPLAY_X=2\0";
        assert_eq!(environ_value(env, "DISPLAY").as_deref(), Some(":1"));
        assert_eq!(environ_value(env, "HOME"), None);
    }

    #[test]
    fn finds_the_reaper_of_one_steam_game() {
        let reaper = b"/home/u/.local/share/Steam/steamrt64/reaper\0SteamLaunch\0AppId=2073850\0--\0/x/_v2-entry-point\0";
        assert!(is_steam_reaper(reaper, "2073850"));
        assert!(!is_steam_reaper(reaper, "207385"), "another game");
        assert!(!is_steam_reaper(b"/usr/bin/reaper\0SteamLaunch\0AppId=20738501\0", "2073850"));
        assert!(!is_steam_reaper(b"/games/run.sh\0SteamLaunch\0AppId=2073850\0", "2073850"), "not the reaper");
        assert!(!is_steam_reaper(b"/x/reaper\0--\0SteamLaunch\0AppId=2073850\0", "2073850"), "the game's arguments");
    }

    #[test]
    fn a_proton_window_can_belong_to_the_launch_group_or_a_steam_reaper() {
        let mut cache = ProcCache::default();
        cache.stats.extend([(101, Some((100, 90))), (102, Some((1, 100))), (201, Some((200, 201))), (202, Some((1, 200)))]);
        cache.reapers.extend([(200, true), (201, false), (202, false)]);
        assert!(cache.belongs_to_game(100, Some(100), None));
        assert!(cache.belongs_to_game(101, Some(100), None));
        assert!(cache.belongs_to_game(102, Some(100), None));
        assert!(cache.belongs_to_game(201, Some(100), Some("620")));
        assert!(cache.belongs_to_game(202, Some(100), Some("620")));
        assert!(!cache.belongs_to_game(202, Some(100), None));
        assert!(!cache.belongs_to_game(202, Some(100), Some("620x")));
    }
}
