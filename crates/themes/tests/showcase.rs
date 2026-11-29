//! The three official themes (a copy in `tests/fixtures/showcase/`, with
//! heronite-addons' list of them: the themes live in
//! heronite-addons-official), read,
//! checked, resolved in every variant and option, packed and read back,
//! and installed through the repository's own list as a list on this
//! computer.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use heronite_data::appearance::ThemeOptionsState;
use heronite_data::paths::{AppPaths, DataPaths};
use heronite_metadata::http::Http;
use heronite_themes::layout::{EvalCtx, LayoutNode, LayoutTarget};
use heronite_themes::lists::{Origin, ThemeLists};
use heronite_themes::manifest::{BaseScheme, OptionSpec, StartView};
use heronite_themes::package::{self, ThemePackage};
use heronite_themes::tokens::{parse_hex_rgba, Rgba8, TokenId};
use heronite_themes::validate::{contrast_of, MIN_CONTRAST};
use heronite_themes::{index, resolve, store};
use serde_json::Value as Json;

const THEMES: [&str; 3] = ["bento-grid", "classic-client", "frosted-glass"];

fn themes_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/showcase").canonicalize().unwrap()
}

fn hex(s: &str) -> Rgba8 {
    parse_hex_rgba(s).unwrap()
}

fn read(id: &str) -> ThemePackage {
    package::read(&themes_dir().join(id)).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// Every set of values of the theme's options.
fn option_sets(pkg: &ThemePackage) -> Vec<BTreeMap<String, Json>> {
    let mut sets = vec![BTreeMap::new()];
    for o in &pkg.manifest.options {
        let values: Vec<Json> = match o {
            OptionSpec::Switch { .. } => vec![Json::Bool(false), Json::Bool(true)],
            OptionSpec::Select { choices, .. } => choices.iter().map(|c| Json::String(c.id.clone())).collect(),
        };
        sets = sets
            .into_iter()
            .flat_map(|set| {
                values.iter().map(move |v| {
                    let mut s = set.clone();
                    s.insert(o.id().to_owned(), v.clone());
                    s
                })
            })
            .collect();
    }
    sets
}

fn widgets(node: &LayoutNode, out: &mut Vec<String>) {
    assert!(!matches!(node, LayoutNode::When { .. }), "an evaluated tree has no <when>");
    if let LayoutNode::Widget { id, .. } = node {
        out.push(id.clone());
    }
    for c in node.children() {
        widgets(c, out);
    }
}

/// Whether the widget `id` sits inside a `<scroll>` (`None`: not placed).
fn scrolls_with(node: &LayoutNode, id: &str, inside: bool) -> Option<bool> {
    match node {
        LayoutNode::Widget { id: w, .. } if w == id => Some(inside),
        _ => {
            let inside = inside || matches!(node, LayoutNode::Scroll { .. });
            node.children().into_iter().find_map(|c| scrolls_with(c, id, inside))
        }
    }
}

#[test]
fn the_showcase_themes_read_clean_and_match_the_list() {
    let body = std::fs::read(themes_dir().join("index.json")).unwrap();
    let list = index::parse(&body).unwrap();
    for id in THEMES {
        let pkg = read(id);
        assert!(pkg.warnings.is_empty(), "{id}: {:?}", pkg.warnings);
        let m = &pkg.manifest;
        let entry = list.get(id).unwrap();
        assert_eq!((m.name.as_str(), &m.version, m.base), (entry.name.as_str(), &entry.version, entry.base), "{id}");
        assert_eq!(m.schemes, entry.schemes, "{id}");
        assert_eq!(pkg.layouts.keys().copied().collect::<Vec<_>>().len(), entry.layouts.len(), "{id}");
        for t in &entry.layouts {
            assert!(pkg.layouts.contains_key(t), "{id}: {t:?}");
        }
        assert_eq!(
            m.variants.iter().map(|v| (&v.id, &v.name)).collect::<Vec<_>>(),
            entry.variants.iter().map(|v| (&v.id, &v.name)).collect::<Vec<_>>()
        );
        for (o, e) in m.options.iter().zip(&entry.options) {
            assert_eq!(
                (o.id(), o.label(), o.type_name(), o.default_value()),
                (e.id.as_str(), e.label.as_str(), e.kind.as_str(), e.default.clone())
            );
        }
        assert_eq!(pkg.icons.len(), m.icons.len(), "{id}");
        assert!(pkg.preview.is_some(), "{id}");
        assert_eq!(pkg.preview_light.is_some(), entry.preview_light.is_some(), "{id}");
        assert_eq!(heronite_package::id::sha256_hex(pkg.preview.as_ref().unwrap()), entry.preview.sha256, "{id}");
        assert!(pkg.license_text().is_some(), "{id}");
    }
}

#[test]
fn every_variant_and_option_resolves_readable() {
    for id in THEMES {
        let pkg = read(id);
        let mut variants: Vec<Option<String>> = vec![None];
        variants.extend(pkg.manifest.variants.iter().map(|v| Some(v.id.clone())));
        for variant in &variants {
            for options in option_sets(&pkg) {
                let choices = ThemeOptionsState { variant: variant.clone(), options: options.clone() };
                let r = resolve(&pkg, &choices, None);
                let at = format!("{id} {variant:?} {options:?}");
                assert!(r.warnings.is_empty(), "{at}: {:?}", r.warnings);
                assert_eq!(&r.variant, variant, "{at}");
                assert!(!r.contrast_adjusted, "{at}: the showcase colours read as they are");
                for scheme in &pkg.manifest.schemes {
                    let s = r.scheme(*scheme).unwrap_or_else(|| panic!("{at}: {scheme:?}"));
                    for fg in [s.text, s.muted, s.accent] {
                        assert!(contrast_of(fg, s.page) >= MIN_CONTRAST && contrast_of(fg, s.panel) >= MIN_CONTRAST, "{at}");
                    }
                    assert!(contrast_of(s.play_text, s.play) >= MIN_CONTRAST, "{at}");
                    // Every layout evaluates, in narrow and wide windows, with
                    // and without the game's art.
                    for (target, tree) in &pkg.layouts {
                        for width in [900., 1080., 1200., 1280., 1300., 1360., 1440., 1600., 1640., 1680., 1920.] {
                            for art in [false, true] {
                                let mut ctx = EvalCtx::new(&r.options);
                                ctx.scheme = *scheme;
                                ctx.variant = r.variant.as_deref();
                                ctx.window_width = width;
                                ctx.game_has_hero = art;
                                ctx.game_has_logo = art;
                                let mut placed = Vec::new();
                                let evaluated = tree.evaluate(&ctx);
                                widgets(&evaluated, &mut placed);
                                assert!(!placed.is_empty(), "{at} {target:?}");
                                if *target == LayoutTarget::Shell {
                                    for needed in ["header.bar", "library.panel", "focus.panel"] {
                                        assert_eq!(placed.iter().filter(|w| *w == needed).count(), 1, "{at}: {needed} once in the shell");
                                    }
                                }
                                if *target == LayoutTarget::Focus {
                                    let titles = placed.iter().filter(|w| *w == "game.logo" || *w == "game.title").count();
                                    assert!(titles >= 1, "{at}: a title in every branch");
                                    // Nothing of the game is lost at any width.
                                    for needed in [
                                        "game.play_button",
                                        "game.status_picker",
                                        "game.action_buttons",
                                        "game.rating",
                                        "game.left_off",
                                        "game.copies",
                                        "game.details",
                                        "game.hltb",
                                        "game.overview",
                                        "game.screenshots",
                                        "game.achievements",
                                        "game.timeline",
                                        "game.related",
                                        "game.links",
                                        "game.media",
                                    ] {
                                        assert!(placed.iter().any(|w| w == needed), "{at} {width}: {needed} in every branch");
                                    }
                                    if !options.get("stats_tile").is_some_and(|v| v == &Json::Bool(false)) {
                                        assert!(placed.iter().any(|w| w == "game.quick_facts"), "{at} {width}: the quick facts");
                                    }
                                }
                                if *target == LayoutTarget::Drawer {
                                    // What the app's own drawer offers, each once.
                                    for needed in [
                                        "drawer.head",
                                        "game.play_button",
                                        "game.status_picker",
                                        "game.action_buttons",
                                        "game.rating",
                                        "game.left_off",
                                        "game.copies",
                                        "game.quick_facts",
                                        "game.overview",
                                        "game.screenshots",
                                        "game.details",
                                        "game.hltb",
                                        "game.achievements",
                                        "game.timeline",
                                        "game.open_page_button",
                                    ] {
                                        assert_eq!(
                                            placed.iter().filter(|w| *w == needed).count(),
                                            1,
                                            "{at} {width}: {needed} in the drawer"
                                        );
                                    }
                                    // The art and its close button stay put; the rest scrolls.
                                    assert_eq!(scrolls_with(&evaluated, "drawer.head", false), Some(false), "{at}: a pinned drawer head");
                                    assert_eq!(scrolls_with(&evaluated, "game.play_button", false), Some(true), "{at}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn what_each_showcase_theme_says() {
    let shell_order = |pkg: &ThemePackage, options: BTreeMap<String, Json>| {
        let r = resolve(pkg, &ThemeOptionsState { variant: None, options }, None);
        let mut ctx = EvalCtx::new(&r.options);
        ctx.window_width = 1440.;
        let mut placed = Vec::new();
        widgets(&pkg.layouts[&LayoutTarget::Shell].evaluate(&ctx), &mut placed);
        placed
    };

    let frosted_glass = read("frosted-glass");
    let plain = resolve(&frosted_glass, &ThemeOptionsState::default(), None);
    assert_eq!(plain.base, BaseScheme::Dark);
    assert_eq!(plain.radius_scale, 1.1);
    let dark = plain.dark.as_ref().unwrap();
    assert_eq!(dark.accent, hex("#5fd0d6"));
    assert_eq!(dark.token(TokenId::PlayFill), hex("#f2a65a"), "the play button follows the palette's play");
    assert_eq!(plain.light.as_ref().unwrap().play, hex("#a8481a"));
    assert_eq!(plain.background.vignette, 0.28);
    assert_eq!(plain.background.gradient_stops, [hex("#5fd0d614"), hex("#00000000")]);
    assert_eq!(plain.icons.len(), 7);
    assert_eq!(plain.options["cover_in_hero"], Json::Bool(true));
    assert!(plain.layouts.shell.is_some() && plain.layouts.drawer.is_some());
    let mint = resolve(&frosted_glass, &ThemeOptionsState { variant: Some("mint".into()), options: BTreeMap::new() }, None);
    assert_eq!(mint.dark.as_ref().unwrap().play, hex("#b9a4ff"));
    assert_eq!(mint.light.as_ref().unwrap().accent, hex("#17704c"));
    assert_eq!(shell_order(&frosted_glass, BTreeMap::new()), ["header.bar", "library.panel", "focus.panel"]);

    let bento = read("bento-grid");
    let plain = resolve(&bento, &ThemeOptionsState::default(), None);
    assert_eq!(plain.dark.as_ref().unwrap().accent, hex("#c5f04a"));
    assert_eq!(plain.light.as_ref().unwrap().accent, hex("#4a6a00"));
    assert_eq!(plain.light.as_ref().unwrap().play, hex("#c5f04a"), "the chartreuse play key in both schemes");
    assert_eq!(plain.look.cover_label, Some(heronite_data::appearance::CoverLabel::Status));
    let coral = resolve(&bento, &ThemeOptionsState { variant: Some("coral".into()), options: BTreeMap::new() }, None);
    assert_eq!(coral.light.as_ref().unwrap().accent, hex("#a83418"));
    assert_eq!(coral.dark.as_ref().unwrap().play_text, hex("#2a0a02"));
    assert_eq!(shell_order(&bento, BTreeMap::new()), ["header.bar", "library.panel", "focus.panel"]);
    let mut right = BTreeMap::new();
    right.insert("library_right".to_owned(), Json::Bool(true));
    assert_eq!(shell_order(&bento, right), ["header.bar", "focus.panel", "library.panel"], "the library moves to the right");

    let classic = read("classic-client");
    let r = resolve(&classic, &ThemeOptionsState::default(), None);
    assert_eq!(r.base, BaseScheme::Dark);
    assert!(r.light.is_none(), "dark only");
    assert_eq!(r.radius_scale, 0.35);
    let dark = r.dark.as_ref().unwrap();
    assert_eq!(
        (dark.page, dark.accent, dark.play),
        (hex("#1b2838"), hex("#66c0f4"), hex("#3d8213")),
        "navy, sky blue, a green play button"
    );
    assert_eq!(r.look.cover_label, Some(heronite_data::appearance::CoverLabel::Nothing), "covers only, as the client shows them");
    assert!(r.layouts.shell.is_some() && r.layouts.drawer.is_some());
    assert_eq!(shell_order(&classic, BTreeMap::new()), ["header.bar", "library.panel", "focus.panel"], "the sidebar on the left");
    assert_eq!(r.start, StartView { grid: Some(false), rows: Some(true) }, "opens on the game page with the list as rows");
    let olive = resolve(&classic, &ThemeOptionsState { variant: Some("olive".into()), options: BTreeMap::new() }, None);
    assert_eq!(olive.dark.as_ref().unwrap().page, hex("#3a4232"));
    assert_eq!(olive.dark.as_ref().unwrap().play, hex("#8fa83a"), "moss green, apart from the khaki accent");
}

#[test]
fn packing_reads_back_the_same_theme() {
    let tmp = tempfile::tempdir().unwrap();
    for id in THEMES {
        let folder = read(id);
        let out = tmp.path().join(format!("{id}{}", package::SUFFIX));
        let sha = package::pack_folder(&themes_dir().join(id), &out).unwrap();
        let zipped = package::read(&out).unwrap();
        assert_eq!(zipped.sha256, sha);
        assert_eq!(zipped.files, folder.files, "{id}");
        assert_eq!(zipped.manifest, folder.manifest, "{id}");
        assert_eq!(zipped.layouts, folder.layouts, "{id}");
        assert_eq!(package::pack_folder(&themes_dir().join(id), &tmp.path().join("again.zip")).unwrap(), sha, "{id}: deterministic");
    }
}

#[test]
fn installing_through_the_repository_list() {
    let tmp = tempfile::tempdir().unwrap();
    let data = DataPaths::at(tmp.path().join("data"));
    let app = AppPaths { config: tmp.path().join("cfg"), cache: tmp.path().join("cache") };
    let list_path = themes_dir().join("index.json");
    let list = list_path.display().to_string();
    let lists = ThemeLists::new(list.clone(), Http::default());
    let copies = lists.cached(&data, &app);
    assert_eq!(copies.len(), 1);
    assert!(copies[0].builtin && copies[0].error.is_none(), "{:?}", copies[0].error);
    let index = copies[0].index.clone().unwrap();
    assert_eq!(index.entries.len(), 3);
    for entry in &index.entries {
        let prepared = lists.prepare(&data, &list, entry).unwrap_or_else(|e| panic!("{}: {e}", entry.id));
        assert_eq!(prepared.package.sha256, entry.package.sha256, "{}: the committed package", entry.id);
        assert!(
            std::path::Path::new(&prepared.from).ends_with(std::path::Path::new("packages").join(format!(
                "{}-{}{}",
                entry.id,
                entry.version,
                package::SUFFIX
            ))),
            "{}",
            prepared.from
        );
        assert_eq!(prepared.package.files, read(&entry.id).files, "{}: the package is the folder", entry.id);
        assert_eq!(prepared.info.action, store::InstallAction::New);
        let out = lists.install_prepared(&data, &prepared, false).unwrap();
        assert_eq!(out.dir, data.theme_extensions_dir().join(&entry.id));
        for scheme in [BaseScheme::Dark, BaseScheme::Light] {
            let path = lists.load_preview(&data, &list, entry, scheme).unwrap();
            assert!(path.starts_with(themes_dir().join(&entry.id)), "{}", path.display());
            assert!(entry.preview_for(scheme).matches(&std::fs::read(&path).unwrap()));
        }
    }
    let installed = store::list_installed(&data);
    assert_eq!(installed.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), THEMES);
    for t in &installed {
        assert!(t.error.is_none(), "{}: {:?}", t.id, t.error);
        assert_eq!(t.list(), Some(list.as_str()));
        assert_eq!(lists.origin(&app, t), Origin::Local(list.clone()));
        let pkg = store::load_installed(&data, &t.id).unwrap();
        assert_eq!(pkg.files, read(&t.id).files);
        let r = resolve(&pkg, &ThemeOptionsState::default(), Some(t.dir.clone()));
        if let Some(path) = &r.background.image_path {
            assert!(path.is_file(), "{}", path.display());
        }
    }
    assert!(heronite_themes::lists::updates(&copies, &installed).is_empty(), "the versions listed are installed");
    // Again: the same version needs confirming.
    let entry = &index.entries[0];
    let again = lists.prepare(&data, &list, entry).unwrap();
    assert_eq!(again.info.action, store::InstallAction::Reinstall);
    assert!(lists.install_prepared(&data, &again, false).is_err());
    assert!(lists.install_prepared(&data, &again, true).is_ok());
}

#[test]
fn a_working_copy_beside_a_list_without_its_package() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("themes");
    std::fs::create_dir_all(root.join("classic-client/layouts")).unwrap();
    std::fs::create_dir_all(root.join("classic-client/icons")).unwrap();
    let src = themes_dir().join("classic-client");
    for rel in [
        "theme.toml",
        "LICENSE",
        "README.md",
        "preview.webp",
        "layouts/card.xml",
        "layouts/drawer.xml",
        "layouts/focus.xml",
        "layouts/shell.xml",
        "icons/fa_search.svg",
        "icons/grid_view.svg",
        "icons/menu.svg",
        "icons/play_arrow.svg",
        "icons/settings.svg",
        "icons/star.svg",
        "icons/tune.svg",
    ] {
        std::fs::copy(src.join(rel), root.join("classic-client").join(rel)).unwrap();
    }
    std::fs::copy(themes_dir().join("index.json"), root.join("index.json")).unwrap();
    let list = root.join("index.json").display().to_string();
    let lists = ThemeLists::new(list.clone(), Http::default());
    let index = lists.cached(&DataPaths::at(tmp.path().join("d")), &AppPaths { config: tmp.path().join("c"), cache: tmp.path().join("k") })
        [0]
    .index
    .clone()
    .unwrap();
    let data = DataPaths::at(tmp.path().join("data"));
    let classic = lists.prepare(&data, &list, index.get("classic-client").unwrap()).unwrap();
    assert!(classic.from.ends_with("classic-client"), "{}", classic.from);
    // Another theme has neither its package nor its folder here.
    assert!(lists.prepare(&data, &list, index.get("bento-grid").unwrap()).is_err());
    // A folder that says another version than the list is refused.
    let toml = root.join("classic-client/theme.toml");
    std::fs::write(&toml, std::fs::read_to_string(&toml).unwrap().replace("version = \"1.0.0\"", "version = \"1.0.1\"")).unwrap();
    let e = lists.prepare(&data, &list, index.get("classic-client").unwrap()).unwrap_err();
    assert!(e.to_string().contains("version"), "{e}");
    // A link out of the list's folder is not followed.
    #[cfg(unix)]
    {
        std::fs::create_dir_all(root.join("packages")).unwrap();
        std::os::unix::fs::symlink(
            themes_dir().join("packages/bento-grid-1.0.0.heronite-theme"),
            root.join("packages/bento-grid-1.0.0.heronite-theme"),
        )
        .unwrap();
        let e = lists.prepare(&data, &list, index.get("bento-grid").unwrap()).unwrap_err();
        assert!(e.to_string().contains("leaves"), "{e}");
    }
}
