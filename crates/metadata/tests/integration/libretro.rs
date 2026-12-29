use std::collections::HashMap;
use std::fs;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;

use super::common::{png_of, Req, Resp, Server};
use heronite_data::json_store;
use heronite_data::paths::DataPaths;
use heronite_metadata::sources::{SourceContext, SourceGame};
use heronite_metadata::*;
use parking_lot::Mutex;
use serde_json::{json, Value};

const PREFIX: &str = "/libretro/";
const SNES: &str = "Nintendo - Super Nintendo Entertainment System";

type Files = Arc<Mutex<HashMap<String, (u32, u32)>>>;

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

fn asked(req: &Req) -> Option<String> {
    let rest = unescape(req.path().strip_prefix(PREFIX)?);
    if let Some((system, name)) = rest.split_once("/Named_Logos/") {
        return Some(format!("logo:{system}/{}", name.strip_suffix(".png")?));
    }
    let (system, name) = rest.split_once("/Named_Boxarts/")?;
    Some(format!("{system}/{}", name.strip_suffix(".png")?))
}

struct Mock {
    server: Server,
    files: Files,
    outage: Arc<AtomicU16>,
    _throttled: Arc<AtomicU16>,
}

impl Mock {
    fn requests(&self) -> Vec<String> {
        self.server.log.lock().iter().filter_map(asked).filter(|k| !k.starts_with("logo:")).collect()
    }
}

fn mock(files: &[(&str, u32, u32)]) -> Mock {
    let files: Files = Arc::new(Mutex::new(files.iter().map(|(n, w, h)| (n.to_string(), (*w, *h))).collect()));
    let outage = Arc::new(AtomicU16::new(0));
    let throttled = Arc::new(AtomicU16::new(0));
    let (f, o, t) = (files.clone(), outage.clone(), throttled.clone());
    let server = Server::start(move |req: &Req| {
        if let Some(key) = asked(req) {
            if t.load(Ordering::SeqCst) > 0 {
                t.fetch_sub(1, Ordering::SeqCst);
                return Resp::status(429).with_header("Retry-After", "1");
            }
            return match (o.load(Ordering::SeqCst), f.lock().get(&key)) {
                (0, Some(&(w, h))) => match req.header("Range") {
                    Some("bytes=0-31") => {
                        let mut r = Resp::image(png_of(w, h, 32)).with_header("Content-Range", "bytes 0-31/314351");
                        r.status = 206;
                        r
                    }
                    _ => Resp::image(png_of(w, h, 3000)),
                },
                (0, None) => Resp::status(404),
                (status, _) => Resp::status(status),
            };
        }
        match req.path() {
            "/lutris/api/games" => {
                let q = req.query("search").unwrap_or_default();
                Resp::json(json!({"count": 1, "results": [{"id": 1, "name": q, "slug": q.to_lowercase().replace(' ', "-"), "year": 1991}]}))
            }
            p if p.starts_with("/lutris/api/games/") => {
                let slug = p.trim_start_matches("/lutris/api/games/");
                let name = if slug.starts_with("sonic") { "Sonic The Hedgehog" } else { "Super Metroid" };
                Resp::json(json!({"name": name, "slug": slug, "year": 1991, "description": "What Lutris says.",
                                  "genres": [{"name": "Platform"}], "platforms": [], "coverart": "https://lutris.net/c.jpg"}))
            }
            _ => Resp::status(404),
        }
    });
    Mock { server, files, outage, _throttled: throttled }
}

fn emulated(platform: &str, rom: Option<&str>, title: &str) -> SourceGame {
    SourceGame {
        app_name: "a".into(),
        runner: "sideload".into(),
        title: title.into(),
        emulated: true,
        platform: Some(platform.into()),
        rom_file: rom.map(Into::into),
        ..Default::default()
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    paths: DataPaths,
    svc: MetadataService,
    mock: Mock,
}

fn write(path: &std::path::Path, v: Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    json_store::write(path, &v).unwrap();
}

fn entry(app: &str, title: &str, platform: &str, rom: &str) -> Value {
    json!({"appName": app, "runner": "sideload", "title": title, "playniteId": "", "source": "emulator", "launchKind": "emulator",
           "platformId": platform, "roms": [{"path": rom}]})
}

fn setup(files: &[(&str, u32, u32)], keep: &[&str]) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path());
    write(
        &paths.local_meta(),
        json!({"games": {
            "sonic": entry("sonic", "Sonic The Hedgehog", "sega_genesis", "/roms/md/Sonic The Hedgehog (USA, Europe).md"),
            "renamed": entry("renamed", "Sonic The Hedgehog", "sega_genesis", "/roms/md/sonic.md"),
            "sm": entry("sm", "Super Metroid", "nintendo_super_nes", "/roms/snes/Super Metroid (Japan, USA) (En,Ja).sfc"),
            "ps3": entry("ps3", "Demon's Souls", "sony_playstation3", "/roms/ps3/Demon's Souls (USA)/PS3_GAME/USRDIR/EBOOT.BIN"),
            "hk": {"appName": "hk", "runner": "sideload", "title": "Hollow Knight", "playniteId": "", "source": "manual", "launchKind": "executable"}
        }}),
    );
    write(&paths.collection_settings(), json!({"metadata": {"keepCoverFamilies": keep}}));
    let mock = mock(files);
    let svc = MetadataService::with_endpoints(paths.clone(), mock.server.endpoints());
    Setup { _dir: dir, paths, svc, mock }
}

fn args(app: &str, title: &str) -> MetadataApplyArgs {
    MetadataApplyArgs { app_name: app.into(), runner: "sideload".into(), title: title.into(), ..Default::default() }
}

fn lookup(s: &Setup, game: &SourceGame) -> Lookup<MetadataCandidate> {
    let sources = s.svc.sources();
    let source = sources.lookups().find(|l| l.descriptor().id == "libretro").unwrap();
    source.lookup(&SourceContext::new(&s.paths, &s.svc.http), game)
}

fn url(s: &Setup, system: &str, name: &str) -> String {
    let escape = |text: &str| text.replace(' ', "%20").replace(',', "%2C");
    format!("{}/libretro/{}/Named_Boxarts/{}.png", s.mock.server.base, escape(system), escape(name))
}

#[test]
fn the_dumps_own_name_is_one_request_and_a_sure_match() {
    let s = setup(&[("Nintendo - Super Nintendo Entertainment System/Super Metroid (Japan, USA) (En,Ja)", 512, 357)], &[]);
    let c =
        lookup(&s, &emulated("nintendo_super_nes", Some("Super Metroid (Japan, USA) (En,Ja).sfc"), "Super Metroid")).into_option().unwrap();
    assert_eq!((c.matched_by, c.match_name.as_deref(), c.match_id), (Some(MatchedBy::ExactTitle), Some("Super Metroid"), None));
    assert!(c.matched_by.unwrap().is_sure() && c.adult_pictures.is_empty(), "no rating, nothing flagged adult");
    assert_eq!(s.mock.requests(), [format!("{SNES}/Super Metroid (Japan, USA) (En,Ja)")]);
    let req = s.mock.server.log.lock()[0].clone();
    assert_eq!(req.method, "GET");
    assert_eq!(req.header("Range"), Some("bytes=0-31"), "the head of the picture only");
    assert_eq!(req.header("User-Agent").unwrap_or_default(), format!("Heronite/{}", env!("CARGO_PKG_VERSION")));
    let md = &c.metadata;
    assert_eq!(md.cover_wide_url.as_deref(), Some(url(&s, SNES, "Super Metroid (Japan, USA) (En,Ja)").as_str()));
    assert!(md.cover_url.is_none() && md.cover_square_url.is_none() && md.hero_url.is_none() && md.title.is_none());
}

#[test]
fn the_shape_of_the_picture_picks_the_cover_family() {
    let files = [
        ("Sega - Mega Drive - Genesis/Tall (USA)", 512, 731),
        ("Sony - PlayStation/Round (USA)", 512, 512),
        ("Nintendo - Nintendo 64/Wide (USA)", 512, 357),
    ];
    let s = setup(&files, &["square", "wide"]);
    let fields = |c: &MetadataCandidate| {
        let m = &c.metadata;
        (m.cover_url.is_some(), m.cover_square_url.is_some(), m.cover_wide_url.is_some())
    };
    let tall = lookup(&s, &emulated("sega_genesis", Some("Tall (USA).md"), "Tall")).into_option().unwrap();
    let square = lookup(&s, &emulated("sony_playstation", Some("Round (USA).chd"), "Round")).into_option().unwrap();
    let wide = lookup(&s, &emulated("nintendo_64", Some("Wide (USA).z64"), "Wide")).into_option().unwrap();
    assert_eq!((fields(&tall), fields(&square), fields(&wide)), ((true, false, false), (false, true, false), (false, false, true)));

    let only = |families: &[&str]| SourceGame {
        fields: Some(families.iter().map(|f| f.to_string()).collect()),
        ..emulated("sony_playstation", Some("Round (USA).chd"), "Round")
    };
    let before = s.mock.requests().len();
    assert!(matches!(lookup(&s, &only(&["cover", "coverWide"])), Lookup::NotFound));
    assert_eq!(s.mock.requests().len(), before + 1);
    assert!(lookup(&s, &only(&["coverSquare"])).into_option().is_some());
    let before = s.mock.requests().len();
    assert!(matches!(lookup(&s, &only(&["hero", "description"])), Lookup::Skipped));
    assert_eq!(s.mock.requests().len(), before);
}

#[test]
fn a_server_that_cannot_answer_is_unreachable_and_a_page_is_not_a_picture() {
    let s = setup(&[("Sega - Mega Drive - Genesis/Sonic The Hedgehog (USA, Europe)", 512, 731)], &[]);
    let game = emulated("sega_genesis", Some("Sonic The Hedgehog (USA, Europe).md"), "Sonic The Hedgehog");
    for status in [429, 500, 503, 400, 401, 403] {
        s.mock.outage.store(status, Ordering::SeqCst);
        let before = s.mock.requests().len();
        assert!(matches!(lookup(&s, &game), Lookup::Unreachable), "{status}");
        assert_eq!(s.mock.requests().len(), before + 1, "{status}: it stops at the first answer it cannot use");
    }
    s.mock.outage.store(0, Ordering::SeqCst);
    s.mock.files.lock().clear();
    let portal = Server::start(|_: &Req| Resp::html("<html>sign in</html>"));
    let http = Http::new(Endpoints { libretro_thumbnails: portal.base.clone(), ..s.mock.server.endpoints() });
    let found = heronite_metadata::libretro::find(&http, &game, heronite_i18n::Lang::En, &[heronite_data::cover_family::CoverFamily::Tall]);
    assert!(matches!(found, Lookup::NotFound));

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            drop(stream);
        }
    });
    let svc = MetadataService::with_endpoints(
        s.paths.clone(),
        Endpoints { libretro_thumbnails: dead.clone(), lutris: format!("{dead}/lutris"), ..s.mock.server.endpoints() },
    );
    let preview = svc.preview_game_metadata(&args("sonic", "Sonic The Hedgehog")).unwrap();
    assert!(preview.offline, "every network source asked was unreachable");
    let svc = MetadataService::with_endpoints(s.paths.clone(), Endpoints { libretro_thumbnails: dead, ..s.mock.server.endpoints() });
    let preview = svc.preview_game_metadata(&args("sonic", "Sonic The Hedgehog")).unwrap();
    assert!(!preview.offline && preview.candidates.iter().any(|c| c.source == "lutris"));
}

#[test]
fn a_picture_guess_keeps_the_same_cover_with_rom_titles_on_or_off() {
    let s = setup(&[("Sega - Mega Drive - Genesis/Sonic The Hedgehog (USA)", 512, 731)], &[]);
    let name = "Sonic The Hedgehog";
    write(&s.paths.sideload_library(), json!({"games": [{"runner":"sideload", "app_name":"renamed", "title":name}]}));
    for on in [false, true] {
        heronite_data::settings::update_metadata(&s.paths, |m| {
            m.use_rom_titles = on;
            for d in s.svc.sources().descriptors() {
                heronite_data::source_prefs::set_on(m, &d.id, matches!(d.id.as_str(), "store" | "libretro"));
            }
        })
        .unwrap();
        let p = s.svc.preview_game_metadata(&args("renamed", name)).unwrap();
        assert!(p.candidates.iter().any(|c| c.source == "libretro" && c.matched_by == Some(MatchedBy::FuzzyTitle)));
        assert_eq!(p.proposed.field_sources.get("cover").map(String::as_str), Some("libretro"));
        assert!(p.proposed.title.is_none() && p.review.is_none());
    }
}
