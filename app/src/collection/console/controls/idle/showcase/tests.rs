use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui_kit::{RenderImage, SharedString, Task};
use heronite_data::{AppPaths, DataPaths};
use heronite_images::{ImageRef, Variant};

use super::super::{shuffled, Idle, IdleLayout, IdleMode, MAX_SLIDES};
use super::{cancel, caption_corner, local, visible, ArtChains, Candidate, Caption, ImageStore, Session, Step, MAX_SKIPS, PREFIX};

fn idle(keys: &[&str]) -> Idle {
    Idle {
        mode: IdleMode::Attract,
        showcase: Some(Session::new(ArtChains::default())),
        order: keys.iter().map(|s| s.to_string().into()).collect(),
        at: 0,
        turns: 0,
        shown: 0,
        slide: Duration::from_secs(5),
        cur: None,
        prev: None,
        _slides: Task::ready(()),
    }
}

fn pixel(rgba: [u8; 4]) -> Arc<RenderImage> {
    let frame = image::Frame::new(image::RgbaImage::from_pixel(1, 1, image::Rgba(rgba)));
    Arc::new(RenderImage::new(smallvec::smallvec![frame]))
}

fn request(key: &str) -> super::Request {
    super::Request::new(key, 0, (128, 32), (1920, 1080))
}

fn ready(key: &SharedString, _: Option<&super::Request>) -> Candidate {
    let art = pixel([255; 4]);
    let caption = Caption { ids: request(key).ids, logo: art.clone(), system: None, genre: None };
    Candidate::Ready(art, caption)
}

#[test]
fn full_rounds_are_distinct_and_reshuffle_without_a_boundary_repeat() {
    let mut keys: Vec<SharedString> = (0..10_000).map(|i| i.to_string().into()).collect();
    keys.push(keys[0].clone());
    assert_eq!(shuffled(keys.clone(), IdleLayout::Classic, 11).len(), MAX_SLIDES);
    let mut show = idle(&[]);
    show.order = shuffled(keys, IdleLayout::Showcase, 11);
    let mut previous = Vec::new();
    for seed in [13, 29, 41] {
        let mut round = Vec::new();
        for _ in 0..10_000 {
            show.resolve(Instant::now(), ready);
            round.push(show.cur.as_ref().unwrap().key.clone());
            assert_eq!(show.advance_showcase(Instant::now() + show.slide, seed), Step::Next);
        }
        assert_eq!(round.iter().collect::<HashSet<_>>().len(), 10_000);
        assert_ne!(previous.last(), round.first());
        assert_ne!(previous, round);
        previous = round;
    }
}

#[test]
fn two_valid_games_alternate_across_every_round_boundary() {
    let mut show = idle(&["a", "b"]);
    for turn in 0..64 {
        show.resolve(Instant::now(), ready);
        assert_eq!(show.cur.as_ref().unwrap().key, if turn % 2 == 0 { "a" } else { "b" });
        assert_eq!(show.advance_showcase(Instant::now() + show.slide, turn), Step::Next);
    }
}

#[test]
fn a_failed_first_pick_cannot_repeat_the_last_game() {
    let mut show = idle(&["bad", "other", "last"]);
    show.at = 2;
    show.resolve(Instant::now(), ready);
    assert_eq!(show.advance_showcase(Instant::now() + show.slide, 7), Step::Next);
    show.order = ["bad", "other", "last"].map(SharedString::from).into();
    show.resolve(Instant::now(), |key, _| if key == "bad" { Candidate::Failed } else { ready(key, None) });
    assert_eq!(show.cur.as_ref().unwrap().key, "other");
    assert_eq!(show.order.len(), 2);
}

#[test]
fn only_a_late_first_picture_needs_its_own_fade() {
    for (ms, expected) in [(0, false), (1399, false), (1400, true), (3000, true)] {
        let mut show = idle(&["first", "second"]);
        let start = Instant::now();
        let ready_at = start + Duration::from_millis(ms);
        show.showcase.as_mut().unwrap().start_layer(start);
        show.resolve(start, |key, _| Candidate::Loading(request(key)));
        show.showcase.as_mut().unwrap().start_layer(ready_at);
        show.resolve(ready_at, ready);
        show.resolve(ready_at + Duration::from_secs(2), ready);
        assert_eq!(show.showcase.as_ref().unwrap().fade_first, expected);
        let next = ready_at + show.slide;
        assert_eq!(show.advance_showcase(next, 5), Step::Next);
        show.resolve(next, ready);
        assert!(!show.showcase.as_ref().unwrap().fade_first);
    }
}

#[test]
fn a_slow_last_logo_gets_a_full_turn_before_the_round_wraps() {
    let mut show = idle(&["first", "last"]);
    let start = Instant::now();
    show.resolve(start, ready);
    let requested = start + show.slide;
    assert_eq!(show.advance_showcase(requested, 13), Step::Next);
    show.turns = 1;
    show.resolve(requested, |key, _| Candidate::Loading(request(key)));
    let tick = requested + show.slide;
    assert_eq!(show.advance_showcase(tick, 17), Step::Wait(super::RETRY));
    assert_eq!(show.cur.as_ref().unwrap().key, "first");
    assert_eq!(show.shown, 0);
    let delay = Duration::from_secs(2);
    show.resolve(tick + delay, ready);
    assert_eq!(show.cur.as_ref().unwrap().key, "last");
    assert_eq!(show.shown, 1);
    assert_eq!(show.advance_showcase(tick + show.slide, 19), Step::Wait(delay));
    assert_eq!(show.advance_showcase(tick + show.slide + delay, 23), Step::Next);
    assert_eq!(show.at, 0);
    assert_eq!(show.order[0], "first");
}

#[test]
fn late_pair_keeps_the_old_frame_then_times_out_without_replacing_it() {
    let mut show = idle(&["first", "late", "next"]);
    show.resolve(Instant::now(), ready);
    assert_eq!(show.advance_showcase(Instant::now() + show.slide, 5), Step::Next);
    show.turns = 1;
    show.resolve(Instant::now(), |key, _| Candidate::Loading(request(key)));
    show.resolve(Instant::now() + Duration::from_secs(12), |key, _| Candidate::Loading(request(key)));
    assert_eq!(show.cur.as_ref().unwrap().key, "first");
    assert_eq!(show.shown, 0);
    assert_eq!(show.advance_showcase(Instant::now() + Duration::from_secs(20), 7), Step::Cancel(request("late").ids));
    show.turns = 2;
    show.resolve(Instant::now(), ready);
    assert_eq!(show.cur.as_ref().unwrap().key, "next");
    assert_eq!(show.prev.as_ref().unwrap().0.key, "first");
    assert!(!show.order.iter().any(|key| key == "late"));
}

#[test]
fn one_working_pair_rotates_without_any_more_loads() {
    let mut show = idle(&["good", "bad", "also bad"]);
    show.resolve(Instant::now(), ready);
    let mut corners = HashSet::new();
    for turn in 1..=12 {
        assert_eq!(show.advance_showcase(Instant::now() + show.slide, turn as u64), Step::Next);
        show.turns = turn;
        show.resolve(Instant::now(), |key, _| {
            assert_ne!(key, "good");
            Candidate::Failed
        });
        corners.insert(caption_corner(show.shown));
    }
    assert_eq!(show.order.len(), 1);
    assert_eq!(corners.len(), 4);
}

#[test]
fn broken_pairs_are_bounded_per_turn_then_dim_without_retrying() {
    let mut show = idle(&["broken"; MAX_SKIPS + 1]);
    let mut attempts = 0;
    let mut fail = |_: &SharedString, _: Option<&super::Request>| {
        attempts += 1;
        Candidate::Failed
    };
    show.resolve(Instant::now(), &mut fail);
    show.resolve(Instant::now(), &mut fail);
    assert_eq!(show.order.len(), 1);
    assert_eq!(show.advance_showcase(Instant::now() + super::RETRY, 17), Step::Next);
    show.resolve(Instant::now(), fail);
    assert_eq!(attempts, MAX_SKIPS + 1);
    assert_eq!(show.mode, IdleMode::Dim);
    assert!(show.order.is_empty());
    show.resolve(Instant::now(), |_, _| panic!("no more candidates"));
}

#[test]
fn retrying_a_batch_does_not_move_a_held_caption_early() {
    let mut show = idle(&["broken"; 10 * MAX_SKIPS + 2]);
    show.order[0] = "visible".into();
    let start = Instant::now();
    show.resolve(start, ready);
    let end = start + show.slide;
    assert_eq!(super::RETRY, Duration::from_secs(1));
    for batch in 0..10 {
        let now = end + batch * super::RETRY;
        assert_eq!(show.advance_showcase(now, 11), Step::Next);
        let before = show.order.len();
        show.resolve(now, |_, _| Candidate::Failed);
        assert_eq!(show.order.len(), before - MAX_SKIPS);
        assert_eq!(show.cur.as_ref().unwrap().key, "visible");
        assert_eq!(show.shown, (batch / 5) as usize);
    }
}

#[test]
fn a_transparent_logo_or_blank_background_is_not_a_slide() {
    let opaque = pixel([255; 4]);
    assert!(visible(&opaque, &opaque));
    assert!(!visible(&pixel([255, 255, 255, 0]), &opaque));
    assert!(!visible(&opaque, &pixel([0, 0, 0, 255])));
}

#[test]
fn only_local_files_and_steam_cache_lookups_reach_the_loader() {
    let cache = Path::new("images-cache");
    let file = ImageRef::File("mark.png".into());
    let steam = ImageRef::Find { dir: "librarycache".into(), name: "logo.png".into() };
    let url = "https://example.invalid/logo.png";
    let chain = local(vec![file.clone(), steam.clone(), ImageRef::Url(url.into())], cache);
    assert_eq!(chain, [file, steam, ImageRef::File(heronite_images::cache_path(cache, url))]);
}

#[test]
fn leaving_showcase_discards_late_results_even_for_the_same_key() {
    let dir = tempfile::tempdir().unwrap();
    let data = DataPaths::at(dir.path());
    let (mut store, mut rx) = ImageStore::new(data.images_cache_dir(), &AppPaths::for_data(&data));
    let id = format!("{PREFIX}logo:one:8x8").into();
    let sources = || vec![ImageRef::File(dir.path().join("missing.png"))];
    let request = |s: &mut ImageStore| s.get_or_request(&id, sources, 8, 8, Variant::Fit { ink: None }, 150);
    assert!(request(&mut store).is_none());
    let late = futures::executor::block_on(rx.next()).unwrap();
    cancel(&mut store);
    assert!(request(&mut store).is_none());
    store.on_loaded(late);
    assert!(!store.is_failed(&id));
    store.on_loaded(futures::executor::block_on(rx.next()).unwrap());
    assert!(store.is_failed(&id));
}

#[test]
fn timing_out_discards_only_the_pending_pair() {
    let dir = tempfile::tempdir().unwrap();
    let data = DataPaths::at(dir.path());
    let (mut store, mut rx) = ImageStore::new(data.images_cache_dir(), &AppPaths::for_data(&data));
    let file = dir.path().join("picture.png");
    image::RgbaImage::from_pixel(8, 8, image::Rgba([255u8; 4])).save(&file).unwrap();
    let mut show = idle(&["a", "b", "late", "next"]);
    let mut now = Instant::now();
    for key in ["a", "b", "late"] {
        for id in &request(key).ids {
            let sources = || vec![ImageRef::File(file.clone())];
            assert!(store.get_or_request(id, sources, 8, 8, Variant::Cover, 1).is_none());
            if key != "late" || id.contains(":logo:") {
                store.on_loaded(futures::executor::block_on(rx.next()).unwrap());
            }
        }
        if key == "late" {
            show.resolve(now, |key, _| Candidate::Loading(request(key)));
        } else {
            show.resolve(now, ready);
            now += show.slide;
            assert_eq!(show.advance_showcase(now, 3), Step::Next);
        }
        show.pin_slides(&mut store);
    }
    let late = futures::executor::block_on(rx.next()).unwrap();
    let Step::Cancel(ids) = show.advance_showcase(now + Duration::from_secs(16), 3) else { panic!("expected timeout") };
    assert_eq!(ids, request("late").ids);
    assert_eq!(show.order[show.at], "next");
    show.discard(&mut store, &ids);
    store.on_loaded(late);
    assert!(ids.iter().all(|id| store.loaded(id).is_none() && store.source(id).is_none()));
    for key in ["a", "b"] {
        assert!(request(key).ids.iter().all(|id| store.loaded(id).is_some()));
    }
    drop(show);
    cancel(&mut store);
    assert!(request("b").ids.iter().all(|id| store.loaded(id).is_none()));
}

#[test]
fn a_cached_cover_cannot_rescue_an_uncached_hero() {
    use heronite_data::{json_store, Library};
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    let hero = "https://example.invalid/hero.png";
    let cover = "https://example.invalid/cover.png";
    let cache = paths.images_cache_dir();
    std::fs::create_dir_all(&cache).unwrap();
    image::RgbaImage::from_pixel(8, 12, image::Rgba([255u8; 4]))
        .save_with_format(heronite_images::cache_path(&cache, cover), image::ImageFormat::Png)
        .unwrap();
    json_store::write(
        &paths.sideload_library(),
        &json!({"games":[
            {"app_name":"a","runner":"sideload","title":"A","art_background":hero,"art_cover":cover}
        ]}),
    )
    .unwrap();
    let lib = Arc::new(Library::load(&paths).unwrap());
    let art = ArtChains::new(lib);
    let (mut store, mut rx) = ImageStore::new(cache.clone(), &AppPaths::for_data(&paths));
    let mut loads = |id: &str, chain| {
        let id = id.into();
        assert!(store.get_or_request(&id, || local(chain, &cache), 8, 8, Variant::Stage { blur_px: 0., saturation: 1. }, 1).is_none());
        store.on_loaded(futures::executor::block_on(rx.next()).unwrap());
        store.loaded(&id).is_some()
    };
    assert!(art.has_backdrop("sideload_a"));
    assert!(!loads("showcase", art.backdrop("sideload_a")));
    assert!(loads("classic", art.stage("sideload_a")));
}

fn keys(names: &[&str]) -> Vec<SharedString> {
    names.iter().map(|k| (*k).to_owned().into()).collect()
}

#[test]
fn a_reload_changes_only_the_unvisited_part_of_a_round() {
    let dir = tempfile::tempdir().unwrap();
    let data = DataPaths::at(dir.path());
    let (mut store, _rx) = ImageStore::new(data.images_cache_dir(), &AppPaths::for_data(&data));
    let mut show = idle(&["first", "broken", "gone", "kept", "second"]);
    let start = Instant::now();
    show.resolve(start, ready);
    let next = start + show.slide;
    assert_eq!(show.advance_showcase(next, 11), Step::Next);
    show.resolve(next, |key, pending| if key == "broken" { Candidate::Failed } else { ready(key, pending) });
    let slide = show.cur.as_ref().unwrap().art.clone();
    assert_eq!(show.cur.as_ref().unwrap().key, "second");
    let lib = Arc::new(heronite_data::Library::load(&data).unwrap());
    let source = ArtChains::new(lib);
    assert!(!show.reload_showcase(source.clone(), keys(&["new", "first", "kept", "broken"]), &mut store));
    assert!(show.showcase.as_ref().unwrap().source.same_as(&source));
    assert_eq!(show.order, keys(&["first", "second", "kept", "new"]));
    assert_eq!(show.at, 1);
    assert!(Arc::ptr_eq(&show.cur.as_ref().unwrap().art, &slide));
    assert_eq!(show.advance_showcase(next + Duration::from_secs(4), 7), Step::Wait(Duration::from_secs(1)));
    let mut now = next + show.slide;
    assert_eq!(show.advance_showcase(now, 7), Step::Next);
    show.resolve(now, |_, _| Candidate::Loading(request("kept")));
    assert!(Arc::ptr_eq(&show.cur.as_ref().unwrap().art, &slide));
    // A removed game finishes its turn, but is gone at the next shuffle.
    for key in ["kept", "new"] {
        show.resolve(now, ready);
        assert_eq!(show.cur.as_ref().unwrap().key, key);
        now += show.slide;
        assert_eq!(show.advance_showcase(now, 7), Step::Next);
    }
    show.order.sort();
    assert_eq!(show.order, keys(&["first", "kept", "new"]));
}

#[test]
fn reload_retries_the_pending_key_and_ignores_its_old_result() {
    let dir = tempfile::tempdir().unwrap();
    let data = DataPaths::at(dir.path());
    let (mut store, mut rx) = ImageStore::new(data.images_cache_dir(), &AppPaths::for_data(&data));
    let mut show = idle(&["a", "b", "c"]);
    let now = Instant::now();
    show.resolve(now, ready);
    let next = now + show.slide;
    assert_eq!(show.advance_showcase(next, 3), Step::Next);
    let old = request("b");
    let sources = || vec![ImageRef::File(dir.path().join("missing.png"))];
    store.get_or_request(&old.ids[0], sources, 8, 8, Variant::Cover, 1);
    let late = futures::executor::block_on(rx.next()).unwrap();
    show.resolve(next, |_, _| Candidate::Loading(old.clone()));
    show.pin_slides(&mut store);
    store.recheck_sources();
    assert!(!show.reload_showcase(ArtChains::default(), keys(&["c", "a", "b"]), &mut store));
    assert_eq!(show.cur.as_ref().unwrap().key, "a");
    assert_eq!(show.at, 1);
    let generation = show.showcase.as_ref().unwrap().generation;
    let mut retried = false;
    show.resolve(next, |key, pending| {
        assert_eq!(key, "b");
        assert!(pending.is_none());
        let new = super::Request::new(key, generation, old.logo, old.art);
        assert_ne!(new.ids, old.ids);
        retried = true;
        Candidate::Loading(new)
    });
    assert!(retried);
    store.on_loaded(late);
    assert!(!store.is_failed(&old.ids[0]));
    assert!(store.source(&old.ids[0]).is_none());
    show.resolve(next, ready);
    assert_eq!(show.cur.as_ref().unwrap().key, "b");
}

#[test]
fn dim_can_gain_a_first_picture_but_does_not_retry_failed_games() {
    let dir = tempfile::tempdir().unwrap();
    let data = DataPaths::at(dir.path());
    let (mut store, _rx) = ImageStore::new(data.images_cache_dir(), &AppPaths::for_data(&data));
    let mut show = idle(&["broken"]);
    show.resolve(Instant::now(), |_, _| Candidate::Failed);
    assert_eq!(show.mode, IdleMode::Dim);
    assert!(!show.reload_showcase(ArtChains::default(), keys(&["broken"]), &mut store));
    assert_eq!(show.mode, IdleMode::Dim);
    assert!(show.reload_showcase(ArtChains::default(), keys(&["broken", "a"]), &mut store));
    assert_eq!(show.mode, IdleMode::Attract);
    assert_eq!(show.order, keys(&["a"]));
    show.resolve(Instant::now(), ready);
    assert_eq!(show.cur.as_ref().unwrap().key, "a");
    assert!(!show.reload_showcase(ArtChains::default(), keys(&["broken"]), &mut store));
    assert_eq!(show.mode, IdleMode::Dim);
    assert!(show.cur.is_none() && show.prev.is_none() && show.order.is_empty());
}

#[test]
fn the_platform_label_describes_this_copy() {
    use heronite_data::organize::GameExtras;
    use heronite_data::{json_store, Library};
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    json_store::write(&paths.sideload_library(), &json!({"games":[{"app_name":"a","runner":"sideload","title":"A"}]})).unwrap();
    json_store::write(
        &paths.metadata(),
        &json!({"games":{"sideload:a":{"appName":"a","runner":"sideload","platforms":["PlayStation 4", "PC"]}}}),
    )
    .unwrap();
    let lib = Library::load(&paths).unwrap();
    let mut game = lib.get("sideload_a").unwrap().as_ref().clone();
    let mut extras = GameExtras::default();
    let label =
        |game: &heronite_data::CollectionGame, extras: &GameExtras| Caption::new(pixel([255; 4]), request("a").ids, game, extras).system;
    assert_eq!(label(&game, &extras).as_deref(), Some("PC"));
    Arc::make_mut(&mut game.game).install.platform = Some("linux".into());
    assert_eq!(label(&game, &extras).as_deref(), Some("LINUX"));
    game.launch_kind = Some("emulator".into());
    extras.systems.insert(game.key.clone(), "Saturn".into());
    assert_eq!(label(&game, &extras).as_deref(), Some("SATURN"));
    extras.systems.insert(game.key.clone(), "Other".into());
    assert!(label(&game, &extras).is_none());
    extras.systems.clear();
    assert!(label(&game, &extras).is_none());
}
