use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use heronite_data::clients::Client;
use heronite_data::{game_config, Library};
use heronite_i18n::tr;
use heronite_launch::steam::SteamLocator;
use heronite_wine::WineVersionInfo;
use serde_json::Value;

use crate::{Ctx, Group, Item, Kind, State};

/// A build the Wine Manager installed, and what runs on it.
#[derive(Clone, Debug)]
pub struct Build {
    pub release: WineVersionInfo,
    pub dir: PathBuf,
    /// Games without a build of their own run on it.
    pub default: bool,
    /// Collection keys of the installed games set to it.
    pub games: Vec<String>,
    /// The store clients set to it: their games run with it too.
    pub clients: Vec<Client>,
    /// Steam runs a game with it.
    pub steam: bool,
}

/// The installed builds of the Wine Manager. Blocking (reads the games' settings).
pub fn installed(ctx: &Ctx, lib: &Library) -> Vec<Build> {
    builds(ctx, lib, &ctx.steam())
}

fn builds(ctx: &Ctx, lib: &Library, steam: &SteamLocator) -> Vec<Build> {
    let default = heronite_wine::default::current(&ctx.data_paths).map(|w| PathBuf::from(w.bin));
    let users = game_builds(ctx, lib, default.as_deref());
    let by_client = client_builds(ctx);
    let steam_config = fs::read_to_string(steam.steam_path.join("config/config.vdf")).unwrap_or_default();
    heronite_wine::store::read_releases(&ctx.data_paths)
        .into_iter()
        .filter(|r| r.installed())
        .filter_map(|release| {
            let dir = PathBuf::from(release.install_dir.as_deref()?);
            dir.is_dir().then_some((release, dir))
        })
        .map(|(release, dir)| Build {
            release,
            default: default.as_deref().is_some_and(|bin| bin.starts_with(&dir)),
            games: users.iter().filter(|(bin, _)| bin.starts_with(&dir)).flat_map(|(_, keys)| keys.clone()).collect(),
            clients: by_client.iter().filter(|(bin, _)| bin.starts_with(&dir)).map(|(_, c)| *c).collect(),
            steam: steam_names(&dir).iter().any(|n| steam_config.contains(&format!("\"{n}\""))),
            dir,
        })
        .collect()
}

pub(crate) fn items(ctx: &Ctx, lib: &Library, steam: &SteamLocator) -> Vec<Item> {
    let mut out: Vec<Item> = builds(ctx, lib, steam)
        .into_iter()
        .map(|b| {
            let mut games = b.games;
            // A client's games run with its build.
            games.extend(
                lib.games.iter().filter(|g| g.installed && g.client().is_some_and(|c| b.clients.contains(&c))).map(|g| g.key.clone()),
            );
            let state = if b.default || b.steam || !games.is_empty() || !b.clients.is_empty() { State::InUse } else { State::Unused };
            let version = b.release.version;
            let mut item = Item::new(Group::Builds, Kind::Build { version: version.clone(), default: b.default }, state, version, b.dir);
            item.games = games;
            item.clients = b.clients.iter().map(|c| c.name().to_string()).collect();
            item.source = Some(b.release.kind).filter(|k| !k.is_empty());
            item
        })
        .collect();
    out.extend(runtimes(ctx));
    out
}

fn game_builds(ctx: &Ctx, lib: &Library, default: Option<&Path>) -> Vec<(PathBuf, Vec<String>)> {
    // Xbox may pick a compatible build when its own or the global Wine
    // setting points at an ordinary Wine. Don't offer that build for cleanup.
    let xodus = std::cell::LazyCell::new(|| heronite_wine::list_xodus_installations(&ctx.data_paths));
    let mut by_bin: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for g in lib.games.iter().filter(|g| g.installed) {
        let mut bin = build_of(ctx, &g.app_name);
        if g.is_xbox_pc() {
            let configured = bin.as_deref().or(default);
            bin = xodus.iter().find(|w| Some(Path::new(&w.bin)) == configured).or_else(|| xodus.first()).map(|w| PathBuf::from(&w.bin));
        }
        if let Some(bin) = bin {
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use heronite_data::{AppPaths, DataPaths};
    use serde_json::json;

    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn an_automatically_selected_xodus_wine_is_in_use() {
        use heronite_data::models::{LocalGameMeta, LocalMetaFile};
        use heronite_data::{json_store, xbox};
        use heronite_wine::store;

        let tmp = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(tmp.path().join("data"));
        let ctx = Ctx { app: AppPaths::for_data(&paths), data_paths: paths.clone(), home: tmp.path().into(), updating: false };
        let dir = paths.tools_dir().join("wine/Xodus-Wine-abcdef0");
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("REVISION"), "abcdef0123456789abcdef0123456789abcdef01").unwrap();
        for name in ["wine", "wineserver"] {
            let path = dir.join("bin").join(name);
            heronite_data::temps::write_atomic(&path, b"test", Some(0o700)).unwrap();
        }
        store::register_xodus(&paths).unwrap();
        store::register_xodus(&paths).unwrap();
        assert_eq!(store::read_releases(&paths).len(), 1);
        let app = "xbox_pc_9nkx70bbcdrn";
        let mut file = LocalMetaFile::default();
        let mut meta = LocalGameMeta {
            app_name: app.into(),
            runner: "sideload".into(),
            source: xbox::SOURCE.into(),
            launch_kind: xbox::LAUNCH_KIND.into(),
            store_game_id: Some("pc_9NKX70BBCDRN".into()),
            ..Default::default()
        };
        meta.extra.insert(xbox::STORE_ID_KEY.into(), json!("9NKX70BBCDRN"));
        file.games.insert(app.into(), meta);
        json_store::write(&paths.local_meta(), &file).unwrap();
        json_store::write(
            &paths.root.join("sideload_apps/library.json"),
            &json!({"games":[{
                "app_name":app,"runner":"sideload","title":"PC game","is_installed":true,"install":{"platform":"Windows"}
            }]}),
        )
        .unwrap();
        let lib = Library::load(&paths).unwrap();
        let rows = installed(&ctx, &lib);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].games, [format!("sideload_{app}")]);
    }

    #[test]
    fn a_build_knows_what_runs_on_it() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let ctx = Ctx {
            data_paths: DataPaths::at(r.join("data")),
            app: AppPaths { config: r.join("cfg"), cache: r.join("cache") },
            home: r.join("home"),
            updating: false,
        };
        let write = |p: PathBuf, v: Value| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, v.to_string()).unwrap();
        };
        let tools = ctx.data_paths.tools_dir();
        let build = |v: &str| {
            let dir = tools.join("proton").join(v);
            write(dir.join("proton"), json!(""));
            (dir.clone(), json!({ "bin": dir.join("proton"), "name": v, "type": "proton" }))
        };
        let ((a, wine_a), (b, wine_b), (idle, _)) = (build("A"), build("B"), build("Idle"));
        let release = |v: &str, dir: &Path| json!({ "version": v, "type": "GE-Proton", "isInstalled": true, "installDir": dir });
        write(
            heronite_wine::store::store_path(&ctx.data_paths),
            json!({ "wine-releases": [release("A", &a), release("B", &b), release("Idle", &idle), release("Gone", &r.join("gone"))] }),
        );
        write(ctx.data_paths.global_config(), json!({ "defaultSettings": { "wineVersion": wine_a }, "version": "v0" }));
        let app = Client::BattleNet.config_app();
        write(ctx.data_paths.game_config("g"), json!({ "g": { "wineVersion": wine_b.clone() } }));
        write(ctx.data_paths.game_config(app), json!({ app: { "wineVersion": wine_b } }));
        write(
            ctx.data_paths.root.join("sideload_apps/library.json"),
            json!({ "games": [{ "app_name": "g", "title": "G", "runner": "sideload", "is_installed": true, "install": { "platform": "Windows" } }] }),
        );
        let lib = Library::load(&ctx.data_paths).unwrap();
        let steam = r.join("steam");
        write(steam.join("config/config.vdf"), json!({ "CompatToolMapping": { "1": { "name": "B" } } }));
        let mut locator = ctx.steam();
        locator.steam_path = steam;

        let found = builds(&ctx, &lib, &locator);
        let row = |v: &str| found.iter().find(|b| b.release.version == v).unwrap();
        assert_eq!(found.len(), 3, "a build whose folder is gone is not there");
        assert!(row("A").default && row("A").games.is_empty() && !row("A").steam);
        assert_eq!(row("B").games, ["sideload_g"]);
        assert_eq!(row("B").clients, [Client::BattleNet]);
        assert!(row("B").steam && !row("B").default);
        let free: Vec<_> = items(&ctx, &lib, &locator).into_iter().filter(|i| i.state == State::Unused).map(|i| i.title).collect();
        assert_eq!(free, ["Idle"], "only what nothing runs on can go");
    }
}
