//! Frame generation in the launch options: lsfg-vk 2's variables, or MAKO's
//! variables with its `mako-launch` right before `%command%` (upstream's
//! Steam usage). One method at a time ([`Method`]); MAKO wins.

use std::path::Path;

use heronite_launch::frame_gen::Method;
use heronite_launch::lsfg::{self, Layer};
use heronite_launch::mako::{self, Quality};
use heronite_launch::settings::GameSettings;
use serde_json::{json, Value};

use super::{base_name, Settings};

const LAUNCHER_NAME: &str = "mako-launch";

/// The frame generation keys at their defaults.
pub(super) fn defaults(s: &mut Settings) {
    for key in [lsfg::KEY_ENABLED, lsfg::KEY_PERFORMANCE, lsfg::KEY_HDR] {
        s.insert(key.into(), Value::Bool(false));
    }
    s.insert(lsfg::KEY_MULTIPLIER.into(), json!(lsfg::DEFAULT_MULTIPLIER));
    s.insert(lsfg::KEY_FLOW_SCALE.into(), json!(lsfg::DEFAULT_FLOW_SCALE));
    for key in [lsfg::KEY_PROFILE, lsfg::KEY_DLL, mako::KEY_DIR] {
        s.insert(key.into(), Value::String(String::new()));
    }
    for key in [mako::KEY_ENABLED, mako::KEY_ADAPTIVE, mako::KEY_HDR, mako::KEY_OVERLAY] {
        s.insert(key.into(), Value::Bool(false));
    }
    s.insert(mako::KEY_MULTIPLIER.into(), json!(mako::DEFAULT_MULTIPLIER));
    s.insert(mako::KEY_TARGET_FPS.into(), json!(mako::DEFAULT_TARGET_FPS));
    s.insert(mako::KEY_MAX_MULTIPLIER.into(), json!(mako::DEFAULT_MAX_MULTIPLIER));
    s.insert(mako::KEY_QUALITY.into(), json!(Quality::default().id()));
    s.insert(mako::KEY_FLOW_SCALE.into(), json!(mako::DEFAULT_FLOW_SCALE));
}

/// Splits our `mako-launch` (optionally followed by `--`) off the end of
/// `wrappers`: `(the other wrappers, its word)`. Ours only with `MAKO_ENV=1`
/// in `env` and as the innermost wrapper; anywhere else it is someone else's
/// setup and stays an unknown wrapper.
pub(super) fn take_launcher<'a>(wrappers: &'a [String], env: &[(String, String)]) -> (&'a [String], Option<&'a str>) {
    let by_env = env.iter().any(|(k, v)| k == "MAKO_ENV" && v == "1");
    let end = match wrappers {
        [.., w, dashes] if dashes == "--" && base_name(w) == LAUNCHER_NAME => wrappers.len() - 2,
        [.., w] if base_name(w) == LAUNCHER_NAME => wrappers.len() - 1,
        _ => return (wrappers, None),
    };
    if !by_env {
        return (wrappers, None);
    }
    (&wrappers[..end], Some(wrappers[end].as_str()))
}

/// Takes the frame generation variables this module writes out of `env`.
/// `launcher`: the word [`take_launcher`] took.
pub(super) fn read(env: &mut Vec<(String, String)>, launcher: Option<&str>, s: &mut Settings) {
    read_lsfg(env, s);
    if let Some(launcher) = launcher {
        read_mako(env, launcher, s);
    }
}

/// `LSFGVK_ENV=1` with the values, or `LSFGVK_PROFILE`. A value the panel
/// cannot show stays a plain variable.
fn read_lsfg(env: &mut Vec<(String, String)>, s: &mut Settings) {
    let profile = last(env, "LSFGVK_PROFILE").filter(|p| !p.is_empty());
    let by_env = last(env, "LSFGVK_ENV").as_deref() == Some("1");
    if !by_env && profile.is_none() {
        return;
    }
    keep_last(env, "LSFGVK_");
    let get = |k: &str| last(env, k);
    let mut taken: Vec<&str> = vec!["LSFGVK_ENV", "LSFGVK_PROFILE"];
    s.insert(lsfg::KEY_ENABLED.into(), Value::Bool(true));
    if let Some(dll) = get("LSFGVK_DLL_PATH").filter(|d| !d.is_empty()) {
        s.insert(lsfg::KEY_DLL.into(), Value::String(dll));
        taken.push("LSFGVK_DLL_PATH");
    }
    match profile {
        // With both, lsfg-vk uses the variables.
        Some(p) if !by_env => {
            s.insert(lsfg::KEY_PROFILE.into(), Value::String(p));
        }
        _ => {
            if let Some(n) = get("LSFGVK_MULTIPLIER").and_then(|v| v.parse::<u32>().ok()).filter(|n| lsfg::MULTIPLIERS.contains(n)) {
                s.insert(lsfg::KEY_MULTIPLIER.into(), json!(n));
                taken.push("LSFGVK_MULTIPLIER");
            }
            if let Some(pct) = percent(get("LSFGVK_FLOW_SCALE")).filter(|p| (25..=100).contains(p)) {
                s.insert(lsfg::KEY_FLOW_SCALE.into(), json!(pct));
                taken.push("LSFGVK_FLOW_SCALE");
            }
            if let Some(v @ ("0" | "1")) = get("LSFGVK_PERFORMANCE_MODE").as_deref() {
                s.insert(lsfg::KEY_PERFORMANCE.into(), Value::Bool(v == "1"));
                taken.push("LSFGVK_PERFORMANCE_MODE");
            }
            if get("LSFGVK_COLOR_SPACE").as_deref() == Some("hdr10") && get("LSFGVK_TRANSFER_FUNCTION").as_deref() == Some("pq") {
                s.insert(lsfg::KEY_HDR.into(), Value::Bool(true));
                taken.extend(["LSFGVK_COLOR_SPACE", "LSFGVK_TRANSFER_FUNCTION"]);
            }
        }
    }
    env.retain(|(k, _)| !taken.contains(&k.as_str()));
}

/// `MAKO_ENV=1` with the values of [`mako::env_for_dir`]. A value the panel
/// cannot show stays a plain variable; only the variables of the line's mode
/// (Fixed or Adaptive) are read.
fn read_mako(env: &mut Vec<(String, String)>, launcher: &str, s: &mut Settings) {
    keep_last(env, "MAKO_");
    let get = |k: &str| last(env, k);
    let mut taken: Vec<&str> = vec!["MAKO_ENV"];
    s.insert(mako::KEY_ENABLED.into(), Value::Bool(true));
    if let Some(dir) = mako::dir_of_launcher(Path::new(launcher)) {
        s.insert(mako::KEY_DIR.into(), Value::String(dir.to_string_lossy().into_owned()));
    }
    let mut switch = |var: &'static str, key: &str, taken: &mut Vec<&str>| {
        if let Some(v @ ("0" | "1")) = get(var).as_deref() {
            s.insert(key.into(), Value::Bool(v == "1"));
            taken.push(var);
        }
    };
    switch("MAKO_ADAPTIVE", mako::KEY_ADAPTIVE, &mut taken);
    switch("MAKO_OVERLAY", mako::KEY_OVERLAY, &mut taken);
    let choice = |var: &str, choices: &[u32]| get(var).and_then(|v| v.parse::<u32>().ok()).filter(|n| choices.contains(n));
    let numbers: &[(&str, &str, &[u32])] = if s.get(mako::KEY_ADAPTIVE) == Some(&Value::Bool(true)) {
        &[
            ("MAKO_TARGET_FPS", mako::KEY_TARGET_FPS, &mako::TARGET_FPS),
            ("MAKO_ADAPTIVE_MAX_MULTIPLIER", mako::KEY_MAX_MULTIPLIER, &mako::MULTIPLIERS),
        ]
    } else {
        &[("MAKO_MULTIPLIER", mako::KEY_MULTIPLIER, &mako::MULTIPLIERS)]
    };
    for (var, key, choices) in numbers {
        if let Some(n) = choice(var, choices) {
            s.insert((*key).into(), json!(n));
            taken.push(*var);
        }
    }
    if let Some(q) = get("MAKO_FG_MODE").and_then(|v| Quality::ALL.into_iter().find(|q| q.id() == v)) {
        s.insert(mako::KEY_QUALITY.into(), json!(q.id()));
        taken.push("MAKO_FG_MODE");
    }
    if let Some(pct) = percent(get("MAKO_FLOW_SCALE")).filter(|p| mako::FLOW_SCALES.contains(p)) {
        s.insert(mako::KEY_FLOW_SCALE.into(), json!(pct));
        taken.push("MAKO_FLOW_SCALE");
    }
    let config = get("MAKO_LAUNCH_CONFIG").unwrap_or_default();
    // As a path: its folder is joined the way of the system that wrote it.
    let file = Path::new(&config).file_name().and_then(|f| f.to_str()).unwrap_or_default();
    if let Some(hdr) = [false, true].into_iter().find(|hdr| file == mako::launcher_config_name(*hdr)) {
        s.insert(mako::KEY_HDR.into(), Value::Bool(hdr));
        taken.push("MAKO_LAUNCH_CONFIG");
    }
    env.retain(|(k, _)| !taken.contains(&k.as_str()));
}

/// The value the game gets: the last one.
fn last(env: &[(String, String)], key: &str) -> Option<String> {
    env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

/// Drops the variables starting with `prefix` that a later one of the same
/// name hides. A value the panel cannot show stays after ours when the line
/// is written again: read back, only it is kept.
fn keep_last(env: &mut Vec<(String, String)>, prefix: &str) {
    let mut seen: Vec<String> = Vec::new();
    let mut kept: Vec<(String, String)> = Vec::new();
    for (k, v) in env.drain(..).rev() {
        if k.starts_with(prefix) {
            if seen.contains(&k) {
                continue;
            }
            seen.push(k.clone());
        }
        kept.push((k, v));
    }
    kept.reverse();
    *env = kept;
}

/// `0.75` as `75`.
fn percent(value: Option<String>) -> Option<u32> {
    value.and_then(|v| v.parse::<f32>().ok()).map(|f| (f * 100.0).round() as u32)
}

/// What the chosen method writes: its variables, in order, and the wrapper
/// that goes right before `%command%`.
pub(super) fn build(settings: &Settings, g: &GameSettings) -> (Vec<(String, String)>, Option<String>) {
    match Method::of_settings(g) {
        Method::Off => (Vec::new(), None),
        Method::Lsfg => {
            let dll = settings.get(lsfg::KEY_DLL).and_then(Value::as_str).filter(|d| !d.is_empty());
            let vars = lsfg::env_for(&g.lsfg, Layer::V2, dll, !g.lsfg.profile.is_empty());
            (lead_first(vars, &["LSFGVK_ENV", "LSFGVK_PROFILE"]), None)
        }
        Method::Mako => {
            // Without the folder there is no launcher to name.
            let Some(dir) = settings.get(mako::KEY_DIR).and_then(Value::as_str).filter(|d| !d.is_empty()).map(Path::new) else {
                return (Vec::new(), None);
            };
            let vars = mako::env_for_dir(&g.mako, dir);
            (lead_first(vars, &["MAKO_ENV"]), Some(mako::launcher_in(dir).to_string_lossy().into_owned()))
        }
    }
}

/// `lead` first: they say what the other variables are.
fn lead_first(vars: heronite_launch::env::Env, lead: &[&str]) -> Vec<(String, String)> {
    let (first, rest): (Vec<_>, Vec<_>) = vars.into_iter().partition(|(k, _)| lead.contains(&k.as_str()));
    first.into_iter().chain(rest).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{build, defaults, parse, quote, Parsed};
    use super::*;

    const WRAP: &str = "/data/tools/bin/heronite-steam-wrap";
    const DIR: &str = "/data/tools/mako";

    fn roundtrip(line: &str) -> String {
        let p = parse(line);
        assert!(p.editable, "{line}");
        build(&p.settings, WRAP)
    }

    fn env(p: &Parsed) -> Vec<(String, String)> {
        GameSettings::from_map(&p.settings, "").env_options
    }

    /// As written in the line (quoted when needed).
    fn launcher(dir: &str) -> String {
        quote(&mako::launcher_in(Path::new(dir)).to_string_lossy())
    }

    fn config(dir: &str, hdr: bool) -> String {
        quote(&mako::launcher_config_in(Path::new(dir), hdr).to_string_lossy())
    }

    /// The settings with MAKO on in [`DIR`] and `extra` set.
    fn mako_on(extra: Value) -> Settings {
        let mut s = defaults();
        s.insert(mako::KEY_ENABLED.into(), json!(true));
        s.insert(mako::KEY_DIR.into(), json!(DIR));
        s.extend(extra.as_object().unwrap().clone());
        s
    }

    #[test]
    fn lsfg_reads_back() {
        let ours = "LSFGVK_ENV=1 LSFGVK_FLOW_SCALE=0.75 LSFGVK_MULTIPLIER=3 LSFGVK_PERFORMANCE_MODE=1 %command%";
        let p = parse(ours);
        assert_eq!(p.settings["heroniteLsfg"], true);
        assert_eq!(p.settings["heroniteLsfgMultiplier"], 3);
        assert_eq!(p.settings["heroniteLsfgFlowScale"], 75);
        assert_eq!(p.settings["heroniteLsfgPerformance"], true);
        assert!(env(&p).is_empty());
        assert_eq!(roundtrip(ours), ours);
        let hdr = "LSFGVK_ENV=1 LSFGVK_COLOR_SPACE=hdr10 LSFGVK_DLL_PATH=/d/lsfg-vk.dll LSFGVK_FLOW_SCALE=1.00 \
                   LSFGVK_MULTIPLIER=2 LSFGVK_PERFORMANCE_MODE=0 LSFGVK_TRANSFER_FUNCTION=pq %command%";
        assert_eq!(roundtrip(hdr), hdr);
        let profile = "LSFGVK_PROFILE='4x FG' %command%";
        assert_eq!(parse(profile).settings["heroniteLsfgProfile"], "4x FG");
        assert_eq!(roundtrip(profile), profile);
        // Values the panel cannot show stay plain variables.
        let odd = parse("LSFGVK_ENV=1 LSFGVK_MULTIPLIER=12 LSFGVK_COLOR_SPACE=scrgb %command%");
        assert_eq!(odd.settings["heroniteLsfgMultiplier"], 2);
        assert_eq!(env(&odd), [("LSFGVK_MULTIPLIER".into(), "12".into()), ("LSFGVK_COLOR_SPACE".into(), "scrgb".into())]);
        // Written after ours they win, and read back the same.
        let again = build(&odd.settings, WRAP);
        assert!(again.ends_with("LSFGVK_MULTIPLIER=12 LSFGVK_COLOR_SPACE=scrgb %command%"), "{again}");
        assert_eq!(parse(&again).settings, odd.settings);
        // Without LSFGVK_ENV the variables are someone else's.
        assert_eq!(parse("LSFGVK_MULTIPLIER=3 %command%").settings["heroniteLsfg"], false);
    }

    #[test]
    fn mako_fixed_and_adaptive_read_back() {
        let fixed = build(&mako_on(json!({"heroniteMakoMultiplier": 3, "heroniteMakoFlowScale": 65})), WRAP);
        assert_eq!(
            fixed,
            format!(
                "MAKO_ENV=1 MAKO_ADAPTIVE=0 MAKO_FG_MODE=balanced MAKO_FLOW_SCALE=0.65 MAKO_LAUNCH_CONFIG={} \
                 MAKO_MULTIPLIER=3 MAKO_OVERLAY=0 {} %command%",
                config(DIR, false),
                launcher(DIR)
            )
        );
        let p = parse(&fixed);
        assert!(env(&p).is_empty() && p.settings["wrapperOptions"] == json!([]));
        assert_eq!(p.settings, mako_on(json!({"heroniteMakoMultiplier": 3, "heroniteMakoFlowScale": 65})));
        assert_eq!(roundtrip(&fixed), fixed);

        let adaptive = mako_on(json!({
            "heroniteMakoAdaptive": true, "heroniteMakoTargetFps": 144, "heroniteMakoMaxMultiplier": 4,
            "heroniteMakoQuality": "extra-performance", "heroniteMakoHdr": true, "heroniteMakoOverlay": true
        }));
        let line = build(&adaptive, WRAP);
        assert_eq!(
            line,
            format!(
                "MAKO_ENV=1 MAKO_ADAPTIVE=1 MAKO_ADAPTIVE_MAX_MULTIPLIER=4 MAKO_FG_MODE=extra-performance MAKO_FLOW_SCALE=0.80 \
                 MAKO_LAUNCH_CONFIG={} MAKO_OVERLAY=1 MAKO_TARGET_FPS=144 {} %command%",
                config(DIR, true),
                launcher(DIR)
            )
        );
        assert_eq!(parse(&line).settings, adaptive);
        // HDR off again: the other launcher file.
        let mut sdr = adaptive.clone();
        sdr.insert(mako::KEY_HDR.into(), json!(false));
        assert!(build(&sdr, WRAP).contains(&format!("MAKO_LAUNCH_CONFIG={} ", config(DIR, false))));
        assert_eq!(parse(&build(&sdr, WRAP)).settings, sdr);
    }

    #[test]
    fn mako_launch_is_the_innermost_wrapper() {
        let mut s = mako_on(json!({
            "showMangohud": true, "useGameMode": true, "beforeLaunchScriptPath": "/s/b.sh",
            "wrapperOptions": [{"exe": "strangle", "args": "60"}],
            "gamescope": {"enableUpscaling": true, "windowType": "fullscreen"}
        }));
        let line = build(&s, WRAP);
        assert!(
            line.ends_with(&format!(
                "{WRAP} --before /s/b.sh -- gamescope -f --mangoapp -- strangle 60 gamemoderun {} %command%",
                launcher(DIR)
            )),
            "{line}"
        );
        assert_eq!(roundtrip(&line), line);
        s.insert("gamescope".into(), json!({"enableUpscaling": false}));
        let line = build(&s, WRAP);
        assert!(line.ends_with(&format!("strangle 60 mangohud gamemoderun {} %command%", launcher(DIR))), "{line}");
        assert_eq!(roundtrip(&line), line);
        // Upstream's `--` after it is optional: read, not written back.
        let dashes = line.replace(" %command%", " -- %command%");
        assert_eq!(parse(&dashes).settings, parse(&line).settings);
        assert_eq!(roundtrip(&dashes), line);
    }

    #[test]
    fn odd_mako_values_stay_variables() {
        let line = format!(
            "MAKO_ENV=1 MAKO_ADAPTIVE=0 MAKO_MULTIPLIER=7 MAKO_FG_MODE=ultra MAKO_FLOW_SCALE=0.33 MAKO_OVERLAY=yes \
             MAKO_TARGET_FPS=144 MAKO_LAUNCH_CONFIG=/home/u/my.conf MAKO_FRAME_GENERATION_MODEL=x {} %command%",
            launcher(DIR)
        );
        let p = parse(&line);
        assert_eq!(p.settings[mako::KEY_ENABLED], true);
        assert_eq!((&p.settings[mako::KEY_MULTIPLIER], &p.settings[mako::KEY_QUALITY]), (&json!(2), &json!("balanced")));
        let plain: Vec<String> = env(&p).into_iter().map(|(k, _)| k).collect();
        assert_eq!(
            plain,
            [
                "MAKO_MULTIPLIER",
                "MAKO_FG_MODE",
                "MAKO_FLOW_SCALE",
                "MAKO_OVERLAY",
                "MAKO_TARGET_FPS",
                "MAKO_LAUNCH_CONFIG",
                "MAKO_FRAME_GENERATION_MODEL"
            ]
        );
        // Written after ours, the user's values win.
        let again = roundtrip(&line);
        assert!(again.ends_with(&format!("MAKO_FRAME_GENERATION_MODEL=x {} %command%", launcher(DIR))), "{again}");
        assert_eq!(parse(&again).settings, p.settings);
    }

    #[test]
    fn mako_launch_without_mako_env_is_someone_elses() {
        for line in ["MAKO_MULTIPLIER=3 /opt/mako/current/bin/mako-launch %command%", "MAKO_ENV=0 mako-launch -- %command%"] {
            let p = parse(line);
            assert_eq!(p.settings[mako::KEY_ENABLED], false, "{line}");
            assert_eq!(p.settings[mako::KEY_DIR], "");
            assert_eq!(env(&p).len(), 1);
            assert_eq!(p.settings["wrapperOptions"].as_array().unwrap().len(), 1);
            assert_eq!(roundtrip(line), line);
        }
        // Not innermost: not ours either, and kept where it is.
        let outer = format!("MAKO_ENV=1 {} gamemoderun %command%", launcher(DIR));
        let p = parse(&outer);
        assert_eq!(p.settings[mako::KEY_ENABLED], false);
        let exe = mako::launcher_in(Path::new(DIR)).to_string_lossy().into_owned();
        assert_eq!(p.settings["wrapperOptions"], json!([{"exe": exe, "args": ""}]));
        assert_eq!(roundtrip(&outer), outer);
        // Another folder's launcher: MAKO, without our folder.
        let p = parse("MAKO_ENV=1 MAKO_MULTIPLIER=4 /usr/bin/mako-launch %command%");
        assert_eq!((&p.settings[mako::KEY_ENABLED], &p.settings[mako::KEY_DIR]), (&json!(true), &json!("")));
        assert_eq!(p.settings[mako::KEY_MULTIPLIER], 4);
    }

    #[test]
    fn mako_wins_over_lsfg_and_off_removes_it() {
        let mut s = mako_on(json!({"heroniteLsfg": true, "heroniteLsfgMultiplier": 3, "useGameMode": true}));
        let line = build(&s, WRAP);
        assert!(line.starts_with("MAKO_ENV=1 ") && !line.contains("LSFGVK"), "{line}");
        // Off: nothing of MAKO left.
        let mut read = parse(&line).settings;
        read.insert(mako::KEY_ENABLED.into(), json!(false));
        assert_eq!(build(&read, WRAP), "gamemoderun %command%");
        // Lossless Scaling chosen: as before, no MAKO.
        read.insert(lsfg::KEY_ENABLED.into(), json!(true));
        assert_eq!(
            build(&read, WRAP),
            "LSFGVK_ENV=1 LSFGVK_FLOW_SCALE=1.00 LSFGVK_MULTIPLIER=2 LSFGVK_PERFORMANCE_MODE=0 gamemoderun %command%"
        );
        // No folder: nothing valid to write.
        s.insert(mako::KEY_DIR.into(), json!(""));
        s.insert(lsfg::KEY_ENABLED.into(), json!(false));
        assert_eq!(build(&s, WRAP), "gamemoderun %command%");
    }

    #[test]
    fn a_folder_with_spaces_is_quoted_and_reads_back() {
        let dir = "/home/u/My Games/tools/mako";
        let mut s = mako_on(json!({}));
        s.insert(mako::KEY_DIR.into(), json!(dir));
        let line = build(&s, WRAP);
        assert!(launcher(dir).starts_with(['\'', '"']) && line.contains(&format!(" {} %command%", launcher(dir))), "{line}");
        assert!(line.contains(&format!("MAKO_LAUNCH_CONFIG={}", config(dir, false))), "{line}");
        let p = parse(&line);
        assert!(p.editable && env(&p).is_empty());
        assert_eq!(p.settings, s);
    }
}
