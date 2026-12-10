//! The host operations a script may ask for (`ctx.call("library.get")`, or
//! `import library from "heronite:library"` and `library.get(...)`), and
//! the `heronite:<module>` each belongs to.
//!
//! One table ([`OPS`]) is the source of three things that used to be kept
//! apart and drifted: which operations the broker answers, which module a
//! manifest must have been granted to call one ([`allowed`]), and which
//! methods each `heronite:<module>` has ([`ops_for`], sent to the process
//! so an unknown method is refused with a message that lists the right
//! ones).
//!
//! An operation's module is its prefix (`library.get` -> `library`),
//! except `store.game.*` (an extension's own per-game storage), which only
//! needs `storage` (also reachable as `storage.game.*`), and the bare
//! `notify`, which needs `ui`. A few modules are also reached through the
//! older, wider one they grew out of (`games.*` and `stats.*` through
//! `library`, `fs.*` through `files`, `ids.*` through `storage`, `text.*`,
//! `app.*` and `notify.*` through `ui`), so a manifest granted the wider
//! one keeps working.

/// Every operation the broker answers.
pub const OPS: &[&str] = &[
    "http.get",
    "http.post",
    "http.request",
    "http.local",
    "files.list",
    "files.stat",
    "files.readText",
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
    "games.get",
    "games.query",
    "games.statuses",
    "games.categories",
    "games.smartGroups",
    "games.sessions",
    "games.achievements",
    "games.applyBatch",
    "games.addLocal",
    "games.findByPath",
    "library.get",
    "library.query",
    "library.statuses",
    "library.categories",
    "library.smartGroups",
    "library.sessions",
    "library.achievements",
    "library.statsPeriod",
    "library.applyBatch",
    "library.addLocal",
    "library.findByPath",
    "stats.period",
    "store.sync",
    "store.removeOwned",
    "store.appName",
    "launch.start",
    "launch.stop",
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
    "app.setGridPolicy",
    "app.startWebLogin",
    "app.notify",
    "layout.setGridPolicy",
    "auth.webLogin",
    "auth.openBrowser",
    "notify.send",
    "ui.notify",
    "ui.openSurface",
    "log.info",
    "log.warn",
    "log.error",
    "log.debug",
    "assets.list",
    "assets.readText",
    "assets.readBytes",
];

/// The module `op` needs, and the wider one it may also be reached through.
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
/// [`crate::permissions::granted_modules`]). Does not say the broker
/// answers it: that is [`is_known`].
pub fn allowed(granted: &[String], op: &str) -> bool {
    let Some((module, wider)) = requires(op) else { return false };
    granted.iter().any(|g| g == module || Some(g.as_str()) == wider)
}

/// Whether the broker answers `op`.
pub fn is_known(op: &str) -> bool {
    op == "notify" || OPS.contains(&op)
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
    }

    #[test]
    fn every_module_of_the_table_can_be_imported_by_its_name() {
        // What `granted_modules` of a manifest with every permission names.
        let all = granted(&[
            "settings", "storage", "data", "ui", "log", "ids", "text", "app", "notify", "assets", "http", "files", "fs", "library",
            "games", "stats", "store", "launch", "auth", "secrets", "images", "layout", "system",
        ]);
        for op in OPS {
            let (prefix, _) = op.split_once('.').unwrap();
            assert!(all.iter().any(|g| g == prefix), "{op}: its module {prefix} is never granted");
            assert!(allowed(&all, op), "{op}");
        }
    }

    #[test]
    fn the_methods_of_a_module_are_what_the_table_lists() {
        let ops = ops_for(&granted(&["library", "storage"]));
        assert!(ops.contains(&"library.get".to_owned()) && ops.contains(&"games.get".to_owned()));
        assert!(ops.contains(&"storage.game.get".to_owned()) && ops.contains(&"store.game.get".to_owned()));
        assert!(!ops.iter().any(|o| o.starts_with("files.") || o.starts_with("http.")));
    }

    #[test]
    fn the_table_has_no_duplicates() {
        let mut seen = std::collections::HashSet::new();
        for op in OPS {
            assert!(seen.insert(*op), "{op} is listed twice");
        }
    }
}
