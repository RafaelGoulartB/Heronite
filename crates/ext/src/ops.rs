//! The host operations a script may ask for (`ctx.call("library.get")`, or
//! `import library from "heronite:library"` and `library.get(...)`), and
//! the `heronite:<module>` each belongs to.

/// Every operation the broker answers.
pub const OPS: &[&str] = &[
    "http.get",
    "http.post",
    "http.request",
    "http.local",
    "files.list",
    "files.stat",
    "files.readText",
    "files.readBytes",
    "files.readJson",
    "files.writeText",
    "files.mkdir",
    "files.findPrograms",
    "files.space",
    "files.moveDir",
    "files.trash",
    "files.pick",
    "files.saveAs",
    "fs.list",
    "fs.stat",
    "fs.readText",
    "fs.readBytes",
    "fs.readJson",
    "fs.writeText",
    "fs.mkdir",
    "fs.findPrograms",
    "fs.space",
    "fs.moveDir",
    "fs.trash",
    "storage.get",
    "storage.set",
    "storage.delete",
    "storage.list",
    "storage.game.get",
    "storage.game.set",
    "storage.game.delete",
    "storage.game.list",
    "store.game.get",
    "store.game.set",
    "store.game.delete",
    "store.game.list",
    "ids.get",
    "ids.set",
    "ids.delete",
    "ids.find",
    "ids.list",
    "settings.get",
    "settings.all",
    "settings.getSecret",
    "secrets.get",
    "secrets.set",
    "secrets.delete",
    "secrets.has",
    "data.set",
    "data.setGame",
    "data.publishList",
    "data.setMany",
    "data.read",
    "games.get",
    "games.query",
    "games.statuses",
    "games.categories",
    "games.smartGroups",
    "games.sessions",
    "games.achievements",
    "games.applyBatch",
    "games.setAchievements",
    "games.updateAchievements",
    "games.addSessions",
    "games.setArt",
    "games.addLocal",
    "games.findByPath",
    "games.selected",
    "games.createCategory",
    "games.renameCategory",
    "games.deleteCategory",
    "games.createSmartGroup",
    "games.deleteSmartGroup",
    "games.createStatus",
    "library.get",
    "library.query",
    "library.statuses",
    "library.categories",
    "library.smartGroups",
    "library.sessions",
    "library.achievements",
    "library.statsPeriod",
    "library.applyBatch",
    "library.setAchievements",
    "library.updateAchievements",
    "library.addSessions",
    "library.setArt",
    "library.addLocal",
    "library.findByPath",
    "library.selected",
    "library.createCategory",
    "library.renameCategory",
    "library.deleteCategory",
    "library.createSmartGroup",
    "library.deleteSmartGroup",
    "library.createStatus",
    "stats.period",
    "store.sync",
    "store.removeOwned",
    "store.appName",
    "emulators.list",
    "launch.start",
    "launch.stop",
    "launch.install",
    "launch.uninstall",
    "launch.running",
    "downloads.list",
    "downloads.pause",
    "downloads.resume",
    "ext.run",
    "images.palette",
    "images.render",
    "system.hardware",
    "text.cleanTitle",
    "text.facetKey",
    "text.sanitizeFilename",
    "app.openMetadataEditor",
    "app.openCovers",
    "app.openGameSettings",
    "app.fetchMetadata",
    "app.navigate",
    "app.removeGame",
    "app.info",
    "app.capabilities",
    "app.view",
    "app.setView",
    "app.runAction",
    "app.setGridPolicy",
    "app.startWebLogin",
    "app.notify",
    "layout.setGridPolicy",
    "auth.webLogin",
    "auth.openBrowser",
    "notify.send",
    "ui.notify",
    "ui.openSurface",
    "ui.confirm",
    "ui.prompt",
    "ui.choose",
    "ui.copy",
    "log.info",
    "log.warn",
    "log.error",
    "log.debug",
    "assets.list",
    "assets.readText",
    "assets.readBytes",
];

fn requires(op: &str) -> Option<(&str, Option<&'static str>)> {
    if op == "notify" {
        return Some(("ui", None));
    }
    let (prefix, rest) = op.split_once('.')?;
    if rest.is_empty() {
        return None;
    }
    if prefix == "store" && rest.starts_with("game.") {
        return Some(("storage", None));
    }
    let wider = match prefix {
        "games" | "stats" => Some("library"),
        "fs" => Some("files"),
        "ids" => Some("storage"),
        "text" | "app" | "notify" => Some("ui"),
        _ => None,
    };
    Some((prefix, wider))
}

/// Whether `op` is in a module of `granted` (a manifest's
/// [`crate::permissions::granted_modules`]).
pub fn allowed(granted: &[String], op: &str) -> bool {
    let Some((module, wider)) = requires(op) else { return false };
    granted.iter().any(|g| g == module || Some(g.as_str()) == wider)
}

/// The operations of the modules in `granted`, each as `module.method`
/// (what [`heronite_ext_runtime::proto::HostToGuest::Activate`] carries so
/// `heronite:<module>` can refuse a method that does not exist).
pub fn ops_for(granted: &[String]) -> Vec<String> {
    OPS.iter().filter(|op| allowed(granted, op)).map(|op| (*op).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn granted(list: &[&str]) -> Vec<String> {
        list.iter().map(|g| (*g).to_owned()).collect()
    }

    #[test]
    fn an_operation_needs_its_module_or_the_wider_one() {
        let lib = granted(&["library"]);
        assert!(allowed(&lib, "library.get") && allowed(&lib, "games.get") && allowed(&lib, "stats.period"));
        assert!(!allowed(&lib, "files.list") && !allowed(&lib, "library") && !allowed(&lib, "libraryx.get"));
        let ui = granted(&["ui"]);
        assert!(allowed(&ui, "notify") && allowed(&ui, "text.cleanTitle") && allowed(&ui, "app.navigate"));
        let storage = granted(&["storage"]);
        assert!(allowed(&storage, "store.game.get") && allowed(&storage, "ids.get"));
        assert!(!allowed(&storage, "store.sync"), "the store's own sync is a library permission");
        assert!(allowed(&granted(&["store"]), "store.sync"));
        assert!(allowed(&granted(&["files"]), "fs.list"));
        assert!(allowed(&lib, "games.selected") && allowed(&lib, "library.selected"));
        assert!(!allowed(&ui, "games.selected"), "the selection is a library read");
        assert!(allowed(&ui, "app.info") && allowed(&granted(&["app"]), "app.info"));
        assert!(!allowed(&lib, "app.info"));
        let launch = granted(&["launch"]);
        assert!(["launch.install", "launch.uninstall", "launch.running"].iter().all(|op| allowed(&launch, op)));
        assert!(!allowed(&lib, "launch.install") && !allowed(&ui, "launch.running"));
        let downloads = granted(&["downloads"]);
        assert!(["downloads.list", "downloads.pause", "downloads.resume"].iter().all(|op| allowed(&downloads, op)));
        assert!(!allowed(&launch, "downloads.list") && !allowed(&lib, "downloads.pause") && !allowed(&ui, "downloads.resume"));
        assert!(allowed(&granted(&["ext"]), "ext.run") && !allowed(&ui, "ext.run") && !allowed(&lib, "ext.run"));
        assert!(allowed(&granted(&["data"]), "data.read"));
    }

    #[test]
    fn the_table_has_no_duplicates() {
        let mut seen = std::collections::HashSet::new();
        for op in OPS {
            assert!(seen.insert(*op), "{op} is listed twice");
        }
    }
}
