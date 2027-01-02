use super::*;
use std::sync::mpsc;
use std::time::Duration;

fn write_png(path: &std::path::Path, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) {
    let mut img = image::RgbaImage::new(w, h);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba(f(x, y));
    }
    img.save(path).unwrap();
}

fn opts(dir: &std::path::Path) -> Opts {
    let mut o = Opts::new(dir.join("images-cache"), Some(dir.join("thumbs")));
    o.allow_network = false;
    o
}

#[test]
fn bgra_layout_and_straight_alpha() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("red.png");
    write_png(&p, 40, 60, |_, _| [255, 0, 0, 255]);
    let mut o = opts(dir.path());
    o.thumbs_dir = None;
    let d = load_cover(&[ImageRef::File(p.clone())], 20, 30, &o).unwrap();
    assert_eq!((d.width, d.height, d.bgra.len(), d.bgra.capacity()), (20, 30, 20 * 30 * 4, 20 * 30 * 4));
    for px in d.bgra.chunks(4) {
        assert_eq!(px, [0, 0, 255, 255]);
    }
    let p2 = dir.path().join("g.png");
    write_png(&p2, 8, 8, |_, _| [0, 200, 0, 100]);
    let d = load_cover(&[ImageRef::File(p2)], 4, 4, &o).unwrap();
    for px in d.bgra.chunks(4) {
        assert!(px[0] <= 1 && (px[1] as i32 - 200).abs() <= 1 && px[2] <= 1 && (px[3] as i32 - 100).abs() <= 1, "{px:?}");
    }
    let d = load_cover(&[ImageRef::File(p)], 2, 3, &o).unwrap();
    let ptr = d.bgra.as_ptr();
    let buf = d.into_image_buffer();
    assert_eq!(buf.as_raw().as_ptr(), ptr);
    assert_eq!(buf.get_pixel(0, 0).0, [0, 0, 255, 255]);
}

#[test]
fn jxl_uses_the_same_artwork_pipeline_as_other_pictures() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("art.jxl");
    std::fs::write(&p, include_bytes!("../tests/fixtures/opaque-4x3.jxl")).unwrap();
    let o = opts(dir.path());
    let chain = [ImageRef::File(p)];
    let d = load_cover(&chain, 4, 3, &o).unwrap();
    assert_eq!((d.width, d.height), (4, 3));
    assert_eq!(d.bgra, [0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 60, 40, 20, 255].repeat(3));
    assert_eq!(d, load_cover(&chain, 4, 3, &o).unwrap());
}

#[test]
fn thumb_cache_hit_and_invalidation() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.png");
    write_png(&p, 40, 40, |x, _| [x as u8 * 6, 10, 20, 255]);
    let o = opts(dir.path());
    let chain = [ImageRef::File(p.clone())];
    let a = load_cover(&chain, 16, 16, &o).unwrap();
    let thumbs = std::fs::read_dir(dir.path().join("thumbs"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".hit"))
        .count();
    assert_eq!(thumbs, 1);
    let b = load_cover(&chain, 16, 16, &o).unwrap();
    assert_eq!(a, b);
    load_cover(&chain, 17, 16, &o).unwrap();
    write_png(&p, 41, 40, |_, _| [200, 0, 0, 255]);
    let c = load_cover(&chain, 16, 16, &o).unwrap();
    assert_ne!(a, c);
    let thumbs = std::fs::read_dir(dir.path().join("thumbs"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".hit"))
        .count();
    assert_eq!(thumbs, 3);
}

fn loader_with_png(dir: &std::path::Path, threads: usize) -> (Loader, ImageRef) {
    let p = dir.join("a.png");
    write_png(&p, 64, 64, |_, _| [1, 2, 3, 255]);
    let mut o = opts(dir);
    o.thumbs_dir = None;
    let mut cfg = LoaderConfig::new(o);
    cfg.threads = threads;
    (Loader::new(cfg), ImageRef::File(p))
}

#[test]
fn steam_icon_skips_banners_and_nested_capsules() {
    let dir = tempfile::tempdir().unwrap();
    let icon = ImageRef::SteamIcon(dir.path().to_owned());
    std::fs::write(dir.path().join("header.jpg"), b"header").unwrap();
    std::fs::create_dir(dir.path().join(format!("{}.jpg", "0".repeat(40)))).unwrap();
    assert!(icon.local_path().is_none());
    let file = dir.path().join(format!("{}.jpg", "a".repeat(40)));
    std::fs::write(&file, b"icon").unwrap();
    assert_eq!(icon.local_path(), Some(file));
}

#[test]
fn loader_reports_the_decoded_file_even_after_a_broken_first_choice() {
    let dir = tempfile::tempdir().unwrap();
    let (loader, first) = loader_with_png(dir.path(), 1);
    let broken = dir.path().join("broken.png");
    std::fs::write(&broken, b"broken PNG").unwrap();
    let other = dir.path().join("wide.png");
    write_png(&other, 70, 50, |_, _| [200, 30, 10, 255]);
    let find = ImageRef::Find { dir: dir.path().to_owned(), name: "wide.png".into() };

    for (chain, winner, bgra) in [
        (vec![first.clone(), find.clone()], first.clone(), [3, 2, 1, 255]),
        (vec![ImageRef::File(broken), find, first], ImageRef::File(other), [10, 30, 200, 255]),
    ] {
        let (tx, rx) = mpsc::channel();
        let request = Request { chain, width: 70, height: 70, variant: Variant::Fit { ink: None }, priority: 0 };
        loader.submit_with_source(request, move |result, source| {
            let _ = tx.send((result, source.cloned()));
        });
        let (result, source) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(source, Some(winner));
        assert_eq!(result.unwrap().bgra[..4], bgra);
    }
}

#[test]
fn loader_runs_higher_priority_first_and_cancels() {
    let dir = tempfile::tempdir().unwrap();
    let (l, img) = loader_with_png(dir.path(), 1);
    let (tx, rx) = mpsc::channel();
    let mk = |w: u32, prio: i32| Request::cover(vec![img.clone()], w, 32, prio);
    let (gate_tx, gate_rx) = mpsc::channel::<()>();
    l.submit(mk(31, 1000), move |_| {
        let _ = gate_rx.recv_timeout(Duration::from_secs(5));
    });
    std::thread::sleep(Duration::from_millis(100)); // worker now inside the callback
    let low = l.submit_channel(mk(10, 0), tx.clone());
    let mid = l.submit_channel(mk(11, 5), tx.clone());
    let high = l.submit_channel(mk(12, 9), tx.clone());
    let cancelled = l.submit_channel(mk(13, 7), tx.clone());
    assert!(l.cancel(cancelled));
    l.set_priority(low, 20); // bump the lowest to the front
    gate_tx.send(()).unwrap();
    let order: Vec<RequestKey> = (0..3).map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap().0).collect();
    assert_eq!(order, vec![low, high, mid]);
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err(), "cancelled request must not call back");
}

#[test]
fn a_picture_s_size_is_read_from_its_header_and_checked_against_what_the_loader_decodes() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("wide.png");
    write_png(&p, 30, 12, |_, _| [0, 0, 0, 255]);
    assert_eq!(source_size(&std::fs::read(&p).unwrap()).unwrap(), (30, 12));
    let mut jpeg = Vec::new();
    image::RgbImage::new(9, 4).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
    assert_eq!(source_size(&jpeg).unwrap(), (9, 4));
    assert!(matches!(source_size(b"not a picture at all"), Err(ImageError::NotAnImage(_))));
    assert!(fits_source_pixels(12_000, 10_000) && !fits_source_pixels(12_000, 10_001));
}
