use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, RwLock};

use gpui_kit::{Image, ImageFormat};
use heronite_ext::supervisor::ExtStatus;
use heronite_ext::{ExtDataStore, ExtManager, ExtSnapshot};
use heronite_themes::ExtThemeData;

use super::InstalledExtSummary;

static ACTIVE: RwLock<Option<Arc<ExtDataStore>>> = RwLock::new(None);

/// Games whose [`ExtThemeData`] stays cached for one epoch (the focused game, the drawer's and the shell's are usually the same few).
const CACHED_GAMES: usize = 32;

#[derive(Default)]
struct Cache {
    /// The global and game scopes' epochs the cached data was made at.
    epoch: (u64, u64),
    by_game: HashMap<Option<String>, Arc<ExtThemeData>>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

pub(super) fn set_active(store: Option<Arc<ExtDataStore>>) {
    *ACTIVE.write().unwrap_or_else(|e| e.into_inner()) = store;
    CACHE.with(|c| *c.borrow_mut() = Cache::default());
}

fn snapshot() -> Option<Arc<ExtSnapshot>> {
    ACTIVE.read().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.snapshot())
}

/// The published data's epoch (`0` with extensions off): bumped by every value an extension publishes or clears.
pub fn epoch() -> u64 {
    ACTIVE.read().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |s| s.epoch())
}

/// The epochs of the last change to global values and to game values (`(0, 0)` with extensions off), read at once.
pub fn scope_epochs() -> (u64, u64) {
    ACTIVE.read().unwrap_or_else(|e| e.into_inner()).as_ref().map_or((0, 0), |s| s.scope_epochs())
}

/// What `$ext.*`, `{ext.*}` and `ext.*` read: every extension's global values and colours, with those of the game `game_key` over them.
pub fn theme_data(game_key: Option<&str>) -> Option<Arc<ExtThemeData>> {
    let snap = snapshot()?;
    if snap.installed_ids.is_empty() {
        return None;
    }
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        // Theme data reads global and game values only, not the lists.
        let epoch = (snap.global_epoch, snap.game_epoch);
        if cache.epoch != epoch {
            cache.epoch = epoch;
            cache.by_game.clear();
        }
        let key = game_key.map(str::to_owned);
        if let Some(hit) = cache.by_game.get(&key) {
            return Some(hit.clone());
        }
        if cache.by_game.len() >= CACHED_GAMES {
            cache.by_game.clear();
        }
        let global = match cache.by_game.get(&None) {
            Some(g) => g.clone(),
            None => {
                let g = Arc::new(global_data(&snap));
                cache.by_game.insert(None, g.clone());
                g
            }
        };
        let data = match game_key {
            Some(k) => of_game(&snap, &global, k),
            None => global,
        };
        cache.by_game.insert(key, data.clone());
        Some(data)
    })
}

/// `global` (what [`theme_data`] gives with no game) with the values and colours of the game `game_key` over it.
/// The global part is shared; a game with nothing of its own is `global` itself.
pub fn game_theme_data(global: &Arc<ExtThemeData>, game_key: &str) -> Arc<ExtThemeData> {
    match snapshot() {
        Some(snap) => of_game(&snap, global, game_key),
        None => global.clone(),
    }
}

fn global_data(snap: &ExtSnapshot) -> ExtThemeData {
    ExtThemeData {
        installed: Arc::new(snap.installed_ids.clone()),
        global: snap.global.clone(),
        colors: snap.colors.clone(),
        ..ExtThemeData::default()
    }
}

fn of_game(snap: &ExtSnapshot, global: &Arc<ExtThemeData>, game_key: &str) -> Arc<ExtThemeData> {
    let (values, colors) = (snap.game_values_for(game_key), snap.game_colors_for(game_key));
    if values.is_empty() && colors.is_empty() {
        return global.clone();
    }
    Arc::new(global.with_game(values, colors))
}

/// `snap` as themes read it, for the game `game_key` when given.
#[cfg(test)]
pub(super) fn to_theme_data(snap: &ExtSnapshot, game_key: Option<&str>) -> ExtThemeData {
    let global = Arc::new(global_data(snap));
    match game_key {
        Some(k) => (*of_game(snap, &global, k)).clone(),
        None => (*global).clone(),
    }
}

pub(super) fn registered_ids(manager: &ExtManager) -> Vec<String> {
    manager.snapshot().installed_ids.iter().cloned().collect()
}

/// Packages bound the file size and check the signature. Bound the decoded
/// image too, then keep just a static thumbnail for GPUI. A damaged icon
/// leaves the store's ordinary mark in place.
fn store_icon((name, bytes): (String, Vec<u8>)) -> Option<Arc<Image>> {
    if name != "icon.png" {
        return None;
    }
    let (w, h) = heronite_images::source_size(&bytes).ok()?;
    if w.max(h) > 1024 {
        return None;
    }
    let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?;
    let mut png = Cursor::new(Vec::new());
    decoded.thumbnail(96, 96).to_rgba8().write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, png.into_inner())))
}

/// Every installed extension of `listed` (what [`heronite_ext::ExtStore::list`]
/// read), with its texts in `language`. Blocking.
pub(super) fn summaries(
    manager: &ExtManager,
    listed: Vec<(String, Result<heronite_ext::store::Installed, heronite_ext::ExtError>)>,
    language: &str,
) -> Vec<InstalledExtSummary> {
    let mut out: Vec<InstalledExtSummary> = listed
        .into_iter()
        .map(|(id, loaded)| {
            let record = manager.store().read_record(&id);
            let stats = manager.supervisor().stats(&id);
            let grants_count = manager.grants(&id).map_or(0, |g| g.entries().len());
            let status =
                stats.as_ref().map(|s| s.status.clone()).unwrap_or_else(|| match record.as_ref().and_then(|r| r.stopped_reason.clone()) {
                    Some(reason) => ExtStatus::Stopped { reason },
                    None => ExtStatus::Idle,
                });
            match loaded {
                Ok(installed) => {
                    let m = installed.package.manifest;
                    let store_icon = installed.package.icon.filter(|_| m.library.is_some()).and_then(store_icon);
                    InstalledExtSummary {
                        store_icon,
                        ..shown_summary(id, Arc::new(m), installed.record, status, stats, grants_count, language)
                    }
                }
                Err(e) => InstalledExtSummary {
                    id,
                    manifest: None,
                    source: None,
                    store_icon: None,
                    record,
                    error: Some(e.to_string()),
                    status,
                    stats,
                    risk_level: heronite_ext::RiskLevel::Low,
                    permissions_summary: Vec::new(),
                    grants_count,
                    has_settings: false,
                },
            }
        })
        .collect();
    // The folders being worked on (`--ext-dev`), in place of an installed copy.
    for (id, dir) in manager.dev_extensions() {
        let Some(m) = manager.manifest(&id) else { continue };
        out.retain(|e| e.id != id);
        out.push(dev_summary(manager, id, &dir, m, language));
    }
    out.sort_by_cached_key(|e| e.name().to_lowercase());
    out
}

/// `installed` with the texts of each manifest in `language`, made from the
/// manifests as written that it holds: what a change of the interface's
/// language shows, nothing read from disk again.
pub(super) fn relocalized(installed: Vec<InstalledExtSummary>, language: &str) -> Vec<InstalledExtSummary> {
    let mut out: Vec<InstalledExtSummary> = installed
        .into_iter()
        .map(|e| match (e.source.clone(), e.record.clone()) {
            (Some(source), Some(record)) => InstalledExtSummary {
                store_icon: e.store_icon,
                ..shown_summary(e.id, source, record, e.status, e.stats, e.grants_count, language)
            },
            _ => e,
        })
        .collect();
    out.sort_by_cached_key(|e| e.name().to_lowercase());
    out
}

/// A development extension as the dialog and Settings show it: always on, "installed" from its folder (a local origin), never damaged.
fn dev_summary(manager: &ExtManager, id: String, dir: &std::path::Path, m: heronite_ext::Manifest, language: &str) -> InstalledExtSummary {
    let stats = manager.supervisor().stats(&id);
    let status = stats.as_ref().map_or(ExtStatus::Idle, |s| s.status.clone());
    let grants_count = manager.grants(&id).map_or(0, |g| g.entries().len());
    let record = heronite_ext::InstallRecord {
        from: dir.display().to_string(),
        origin: heronite_ext::InstallOrigin::Local(dir.display().to_string()),
        version: m.version.to_string(),
        author: m.author.clone(),
        permissions_digest: heronite_ext::permissions::permissions_digest(&m),
        enabled: true,
        ..Default::default()
    };
    shown_summary(id, Arc::new(m), record, status, stats, grants_count, language)
}

/// An extension whose folder reads, as the interface shows it: its
/// manifest with the texts it draws in the interface's `language`
/// ([`heronite_ext::Manifest::localized`]), so every reader of a label (the
/// palette, the menus, the tabs, the widgets, the UI & Activity list) gets it
/// translated. Made again from `m` when the language changes
/// ([`super::on_language_changed`], [`relocalized`]).
fn shown_summary(
    id: String,
    m: Arc<heronite_ext::Manifest>,
    record: heronite_ext::InstallRecord,
    status: ExtStatus,
    stats: Option<heronite_ext::ActivityStats>,
    grants_count: usize,
    language: &str,
) -> InstalledExtSummary {
    let source = m;
    let m = source.localized(language);
    let (risk_level, permissions_summary) = super::describe(&m);
    InstalledExtSummary {
        id,
        has_settings: !m.settings.is_empty(),
        manifest: Some(Arc::new(m)),
        source: Some(source),
        store_icon: None,
        record: Some(record),
        error: None,
        status,
        stats,
        risk_level,
        permissions_summary,
        grants_count,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn png(w: u32, h: u32) -> (String, Vec<u8>) {
        let mut data = Cursor::new(Vec::new());
        image::RgbaImage::new(w, h).write_to(&mut data, image::ImageFormat::Png).unwrap();
        ("icon.png".into(), data.into_inner())
    }

    #[test]
    fn store_logos_are_bounded_static_thumbnails_or_absent() {
        let icon = store_icon(png(1024, 512)).unwrap();
        assert_eq!(heronite_images::source_size(&icon.bytes).unwrap(), (96, 48));
        assert!(store_icon(png(16, 1025)).is_none());
        assert!(store_icon(("icon.svg".into(), png(16, 16).1)).is_none());
        assert!(store_icon(("icon.png".into(), b"\x89PNG\r\n\x1a\n".to_vec())).is_none());
    }

    const WORDS: &str = r#"
api = 1
id = "capability-small"
name = "Capability Small"
version = "1.0.0"
author = "Tests"
main = "main.js"

[[contributes.commands]]
id = "copy"
label = "Small test: copy"

[[contributes.nav_pages]]
id = "small"
label = "Small page"
surface = "small"

[[contributes.nav_tabs]]
id = "small"
route = "ext:capability-small/small"
label = "Small page"

[translations.pt-BR]
"Small test: copy" = "Teste pequeno: copiar"
"Small page" = "Página pequena"

[translations.de]
"Small test: copy" = "Kleiner Test: kopieren"
"#;

    #[test]
    fn the_palette_and_the_tabs_show_an_extension_s_labels_in_the_interface_s_language() {
        let m = heronite_ext::manifest::parse(WORDS).unwrap();
        let record = heronite_ext::InstallRecord { enabled: true, ..Default::default() };
        let shown = |language: &str| {
            let summary = shown_summary("capability-small".into(), Arc::new(m.clone()), record.clone(), ExtStatus::Idle, None, 0, language);
            crate::ui::hui::ui_manifests(&[summary]).remove(0)
        };
        let pt = shown("pt-BR");
        assert_eq!(pt.contributes.commands[0].label, "Teste pequeno: copiar", "the palette's entry");
        assert_eq!(pt.contributes.nav_tabs[0].label.as_deref(), Some("Página pequena"), "the tab");
        assert_eq!(pt.contributes.nav_pages[0].label, "Página pequena");
        let de = shown("de");
        assert_eq!(de.contributes.commands[0].label, "Kleiner Test: kopieren");
        assert_eq!(de.contributes.nav_tabs[0].label.as_deref(), Some("Small page"), "untranslated there: as written");
        let en = shown("en");
        assert_eq!(en.contributes.commands[0].label, "Small test: copy");
        for m in [&pt, &de, &en] {
            assert_eq!((m.contributes.commands[0].id.as_str(), m.name.as_str()), ("copy", "Capability Small"), "ids and the name stay");
        }
    }

    #[test]
    fn a_change_of_language_translates_the_installed_list_from_the_manifests_it_holds() {
        let m = Arc::new(heronite_ext::manifest::parse(WORDS).unwrap());
        let record = heronite_ext::InstallRecord { enabled: true, ..Default::default() };
        let summary =
            |language: &str| shown_summary("capability-small".into(), m.clone(), record.clone(), ExtStatus::Idle, None, 2, language);
        let broken = InstalledExtSummary {
            id: "broken".into(),
            manifest: None,
            source: None,
            store_icon: None,
            record: None,
            error: Some("its files changed since it was installed".into()),
            status: ExtStatus::Idle,
            stats: None,
            risk_level: heronite_ext::RiskLevel::Low,
            permissions_summary: Vec::new(),
            grants_count: 0,
            has_settings: false,
        };
        let icon = store_icon(png(96, 96)).unwrap();
        let english = vec![InstalledExtSummary { store_icon: Some(icon.clone()), ..summary("en") }, broken];
        assert_eq!(english[0].manifest.as_ref().unwrap().contributes.commands[0].label, "Small test: copy");

        let pt = relocalized(english, "pt-BR");
        let ids: Vec<&str> = pt.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["broken", "capability-small"], "sorted by name, as a read is");
        let shown = &pt[1];
        assert!(Arc::ptr_eq(shown.store_icon.as_ref().unwrap(), &icon));
        let fresh = summary("pt-BR");
        assert_eq!(shown.manifest, fresh.manifest, "as a read in that language gives");
        assert_eq!(shown.manifest.as_ref().unwrap().contributes.commands[0].label, "Teste pequeno: copiar");
        assert_eq!((shown.grants_count, shown.record.is_some(), shown.error.is_none()), (2, true, true));
        assert_eq!(pt[0].error.as_deref(), Some("its files changed since it was installed"), "one that did not read stays as it was");

        let back = relocalized(pt, "en");
        assert_eq!(back[1].manifest.as_ref().unwrap().contributes.commands[0].label, "Small test: copy", "and back again");
    }

    #[test]
    fn a_theme_reads_every_global_value_and_those_of_its_game_only() {
        let mut snap = ExtSnapshot::default();
        snap.installed_ids.insert("capability-test".into());
        std::sync::Arc::make_mut(&mut snap.global).insert("capability-test.ready".into(), json!(true));
        std::sync::Arc::make_mut(&mut snap.colors).insert("capability-test.accent".into(), "#ff5a36".into());
        std::sync::Arc::make_mut(&mut snap.game).insert(("sideload_a".into(), "capability-test.tier".into()), json!("gold"));
        std::sync::Arc::make_mut(&mut snap.game).insert(("sideload_b".into(), "capability-test.tier".into()), json!("silver"));
        std::sync::Arc::make_mut(&mut snap.game_colors).insert(("sideload_b".into(), "capability-test.tint".into()), "#112233".into());

        let a = to_theme_data(&snap, Some("sideload_a"));
        assert!(a.is_installed("capability-test"));
        assert_eq!(a.get("capability-test", "tier"), Some(&json!("gold")));
        assert_eq!(a.get("capability-test", "ready"), Some(&json!(true)));
        assert!(a.get_color("capability-test", "accent").is_some());
        assert!(a.get_color("capability-test", "tint").is_none(), "another game's colour");

        let b = to_theme_data(&snap, Some("sideload_b"));
        assert_eq!(b.get("capability-test", "tier"), Some(&json!("silver")));
        assert!(b.get_color("capability-test", "tint").is_some());

        let none = to_theme_data(&snap, None);
        assert_eq!(none.get("capability-test", "tier"), None, "no game: global values only");
        assert_eq!(none.get("capability-test", "ready"), Some(&json!(true)));
    }
}
