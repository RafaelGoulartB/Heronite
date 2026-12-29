use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_mods::apply::merge_dll_overrides;
use heronite_mods::ModList;
use heronite_steam::{options, Access, Change};

use super::{ModsEvent, ModsService};
use gpui_kit::*;

const VAR: &str = "WINEDLLOVERRIDES";

/// The proxy DLLs the enabled mods need when the game plays with mods.
pub(super) fn wanted(list: &ModList) -> Vec<String> {
    if !list.active || cfg!(windows) {
        return Vec::new();
    }
    let mut dlls: Vec<String> = heronite_mods::layers::enabled_layers(list)
        .iter()
        .flat_map(|layer| layer.dll_overrides().iter().map(|d| d.to_lowercase()))
        .collect();
    dlls.sort();
    dlls.dedup();
    dlls
}

/// Where each word of the line starts and ends, quotes kept together.
fn words(line: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let (mut start, mut quote) = (None, None::<char>);
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => {
                quote = Some(c);
                start.get_or_insert(i);
            }
            (None, c) if c.is_whitespace() => {
                if let Some(s) = start.take() {
                    out.push((s, i));
                }
            }
            (None, _) => {
                start.get_or_insert(i);
            }
        }
    }
    if let Some(s) = start {
        out.push((s, line.len()));
    }
    out
}

/// The `WINEDLLOVERRIDES=` word of a launch options line: where it is and its value.
fn assignment(line: &str) -> Option<((usize, usize), String)> {
    words(line).into_iter().find_map(|(s, e)| {
        let word = &line[s..e];
        let value = word.strip_prefix(VAR)?.strip_prefix('=')?;
        let value = value.trim_matches(|c| c == '"' || c == '\'');
        Some(((s, e), value.to_string()))
    })
}

/// The DLLs of `wanted` the line does not already load as native.
fn missing(line: &str, wanted: &[String]) -> Vec<String> {
    let current = assignment(line).map(|(_, v)| v).unwrap_or_default();
    let native: Vec<String> = current
        .split(';')
        .filter_map(|entry| entry.split_once('='))
        .filter(|(_, mode)| mode.trim_start().starts_with('n'))
        .flat_map(|(modules, _)| {
            modules.split(',').map(|m| {
                let name = m.trim().to_ascii_lowercase();
                if let Some(stem) = name.strip_suffix(".dll") {
                    stem.to_string()
                } else {
                    name
                }
            })
        })
        .collect();
    wanted.iter().filter(|d| !native.contains(d)).cloned().collect()
}

/// `winhttp=n,b`: what Steam's launch options still need, if anything.
fn value_to_add(line: &str, wanted: &[String]) -> Option<String> {
    let missing = missing(line, wanted);
    (!missing.is_empty()).then(|| merge_dll_overrides(None, &missing))
}

/// The line with the overrides in it: the variable joins the one already there, or goes in front of the command (`%command%` is added to a line that only has arguments).
fn with_overrides(line: &str, add: &[String]) -> String {
    let line = line.trim();
    if let Some(((s, e), old)) = assignment(line) {
        let merged = merge_dll_overrides(Some(&old), add);
        return format!("{}{VAR}=\"{merged}\"{}", &line[..s], &line[e..]);
    }
    let value = merge_dll_overrides(None, add);
    let command = if line.contains(options::COMMAND) {
        line.to_string()
    } else if line.is_empty() {
        options::COMMAND.to_string()
    } else {
        format!("{} {line}", options::COMMAND)
    };
    format!("{VAR}=\"{value}\" {command}")
}

#[cfg(target_os = "linux")]
pub(super) fn overlay_prefix(layers: &std::path::Path, steam: bool) -> Result<Vec<String>, String> {
    use heronite_mods::deploy::kernel::{STEAM, WRAP};
    // Steam persists this path beyond the lifetime of an AppImage mount.
    let exe = if steam {
        crate::system::own_exe::own_executable().ok_or_else(|| "Cannot locate the Heronite executable".to_string())?
    } else {
        std::env::current_exe().map_err(|e| e.to_string())?
    };
    let path = |p: &std::path::Path| p.to_str().map(str::to_owned).ok_or_else(|| format!("Invalid UTF-8 path: {}", p.display()));
    Ok(vec![path(&exe)?, (if steam { STEAM } else { WRAP }).into(), path(layers)?, "--".into()])
}

fn kernel_prefix(paths: &DataPaths, game_key: &str, list: &ModList) -> Result<Vec<String>, String> {
    #[cfg(target_os = "linux")]
    if list.deployment_backend == heronite_mods::DeploymentBackend::KernelOverlayfs && list.applies() {
        return overlay_prefix(&heronite_mods::ModsRoot::default_for(paths).game(game_key).layers(), true);
    }
    let _ = (paths, game_key, list);
    Ok(Vec::new())
}

fn has_prefix(line: &str, prefix: &[String]) -> bool {
    prefix.is_empty()
        || shlex::split(line).is_some_and(|tokens| {
            tokens.iter().position(|t| t == options::COMMAND).is_some_and(|i| tokens[..i].windows(prefix.len()).any(|w| w == prefix))
        })
}

#[cfg(target_os = "linux")]
pub(super) fn require_kernel_wrapper(paths: &DataPaths, app_id: &str, game_key: &str) -> Result<(), String> {
    let prefix = overlay_prefix(&heronite_mods::ModsRoot::default_for(paths).game(game_key).layers(), true)?;
    let line = crate::services::steam_library::steam(paths).read(app_id)?.launch_options;
    if !has_prefix(&line, &prefix) {
        return Err(tr!(
            "Kernel OverlayFS needs a Steam launch option. Open Mods and choose “Add to Steam launch options” before playing."
        )
        .to_string());
    }
    Ok(())
}

fn with_prefix(line: &str, prefix: &[String]) -> Result<String, String> {
    if has_prefix(line, prefix) {
        return Ok(line.to_string());
    }
    let quoted = shlex::try_join(prefix.iter().map(String::as_str)).map_err(|e| e.to_string())?;
    let line = line.trim();
    let spans = words(line);
    if let Some(i) = spans.iter().position(|&(s, e)| line[s..e].trim_matches(['"', '\'']) == options::COMMAND) {
        // Replace our previous wrapper if Heronite or the mod store moved.
        let command = spans[i].0;
        let mut start = command;
        if let Some(previous) = i.checked_sub(prefix.len()) {
            let before = spans[previous].0;
            if shlex::split(&line[before..command])
                .is_some_and(|args| args.len() == prefix.len() && args.get(1) == prefix.get(1) && args.last() == prefix.last())
            {
                start = before;
            }
        }
        Ok(format!("{}{quoted} {}", &line[..start], &line[command..]))
    } else {
        Ok(format!("{quoted} {} {line}", options::COMMAND).trim_end().to_string())
    }
}

fn needed(line: &str, dlls: &[String], prefix: &[String]) -> Option<String> {
    let mut values = Vec::new();
    if let Some(value) = value_to_add(line, dlls) {
        values.push(value);
    }
    if !has_prefix(line, prefix) {
        values.push("kernel OverlayFS".into());
    }
    (!values.is_empty()).then(|| values.join(", "))
}

pub(super) fn missing_overrides(paths: &DataPaths, app_id: &str, game_key: &str, list: &ModList) -> Option<String> {
    let wanted = wanted(list);
    let prefix = kernel_prefix(paths, game_key, list).ok()?;
    if wanted.is_empty() && prefix.is_empty() {
        return None;
    }
    let snapshot = crate::services::steam_library::steam(paths).read(app_id).ok()?;
    needed(&snapshot.launch_options, &wanted, &prefix)
}

impl ModsService {
    pub(super) fn write_steam_overrides(&mut self, game_key: &str, cx: &mut Context<Self>) {
        let (Some(game), Some(shared)) = (self.games.get(game_key), self.shared.get(game_key).cloned()) else { return };
        let Some(app_id) = game.info.steam_app_id.clone().filter(|_| game.info.through_steam) else { return };
        let (paths, key, title) = (self.data_paths.clone(), game_key.to_string(), game.info.title.clone());
        cx.spawn(async move |this, cx| {
            let game_key = key.clone();
            let result = cx.background_spawn(async move { add_to_steam(&paths, &app_id, &game_key, &shared.list(), &title) }).await;
            this.update(cx, |s, cx| {
                let (message, error) = match result {
                    Ok(message) => {
                        cx.emit(ModsEvent::SteamOptionsChanged { game_key: key.clone() });
                        (message, false)
                    }
                    Err(message) => (message, true),
                };
                cx.emit(ModsEvent::Notice { game_key: key.clone(), message, error });
                s.recheck(&key, cx);
            })
            .ok();
        })
        .detach();
    }
}

/// Changes the launch options in Steam. The error says what to paste instead.
fn add_to_steam(paths: &DataPaths, app_id: &str, game_key: &str, list: &ModList, title: &str) -> Result<String, String> {
    let wanted = wanted(list);
    let steam = crate::services::steam_library::steam(paths);
    let snapshot = steam.read(app_id)?;
    let line = snapshot.launch_options;
    let prefix = kernel_prefix(paths, game_key, list)?;
    let Some(value) = needed(&line, &wanted, &prefix) else {
        return Ok(tr!("The launch options of {game} in Steam already have what the mods need", game = title).to_string());
    };
    let add = missing(&line, &wanted);
    let new_line = with_prefix(&line, &prefix)?;
    let new_line = if add.is_empty() { new_line } else { with_overrides(&new_line, &add) };
    let paste = tr!("In Steam, open the game's Properties and put this in the launch options: {line}", line = new_line);
    if !options::parse(&line).editable {
        return Err(tr!(
            "The launch options of {game} use shell syntax, which Heronite does not change. {paste}",
            game = title,
            paste = paste
        ));
    }
    match steam.apply(app_id, &Change { launch_options: Some(new_line), compat_tool: None }) {
        Ok(Access::Client) => Ok(tr!("Added {value} to the launch options of {game} in Steam", value = value, game = title)),
        Ok(_) => Ok(tr!(
            "Added {value} to the launch options of {game} in Steam; Steam reads them the next time it starts",
            value = value,
            game = title
        )),
        Err(e) => Err(tr!("Could not change the launch options in Steam: {error} {paste}", error = e, paste = paste)),
    }
}

#[cfg(test)]
mod tests {
    use super::{missing, value_to_add, with_overrides};

    #[test]
    fn overlay_wrapper_preserves_command_arguments_and_environment() {
        let prefix = dlls(&["/path with space/app", "--heronite-steam-overlay", "/layer dir", "--"]);
        for line in ["", "-fullscreen", "FOO=1 gamemoderun %command% -fullscreen"] {
            let wrapped = super::with_prefix(line, &prefix).unwrap();
            assert!(super::has_prefix(&wrapped, &prefix));
            assert_eq!(super::with_prefix(&wrapped, &prefix).unwrap(), wrapped);
            assert_eq!(wrapped.matches("%command%").count(), 1);
            assert!(wrapped.ends_with(if line.is_empty() { "%command%" } else { "%command% -fullscreen" }));
            let both = with_overrides(&wrapped, &dlls(&["dinput8"]));
            assert!(super::has_prefix(&both, &prefix));
            assert!(super::needed(&both, &dlls(&["dinput8"]), &prefix).is_none());
            let moved = dlls(&["/new/app", "--heronite-steam-overlay", "/new/layers", "--"]);
            let replaced = super::with_prefix(&wrapped, &moved).unwrap();
            assert_eq!(replaced, super::with_prefix(line, &moved).unwrap());
        }
    }

    fn dlls(names: &[&str]) -> Vec<String> {
        names.iter().map(|d| d.to_string()).collect()
    }

    #[test]
    fn only_dlls_not_loaded_as_native_are_missing() {
        let want = dlls(&["winhttp", "version"]);
        assert_eq!(missing("", &want), want);
        assert_eq!(missing("WINEDLLOVERRIDES=\"winhttp=n,b\" %command%", &want), dlls(&["version"]));
        assert_eq!(missing("WINEDLLOVERRIDES=\"winhttp,version=n,b\" %command%", &want), Vec::<String>::new());
        assert_eq!(missing("WINEDLLOVERRIDES=\"winhttp.dll,VERSION.DLL=n,b\" %command%", &want), Vec::<String>::new());
        assert_eq!(missing("WINEDLLOVERRIDES=\"winhttp=b\" %command%", &want), want);
        assert_eq!(value_to_add("", &want).as_deref(), Some("winhttp=n,b;version=n,b"));
        assert_eq!(value_to_add("WINEDLLOVERRIDES=\"winhttp,version=n,b\" %command%", &want), None);
    }

    #[test]
    fn the_variable_goes_in_front_of_the_command() {
        let add = dlls(&["winhttp"]);
        assert_eq!(with_overrides("", &add), "WINEDLLOVERRIDES=\"winhttp=n,b\" %command%");
        assert_eq!(
            with_overrides("gamemoderun %command% -windowed", &add),
            "WINEDLLOVERRIDES=\"winhttp=n,b\" gamemoderun %command% -windowed"
        );
        assert_eq!(with_overrides("-windowed", &add), "WINEDLLOVERRIDES=\"winhttp=n,b\" %command% -windowed");
    }

    #[test]
    fn an_existing_variable_is_joined_not_repeated() {
        let add = dlls(&["winhttp"]);
        let line = with_overrides("FOO=1 WINEDLLOVERRIDES=\"d3d9=b;winhttp=b\" %command%", &add);
        assert_eq!(line, "FOO=1 WINEDLLOVERRIDES=\"d3d9=b;winhttp=n,b\" %command%");
        assert_eq!(missing(&line, &add), Vec::<String>::new());
    }
}
