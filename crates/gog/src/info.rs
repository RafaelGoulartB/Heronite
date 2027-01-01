use std::collections::BTreeMap;

use anyhow::{anyhow, bail, Result};
use heronite_data::DataPaths;
use heronite_epic::cache_store::CacheStore;
use heronite_i18n::tr;
use heronite_launch::host::{run_mode, Os, RunMode};
use serde_json::Value;

use crate::cmd::{last_json_object, Cancel, Gogdl};
use crate::gamesdb::id_text;
use crate::library;

const CACHE: &str = "gog_install_info";
/// Hours-in-minutes lifespan of a saved answer.
const LIFESPAN_MINUTES: u64 = 60 * 6;

/// Bytes per language key; `"*"` is shared by every language.
pub type Sizes = BTreeMap<String, (u64, u64)>;

/// A DLC the account owns for the game.
#[derive(Debug, Clone, PartialEq)]
pub struct Dlc {
    pub id: String,
    pub title: String,
    /// `(download, disk)` bytes per language key.
    pub sizes: Sizes,
}

/// A build of the game's main branch that GOG still serves, newest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Build {
    /// What `gogdl download --build` takes.
    pub id: String,
    /// The version GOG shows, e.g. `1.5 (A)`; empty for some old builds.
    pub version_name: String,
    /// `YYYY-MM-DD` it was published, or empty.
    pub date: String,
}

impl Build {
    /// `1.5 (A)`, else `Build 3091`, for the version list.
    pub fn label(&self) -> String {
        if self.version_name.is_empty() {
            tr!("Build {id}", id = self.id)
        } else {
            self.version_name.clone()
        }
    }
}

/// The main-branch builds of `gogdl info`'s `builds` (GOG's content system
/// answer), in GOG's order: newest first.
fn parse_builds(doc: &Value) -> Vec<Build> {
    let Some(items) = doc.pointer("/builds/items").and_then(Value::as_array) else { return Vec::new() };
    items
        .iter()
        .filter(|b| b.get("branch").is_none_or(Value::is_null))
        .filter_map(|b| {
            Some(Build {
                id: id_text(b.get("build_id"))?,
                version_name: text(b, "version_name"),
                date: b.get("date_published").and_then(Value::as_str).and_then(|d| d.get(..10)).unwrap_or_default().to_string(),
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstallInfo {
    pub platform: String,
    pub languages: Vec<String>,
    pub dlcs: Vec<Dlc>,
    /// Empty for Linux installers.
    pub build_id: String,
    pub version_name: String,
    pub folder_name: String,
    /// `ETag` of the build manifest; empty for Linux installers.
    pub version_etag: String,
    /// Raw size table; Linux has just `"*"`.
    pub sizes: Sizes,
    /// Builds that can be installed instead of the latest (newest first); empty for Linux installers.
    pub builds: Vec<Build>,
}

fn bytes(v: Option<&Value>) -> u64 {
    v.and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.) as u64))).unwrap_or(0)
}

fn parse_sizes(v: Option<&Value>) -> Sizes {
    let Some(Value::Object(map)) = v else { return Sizes::new() };
    map.iter().map(|(lang, s)| (lang.clone(), (bytes(s.get("download_size")), bytes(s.get("disk_size"))))).collect()
}

fn text(doc: &Value, key: &str) -> String {
    id_text(doc.get(key)).unwrap_or_default()
}

impl InstallInfo {
    /// Reads the JSON `gogdl info` prints.
    pub fn parse(platform: &str, doc: &Value) -> Self {
        let linux = platform == "linux";
        let sizes = if linux {
            Sizes::from([("*".to_string(), (bytes(doc.get("download_size")), bytes(doc.get("disk_size"))))])
        } else {
            parse_sizes(doc.get("size"))
        };
        let dlcs = doc
            .get("dlcs")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|d| Some(Dlc { id: id_text(d.get("id"))?, title: text(d, "title"), sizes: parse_sizes(d.get("size")) }))
                    .collect()
            })
            .unwrap_or_default();
        let languages = doc
            .get("languages")
            .and_then(Value::as_array)
            .map(|l| l.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        Self {
            platform: platform.to_string(),
            languages,
            dlcs,
            build_id: text(doc, "buildId"),
            version_name: text(doc, "versionName"),
            folder_name: text(doc, "folder_name"),
            version_etag: text(doc, "versionEtag"),
            sizes,
            builds: parse_builds(doc),
        }
    }

    /// The folder gogdl creates below the chosen install path: the one it
    /// reports, else the game's id.
    pub fn install_folder<'a>(&'a self, app_name: &'a str) -> &'a str {
        if self.folder_name.is_empty() {
            app_name
        } else {
            &self.folder_name
        }
    }

    /// Linux installers have a single total for the arguments of `gogdl info`.
    /// The initial lookup uses the default installer without any DLC.
    pub fn needs_linux_size(&self, language: &str, dlcs: &[String]) -> bool {
        self.platform == "linux"
            && (!dlcs.is_empty()
                || (self.languages.len() > 1 && language != crate::ops::DEFAULT_LANGUAGE)
                || !matches!(self.sizes.get("*"), Some((1.., 1..))))
    }

    /// `(download, disk)` bytes for `language` with the given DLC ids.
    pub fn size_for(&self, language: &str, dlcs: &[String]) -> (u64, u64) {
        let add = |table: &Sizes| {
            let shared = table.get("*").copied().unwrap_or_default();
            let own = table.get(language).filter(|_| language != "*").copied().unwrap_or_default();
            (shared.0 + own.0, shared.1 + own.1)
        };
        let mut total = add(&self.sizes);
        for dlc in self.dlcs.iter().filter(|d| dlcs.contains(&d.id)) {
            let s = add(&dlc.sizes);
            total = (total.0 + s.0, total.1 + s.1);
        }
        total
    }

    /// The language to preselect: the first of `languages` matching `ui_lang`
    /// (`pt-BR` exactly, else any `pt-*`), else `en-US`, else the first.
    pub fn default_language(&self, ui_lang: &str) -> String {
        let ui = ui_lang.replace('_', "-");
        let primary = ui.split('-').next().unwrap_or("").to_ascii_lowercase();
        let by_primary = |l: &&String| !primary.is_empty() && l.split('-').next().is_some_and(|p| p.eq_ignore_ascii_case(&primary));
        self.languages
            .iter()
            .find(|l| l.eq_ignore_ascii_case(&ui))
            .or_else(|| self.languages.iter().find(by_primary))
            .or_else(|| self.languages.iter().find(|l| l.eq_ignore_ascii_case("en-US")))
            .or_else(|| self.languages.first())
            .cloned()
            .unwrap_or_else(|| "en-US".to_string())
    }
}

/// The platform argument of gogdl for an install platform name.
pub fn os_name(platform: &str) -> &'static str {
    match platform.to_ascii_lowercase().as_str() {
        "linux" => "linux",
        "osx" | "mac" | "macos" => "osx",
        _ => "windows",
    }
}

fn cache_key(app_name: &str, platform: &str, build: Option<&str>) -> String {
    match build {
        Some(build) => format!("{app_name}_{platform}_{build}"),
        None => format!("{app_name}_{platform}"),
    }
}

fn read_info(out: heronite_epic::cmd::Output, platform: &str) -> Result<Value> {
    if out.stderr.contains("Game doesn't support content system api") {
        bail!(tr!("This game cannot be installed for {platform}", platform = platform));
    }
    match last_json_object(&out.stdout) {
        Some(doc) if out.success() => Ok(doc),
        _ => {
            let why = out.error_lines();
            Err(anyhow!(if why.is_empty() {
                tr!("gogdl could not read the install information").to_string()
            } else {
                tr!("gogdl could not read the install information: {error}", error = why)
            }))
        }
    }
}

/// The selected Linux installer and its DLCs, using the download's options.
/// Keep this separate from the cached base game used to populate the choices.
pub fn linux_size(gogdl: &Gogdl, app_name: &str, language: &str, dlcs: &[String], cancel: &Cancel) -> Result<(u64, u64)> {
    let language = if language.is_empty() { crate::ops::DEFAULT_LANGUAGE } else { language };
    let mut args = vec!["info".into(), app_name.into(), "--os".into(), "linux".into(), "--lang".into(), language.into()];
    args.extend(crate::ops::dlc_args(dlcs));
    let doc = read_info(gogdl.run_with(&args, cancel, |_| {}, Some(std::time::Duration::from_secs(45)))?, "linux")?;
    installer_sizes(&doc).ok_or_else(|| anyhow!(tr!("gogdl could not read the install information")))
}

// A failed Linux installer lookup can exit successfully with zeros and
// empty language and DLC lists. Don't keep those lists for six hours.
fn installer_sizes(doc: &Value) -> Option<(u64, u64)> {
    let sizes = (bytes(doc.get("download_size")), bytes(doc.get("disk_size")));
    (sizes.0 > 0 && sizes.1 > 0).then_some(sizes)
}

/// Install information of the latest build, from the 6 hour cache when it has it.
pub fn install_info(paths: &DataPaths, gogdl: &Gogdl, app_name: &str, platform: &str) -> Result<InstallInfo> {
    install_info_of(paths, gogdl, app_name, platform, None)
}

/// [`install_info`] of `build` (`None`: the latest).
pub fn install_info_of(paths: &DataPaths, gogdl: &Gogdl, app_name: &str, platform: &str, build: Option<&str>) -> Result<InstallInfo> {
    let platform = os_name(platform);
    let cache = CacheStore::new(paths, CACHE, Some(LIFESPAN_MINUTES));
    if let Some(doc) = cache.get(&cache_key(app_name, platform, build)).filter(|doc| platform != "linux" || installer_sizes(doc).is_some())
    {
        return Ok(InstallInfo::parse(platform, &doc));
    }
    fresh(paths, gogdl, app_name, platform, build)
}

/// [`install_info`] asking gogdl again (after an update).
pub fn install_info_fresh(paths: &DataPaths, gogdl: &Gogdl, app_name: &str, platform: &str) -> Result<InstallInfo> {
    fresh(paths, gogdl, app_name, os_name(platform), None)
}

fn fresh(paths: &DataPaths, gogdl: &Gogdl, app_name: &str, platform: &str, build: Option<&str>) -> Result<InstallInfo> {
    let mut args = vec!["info", app_name, "--os", platform];
    if let Some(build) = build {
        args.extend(["--build", build]);
    }
    let doc = read_info(gogdl.run(&args)?, platform)?;
    let info = InstallInfo::parse(platform, &doc);
    if platform != "linux" || installer_sizes(&doc).is_some() {
        if let Err(err) = CacheStore::new(paths, CACHE, Some(LIFESPAN_MINUTES)).set(&cache_key(app_name, platform, build), doc) {
            log::warn!("saving the install information: {err:#}");
        }
    }
    Ok(info)
}

/// Platforms the game can be installed for and run here: a Linux build is not offered on Windows.
pub fn platforms(paths: &DataPaths, app_name: &str) -> Vec<String> {
    let mut out = vec!["windows".to_string()];
    let linux = library::game_info(paths, app_name).and_then(|g| g.get("is_linux_native").and_then(Value::as_bool)).unwrap_or(false);
    if linux {
        out.push("linux".into());
    }
    let runs = |p: &String| Os::from_name(p).is_some_and(|os| run_mode(os) != RunMode::Unavailable);
    if out.iter().any(runs) {
        out.retain(runs);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testing::*;
    use serde_json::json;

    fn windows_doc() -> Value {
        json!({
            "size": {"*": {"download_size": 1000, "disk_size": 3000}, "en-US": {"download_size": 200, "disk_size": 400}, "pt-BR": {"download_size": 50, "disk_size": 80}},
            "dlcs": [
                {"title": "Soundtrack", "id": "111", "size": {"*": {"download_size": 10, "disk_size": 20}}},
                {"title": "Expansion", "id": 222, "size": {"*": {"download_size": 100, "disk_size": 300}, "en-US": {"download_size": 1, "disk_size": 2}}}
            ],
            "buildId": "5555", "languages": ["en-US", "de-DE", "pt-BR"], "folder_name": "The Game",
            "dependencies": ["MSVC2010"], "versionEtag": "\"abc\"", "versionName": "2.1", "available_branches": [null], "builds": {}
        })
    }

    #[test]
    fn sizes_include_shared_files_one_language_and_just_the_selected_dlcs() {
        let info = InstallInfo::parse("windows", &windows_doc());
        assert!(!info.needs_linux_size("pt-BR", &["222".into()]));
        assert_eq!(info.size_for("pt-BR", &[]), (1050, 3080));
        assert_eq!(info.size_for("en-US", &["222".into()]), (1301, 3702));
        assert_eq!(info.size_for("de-DE", &["111".into()]), (1010, 3020));
        assert_eq!(info.size_for("*", &[]), (1000, 3000));
    }

    #[test]
    fn linux_info_uses_the_transfer_options_without_replacing_the_base_size() {
        let (dir, paths) = setup();
        let base = json!({"download_size": 100, "disk_size": 200, "languages":["en-US","de-DE"], "dlcs":[{"id":11},{"id":22}]});
        let tool = fake_tool(dir.path())
            .on(&["--with-dlcs"], Reply::new().out(r#"{"download_size":160,"disk_size":290}"#))
            .on(&["--skip-dlcs"], Reply::new().out(r#"{"download_size":120,"disk_size":220}"#))
            .otherwise(Reply::new().out(&base.to_string()));
        let g = gogdl(&tool, &paths);
        let info = install_info(&paths, &g, "42", "linux").unwrap();
        let dlcs = ["11".to_string(), "22".to_string()];
        assert!(!info.needs_linux_size("en-US", &[]));
        assert!(info.needs_linux_size("de-DE", &[]));
        assert!(info.needs_linux_size("en-US", &dlcs));
        assert_eq!(linux_size(&g, "42", "en-US", &dlcs, &Cancel::new()).unwrap(), (160, 290));
        assert_eq!(linux_size(&g, "42", "de-DE", &[], &Cancel::new()).unwrap(), (120, 220));
        assert_eq!(install_info(&paths, &g, "42", "linux").unwrap().size_for("en-US", &[]), (100, 200));
        assert_eq!(
            calls_of(&tool),
            [
                "info 42 --os linux",
                "info 42 --os linux --lang en-US --with-dlcs --dlcs 11,22",
                "info 42 --os linux --lang de-DE --skip-dlcs"
            ]
        );
    }

    #[test]
    fn missing_linux_installer_sizes_are_unknown() {
        let (dir, paths) = setup();
        for doc in [json!({"download_size":0, "disk_size":0}), json!({"disk_size":200})] {
            let tool = fake_tool(dir.path()).otherwise(Reply::new().out(&doc.to_string()));
            let base = InstallInfo::parse("linux", &doc);
            assert!(base.needs_linux_size("en-US", &[]));
            assert!(linux_size(&gogdl(&tool, &paths), "42", "en-US", &[], &Cancel::new()).is_err());
        }
    }

    #[test]
    fn failed_linux_lookups_do_not_hide_choices_in_the_cache() {
        let (dir, paths) = setup();
        let invalid = json!({"download_size":0,"disk_size":0,"languages":[]});
        let valid = json!({"download_size":100,"disk_size":200,"languages":["en-US","de-DE"]});
        let cache = CacheStore::new(&paths, CACHE, Some(LIFESPAN_MINUTES));
        cache.set("42_linux", invalid.clone()).unwrap();
        let tool =
            fake_tool(dir.path()).on(&["43"], Reply::new().out(&invalid.to_string())).otherwise(Reply::new().out(&valid.to_string()));
        let g = gogdl(&tool, &paths);
        for _ in 0..2 {
            assert_eq!(install_info(&paths, &g, "42", "linux").unwrap().languages, ["en-US", "de-DE"]);
            assert!(install_info(&paths, &g, "43", "linux").unwrap().languages.is_empty());
        }
        assert_eq!(calls_of(&tool), ["info 42 --os linux", "info 43 --os linux", "info 43 --os linux"]);
        assert!(cache.get("43_linux").is_none());
    }

    #[test]
    fn info_runs_gogdl_and_is_cached() {
        let (dir, paths) = setup();
        let tool = fake_tool(dir.path()).otherwise(Reply::new().err("[INFO] noise").out(&windows_doc().to_string()));
        let g = gogdl(&tool, &paths);
        let info = install_info(&paths, &g, "42", "Windows").unwrap();
        assert_eq!(info.build_id, "5555");
        assert_eq!(calls_of(&tool), ["info 42 --os windows"]);
        install_info(&paths, &g, "42", "windows").unwrap();
        assert_eq!(calls_of(&tool).len(), 1);
        install_info_fresh(&paths, &g, "42", "windows").unwrap();
        assert_eq!(calls_of(&tool).len(), 2);
        install_info_of(&paths, &g, "42", "windows", Some("77")).unwrap();
        install_info_of(&paths, &g, "42", "windows", Some("77")).unwrap();
        assert_eq!(calls_of(&tool)[2..], ["info 42 --os windows --build 77"]);
    }
}
