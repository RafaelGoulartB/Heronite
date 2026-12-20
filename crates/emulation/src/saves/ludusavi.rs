//! Importing save locations from a Ludusavi `manifest.yaml` (the game's
//! `files:` entries tagged `save`), matched by Steam app id or title.

use std::fs;
use std::path::{Path, PathBuf};

use heronite_data::DataPaths;

use super::backup::SavesGame;
use super::precise;
use super::roots::{self, GameRoots};
use super::wine;
use super::SavesEnv;
use crate::settings_ext::{import_learned_saves, LearnedObservation};

#[derive(Debug, Default)]
struct Block {
    title: String,
    steam_ids: Vec<String>,
    files: Vec<(String, Vec<String>)>,
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        if let Ok(v) = serde_json::from_str::<String>(s) {
            return v;
        }
        return s[1..s.len() - 1].to_string();
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return s[1..s.len() - 1].replace("''", "'");
    }
    s.to_string()
}

/// The manifest file next to Ludusavi's `config.yaml` (`~/.config/ludusavi/manifest.yaml`).
pub fn default_manifest_path(home: &str) -> Option<PathBuf> {
    let cfg = roots::ludusavi_config_path(home)?;
    cfg.parent().map(|dir| dir.join("manifest.yaml"))
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn parse_blocks(text: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut cur: Option<Block> = None;
    let mut section = String::new();
    let mut in_tags = false;
    let mut tag_indent = 0usize;
    let mut cur_file: Option<(String, Vec<String>)> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "---" {
            continue;
        }
        let indent = indent_of(line);
        if indent == 0 {
            if let (Some((path, tags)), Some(block)) = (cur_file.take(), cur.as_mut()) {
                block.files.push((path, tags));
            }
            if let Some(block) = cur.take() {
                blocks.push(block);
            }
            if !trimmed.ends_with(':') {
                continue;
            }
            let title = unquote(&trimmed[..trimmed.len() - 1]);
            cur = Some(Block { title, ..Default::default() });
            section.clear();
            continue;
        }
        let Some(block) = cur.as_mut() else { continue };
        if indent == 2 {
            if let Some((path, tags)) = cur_file.take() {
                block.files.push((path, tags));
            }
            in_tags = false;
            section = trimmed.trim_end_matches(':').trim().to_string();
            continue;
        }
        match section.as_str() {
            "steam" => {
                if indent == 4 && trimmed.starts_with("id:") {
                    let id = unquote(trimmed[3..].trim().trim_matches('"'));
                    if !id.is_empty() {
                        block.steam_ids.push(id);
                    }
                }
            }
            "id" => {
                if let Some(rest) = trimmed.strip_prefix("- ") {
                    let id = unquote(rest.trim());
                    if !id.is_empty() {
                        block.steam_ids.push(id);
                    }
                }
            }
            "files" => {
                if indent == 4 {
                    if let Some((path, tags)) = cur_file.take() {
                        block.files.push((path, tags));
                    }
                    in_tags = false;
                    if let Some(key) = trimmed.strip_suffix(':') {
                        cur_file = Some((unquote(key), Vec::new()));
                    }
                } else if let Some((_, tags)) = cur_file.as_mut() {
                    if trimmed == "tags:" {
                        in_tags = true;
                        tag_indent = indent;
                    } else if in_tags {
                        if indent > tag_indent && trimmed.starts_with("- ") {
                            tags.push(unquote(trimmed[2..].trim()));
                        } else if indent <= tag_indent {
                            in_tags = false;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if let (Some((path, tags)), Some(block)) = (cur_file.take(), cur.as_mut()) {
        block.files.push((path, tags));
    }
    if let Some(block) = cur.take() {
        blocks.push(block);
    }
    blocks
}

fn is_save_entry(tags: &[String]) -> bool {
    tags.is_empty() || tags.iter().any(|t| t.eq_ignore_ascii_case("save"))
}

fn normalize_title(s: &str) -> String {
    s.trim().to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

fn block_matches(block: &Block, game: &SavesGame, steam_id: Option<&str>) -> bool {
    if let Some(id) = steam_id.filter(|id| !id.is_empty()) {
        if block.steam_ids.iter().any(|s| s.trim() == id) {
            return true;
        }
    }
    let want: Vec<String> =
        [game.title.as_str(), game.app_name.as_str()].iter().map(|t| normalize_title(t)).filter(|t| t.len() >= 3).collect();
    let got = normalize_title(&block.title);
    want.contains(&got)
}

/// Appends a relative path tail to a folder resolved from the prefix/install
/// and maps it into the game's roots.
fn push_dir_tail(out: &mut Vec<LearnedObservation>, root: &str, rel: &str, tail: &str, verified: bool) {
    let tail = tail.trim().trim_start_matches(['/', '\\']);
    let full_rel = if tail.is_empty() {
        rel.to_string()
    } else {
        let mut r = rel.trim_end_matches('/').to_string();
        if !r.is_empty() {
            r.push('/');
        }
        r.push_str(&tail.replace('\\', "/"));
        r
    };
    if full_rel.is_empty() {
        return;
    }
    out.push(LearnedObservation { root: root.to_lowercase(), path: full_rel, verified, at: None });
}

/// Truncates a glob to the folder that holds it (Ludusavi patterns can name
/// `*.sav`; the save *location* is the folder before the first wildcard).
fn before_wildcard(path: &str) -> String {
    let cut = path.find(['*', '?', '[', '{']).unwrap_or(path.len());
    let prefix = &path[..cut];
    if cut == path.len() {
        return prefix.trim_end_matches(['/', '\\']).to_string();
    }
    if prefix.ends_with(['/', '\\']) {
        return prefix.trim_end_matches(['/', '\\']).to_string();
    }
    prefix.rsplit_once(['/', '\\']).map(|(dir, _)| dir.to_string()).unwrap_or_default()
}

/// Resolves one Ludusavi path (with `<home>`, `<winDocuments>`, ...) to
/// learned observations for `roots`.
pub fn resolve_entry(raw: &str, roots: &GameRoots) -> Vec<LearnedObservation> {
    let raw = before_wildcard(raw.trim());
    let mut out = Vec::new();
    if raw.is_empty() {
        return out;
    }
    let (tag, rest) = if let Some(rest) = raw.strip_prefix('<') {
        let Some((tag, rest)) = rest.split_once('>') else { return out };
        (tag, rest.trim_start_matches(['/', '\\']))
    } else {
        ("", raw.as_str())
    };
    match tag {
        "home" => {
            if roots.home.is_empty() {
                return out;
            }
            let base = PathBuf::from(&roots.home);
            let full = if rest.is_empty() { base } else { base.join(rest.replace('\\', "/")) };
            if let Some((root, rel)) = precise::map_host_path(&full, roots) {
                push_dir_tail(&mut out, &root, &rel, "", true);
            }
        }
        "base" => {
            if let Some(install) = roots.install.as_deref() {
                let base = PathBuf::from(install);
                let full = if rest.is_empty() { base } else { base.join(rest.replace('\\', "/")) };
                if let Some((root, rel)) = precise::map_host_path(&full, roots) {
                    push_dir_tail(&mut out, &root, &rel, "", true);
                }
            }
        }
        "winDocuments" | "winAppData" | "winLocalAppData" | "winLocalLow" | "winSavedGames" | "winProgramData" | "winPublic" => {
            let Some(prefix) = roots.prefix.as_deref().map(Path::new) else { return out };
            let Some(user) = roots::wine_user(prefix, None) else { return out };
            let folders = wine::known_folders(prefix, &user);
            let key = match tag {
                "winDocuments" => "documents",
                "winAppData" => "roaming",
                "winLocalAppData" => "local",
                "winLocalLow" => "locallow",
                "winSavedGames" => "saved_games",
                _ => "",
            };
            let base = if key.is_empty() {
                let sub = if tag == "winProgramData" { "ProgramData" } else { "users/Public" };
                prefix.join("drive_c").join(sub)
            } else {
                match folders.get(key) {
                    Some(p) => p.clone(),
                    None => return out,
                }
            };
            let full = if rest.is_empty() { base } else { base.join(rest.replace('\\', "/")) };
            if let Some((root, rel)) = precise::map_host_path(&full, roots) {
                push_dir_tail(&mut out, &root, &rel, "", true);
            }
        }
        _ => {
            // `<root>` (drive root) and other placeholders cannot be mapped
            // safely to a host folder.
        }
    }
    out
}

/// Imports the save locations of `game` from a Ludusavi manifest, recording
/// them as verified learned locations. Returns how many new ones were added.
pub fn import_manifest(_env: &SavesEnv, game: &SavesGame, roots: &GameRoots, manifest_path: &Path) -> usize {
    let Ok(text) = fs::read_to_string(manifest_path) else {
        log::warn!("ludusavi: cannot read manifest {}", manifest_path.display());
        return 0;
    };
    let blocks = parse_blocks(&text);
    let steam_id = game.steam_app_id.as_deref().or(roots.steam_app_id.as_deref());
    let mut observations: Vec<LearnedObservation> = Vec::new();
    for block in blocks.iter().filter(|b| block_matches(b, game, steam_id)) {
        for (path, tags) in &block.files {
            if !is_save_entry(tags) {
                continue;
            }
            for obs in resolve_entry(path, roots) {
                if !observations.iter().any(|o| o.root == obs.root && o.path == obs.path) {
                    observations.push(obs);
                }
            }
        }
        if !observations.is_empty() {
            break;
        }
    }
    if observations.is_empty() {
        return 0;
    }
    let paths = _env.paths;
    match import_learned_saves(paths, &game.runner, &game.app_name, &observations) {
        Ok(n) => {
            log::info!("ludusavi: imported {n} save location(s) for {}", game.title);
            n
        }
        Err(e) => {
            log::warn!("ludusavi: saving learned locations of {}: {e:#}", game.title);
            0
        }
    }
}

/// Imports from the default manifest in the user's home (`~/.config/ludusavi/manifest.yaml`).
pub fn import_for_game(env: &SavesEnv, game: &SavesGame) -> usize {
    let home = env.probe.home();
    let Some(manifest) = default_manifest_path(&home) else { return 0 };
    let roots = roots::game_roots(env, game);
    import_manifest(env, game, &roots, &manifest)
}

/// Whether a manifest exists in the user's home (for showing the import action).
pub fn manifest_available(home: &str) -> bool {
    default_manifest_path(home).is_some_and(|p| p.is_file())
}

/// `DataPaths` variant for callers that only have paths.
pub fn import_from_paths(paths: &DataPaths, runner: &str, app_name: &str, title: &str, manifest_path: Option<&Path>) -> usize {
    let probe = heronite_launch::SystemProbe;
    let env = SavesEnv::new(paths, &probe);
    let game = SavesGame::of_session(paths, app_name, title, runner);
    let roots = roots::game_roots(&env, &game);
    match manifest_path {
        Some(p) => import_manifest(&env, &game, &roots, p),
        None => import_for_game(&env, &game),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots(dir: &Path) -> GameRoots {
        std::fs::create_dir_all(dir.join("prefix/drive_c/users/steamuser")).unwrap();
        GameRoots {
            prefix: Some(dir.join("prefix").to_string_lossy().into_owned()),
            install: Some(dir.join("install").to_string_lossy().into_owned()),
            userdata: None,
            home: dir.join("home").to_string_lossy().into_owned(),
            steam_app_id: Some("449940".into()),
            dedicated_prefix: true,
            windows_game: true,
        }
    }

    #[test]
    fn parses_blocks_and_matches_steam_id_or_title() {
        let text = r#"---
"Other Game":
  steam:
    id: 1
  files:
    "<winLocalAppData>/other":
      tags:
        - save
"Test Game":
  steam:
    id: 449940
  files:
    "<winLocalAppData>/test/saves":
      tags:
        - save
    "<winLocalAppData>/test/config":
      tags:
        - config
    "<home>/.config/test":
      tags:
        - save
"#;
        let blocks = parse_blocks(text);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1].title, "Test Game");
        assert_eq!(blocks[1].steam_ids, vec!["449940".to_string()]);
        assert_eq!(blocks[1].files.len(), 3);
        let game = SavesGame { app_name: "x".into(), title: "Test Game".into(), runner: "steam".into(), steam_app_id: None };
        assert!(block_matches(&blocks[1], &game, Some("449940")));
    }

    #[test]
    fn resolves_placeholders_to_prefix_and_home_roots() {
        let dir = tempfile::tempdir().unwrap();
        let r = roots(dir.path());
        let obs = resolve_entry("<winLocalAppData>/Game/My Saves", &r);
        assert_eq!(obs.len(), 1);
        assert_eq!(obs[0].root, "prefix");
        assert_eq!(obs[0].path, "drive_c/users/steamuser/AppData/Local/Game/My Saves");
        let obs = resolve_entry("<home>/.local/share/game/saves", &r);
        assert_eq!(obs.len(), 1);
        assert_eq!(obs[0].root, "home");
        assert_eq!(obs[0].path, ".local/share/game/saves");
    }

    #[test]
    fn defaults_without_tags_but_skips_config_only() {
        let text = "\"G\":\n  steam:\n    id: 5\n  files:\n    \"<home>/a\":\n    \"<home>/b\":\n      tags:\n        - save\n        - config\n    \"<home>/c\":\n      tags:\n        - config\n";
        let blocks = parse_blocks(text);
        let files = &blocks[0].files;
        assert_eq!(files.len(), 3);
        assert!(is_save_entry(&files[0].1));
        assert!(is_save_entry(&files[1].1));
        assert!(!is_save_entry(&files[2].1));
    }

    #[test]
    fn wildcard_is_cut_to_its_folder() {
        assert_eq!(before_wildcard("<winLocalAppData>/Game/*.sav"), "<winLocalAppData>/Game");
        assert_eq!(before_wildcard("<winLocalAppData>/Game/Saves/"), "<winLocalAppData>/Game/Saves");
    }
}
