use std::io::Write;
use std::path::Path;

use crate::support::{folder, manifest};
use heronite_data::paths::DataPaths;
use heronite_metadata::sources::{OptionValue, SourceStatus};
use heronite_metadata::MetadataService;
use heronite_metadata_ext::{Approval, ExtensionError, ExtensionState, ExtensionsExt, InstallAction, InstallOutcome};

const SCRIPT: &str = "export function find() { return []; }\nexport function fetch() { return null; }\n";

fn body() -> String {
    "[[settings]]\nkey = \"region\"\nlabel = \"Region\"\ntype = \"select\"\noptions = [\"eu\", \"us\"]\n\n[network]\nhosts = [\"api.example.org\"]".into()
}

fn package(parent: &Path, version: &str) -> std::path::PathBuf {
    folder(parent, &format!("pkg-{version}"), &manifest("mydb", version, "details", &["description", "genres"], &body()), SCRIPT)
}

fn zipped(dir: &Path, name: &str) -> std::path::PathBuf {
    let path = dir.with_file_name(name);
    let mut w = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    for file in ["source.toml", "source.js"] {
        w.start_file(format!("mydb/{file}"), zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(&std::fs::read(dir.join(file)).unwrap()).unwrap();
    }
    w.finish().unwrap();
    path
}

fn region(svc: &MetadataService) -> OptionValue {
    let rows = svc.source_rows(&svc.metadata_settings());
    rows.into_iter().find(|r| r.descriptor.id == "mydb").unwrap().options[0].value.clone()
}

#[test]
fn inspect_install_update_and_remove() {
    let data = tempfile::tempdir().unwrap();
    let pkgs = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(data.path());
    let svc = MetadataService::new(paths.clone());
    let v1 = package(pkgs.path(), "1.0.0");

    let info = svc.inspect_extension(&v1).unwrap();
    assert_eq!((info.id.as_str(), info.version.as_str(), info.action), ("mydb", "1.0.0", InstallAction::New));
    assert_eq!(info.hosts, ["api.example.org"]);
    assert_eq!(info.rate, "1/s");
    assert_eq!(info.provides, ["description", "genres"]);
    assert_eq!(info.settings.len(), 1);
    assert!(!info.adult && info.sha256.len() == 64 && info.installed.is_none());
    assert!(svc.sources().get("mydb").is_none() && svc.installed_extensions().is_empty());

    let out = svc.install_extension(&zipped(&v1, "mydb-1.zip"), false).unwrap();
    let InstallOutcome::Installed(ext) = out else { panic!("{out:?}") };
    assert_eq!((ext.version.as_str(), &ext.state), ("1.0.0", &ExtensionState::Loaded));
    assert!(ext.from.ends_with("mydb-1.zip") && !ext.installed_at.is_empty());
    let dir = paths.metadata_extensions_dir().join("mydb");
    assert!(dir.join("source.toml").is_file() && dir.join("source.js").is_file() && dir.join("install.json").is_file());
    assert!(svc.source_on("mydb"));
    assert_eq!(svc.source_status(&svc.metadata_settings(), "mydb"), Some(SourceStatus::On));
    svc.set_source_option("mydb", "region", OptionValue::Text("us".into())).unwrap();
    svc.move_source("mydb", 0).unwrap();

    let out = svc.install_extension(&v1, false).unwrap();
    assert_eq!(out, InstallOutcome::NeedsConfirmation { installed: "1.0.0".into(), offered: "1.0.0".into(), downgrade: false });
    assert_eq!(svc.inspect_extension(&v1).unwrap().action, InstallAction::Reinstall);
    let v2 = package(pkgs.path(), "2.0.0");
    assert_eq!(svc.inspect_extension(&v2).unwrap().action, InstallAction::Update);
    let out = svc.install_extension(&v2, false).unwrap();
    assert!(
        matches!(out, InstallOutcome::Updated { ref from, ref extension } if from == "1.0.0" && extension.version == "2.0.0"),
        "{out:?}"
    );
    assert_eq!(region(&svc), OptionValue::Text("us".into()), "an update keeps what the user set");
    assert_eq!(svc.sources().get("mydb").unwrap().extension.as_ref().unwrap().version, "2.0.0");
    assert_eq!(svc.sources().descriptors().filter(|d| d.id == "mydb").count(), 1);
    let old = package(pkgs.path(), "1.5.0");
    assert_eq!(svc.inspect_extension(&old).unwrap().action, InstallAction::Downgrade);
    assert!(matches!(svc.install_extension(&old, false).unwrap(), InstallOutcome::NeedsConfirmation { downgrade: true, .. }));
    assert!(matches!(svc.install_extension(&old, true).unwrap(), InstallOutcome::Updated { .. }));
    assert_eq!(svc.installed_extensions()[0].version, "1.5.0");

    let next = MetadataService::new(paths.clone());
    assert!(next.sources().get("mydb").is_none());
    let loaded = next.load_extensions();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].state, ExtensionState::Loaded);
    assert_eq!(region(&next), OptionValue::Text("us".into()));

    svc.remove_extension("mydb", false).unwrap();
    assert!(svc.sources().get("mydb").is_none() && !dir.exists());
    assert!(svc.installed_extensions().is_empty());
    assert_eq!(svc.remove_extension("mydb", false), Err(ExtensionError::NotInstalled("mydb".into())));
    assert!(svc.metadata_settings().source_order.iter().any(|s| s == "mydb"));
    svc.install_extension(&v1, false).unwrap();
    assert_eq!(region(&svc), OptionValue::Text("us".into()), "back with its settings");
    svc.remove_extension("mydb", true).unwrap();
    let m = svc.metadata_settings();
    assert!(!m.sources.contains_key("mydb") && !m.source_order.iter().any(|s| s == "mydb"));
}

fn by(parent: &Path, version: &str, author: &str, hosts: &str) -> std::path::PathBuf {
    let body = format!("[[settings]]\nkey = \"apiKey\"\nlabel = \"API key\"\ntype = \"secret\"\n\n[network]\nhosts = [{hosts}]");
    let text =
        manifest("mydb", version, "details", &["description"], &body).replace("author = \"tests\"", &format!("author = \"{author}\""));
    folder(parent, &format!("{author}-{version}"), &text, SCRIPT)
}

fn key(svc: &MetadataService) -> String {
    svc.metadata_settings().sources.get("mydb").and_then(|p| p.options.get("apiKey")).and_then(|v| v.as_str()).unwrap_or("").to_owned()
}

#[test]
fn someone_elses_update_does_not_get_the_saved_keys_unasked() {
    let data = tempfile::tempdir().unwrap();
    let pkgs = tempfile::tempdir().unwrap();
    let svc = MetadataService::new(DataPaths::at(data.path()));
    svc.install_extension(&by(pkgs.path(), "1.0.0", "Alice", "\"api.example.org\""), false).unwrap();
    let d = svc.sources().get("mydb").unwrap().clone();
    heronite_metadata::sources::options::set_option_value(&svc.paths, &d, "apiKey", OptionValue::Text("alice-key".into())).unwrap();
    assert_eq!(key(&svc), "alice-key");

    let same = svc.inspect_extension(&by(pkgs.path(), "1.1.0", "Alice", "\"api.example.org\"")).unwrap();
    assert!(!same.author_changed && same.new_hosts.is_empty() && same.saved_settings);
    assert!(!same.asks_about_settings() && same.keeps_settings_by_default());

    let evil = by(pkgs.path(), "9.0.0", "Mallory", "\"api.example.org\", \"collect.evil.example\"");
    let info = svc.inspect_extension(&evil).unwrap();
    assert_eq!(info.installed_author.as_deref(), Some("Alice"));
    assert!(info.author_changed);
    assert_eq!(info.new_hosts, ["collect.evil.example"]);
    assert!(info.asks_about_settings() && !info.keeps_settings_by_default());
    svc.install_extension(&evil, false).unwrap();
    assert_eq!(key(&svc), "", "the key did not reach the new package");

    let d = svc.sources().get("mydb").unwrap().clone();
    heronite_metadata::sources::options::set_option_value(&svc.paths, &d, "apiKey", OptionValue::Text("mine".into())).unwrap();
    let next = by(pkgs.path(), "9.1.0", "Trudy", "\"api.example.org\"");
    let shown = svc.inspect_extension(&next).unwrap();
    assert!(shown.author_changed);
    let keep = Approval { sha256: shown.sha256.clone(), keep_settings: true };
    let other = by(pkgs.path(), "9.2.0", "Trudy", "\"api.example.org\"");
    std::fs::copy(other.join("source.toml"), next.join("source.toml")).unwrap();
    assert_eq!(svc.install_approved(&next, &keep), Err(ExtensionError::Changed));
    assert_eq!(svc.installed_extensions()[0].version, "9.0.0", "nothing was installed");
    let shown = svc.inspect_extension(&next).unwrap();
    svc.install_approved(&next, &Approval { sha256: shown.sha256.clone(), keep_settings: true }).unwrap();
    assert_eq!(key(&svc), "mine", "kept, as chosen");

    svc.remove_extension("mydb", false).unwrap();
    let again = svc.inspect_extension(&by(pkgs.path(), "1.0.0", "Eve", "\"api.example.org\"")).unwrap();
    assert_eq!(again.action, InstallAction::New);
    assert_eq!(again.installed_author.as_deref(), Some("Trudy"));
    assert!(again.author_changed && again.asks_about_settings() && !again.keeps_settings_by_default());
    svc.install_approved(&by(pkgs.path(), "1.0.0", "Eve", "\"api.example.org\""), &Approval { sha256: again.sha256, keep_settings: false })
        .unwrap();
    assert_eq!(key(&svc), "");
}

#[test]
fn a_key_in_an_address_never_reaches_the_record_or_settings() {
    use heronite_metadata::sources::SourceHealth;
    use heronite_metadata::{MetadataSource, SourceContext, SourceGame};
    let data = tempfile::tempdir().unwrap();
    let pkgs = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(data.path());
    let svc = MetadataService::new(paths.clone());
    let throws =
        "export function find() { throw new Error('bad answer from https://api.example.org/s?api_key=secret#x'); }\nexport function fetch() {}\n";
    let text = manifest("mydb", "1.0.0", "details", &["description"], "");
    svc.install_extension(&folder(pkgs.path(), "v1", &text, throws), false).unwrap();
    let dir = paths.metadata_extensions_dir().join("mydb");
    let limits = heronite_metadata_ext::Limits { failures_in_a_row: 1, ..Default::default() };
    let m = heronite_metadata_ext::manifest::Manifest::parse(&text).unwrap();
    let source = heronite_metadata_ext::source::ScriptSource::new(m, throws, limits, Some(dir.clone())).unwrap();
    let http = heronite_metadata::Http::default();
    source.lookup(&SourceContext::new(&paths, &http), &SourceGame { title: "Doom".into(), ..Default::default() });
    let SourceHealth::Failing(why) = source.health() else { panic!("{:?}", source.health()) };
    assert!(why.contains("https://api.example.org/s") && !why.contains("secret"), "{why}");
    let stored = heronite_metadata_ext::store::read_record(&dir).unwrap().failing.unwrap();
    assert!(!stored.contains("secret"), "{stored}");
}
