use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use heronite_data::clients::Client;
use heronite_data::{game_config, Library};
use heronite_i18n::tr;
use heronite_launch::steam::SteamLocator;
use serde_json::Value;

use crate::{Ctx, Group, Item, Kind, State};

pub(crate) fn items(ctx: &Ctx, lib: &Library, steam: &SteamLocator) -> Vec<Item> {
    let default = heronite_wine::default::current(&ctx.data_paths).map(|w| PathBuf::from(w.bin));
    let users = game_builds(ctx, lib);
    let by_client = client_builds(ctx);
    let steam_config = fs::read_to_string(steam.steam_path.join("config/config.vdf")).unwrap_or_default();
    let mut out: Vec<Item> = heronite_wine::store::read_releases(&ctx.data_paths)
        .into_iter()
        .filter(|r| r.installed())
        .filter_map(|r| {
            let dir = PathBuf::from(r.install_dir.as_deref()?);
            dir.is_dir().then_some((r, dir))
        })
        .map(|(r, dir)| {
            let is_default = default.as_deref().is_some_and(|bin| bin.starts_with(&dir));
            let mut games: Vec<String> = users.iter().filter(|(bin, _)| bin.starts_with(&dir)).flat_map(|(_, keys)| keys.clone()).collect();
            // A client's games run with its build.
            let clients: Vec<Client> = by_client.iter().filter(|(bin, _)| bin.starts_with(&dir)).map(|(_, c)| *c).collect();
            games.extend(
                lib.games.iter().filter(|g| g.installed && g.client().is_some_and(|c| clients.contains(&c))).map(|g| g.key.clone()),
            );
            let by_steam = steam_names(&dir).iter().any(|n| steam_config.contains(&format!("\"{n}\"")));
            let state = if is_default || by_steam || !games.is_empty() || !clients.is_empty() { State::InUse } else { State::Unused };
            let mut item = Item::new(Group::Builds, Kind::Build { version: r.version.clone(), default: is_default }, state, r.version, dir);
            item.games = games;
            item.clients = clients.iter().map(|c| c.name().to_string()).collect();
            item.source = Some(r.kind).filter(|k| !k.is_empty());
            item
        })
        .collect();
    out.extend(runtimes(ctx));
    out
}

fn game_builds(ctx: &Ctx, lib: &Library) -> Vec<(PathBuf, Vec<String>)> {
    let mut by_bin: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for g in lib.games.iter().filter(|g| g.installed) {
        if let Some(bin) = build_of(ctx, &g.app_name) {
            by_bin.entry(bin).or_default().push(g.key.clone());
        }
    }
    by_bin.into_iter().collect()
}

fn client_builds(ctx: &Ctx) -> Vec<(PathBuf, Client)> {
    Client::ALL.into_iter().filter_map(|c| Some((build_of(ctx, c.config_app())?, c))).collect()
}

fn build_of(ctx: &Ctx, app_name: &str) -> Option<PathBuf> {
    let own = game_config::game_overrides(&ctx.data_paths, app_name);
    own.get("wineVersion").and_then(|v| v.get("bin")).and_then(Value::as_str).filter(|b| !b.is_empty()).map(PathBuf::from)
}

fn steam_names(dir: &Path) -> Vec<String> {
    let Some(folder) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else { return Vec::new() };
    let mut out = vec![format!("heronite-{folder}"), folder];
    let manifest = fs::read_to_string(dir.join("compatibilitytool.vdf")).unwrap_or_default();
    out.extend(internal_name(&manifest));
    out
}

fn internal_name(manifest: &str) -> Option<String> {
    let rest = &manifest[manifest.find("\"compat_tools\"")? + 14..];
    let rest = &rest[rest.find('{')? + 1..];
    let start = rest.find('"')? + 1;
    let len = rest[start..].find('"')?;
    Some(rest[start..start + len].to_string()).filter(|n| !n.is_empty())
}

fn runtimes(ctx: &Ctx) -> Vec<Item> {
    let tools = ctx.data_paths.tools_dir();
    let mut parts: Vec<PathBuf> = fs::read_dir(&tools)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && !is_builds_dir(p)).collect())
        .unwrap_or_default();
    parts.sort();
    let mut out = Vec::new();
    if !parts.is_empty() {
        let mut item = Item::new(Group::Builds, Kind::Runtime, State::Needed, tr!("DXVK, VKD3D and other tools"), tools.clone());
        item.id = format!("{}#tools", tools.display());
        item.paths = parts;
        out.push(item);
    }
    let umu = ctx.home.join(".local/share/umu");
    if umu.is_dir() {
        out.push(Item::new(Group::Builds, Kind::Runtime, State::Needed, tr!("Steam Linux Runtime (umu)"), umu));
    }
    out
}

fn is_builds_dir(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n == "proton" || n == "wine" || n == "game-porting-toolkit")
}
