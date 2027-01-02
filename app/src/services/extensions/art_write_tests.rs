use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::channel::mpsc::{unbounded, UnboundedReceiver};
use heronite_data::art::{card_cover, stage_art, ArtContext, ImageRef};
use heronite_data::library::Library;
use heronite_data::sideload::{self, SideloadPlatform};
use heronite_ext::fs_broker::ConfinedFsBroker;
use heronite_ext::library_host::{GivenPicture, LibraryHost};
use heronite_ext::permissions::{GrantStore, HandleId};

use super::super::ExtAppAction;
use super::*;

const KEY: &str = "sideload_Quail";

const MANIFEST: &str = r#"
api = 1
id = "migrate"
name = "Migrate"
version = "1.0.0"
author = "Tests"
main = "main.js"

[permissions.library]
write = ["art"]

[permissions.files]
pick = [{ id = "old", kind = "folder", access = "read", purpose = "The old library" }]
"#;

struct Rig {
    _dir: tempfile::TempDir,
    host: AppLibraryHost,
    rx: UnboundedReceiver<ExtAppAction>,
    /// The folder of the old program the user granted.
    old: PathBuf,
    fs: ConfinedFsBroker,
    handle: HandleId,
}

fn png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    image::RgbaImage::from_pixel(w, h, image::Rgba(rgba)).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::RgbImage::from_pixel(w, h, image::Rgb([0, 128, 128]))
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)
        .unwrap();
    out
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let paths = heronite_data::DataPaths::at(dir.path().join("data"));
    let spec = sideload::SideloadSpec {
        app_name: "Quail".into(),
        title: "Quail Quest".into(),
        executable: "/opt/quail/run".into(),
        platform: SideloadPlatform::Linux,
        art_cover: String::new(),
        art_square: String::new(),
        browser_url: String::new(),
        custom_user_agent: String::new(),
        launch_full_screen: false,
        run_as: None,
        install: false,
        install_folder: String::new(),
        command: String::new(),
    };
    sideload::save_games(&paths, &[spec]).unwrap();
    let (tx, rx) = unbounded();
    let host = AppLibraryHost::new(paths.clone(), tx);
    host.set_library(Arc::new(Library::load(&paths).unwrap()));

    let old = dir.path().join("Old Launcher");
    for sub in ["covers", "backgrounds", "logos"] {
        std::fs::create_dir_all(old.join(sub)).unwrap();
    }
    std::fs::write(old.join("covers/quail.png"), png(60, 90, [255, 0, 255, 255])).unwrap();
    std::fs::write(old.join("backgrounds/quail.jpg"), jpeg(192, 62)).unwrap();
    std::fs::write(old.join("logos/quail.png"), png(40, 16, [255, 255, 0, 0])).unwrap();
    std::fs::write(old.join("covers/notes.png"), "these are notes, not a picture").unwrap();
    let m = heronite_ext::manifest::parse(MANIFEST).unwrap();
    let grants = Arc::new(GrantStore::open(&dir.path().join("ext-data")));
    let handle = grants.grant_handle(&m, "old", &old, None, None).unwrap();
    let fs = ConfinedFsBroker::new(&m.id, grants);
    Rig { _dir: dir, host, rx, old, fs, handle }
}

impl Rig {
    /// A picture as the broker gives it: the file `rel` of the granted folder.
    fn picture(&self, kind: &str, rel: &str) -> GivenPicture {
        let source = match self.fs.picture_file(&self.handle, rel).unwrap() {
            Ok(file) => PictureSource::File(file),
            Err(why) => PictureSource::Unusable(why),
        };
        GivenPicture { kind: kind.into(), source }
    }

    fn give(&self, pictures: Vec<GivenPicture>) -> (UndoEntry, ArtOutcome) {
        let (entry, mut outcomes) =
            self.host.set_art("migrate", "From the old library", vec![ArtGift { key: KEY.into(), pictures }]).unwrap();
        self.reload();
        (entry, outcomes.remove(0))
    }

    fn reload(&self) {
        self.host.set_library(Arc::new(Library::load(&self.host.paths).unwrap()));
    }

    fn game(&self) -> Arc<CollectionGame> {
        self.host.game(KEY).unwrap()
    }

    /// The file the game's view of `kind` draws first, as the Collection resolves it.
    fn drawn(&self, kind: ArtKind) -> Option<PathBuf> {
        let ctx = ArtContext::new(&self.host.paths, None);
        let g = self.game();
        let chain = match kind {
            ArtKind::Cover => card_cover(&ctx, &g),
            ArtKind::Hero => stage_art(&ctx, &g),
            ArtKind::Logo => {
                let sources = heronite_data::console_art::logo_sources(&self.host.paths, None, None, &g);
                return sources.into_iter().find_map(|s| match s {
                    heronite_data::console_art::LogoSource::File(p) => Some(p),
                    _ => None,
                });
            }
            other => heronite_data::art::family_art(&ctx, &g, other.family().unwrap()),
        };
        match chain.into_iter().next() {
            Some(ImageRef::File(p)) => Some(p),
            _ => None,
        }
    }
}

fn inside_art_store(host: &AppLibraryHost, file: &Path) -> bool {
    file.starts_with(host.paths.art_dir())
}

#[test]
fn a_png_and_a_jpeg_become_the_game_s_cover_background_and_logo() {
    let mut r = rig();
    let (entry, outcome) = r.give(vec![
        r.picture("cover", "covers/quail.png"),
        r.picture("hero", "backgrounds/quail.jpg"),
        r.picture("logo", "logos/quail.png"),
    ]);
    assert_eq!(outcome, ArtOutcome { key: KEY.into(), set: vec!["cover".into(), "hero".into(), "logo".into()], ..Default::default() });
    assert_eq!(
        entry.changes.iter().map(|d| (d.field.as_str(), d.before.is_null())).collect::<Vec<_>>(),
        [("art.cover", true), ("art.hero", true), ("art.logo", true)]
    );
    for (kind, rel) in [(ArtKind::Cover, "covers/quail.png"), (ArtKind::Hero, "backgrounds/quail.jpg"), (ArtKind::Logo, "logos/quail.png")]
    {
        let drawn = r.drawn(kind).unwrap_or_else(|| panic!("no {kind:?} drawn"));
        assert!(inside_art_store(&r.host, &drawn), "a copy in Heronite's art store: {}", drawn.display());
        assert_eq!(std::fs::read(&drawn).unwrap(), std::fs::read(r.old.join(rel)).unwrap());
    }
    assert!(r.drawn(ArtKind::Hero).unwrap().extension().is_some_and(|e| e == "jpg"), "kept as the type it is");
    assert!(matches!(r.rx.try_recv(), Ok(ExtAppAction::ReloadLibrary)), "the Collection reads the library again");

    // The old program's folder goes away: the pictures stay.
    std::fs::remove_dir_all(&r.old).unwrap();
    assert!(r.drawn(ArtKind::Cover).is_some_and(|p| p.is_file()));
}

#[test]
fn a_jxl_picture_is_kept_as_jxl() {
    let r = rig();
    let bytes = include_bytes!("../../../../crates/images/tests/fixtures/alpha-4x3.jxl");
    std::fs::write(r.old.join("covers/quail.jxl"), bytes).unwrap();
    let (_, outcome) = r.give(vec![r.picture("cover", "covers/quail.jxl")]);
    assert_eq!(outcome.set, ["cover"]);
    assert!(outcome.skipped.is_empty());
    let drawn = r.drawn(ArtKind::Cover).unwrap();
    assert!(inside_art_store(&r.host, &drawn));
    assert_eq!(drawn.extension().unwrap(), "jxl");
    assert_eq!(std::fs::read(drawn).unwrap(), bytes);
}

#[test]
fn a_file_that_is_not_a_picture_is_left_out_with_why_and_the_others_are_set() {
    let r = rig();
    let (_, outcome) = r.give(vec![
        r.picture("cover", "covers/notes.png"),
        r.picture("logo", "logos/quail.png"),
        r.picture("hero", "backgrounds/none.jpg"),
    ]);
    assert_eq!(outcome.set, ["logo"]);
    assert_eq!(
        outcome.skipped,
        [
            SkippedPicture { kind: "cover".into(), why: "covers/notes.png is not a PNG, JPEG, WebP, GIF or JPEG XL picture".into() },
            SkippedPicture { kind: "hero".into(), why: "there is no file backgrounds/none.jpg".into() },
        ]
    );
    assert!(r.drawn(ArtKind::Cover).is_none(), "no picture of the cover was written");
    let left: Vec<_> = std::fs::read_dir(r.host.paths.art_dir().join("sideload_Quail")).unwrap().flatten().collect();
    assert_eq!(left.len(), 1, "only the logo's file");
}

#[test]
fn a_file_too_large_is_left_out_with_why() {
    let r = rig();
    let mut big = png(4, 4, [0, 0, 0, 255]);
    big.resize(heronite_ext::art_import::MAX_PICTURE_BYTES as usize + 1, 0);
    std::fs::write(r.old.join("covers/big.png"), big).unwrap();
    let (entry, outcome) = r.give(vec![r.picture("cover", "covers/big.png")]);
    assert_eq!(outcome.skipped[0].why, "covers/big.png is larger than 8 MiB");
    assert!(entry.changes.is_empty());
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_is_left_out_and_not_followed() {
    let r = rig();
    let outside = r.old.parent().unwrap().join("elsewhere.png");
    std::fs::write(&outside, png(8, 8, [1, 2, 3, 255])).unwrap();
    std::os::unix::fs::symlink(&outside, r.old.join("covers/link.png")).unwrap();
    let (_, outcome) = r.give(vec![r.picture("cover", "covers/link.png")]);
    assert_eq!(outcome.skipped[0].why, "covers/link.png is a symbolic link, which Heronite does not follow");
    assert!(r.drawn(ArtKind::Cover).is_none());
}

#[test]
fn a_picture_the_user_chose_by_hand_is_not_replaced() {
    let r = rig();
    let mine = r.old.parent().unwrap().join("mine.png");
    std::fs::write(&mine, png(6, 9, [9, 9, 9, 255])).unwrap();
    heronite_metadata::art::set_collection_game_art(&r.host.paths, "sideload", "Quail", ArtKind::Cover, mine.to_str().unwrap()).unwrap();
    // A logo typed in the game's metadata by the user is a choice too.
    let mut md = heronite_metadata::store::current_or_blank(&r.host.paths, "sideload", "Quail").unwrap();
    md.logo_url = Some("https://example.org/my-logo.png".into());
    md.field_sources.insert("logo".into(), "manual".into());
    heronite_metadata::store::upsert_game_metadata(&r.host.paths, md).unwrap();
    r.reload();
    let (entry, outcome) = r.give(vec![
        r.picture("cover", "covers/quail.png"),
        r.picture("logo", "logos/quail.png"),
        r.picture("hero", "backgrounds/quail.jpg"),
    ]);
    assert_eq!(outcome.set, ["hero"]);
    assert_eq!(
        outcome.skipped.iter().map(|s| (s.kind.as_str(), s.why.as_str())).collect::<Vec<_>>(),
        [("cover", BY_HAND), ("logo", BY_HAND)]
    );
    assert_eq!(std::fs::read(r.drawn(ArtKind::Cover).unwrap()).unwrap(), std::fs::read(&mine).unwrap());
    assert_eq!(entry.changes.len(), 1);
}

#[test]
fn the_undo_gives_each_game_back_the_picture_it_showed_before() {
    let r = rig();
    let (first, _) = r.give(vec![r.picture("cover", "covers/quail.png")]);
    let one = r.drawn(ArtKind::Cover).unwrap();
    std::fs::write(r.old.join("covers/quail.png"), png(60, 90, [0, 255, 0, 255])).unwrap();
    let (second, _) = r.give(vec![r.picture("cover", "covers/quail.png"), r.picture("hero", "backgrounds/quail.jpg")]);
    let two = r.drawn(ArtKind::Cover).unwrap();
    assert_ne!(one, two);
    r.host.undo_batch("migrate", &second).unwrap();
    r.reload();
    assert_eq!(r.drawn(ArtKind::Cover), Some(one), "the extension's first picture again");
    assert!(r.drawn(ArtKind::Hero).is_none(), "no background, as before");
    assert!(!two.exists(), "the undone picture's file goes");
    r.host.undo_batch("migrate", &first).unwrap();
    r.reload();
    assert!(r.drawn(ArtKind::Cover).is_none(), "what Heronite finds on its own (here nothing)");
}

#[test]
fn null_takes_back_only_the_extension_s_own_picture() {
    let r = rig();
    r.give(vec![r.picture("logo", "logos/quail.png")]);
    let (entry, outcome) = r.give(vec![
        GivenPicture { kind: "logo".into(), source: PictureSource::TakeBack },
        GivenPicture { kind: "cover".into(), source: PictureSource::TakeBack },
    ]);
    assert_eq!(outcome.removed, ["logo"]);
    assert_eq!(outcome.skipped[0].kind, "cover");
    assert!(r.drawn(ArtKind::Logo).is_none());
    r.host.undo_batch("migrate", &entry).unwrap();
    r.reload();
    assert!(r.drawn(ArtKind::Logo).is_some(), "the undo brings the logo back");
}

#[test]
fn a_refresh_by_heronite_does_not_replace_the_extension_s_picture() {
    let r = rig();
    r.give(vec![r.picture("cover", "covers/quail.png"), r.picture("hero", "backgrounds/quail.jpg")]);
    let (cover, hero) = (r.drawn(ArtKind::Cover).unwrap(), r.drawn(ArtKind::Hero).unwrap());
    // What a metadata update writes: the pictures its sources found.
    let found = r.host.paths.metadata_art_dir().join("sideload_Quail");
    std::fs::create_dir_all(&found).unwrap();
    std::fs::write(found.join("cover.png"), png(6, 9, [1, 1, 1, 255])).unwrap();
    std::fs::write(found.join("hero.png"), png(9, 3, [1, 1, 1, 255])).unwrap();
    let mut md = heronite_metadata::store::current_or_blank(&r.host.paths, "sideload", "Quail").unwrap();
    md.cover_url = Some("localart://metadata-art/sideload_Quail/cover.png".into());
    md.hero_url = Some("localart://metadata-art/sideload_Quail/hero.png".into());
    md.field_sources.insert("cover".into(), "igdb".into());
    md.field_sources.insert("hero".into(), "igdb".into());
    heronite_metadata::store::upsert_game_metadata(&r.host.paths, md).unwrap();
    r.reload();
    assert_eq!((r.drawn(ArtKind::Cover), r.drawn(ArtKind::Hero)), (Some(cover), Some(hero)));
}

#[test]
fn the_square_and_wide_covers_are_given_too() {
    let r = rig();
    std::fs::write(r.old.join("covers/square.png"), png(30, 30, [0, 0, 255, 255])).unwrap();
    let (_, outcome) = r.give(vec![r.picture("coverSquare", "covers/square.png"), r.picture("coverWide", "backgrounds/quail.jpg")]);
    assert_eq!(outcome.set, ["coverSquare", "coverWide"]);
    assert!(r.drawn(ArtKind::CoverSquare).is_some() && r.drawn(ArtKind::CoverWide).is_some());
}
