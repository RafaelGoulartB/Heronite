//! What an extension's author needs: start one ([`new_extension`]), check a
//! folder the way an install reads it ([`check`]), make the `.heronite-ext`
//! file ([`pack`], the same bytes every time), write its entry for a list
//! ([`index_entry`]) and a whole list on this computer that Heronite can add
//! ([`write_local_list`]). `heronite-rs ext new|check|pack|list` call these.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use heronite_package::id::{sha256_hex, valid_id};
use serde_json::{json, Value};

use crate::manifest::{shown, Manifest};
use crate::package::{self, ExtPackage, ASSETS_DIR, PACKAGE_EXTENSION};
use crate::permissions::{self, ItemKind, PermissionItem, RiskLevel};
use crate::ExtError;

/// The address a local list's entries carry: a list on this computer reads
/// its files from beside it and never fetches this (the entry must still
/// have an `https` address to be a valid entry).
pub const LOCAL_PLACEHOLDER_URL: &str = "https://local.invalid/";

fn manifest_template(id: &str, name: &str) -> String {
    let quoted = |s: &str| toml::Value::String(s.to_owned()).to_string();
    format!(
        r##"# extension.toml: what the extension is and what it asks for. Heronite shows
# its permissions to whoever installs it, and refuses any key it does not know.
api = 1
id = {id}
name = {name}
version = "0.1.0"
author = "Your name"
license = "MIT"
description = "What it does, in a sentence."
# homepage = "https://example.org/{id_plain}"
main = "main.js"

# What starts it. Without this it starts when one of its commands runs.
[activation]
on = ["command:hello"]

# Nothing is asked here: it only adds a command and a page. Add what it needs
# (hosts to connect to, folders to read, the library...) and Heronite asks the
# user; see the permissions in the documentation.
# [permissions.network]
# hosts = ["api.example.org"]

[contributes]
commands = [{{ id = "hello", label = {name_label} }}]
nav_pages = [{{ id = "home", label = {name}, icon = "puzzle", surface = "home" }}]

# A setting Heronite draws in the extension's Settings tab.
[[settings]]
key = "greeting"
label = "Greeting"
type = "text"
default = "Hello"
validate = {{ maxLen = 40 }}
"##,
        id = quoted(id),
        id_plain = id,
        name = quoted(name),
        name_label = quoted(&format!("{name}: say hello")),
    )
}

const MAIN_TEMPLATE: &str = r#"// The extension's code. Each exported function is a handler Heronite calls
// with (what happened, ctx). It runs in a sandbox: no network, no files; what
// it may ask the host for is in extension.toml's [permissions].
import ui from "heronite:ui";

// Runs when the user picks one of the extension's commands.
export async function onCommand({ command, args }, ctx) {
  const greeting = await ctx.call("settings.get", { key: "greeting" });
  await ui.notify({ message: `${greeting ?? "Hello"} from ${command}!` });
  return { ok: true };
}

// Draws the extension's pages. `phase` is "open" for the first frame and
// "update" after the user did something (`msg.action` names what).
export function onSurface({ surface, phase, state, msg }, ctx) {
  let count = state?.count ?? 0;
  if (phase === "update" && msg?.action === "inc") count += 1;
  return {
    surface: {
      kind: "page",
      title: "Hello",
      body: [
        { type: "text", text: `Clicked ${count} times` },
        { type: "button", label: "Click me", action: "inc" },
      ],
    },
    state: { count },
  };
}
"#;

fn readme_template(name: &str, id: &str) -> String {
    format!(
        "# {name}\n\nAn extension for Heronite.\n\n- `extension.toml`: what it is and what it asks for.\n- `main.js`: its code (`onCommand`, `onSurface`).\n- `assets/`: pictures, sounds and data it ships with (read them with `assets.list()` and `assets.readText(name)`).\n\n```sh\nheronite-rs ext check .          # read it as an install does\nheronite-rs ext pack . dist      # dist/{id}-0.1.0.heronite-ext\nheronite --ext-dev .             # run it from this folder\n```\n"
    )
}

/// Makes folder `dir` hold a new extension `id` named `name`: its
/// `extension.toml` (commented), a `main.js` with `onCommand` and
/// `onSurface`, a `README.md` and an `assets/` folder. `dir` must not exist
/// or be empty. The result reads as a package ([`package::read`]); returns
/// `dir`.
pub fn new_extension(dir: &Path, id: &str, name: &str) -> Result<PathBuf, ExtError> {
    if !valid_id(id) {
        return Err(ExtError::Manifest(format!("id \"{}\" must be 2 to 40 lowercase letters, digits and single dashes", shown(id))));
    }
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err(ExtError::Manifest("name must be 1 to 40 characters on one line".into()));
    }
    if dir.exists() && std::fs::read_dir(dir).map_err(|e| ExtError::Io(format!("{}: {e}", dir.display())))?.next().is_some() {
        return Err(ExtError::Package(format!("{} already has files in it", dir.display())));
    }
    let io = |e: std::io::Error| ExtError::Io(format!("{}: {e}", dir.display()));
    std::fs::create_dir_all(dir.join(ASSETS_DIR)).map_err(io)?;
    std::fs::write(dir.join("extension.toml"), manifest_template(id, name)).map_err(io)?;
    std::fs::write(dir.join("main.js"), MAIN_TEMPLATE).map_err(io)?;
    std::fs::write(dir.join("README.md"), readme_template(name, id)).map_err(io)?;
    // Dot files are never part of a package; it keeps the empty folder in git.
    std::fs::write(dir.join(ASSETS_DIR).join(".gitkeep"), "").map_err(io)?;
    package::read(dir)?;
    Ok(dir.to_path_buf())
}

/// What [`check`] found.
#[derive(Debug, Clone, Default)]
pub struct CheckReport {
    /// The manifest, when the folder reads.
    pub manifest: Option<Manifest>,
    /// Why it would not install.
    pub errors: Vec<String>,
    /// What an install would accept but a reviewer would not.
    pub warnings: Vec<String>,
    /// Every permission and contribution, the riskiest first.
    pub permissions: Vec<PermissionItem>,
    /// The riskiest permission's level.
    pub risk: Option<RiskLevel>,
    pub files: usize,
    pub scripts_bytes: u64,
    pub assets_bytes: u64,
}

impl CheckReport {
    /// Whether it would install.
    pub fn ok(&self) -> bool {
        self.errors.is_empty() && self.manifest.is_some()
    }

    /// The report as text lines, for a terminal.
    pub fn render(&self) -> String {
        let mut out = String::new();
        if let Some(m) = &self.manifest {
            out.push_str(&format!("{} {} ({}) by {}\n", m.name, m.version, m.id, m.author));
            out.push_str(&format!("{} files, {} bytes of code, {} bytes of assets\n", self.files, self.scripts_bytes, self.assets_bytes));
        }
        for e in &self.errors {
            out.push_str(&format!("error: {e}\n"));
        }
        for w in &self.warnings {
            out.push_str(&format!("warning: {w}\n"));
        }
        if self.manifest.is_some() {
            out.push_str(&format!("risk: {}\n", self.risk.map_or("low".to_owned(), |r| format!("{r:?}").to_lowercase())));
            for p in &self.permissions {
                let kind = if p.kind == ItemKind::Permission { "permission" } else { "adds" };
                let optional = if p.optional { " (asked later)" } else { "" };
                out.push_str(&format!("  [{:?}] {kind}: {}{optional}\n", p.level, p.title));
            }
        }
        out.push_str(if self.ok() { "ok: it would install\n" } else { "not ok: it would not install\n" });
        out
    }
}

/// Reads `dir` exactly as an install does ([`package::read`]) and says what
/// is wrong with it, what is only worth a look, and what it asks for. The
/// modules are also loaded once in the engine (nothing is granted), so a
/// syntax error or an import that does not resolve shows here.
pub fn check(dir: &Path) -> CheckReport {
    let mut report = CheckReport::default();
    let pkg = match package::read(dir) {
        Ok(pkg) => pkg,
        Err(e) => {
            report.errors.push(e.to_string());
            return report;
        }
    };
    let m = &pkg.manifest;
    report.files = pkg.files().len();
    report.scripts_bytes = pkg.scripts_bytes();
    report.assets_bytes = pkg.assets_bytes();
    report.permissions = permissions::summary(m);
    report.risk = Some(permissions::risk_level(m));
    if !m.supports_current_os() {
        report.warnings.push(format!("it does not run on this system (platforms: {:?})", m.platforms));
    }

    let granted = permissions::granted_modules(m);
    let ops = crate::ops::ops_for(&granted);
    let memory = usize::try_from(m.memory).unwrap_or(usize::MAX);
    match heronite_ext_runtime::PersistentEngine::activate_with_ops(&pkg.scripts, &m.main, memory, &granted, &ops) {
        Ok(engine) => report.warnings.extend(handler_warnings(&pkg, engine.exports())),
        Err(e) => report.errors.push(format!("{} does not load: {}", m.main, e.lines().next().unwrap_or(&e))),
    }
    report.warnings.extend(style_warnings(&pkg));
    report.manifest = pkg.manifest.clone().into();
    report
}

/// Handlers the manifest relies on that the entry module does not export.
fn handler_warnings(pkg: &ExtPackage, exports: &[String]) -> Vec<String> {
    let m = &pkg.manifest;
    let has = |name: &str| exports.iter().any(|e| e == name);
    let c = &m.contributes;
    let mut out = Vec::new();
    let menus = !c.commands.is_empty()
        || !c.sidebar.is_empty()
        || !c.library_add_menu.is_empty()
        || !c.header_actions.is_empty()
        || !c.game_menu.is_empty();
    if menus && !has("onCommand") {
        out.push("it contributes commands or menu items but exports no onCommand(payload, ctx)".into());
    }
    let surfaces = !c.nav_pages.is_empty()
        || c.widgets.iter().any(|w| w.surface.is_some())
        || c.console_shelves.iter().any(|s| s.surface.is_some())
        || m.settings.all_fields().any(|f| matches!(f.kind, crate::schema::FieldKind::View { .. }));
    if surfaces && !has("onSurface") {
        out.push("it contributes pages or widgets but exports no onSurface(payload, ctx)".into());
    }
    if m.permissions.background.is_some() && !has("backgroundTick") {
        out.push("it asks to run in the background but exports no backgroundTick()".into());
    }
    let l = &m.permissions.launch;
    if (l.hook || l.veto) && !has("onBeforeLaunch") {
        out.push("it asks for launch.hook or launch.veto but exports no onBeforeLaunch({ game, key })".into());
    }
    out
}

fn style_warnings(pkg: &ExtPackage) -> Vec<String> {
    let m = &pkg.manifest;
    let mut out = Vec::new();
    if pkg.readme.is_none() {
        out.push("no README.md".into());
    }
    if pkg.license.is_none() && m.license.is_none() {
        out.push("no license (a LICENSE file or license in extension.toml)".into());
    }
    if m.description.is_none() {
        out.push("no description in extension.toml".into());
    }
    if pkg.icon.is_none() {
        out.push("no icon.png or icon.svg".into());
    }
    if m.homepage.is_none() {
        out.push("no homepage in extension.toml".into());
    }
    if m.author.trim().eq_ignore_ascii_case("your name") {
        out.push("author is still \"Your name\"".into());
    }
    out
}

/// The files of `pkg` as a zip: entries sorted by path, every timestamp the
/// same, the same permissions, so the same folder gives the same bytes (and
/// the same SHA-256 for a list) on any computer.
fn zip_bytes(pkg: &ExtPackage) -> Result<Vec<u8>, ExtError> {
    let mut files = pkg.files();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default())
        .unix_permissions(0o644);
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let zerr = |e: zip::result::ZipError| ExtError::Package(e.to_string());
    for (path, bytes) in &files {
        w.start_file(path.as_str(), options).map_err(zerr)?;
        w.write_all(bytes).map_err(|e| ExtError::Package(e.to_string()))?;
    }
    Ok(w.finish().map_err(zerr)?.into_inner())
}

/// Packs folder `dir` into `<out_dir>/<id>-<version>.heronite-ext` and
/// returns its path. The folder is read as an install reads it (so what does
/// not install is not packed), dot files are left out, and the zip is
/// deterministic.
pub fn pack(dir: &Path, out_dir: &Path) -> Result<PathBuf, ExtError> {
    let pkg = package::read(dir)?;
    let bytes = zip_bytes(&pkg)?;
    // What was written reads back as the same package.
    let back = package::read_zip(&bytes)?;
    if back.content_sha256 != pkg.content_sha256 {
        return Err(ExtError::Package("the packed file does not hold the same files".into()));
    }
    std::fs::create_dir_all(out_dir).map_err(|e| ExtError::Io(format!("{}: {e}", out_dir.display())))?;
    let file = out_dir.join(format!("{}-{}.{PACKAGE_EXTENSION}", pkg.manifest.id, pkg.manifest.version));
    std::fs::write(&file, &bytes).map_err(|e| ExtError::Io(format!("{}: {e}", file.display())))?;
    Ok(file)
}

/// The entry of `extensions/index.json` for `pkg`, whose zip is at
/// `package_url` (`https`) and is `size` bytes with SHA-256 `sha256`: the
/// object [`crate::index::parse`] accepts.
pub fn index_entry(pkg: &ExtPackage, package_url: &str, sha256: &str, size: u64) -> Value {
    let m = &pkg.manifest;
    // One line per thing it can access (two picks of a file are one line).
    let items: Vec<Value> = permissions::merged(&permissions::summary(m))
        .into_iter()
        .filter(|i| i.item.kind == ItemKind::Permission)
        .map(|i| json!({ "level": i.item.level, "title": i.item.title }))
        .collect();
    let mut entry = json!({
        "id": m.id,
        "name": m.name,
        "version": m.version.to_string(),
        "api": m.api,
        "author": m.author,
        "description": m.description.clone().unwrap_or_default(),
        "os": m.platforms,
        "hosts": m.permissions.network.hosts.iter().map(|h| h.text()).collect::<Vec<_>>(),
        "permissionsDigest": permissions::permissions_digest(m),
        "riskSummary": { "level": permissions::risk_level(m), "items": items },
        "package": { "url": package_url, "sha256": sha256, "size": size },
    });
    let object = entry.as_object_mut().expect("an object");
    if let Some(license) = &m.license {
        object.insert("license".into(), json!(license));
    }
    if let Some(homepage) = &m.homepage {
        object.insert("homepage".into(), json!(homepage));
    }
    entry
}

/// Builds a list on this computer in `out_dir` from the extensions in
/// `ext_dirs`: `index.json` and, beside it, each package as
/// `<id>.heronite-ext` (where [`ListLocation::File`] lists look). Every file
/// is named in the list with its size and SHA-256; the entries' addresses are
/// a placeholder ([`LOCAL_PLACEHOLDER_URL`]) a local list never uses.
/// Returns the absolute path of `index.json`, which Heronite adds as a list
/// (`HERONITE_EXT_LISTS=<that path>`, or `ListLocation::of(path)`).
pub fn write_local_list(out_dir: &Path, ext_dirs: &[PathBuf], name: &str) -> Result<PathBuf, ExtError> {
    if ext_dirs.is_empty() {
        return Err(ExtError::Package("a list needs at least one extension folder".into()));
    }
    let io = |e: std::io::Error| ExtError::Io(format!("{}: {e}", out_dir.display()));
    std::fs::create_dir_all(out_dir).map_err(io)?;
    let mut entries: BTreeMap<String, Value> = BTreeMap::new();
    for dir in ext_dirs {
        let pkg = package::read(dir)?;
        let id = pkg.manifest.id.clone();
        if entries.contains_key(&id) {
            return Err(ExtError::Package(format!("{id} is given twice")));
        }
        let bytes = zip_bytes(&pkg)?;
        let file = out_dir.join(format!("{id}.{PACKAGE_EXTENSION}"));
        std::fs::write(&file, &bytes).map_err(|e| ExtError::Io(format!("{}: {e}", file.display())))?;
        let url = format!("{LOCAL_PLACEHOLDER_URL}{id}.{PACKAGE_EXTENSION}");
        entries.insert(id, index_entry(&pkg, &url, &sha256_hex(&bytes), bytes.len() as u64));
    }
    let list = json!({
        "type": "extensions",
        "version": 1,
        "name": name.trim(),
        "extensions": entries.into_values().collect::<Vec<_>>(),
    });
    let index = out_dir.join("index.json");
    let text = serde_json::to_string_pretty(&list).map_err(|e| ExtError::Io(e.to_string()))?;
    std::fs::write(&index, text).map_err(io)?;
    let absolute = std::fs::canonicalize(&index).map_err(io)?;
    // What was written reads back with no entry left out.
    let back = crate::index::parse(&std::fs::read_to_string(&absolute).map_err(io)?)?;
    if let Some(w) = back.warnings.first() {
        return Err(ExtError::Index(w.clone()));
    }
    Ok(absolute)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lists::{download, read_list, ListFetcher};
    use heronite_package::lists::ListLocation;

    struct Offline;
    impl ListFetcher for Offline {
        fn fetch(&self, _: &str, _: u64) -> Result<Vec<u8>, String> {
            Err("a local list never fetches".into())
        }
    }

    fn scaffold(root: &Path, id: &str) -> PathBuf {
        new_extension(&root.join(id), id, "Hello Ext").unwrap()
    }

    #[test]
    fn a_new_extension_reads_and_checks_clean_of_errors() {
        let dir = tempfile::tempdir().unwrap();
        let ext = scaffold(dir.path(), "hello-ext");
        for f in ["extension.toml", "main.js", "README.md", "assets/.gitkeep"] {
            assert!(ext.join(f).exists(), "{f}");
        }
        let pkg = package::read(&ext).unwrap();
        assert_eq!(pkg.manifest.id, "hello-ext");
        let report = check(&ext);
        assert!(report.ok(), "{}", report.render());
        assert!(report.errors.is_empty());
        assert_eq!(report.risk, Some(RiskLevel::Low));
        assert!(report.render().contains("ok: it would install"));
        // It is not empty-handed: a command and a page are what it adds.
        assert!(report.permissions.iter().any(|p| p.key == "contributes.commands"));
        assert!(new_extension(&ext, "other-ext", "Other").is_err(), "a folder with files is not overwritten");
        assert!(new_extension(&dir.path().join("x"), "Bad Id", "x").is_err());
        assert!(new_extension(&dir.path().join("y"), "fine-id", "a name\nwith a line break").is_err());
    }

    #[test]
    fn a_name_with_quotes_is_still_a_valid_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let ext = new_extension(&dir.path().join("q"), "quoted-ext", r#"My "best" ext"#).unwrap();
        assert_eq!(package::read(&ext).unwrap().manifest.name, r#"My "best" ext"#);
    }

    #[test]
    fn check_says_what_is_wrong() {
        let dir = tempfile::tempdir().unwrap();
        let ext = scaffold(dir.path(), "broken-ext");
        std::fs::write(ext.join("main.js"), "export function onCommand( {").unwrap();
        let report = check(&ext);
        assert!(!report.ok());
        assert!(report.errors.iter().any(|e| e.contains("main.js does not load")), "{:?}", report.errors);
        std::fs::write(ext.join("extension.toml"), "api = 1").unwrap();
        let report = check(&ext);
        assert!(!report.ok() && report.manifest.is_none());
        assert!(report.render().contains("not ok"));
        // Handlers the manifest relies on, missing.
        let ext = scaffold(dir.path(), "quiet-ext");
        std::fs::write(ext.join("main.js"), "export function other() {}").unwrap();
        let report = check(&ext);
        assert!(report.ok());
        assert!(report.warnings.iter().any(|w| w.contains("onCommand")) && report.warnings.iter().any(|w| w.contains("onSurface")));
    }

    #[test]
    fn a_pack_is_the_same_bytes_every_time_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let ext = scaffold(dir.path(), "pack-ext");
        std::fs::write(ext.join("assets/logo.svg"), "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        std::fs::create_dir(ext.join(".git")).unwrap();
        std::fs::write(ext.join(".git/HEAD"), "ref").unwrap();
        let a = pack(&ext, &dir.path().join("a")).unwrap();
        assert_eq!(a.file_name().unwrap(), "pack-ext-0.1.0.heronite-ext");
        // Touching a file (a new timestamp) does not change the bytes.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(ext.join("README.md"), std::fs::read(ext.join("README.md")).unwrap()).unwrap();
        let b = pack(&ext, &dir.path().join("b")).unwrap();
        let (bytes_a, bytes_b) = (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
        assert_eq!(sha256_hex(&bytes_a), sha256_hex(&bytes_b));
        let back = package::read_zip(&bytes_a).unwrap();
        assert!(back.assets.contains_key("assets/logo.svg"));
        assert_eq!(back.files().iter().filter(|(p, _)| p.contains(".git")).count(), 0);
        let mut names: Vec<String> = back.files().into_iter().map(|(p, _)| p).collect();
        let sorted = {
            let mut s = names.clone();
            s.sort();
            s
        };
        names.sort();
        assert_eq!(names, sorted);
        assert!(pack(&dir.path().join("nothing-here"), dir.path()).is_err());
    }

    #[test]
    fn the_index_entry_is_what_the_list_parser_accepts() {
        let dir = tempfile::tempdir().unwrap();
        let ext = scaffold(dir.path(), "entry-ext");
        let pkg = package::read(&ext).unwrap();
        let entry = index_entry(&pkg, "https://example.org/entry-ext.heronite-ext", &"a".repeat(64), 1234);
        let list = json!({ "type": "extensions", "extensions": [entry] }).to_string();
        let index = crate::index::parse(&list).unwrap();
        assert!(index.warnings.is_empty(), "{:?}", index.warnings);
        let e = index.get("entry-ext").unwrap();
        assert_eq!(e.permissions_digest, permissions::permissions_digest(&pkg.manifest));
        assert_eq!(e.version.to_string(), "0.1.0");
        assert_eq!(e.risk_summary.level, Some(RiskLevel::Low));
    }

    #[test]
    fn a_local_list_scaffold_pack_list_read_and_download() {
        let dir = tempfile::tempdir().unwrap();
        let a = scaffold(dir.path(), "list-one");
        let b = scaffold(dir.path(), "list-two");
        let out = dir.path().join("list");
        let index = write_local_list(&out, &[a, b.clone()], "My list").unwrap();
        assert!(index.is_absolute() && index.ends_with("index.json"));
        assert!(out.join("list-one.heronite-ext").is_file() && out.join("list-two.heronite-ext").is_file());

        let location = ListLocation::File(index.clone());
        let copy = read_list(&Offline, dir.path(), &location);
        assert!(copy.error.is_none(), "{:?}", copy.error);
        let list = copy.index.unwrap();
        assert!(list.warnings.is_empty());
        assert_eq!(list.name.as_deref(), Some("My list"));
        assert_eq!(list.entries.len(), 2);
        for entry in &list.entries {
            let pkg = download(&Offline, &location, entry).unwrap();
            assert_eq!(pkg.manifest.id, entry.id);
        }
        // A local list is a local origin.
        assert_eq!(crate::lists::install_origin(&location), crate::store::InstallOrigin::Local(index.display().to_string()));
        // The same id twice, and no folders, are refused.
        assert!(write_local_list(&out, &[b.clone(), b], "x").is_err());
        assert!(write_local_list(&out, &[], "x").is_err());
        // What was packed and changed since is not what the list names.
        std::fs::write(out.join("list-one.heronite-ext"), b"not the file").unwrap();
        let entry = list.entries.iter().find(|e| e.id == "list-one").unwrap();
        let err = download(&Offline, &location, entry).unwrap_err();
        assert!(matches!(err, ExtError::Checksum(ref m) if m.contains("the list says")), "{err}");
    }
}
