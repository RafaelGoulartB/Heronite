//! Bringing a whole Playnite 10 library over, end to end, from a library the
//! real LiteDB 4.1.4 engine wrote the way Playnite 10 writes it
//! (`tests/fixtures/playnite10`, see its `generator/README.md`). The pictures
//! are made here (small PNGs, and a 3 MB background), not kept in git.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use heronite_import::litedb::{self, Bson, Document};
use heronite_import::playnite::{self, Install};
use serde_json::{json, Value};

/// The fixture, as committed.
fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("playnite10")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            copy_dir(&path, &to.join(entry.file_name()));
        } else {
            std::fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

/// `expected.json`: what LiteDB 4.1.4 itself reads of every file.
fn expected() -> Value {
    serde_json::from_slice(&std::fs::read(fixture().join("expected.json")).unwrap()).unwrap()
}

// ---------------------------------------------------------------- pictures

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for b in bytes {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// A valid RGB PNG of `width` × `height` pixels, its pixels stored (not
/// compressed), so its size follows its pixels.
fn png(width: u32, height: u32, seed: u8) -> Vec<u8> {
    let row = 1 + width as usize * 3;
    let mut raw = Vec::with_capacity(row * height as usize);
    for y in 0..height {
        raw.push(0);
        for x in 0..width {
            raw.extend([seed ^ x as u8, (y as u8).wrapping_add(seed), (x ^ y) as u8]);
        }
    }
    // zlib, stored blocks.
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65_535).peekable();
    while let Some(chunk) = chunks.next() {
        z.push(u8::from(chunks.peek().is_none()));
        let len = chunk.len() as u16;
        z.extend(len.to_le_bytes());
        z.extend((!len).to_le_bytes());
        z.extend(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc32(&body).to_be_bytes());
    };
    let mut ihdr = width.to_be_bytes().to_vec();
    ihdr.extend(height.to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

/// The 4K background of S1: over 3 MB.
const BIG_BACKGROUND: &str = "bg_4k.png";

/// Makes the pictures the library's games name (but the ones named
/// `missing…`): under `library/files`, or Playnite's folder for
/// `{PlayniteDir}\…`. Links stay links.
fn make_pictures(program: &Path, expected: &Value) {
    for g in games_of(&expected["files"]["library/games.db"]["Game"]) {
        for field in ["CoverImage", "BackgroundImage", "Icon"] {
            let Some(value) = g.get(field).and_then(Value::as_str) else { continue };
            if value.starts_with("http") || value.contains("missing") {
                continue;
            }
            let file = match value.strip_prefix("{PlayniteDir}") {
                Some(rest) => program.join(rest.trim_start_matches('\\').replace('\\', "/")),
                None => program.join("library").join("files").join(value.replace('\\', "/")),
            };
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            let bytes = if value.ends_with(BIG_BACKGROUND) { png(1024, 1024, 7) } else { png(8, 12, field.len() as u8) };
            std::fs::write(file, bytes).unwrap();
        }
    }
}

fn games_of(list: &Value) -> Vec<&serde_json::Map<String, Value>> {
    list.as_array().unwrap().iter().map(|g| g.as_object().unwrap()).collect()
}

/// A portable Playnite in a folder of its own: the fixture copied, its
/// pictures made.
struct Playnite {
    dir: tempfile::TempDir,
    program: PathBuf,
    install: Install,
    expected: Value,
}

fn playnite() -> Playnite {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("Playnite");
    copy_dir(&fixture(), &program);
    let expected = expected();
    make_pictures(&program, &expected);
    let install = playnite::install(&program, None).expect("a portable Playnite");
    assert_eq!(install.library, program.join("library"));
    assert_eq!(install.config, program);
    Playnite { dir, program, install, expected }
}

// ---------------------------------------------------------------- BSON as expected.json spells it

fn bson_json(b: &Bson) -> Value {
    match b {
        Bson::Null => Value::Null,
        Bson::Int32(n) => json!(n),
        Bson::Int64(n) => json!({"$int64": n.to_string()}),
        Bson::Double(n) => json!({"$double": n}),
        Bson::String(s) => json!(s),
        Bson::Bool(b) => json!(b),
        Bson::Binary(4, bytes) => json!({"$guid": litedb::guid(bytes).unwrap()}),
        Bson::Binary(kind, bytes) => json!({"$binary": format!("{kind}:{bytes:02x?}")}),
        Bson::ObjectId(b) => json!({"$oid": b.iter().map(|x| format!("{x:02x}")).collect::<String>()}),
        Bson::DateTime(ms) => json!({"$date": ms}),
        Bson::Decimal(_) => json!({"$decimal": "?"}),
        Bson::MinValue => json!({"$minKey": 1}),
        Bson::MaxValue => json!({"$maxKey": 1}),
        Bson::Array(items) => Value::Array(items.iter().map(bson_json).collect()),
        Bson::Document(d) => doc_json(d),
    }
}

fn doc_json(d: &Document) -> Value {
    Value::Object(d.0.iter().map(|(k, v)| (k.clone(), bson_json(v))).collect())
}

/// Every document of `docs` equals LiteDB's own, field by field, in its
/// fields' order.
fn assert_same_documents(file: &str, ours: &[Document], theirs: &Value) {
    let theirs = theirs.as_array().unwrap();
    assert_eq!(ours.len(), theirs.len(), "{file}: the number of documents");
    for (d, want) in ours.iter().zip(theirs) {
        let got = doc_json(d);
        assert_eq!(&got, want, "{file}: a document differs");
        let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(&got), keys(want), "{file}: the fields' order");
    }
}

// ---------------------------------------------------------------- what LiteDB says of the games

/// A field of a document of `expected.json` as text, number or id.
fn text<'a>(doc: &'a serde_json::Map<String, Value>, field: &str) -> Option<&'a str> {
    doc.get(field).and_then(Value::as_str)
}

fn int(doc: &serde_json::Map<String, Value>, field: &str) -> Option<i64> {
    match doc.get(field)? {
        Value::Number(n) => n.as_i64(),
        Value::Object(o) => o.get("$int64")?.as_str()?.parse().ok(),
        _ => None,
    }
}

fn date(doc: &serde_json::Map<String, Value>, field: &str) -> Option<i64> {
    doc.get(field)?.get("$date")?.as_i64()
}

fn guids(doc: &serde_json::Map<String, Value>, field: &str) -> Vec<String> {
    doc.get(field).and_then(Value::as_array).into_iter().flatten().filter_map(|g| Some(g.get("$guid")?.as_str()?.to_string())).collect()
}

const EMPTY: &str = "00000000-0000-0000-0000-000000000000";

/// The names of the items of a lookup file, by id.
struct Lookups(Value);

impl Lookups {
    fn names(&self, file: &str, ids: &[String]) -> Vec<String> {
        let (_, docs) = self.0["files"][format!("library/{file}.db")].as_object().unwrap().iter().next().unwrap();
        ids.iter()
            .filter_map(|id| {
                games_of(docs)
                    .into_iter()
                    .find(|d| d["_id"]["$guid"].as_str() == Some(id))
                    .and_then(|d| text(d, "Name"))
                    .map(str::to_string)
            })
            .collect()
    }

    /// Playnite's status of a game: its own, else the settings' by its play time.
    fn status(&self, doc: &serde_json::Map<String, Value>) -> String {
        let all = &self.0["files"]["library/completionstatuses.db"];
        let name = |id: &str| {
            games_of(&all["CompletionStatus"]).into_iter().find(|s| s["_id"]["$guid"].as_str() == Some(id)).and_then(|s| text(s, "Name"))
        };
        let own = doc.get("CompletionStatusId").and_then(|v| v["$guid"].as_str()).filter(|id| *id != EMPTY).and_then(name);
        let settings = &all["CompletionStatusSettings"][0];
        let fallback = if int(doc, "Playtime").unwrap_or(0) > 0 { "PlayedStatus" } else { "DefaultStatus" };
        own.or_else(|| name(settings[fallback]["$guid"].as_str().unwrap())).unwrap().to_string()
    }
}

/// The day of `ms` on this computer's calendar (Playnite shows `Added` so).
fn local_day(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).unwrap().with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()
}

fn rfc3339(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn game<'a>(found: &'a heronite_import::Found, title: &str) -> &'a heronite_import::Game {
    found.games.iter().find(|g| g.title == title).unwrap_or_else(|| panic!("no game {title}"))
}

fn same_path(a: Option<&str>, b: &Path) -> bool {
    a.is_some_and(|a| Path::new(a) == b)
}

/// The stores whose games are left to this app's own store pages here (Xbox
/// only on Windows).
fn xbox_is_a_store() -> bool {
    heronite_platform::supported(heronite_platform::Feature::XboxStore)
}

const S1: &str = "Elden Saga: Chronicles of the Ashen Crown";

/// Every library file reads as LiteDB 4.1.4 reads it, document by document
/// and field by field; every game of Playnite comes with what its document
/// holds.
#[test]
fn reads_real_playnite10_library_completely() {
    let pn = playnite();
    let expected = &pn.expected;
    let files = expected["files"].as_object().unwrap();
    assert_eq!(files.len(), 13, "games.db and its 12 files of named items");
    for (file, collections) in files {
        let bytes = std::fs::read(pn.program.join(file)).unwrap();
        let mut all = Vec::new();
        for (name, docs) in collections.as_object().unwrap() {
            let ours = litedb::collection_documents(&bytes, name).unwrap();
            assert_same_documents(&format!("{file} {name}"), &ours, docs);
            all.extend(docs.as_array().unwrap().iter().map(Value::to_string));
        }
        // Read page by page, every collection: the same documents.
        let mut ours: Vec<String> = litedb::documents(&bytes).unwrap().iter().map(|d| doc_json(d).to_string()).collect();
        ours.sort();
        all.sort();
        assert_eq!(ours, all, "{file}: every document of the file");
    }
    let docs = games_of(&expected["files"]["library/games.db"]["Game"]);
    assert_eq!(docs.len(), 24);
    // S1's description is in a chain of extend pages that are not one after
    // the other (pages freed by deleted games were reused).
    assert!(text(docs.iter().find(|d| text(d, "Name") == Some(S1)).unwrap(), "Description").unwrap().len() > 12_000);

    let found = playnite::read(&pn.install).unwrap();
    assert_eq!(found.launcher, heronite_data::launchers::Launcher::Playnite);
    assert!(!found.in_use && !found.flatpak && found.heroic.is_none());
    assert_eq!(found.location, pn.install.library);
    // Every named game once, sorted by name; the unnamed one (Name "" is BSON
    // Null) and the deleted ones never.
    let mut titles: Vec<&str> = docs.iter().filter_map(|d| text(d, "Name")).collect();
    titles.sort_by_key(|t| t.to_lowercase());
    let got: Vec<&str> = found.games.iter().map(|g| g.title.as_str()).collect();
    assert_eq!(got, titles);
    assert_eq!(got.len(), 23);
    assert!(!got.iter().any(|t| t.starts_with("Deleted")));

    // Each game against its document.
    let lookups = Lookups(expected.clone());
    for doc in docs.iter().filter(|d| text(d, "Name").is_some()) {
        let title = text(doc, "Name").unwrap();
        let g = game(&found, title);
        let t = g.transfer.as_ref().unwrap();
        let id = doc["_id"]["$guid"].as_str().unwrap();
        assert_eq!(g.id, id);
        assert_eq!(g.not_installed, doc["IsInstalled"] != json!(true), "{title}");
        assert_eq!(g.minutes, (int(doc, "Playtime").unwrap() as f64 / 60.0).round() as u64, "{title}");
        assert_eq!(g.stars, int(doc, "UserScore").and_then(heronite_import::transfer::stars), "{title}");
        assert_eq!(g.last_played, date(doc, "LastActivity").filter(|ms| *ms > 0).map(rfc3339), "{title}");
        assert!(g.windows && g.prefix.is_none() && g.own.is_none(), "{title}");
        assert_eq!(t.favourite, doc["Favorite"] == json!(true), "{title}");
        assert_eq!(t.hidden, doc["Hidden"] == json!(true), "{title}");
        assert_eq!(t.notes.as_deref(), text(doc, "Notes"), "{title}");
        assert_eq!(t.install_size, int(doc, "InstallSize").map(|b| b as u64), "{title}");
        assert_eq!(t.added, date(doc, "Added").filter(|ms| *ms > 0).map(local_day), "{title}");
        assert_eq!(t.categories, lookups.names("categories", &guids(doc, "CategoryIds")), "{title}");
        assert_eq!(t.status.as_ref().map(|s| s.1.clone()), Some(lookups.status(doc)), "{title}");
        assert_eq!(t.library, pn.install.library);
        let d = &t.details;
        assert_eq!((d.id.as_str(), d.name.as_str()), (id, title));
        assert_eq!(d.description.as_deref(), text(doc, "Description"), "{title}");
        assert_eq!(d.genres, lookups.names("genres", &guids(doc, "GenreIds")), "{title}");
        assert_eq!(d.tags, lookups.names("tags", &guids(doc, "TagIds")), "{title}");
        assert_eq!(d.features, lookups.names("features", &guids(doc, "FeatureIds")), "{title}");
        assert_eq!(d.platforms, lookups.names("platforms", &guids(doc, "PlatformIds")), "{title}");
        assert_eq!(d.developers, lookups.names("companies", &guids(doc, "DeveloperIds")), "{title}");
        assert_eq!(d.publishers, lookups.names("companies", &guids(doc, "PublisherIds")), "{title}");
        assert_eq!(d.age_ratings, lookups.names("ageratings", &guids(doc, "AgeRatingIds")), "{title}");
        assert_eq!(d.series, lookups.names("series", &guids(doc, "SeriesIds")).into_iter().next(), "{title}");
        assert_eq!(d.critic_score, int(doc, "CriticScore"), "{title}");
        // As written, but one in Playnite's folder: its file there.
        let join_parts = |base: &Path, rel: &str| {
            rel.trim_start_matches(['\\', '/'])
                .split(['\\', '/'])
                .filter(|p| !p.is_empty())
                .fold(base.to_path_buf(), |p, part| p.join(part))
        };
        let in_program = |field: &str| {
            let v = text(doc, field)?;
            match v.strip_prefix("{PlayniteDir}") {
                Some(rest) => Some(join_parts(&pn.program, rest).to_string_lossy().into_owned()),
                None => Some(v.to_string()),
            }
        };
        assert_eq!(
            (d.cover_image.clone(), d.background_image.clone()),
            (in_program("CoverImage"), in_program("BackgroundImage")),
            "{title}"
        );
        let links: Vec<&str> =
            doc.get("Links").and_then(Value::as_array).into_iter().flatten().filter_map(|l| l.get("Url")?.as_str()).collect();
        assert_eq!(d.links, links, "{title}");
        assert_eq!(d.sort_name.as_deref(), text(doc, "SortingName").filter(|s| *s != title), "{title}");
        let steam = doc["PluginId"]["$guid"] == json!("cb91dfc9-b977-43bf-8e70-55f46e410fab");
        assert_eq!(t.steam_app_id.as_deref(), text(doc, "GameId").filter(|_| steam), "{title}");
        // A picture made here comes as its file; a missing one or a link never.
        let files = pn.install.library.join("files");
        let picture = |field: &str| {
            let v = text(doc, field)?;
            if v.starts_with("http") || v.contains("missing") {
                return None;
            }
            Some(match v.strip_prefix("{PlayniteDir}") {
                Some(rest) => join_parts(&pn.program, rest),
                None => join_parts(&files, v),
            })
        };
        assert_eq!(g.cover.as_deref().map(Path::new), picture("CoverImage").as_deref(), "{title}");
        assert_eq!(g.banner.as_deref().map(Path::new), picture("BackgroundImage").as_deref(), "{title}");
    }

    // S1: rich and standalone.
    let s1 = game(&found, S1);
    let t = s1.transfer.as_ref().unwrap();
    assert!(!s1.not_installed && !s1.store);
    assert_eq!((s1.minutes, s1.stars, s1.last_played.as_deref()), (2058, Some(5), Some("2024-11-30T09:30:00.000Z")));
    assert_eq!(t.details.release_date.as_deref(), Some("2020-01-05"));
    assert_eq!((t.details.genres.len(), t.details.tags.len(), t.details.features.len()), (15, 15, 15));
    assert_eq!(t.details.age_ratings, ["PEGI 18", "ESRB Mature 17+", "USK 18", "ClassInd 18"]);
    assert_eq!(t.details.series.as_deref(), Some("Elden Saga"));
    assert_eq!(t.details.sort_name.as_deref(), Some("Elden Saga 1"));
    assert_eq!(t.details.links.len(), 3, "the link with no address is left out");
    assert_eq!(t.status.as_ref().unwrap().1, "100% Platinum");
    assert_eq!((t.favourite, t.install_size, t.added.as_deref()), (true, Some(53_687_091_200), Some("2019-03-10")));
    assert_eq!(t.categories, ["RPGs", "All-Time Favorites"]);
    assert!(std::fs::metadata(s1.banner.as_deref().unwrap()).unwrap().len() > 3 * 1024 * 1024, "the 4K background");
    // Its sessions: the crashed one (0 s) and the underflowed one left out, the
    // default action's names (English, Portuguese) none.
    let sessions: Vec<(&str, f64, Option<&str>)> =
        s1.sessions.iter().map(|s| (s.started_at.as_str(), s.elapsed_seconds.get(), s.game_action_name.as_deref())).collect();
    assert_eq!(
        sessions,
        [
            ("2021-07-04T21:30:00.500Z", 5400.0, Some("Play DX12")),
            ("2019-03-15T19:00:00.123Z", 7200.0, None),
            ("2024-11-29T20:00:00.999Z", 3600.0, None),
            ("2024-11-30T09:00:00.000Z", 1800.0, None),
        ]
    );
    assert!(s1.sessions.iter().all(|s| s.source == "playnite"));
    let names: Vec<&str> = t.actions.iter().map(|a| a.name.as_str()).collect();
    if cfg!(windows) {
        // Brought over: its program starts here; its other actions come along.
        assert_eq!(s1.folder.as_deref(), Some(r"C:\Games\Elden Saga"));
        assert_eq!(
            t.start,
            Some(heronite_import::transfer::Start::Program {
                path: r"C:\Games\Elden Saga\EldenSaga.exe".into(),
                args: "-dx12 -skipintro".into(),
                working_dir: None
            })
        );
        assert_eq!(names, ["Official Wiki", "Mod Manager"]);
    } else {
        // Its folder is a Windows one: Playnite starts it.
        assert_eq!((s1.folder.as_deref(), t.start.as_ref()), (None, None));
        assert_eq!(names, ["Official Wiki"]);
    }
    assert_eq!(s1.command, format!("explorer.exe playnite://playnite/start/{}", s1.id));

    // S2: not installed, never brought over, all it knew.
    let s2 = game(&found, "Starfall Odyssey");
    let t = s2.transfer.as_ref().unwrap();
    assert!(s2.not_installed && !s2.store && t.start.is_none() && s2.folder.is_none());
    assert_eq!(t.details.release_date.as_deref(), Some("2024-09"));
    assert_eq!(t.details.age_ratings, ["PEGI 12", "ESRB T"]);
    assert_eq!((t.status.as_ref().unwrap().1.as_str(), t.favourite, s2.stars), ("Plan to Play", true, Some(4)));

    // S3: installed without a folder: a link, or a program in the folder it lacks
    // (never `\missing.exe`, from the drive's root).
    let s3a = game(&found, "Neon Drift Underground");
    assert_eq!(s3a.command, "rundll32.exe url.dll,FileProtocolHandler https://neondrift.example.com/play?mode=cloud");
    assert!(!s3a.not_installed && s3a.folder.is_none() && s3a.transfer.as_ref().unwrap().start.is_none());
    let s3b = game(&found, "Pixel Garden");
    let t = s3b.transfer.as_ref().unwrap();
    assert!(!s3b.not_installed && s3b.folder.is_none() && t.start.is_none() && t.actions.is_empty() && s3b.runs_from.is_none());
    assert_eq!(s3b.command, format!("explorer.exe playnite://playnite/start/{}", s3b.id));
    assert_eq!((t.details.age_ratings.as_slice(), s3b.stars), (["PEGI 5".to_string()].as_slice(), None), "UserScore 0 is none");

    // S4: emulated. A portable emulator's custom profile starts it here, even
    // though its program is not on this PC; a built-in profile whose emulator
    // is not here leaves it to Playnite.
    let s4a = game(&found, "Gran Saga Trilogy");
    match &s4a.transfer.as_ref().unwrap().start {
        Some(heronite_import::transfer::Start::Emulator { name, program, args, roms }) => {
            assert_eq!(name, "PCSX2 (portable)");
            assert!(program.starts_with(&*pn.program.to_string_lossy()) && program.ends_with(r"Emulators\PCSX2\pcsx2-qt.exe"));
            assert_eq!(args, r#"-batch -fullscreen "{ImagePath}""#);
            let roms: Vec<(Option<&str>, bool)> =
                roms.iter().map(|r| (r.name.as_deref(), r.path.ends_with(r"ROMs\PS2\Gran Saga\Gran Saga (Disc 2).chd"))).collect();
            assert_eq!(roms, [(Some("Disc 1"), false), (Some("Disc 2"), true), (Some("Disc 3"), false)]);
        }
        other => panic!("Gran Saga starts with {other:?}"),
    }
    assert!(s4a.runs_from.as_deref().is_some_and(|r| r.ends_with(r"Emulators\PCSX2")), "its emulator's folder");
    assert_eq!(s4a.sessions.len(), 2, "Game Activity's legacy layout");
    let s4b = game(&found, "Ultimate SNES Collection");
    let snes = docs.iter().find(|d| text(d, "Name") == Some("Ultimate SNES Collection")).unwrap();
    assert_eq!(snes["Roms"].as_array().unwrap().len(), 120);
    assert!(s4b.transfer.as_ref().unwrap().start.is_none());
    assert_eq!(s4b.transfer.as_ref().unwrap().status.as_ref().unwrap().1, "3. Zerei");
    assert_eq!(s4b.runs_from.as_deref(), cfg!(windows).then_some(r"C:\Emulators\RetroArch"));

    // S5: stores. Their own links where they have one, else Playnite's.
    let link = |title: &str| game(&found, title).command.clone();
    let steam = game(&found, "Ashen Ring");
    assert!(steam.store && !steam.not_installed);
    assert_eq!(steam.transfer.as_ref().unwrap().steam_app_id.as_deref(), Some("1245620"));
    assert_eq!(link("Ashen Ring"), "rundll32.exe url.dll,FileProtocolHandler steam://rungameid/1245620");
    assert_eq!(steam.transfer.as_ref().unwrap().details.age_ratings, ["ESRB M", "CERO D", "ACB MA15+"]);
    assert_eq!(
        link("Skyforge Arena"),
        "rundll32.exe url.dll,FileProtocolHandler com.epicgames.launcher://apps/a1b2c3d4e5f6?action=launch&silent=true"
    );
    assert_eq!(link("Glacier Run"), "rundll32.exe url.dll,FileProtocolHandler amazon-games://play/amzn1.adg.product.1234");
    assert_eq!(link("Rogue Signal"), "rundll32.exe url.dll,FileProtocolHandler uplay://launch/5595/0");
    assert_eq!(link("Velocity League"), "rundll32.exe url.dll,FileProtocolHandler origin2://game/launch?offerIds=Origin.OFR.50.0004321");
    for title in ["Witchwood Tales", "Frost Legion", "Aurora Fields", "Tiny Lighthouse", "Harbor Lights"] {
        assert_eq!(link(title), format!("explorer.exe playnite://playnite/start/{}", game(&found, title).id), "{title}");
    }
    for (title, store, not_installed) in [
        ("Ashen Ring", true, false),
        ("Witchwood Tales", true, true),
        ("Skyforge Arena", true, true),
        ("Glacier Run", true, false),
        ("Rogue Signal", true, false),
        ("Velocity League", true, false),
        ("Aurora Fields", xbox_is_a_store(), true),
        ("Frost Legion", true, true),
        ("Tiny Lighthouse", false, false),
        ("Clockwork Garden", false, false),
        ("Harbor Lights", false, false),
    ] {
        let g = game(&found, title);
        assert_eq!((g.store, g.not_installed), (store, not_installed), "{title}");
    }
    assert_eq!(game(&found, "Velocity League").sessions, [], "its Game Activity file is broken");
    assert_eq!(game(&found, "Tiny Lighthouse").sessions[0].game_action_name.as_deref(), Some("Launch via itch"));

    // S6: statuses, Playnite's own or by its settings.
    let status = |title: &str| game(&found, title).transfer.as_ref().unwrap().status.as_ref().unwrap().1.clone();
    for (title, name) in [
        ("Witchwood Tales", "On Hold"),
        ("Skyforge Arena", "Abandoned"),
        ("Clockwork Garden", "Abgeschlossen"),
        ("Harbor Lights", "Co-op Backlog"),
        // A deleted status, or none: Playnite's settings (played, or not).
        ("Glacier Run", "Played"),
        ("Rogue Signal", "Not Played"),
        ("Retro Year Only", "Played"),
        ("Frost Legion", "Not Played"),
    ] {
        assert_eq!(status(title), name, "{title}");
    }

    // S7: hidden ones are read, hidden.
    assert!(game(&found, "Secret Garden").transfer.as_ref().unwrap().hidden);
    assert!(game(&found, "Frost Legion").transfer.as_ref().unwrap().hidden);

    // S8: sentinels.
    let retro = game(&found, "Retro Year Only");
    let t = retro.transfer.as_ref().unwrap();
    assert_eq!((t.details.release_date.as_deref(), t.added.as_deref(), retro.last_played.as_deref()), (Some("1998"), None, None));
    assert_eq!((t.details.description.as_deref(), t.notes.as_deref(), retro.cover.as_deref(), retro.stars), (None, None, None, Some(1)));
    let legacy = game(&found, "Legacy Date Release");
    assert_eq!((legacy.transfer.as_ref().unwrap().details.release_date.as_deref(), legacy.stars), (Some("2003-10-15"), Some(3)));
    let sentinel = game(&found, "Ancient Sentinel");
    assert_eq!((sentinel.transfer.as_ref().unwrap().details.release_date.as_deref(), sentinel.stars), (None, Some(5)));
    assert!(same_path(sentinel.cover.as_deref(), &pn.program.join("ExtraMetadata/covers/sentinel.png")), "{{PlayniteDir}}");
    assert_eq!(sentinel.banner, None, "a link Playnite has not downloaded");
    assert_eq!(game(&found, "Rogue Signal").cover, None, "its file is missing");
    // Portable: its folder is under Playnite's, wherever that is.
    let portable = game(&found, "Portable Indie");
    match &portable.transfer.as_ref().unwrap().start {
        Some(heronite_import::transfer::Start::Program { path, args, working_dir }) => {
            assert!(path.starts_with(&*pn.program.to_string_lossy()) && path.ends_with(r"Games\Portable Indie\PortableIndie.exe"));
            assert_eq!(args, "--windowed");
            assert!(working_dir.as_deref().is_some_and(|w| w.ends_with(r"Portable Indie\bin")));
        }
        other => panic!("Portable Indie starts with {other:?}"),
    }
}

/// Swaps `games.db` for each of the files a LiteDB 4.1.4 write cut short
/// leaves: each reads as LiteDB reads it, the games once each, the deleted
/// ones never.
#[test]
fn recovers_all_three_litedb_crash_states() {
    let pn = playnite();
    let final_docs: Vec<Document> = litedb::documents(&std::fs::read(pn.install.library.join("games.db")).unwrap()).unwrap();
    let by_id = |id: &str| final_docs.iter().find(|d| d.guid("_id").as_deref() == Some(id)).map(doc_json);
    let crashes = pn.expected["crash"].as_object().unwrap();
    assert_eq!(crashes.len(), 3);
    for (file, want) in crashes {
        let bytes = std::fs::read(pn.program.join(file)).unwrap();
        let pages = bytes.len() / litedb::PAGE_SIZE;
        // Each carries its journal after its last page.
        assert!(pages > pn.expected["notes"]["games.db v1 pages"].as_u64().unwrap() as usize, "{file}");
        let recovery = bytes[litedb::PAGE_SIZE - 1];
        assert_eq!(recovery == 1, file.ends_with("midwrite.db"), "{file}: the header's recovery byte (4095)");

        // The documents, as LiteDB 4.1.4 itself reads them.
        let ids: Vec<&str> = want["ids"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        let changed = want["changed"].as_array().unwrap();
        let in_order = litedb::collection_documents(&bytes, "Game").unwrap();
        let got: Vec<String> = in_order.iter().map(|d| d.guid("_id").unwrap()).collect();
        assert_eq!(got, ids, "{file}: the games, in _id order");
        for d in &in_order {
            let id = d.guid("_id").unwrap();
            let theirs = changed.iter().find(|c| c["_id"]["$guid"] == json!(id)).cloned().or_else(|| by_id(&id)).unwrap();
            assert_eq!(doc_json(d), theirs, "{file}: game {id}");
        }
        let mut paged: Vec<String> = litedb::documents(&bytes).unwrap().iter().map(|d| d.guid("_id").unwrap()).collect();
        paged.sort();
        let mut sorted = got.clone();
        sorted.sort();
        assert_eq!(paged, sorted, "{file}: read page by page, the same games once each");

        // And through Playnite's import.
        std::fs::copy(pn.program.join(file), pn.install.library.join("games.db")).unwrap();
        let found = playnite::read(&pn.install).unwrap();
        let titles: Vec<&str> = found.games.iter().map(|g| g.title.as_str()).collect();
        let unique: BTreeSet<&str> = titles.iter().copied().collect();
        assert_eq!(unique.len(), titles.len(), "{file}: a game twice");
        assert!(!titles.iter().any(|t| t.starts_with("Deleted")), "{file}: a deleted game came back");
        let ashen = game(&found, "Ashen Ring");
        let neon = game(&found, "Neon Drift Underground").transfer.as_ref().unwrap().details.description.clone().unwrap();
        if file.ends_with("untruncated.db") {
            // The write was whole: the new state.
            assert_eq!(titles.len(), 23);
            assert!(titles.contains(&"Late Arrival"));
            assert_eq!((ashen.minutes, ashen.last_played.as_deref()), (6120, Some("2026-11-29T21:00:00.000Z")));
            assert!(neon.len() > 9_000);
        } else {
            // Cut short: the state before it, whole.
            assert_eq!(titles.len(), 22, "{file}");
            assert!(!titles.contains(&"Late Arrival"), "{file}");
            assert_eq!((ashen.minutes, ashen.last_played.as_deref()), (6000, Some("2024-02-01T22:00:00.000Z")), "{file}");
            assert_eq!(neon, "<p>Street racing at night.</p>", "{file}");
        }
    }
}

// ---------------------------------------------------------------- into the Collection

use heronite_data::{json_store, DataPaths, Library};
use heronite_import::transfer::Start;
use heronite_import::{Include, Report};

const ALL: Include = Include { not_installed: true, store_games: true };

fn sync(pn: &Playnite, paths: &DataPaths, found: &heronite_import::Found, include: Include) -> Report {
    heronite_import::sync(paths, &pn.dir.path().join("home"), found, &Default::default(), false, include).unwrap()
}

fn read_json(file: &Path) -> Value {
    json_store::read_value(file).unwrap()
}

fn app(g: &heronite_import::Game) -> String {
    format!("playnite_{}", g.id)
}

fn key(g: &heronite_import::Game) -> String {
    format!("sideload_{}", app(g))
}

/// This app's status for Playnite's named `name` (`pid`, its id).
fn status_id(name: &str, pid: &str) -> String {
    match name {
        "Plan to Play" => "plan-to-play".into(),
        "On Hold" => "on-hold".into(),
        "Abandoned" => "abandoned".into(),
        "Completed" | "Abgeschlossen" => "completed".into(),
        "Beaten" | "3. Zerei" => "beaten".into(),
        "Played" => "played".into(),
        "Not Played" => "not-played".into(),
        "Playing" => "playing".into(),
        _ => format!("playnite_{pid}"),
    }
}

/// The files under `root` (an import's data folder) and their bytes.
fn written(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push((path.clone(), std::fs::read(&path).unwrap()));
            }
        }
    }
    walk(root, &mut files);
    files.sort();
    files
}

/// The whole library comes into the Collection: every game with all
/// Playnite knew of it, the user's data (favourites, hidden games,
/// categories, ratings, notes, the days they were added, statuses, play
/// time and sessions, other actions), its details and pictures, and the
/// games that can start here brought over. A second import writes nothing.
#[test]
fn syncs_full_multi_year_library_end_to_end() {
    let pn = playnite();
    let found = playnite::read(&pn.install).unwrap();
    let paths = DataPaths::at(pn.dir.path().join("data"));
    assert_eq!(sync(&pn, &paths, &found, ALL), Report { added: 23, updated: 0 });

    let lib = Library::load_with(&paths, true).unwrap();
    let statuses: Value = read_json(&paths.statuses());
    let timestamps: Value = read_json(&paths.timestamps());
    let ratings: Value = read_json(&paths.ratings());
    let added = heronite_data::added::load(&paths);
    let actions = heronite_data::game_actions::load(&paths);
    let sessions: Value = read_json(&paths.sessions());
    let store: Value = read_json(&paths.store_config());
    let ctx = heronite_data::art::ArtContext::new(&paths, None);
    let art = paths.metadata_art_dir();
    let mut favourites = BTreeSet::new();
    let mut hidden = BTreeSet::new();
    let mut categories: std::collections::BTreeMap<String, BTreeSet<String>> = Default::default();
    for g in &found.games {
        let t = g.transfer.as_ref().unwrap();
        let title = g.title.as_str();
        let e = lib.get(&key(g)).unwrap_or_else(|| panic!("{title} is not in the Collection"));
        let m = e.meta.as_ref().unwrap();
        assert_eq!((e.title.as_str(), e.installed), (title, !g.not_installed), "{title}");
        assert_eq!((e.favourite, e.hidden), (t.favourite, t.hidden), "{title}");
        assert_eq!((m.playnite_id.as_str(), m.notes.as_deref()), (g.id.as_str(), t.notes.as_deref()), "{title}");
        assert_eq!(m.steam_app_id, t.steam_app_id, "{title}");
        assert_eq!(m.extra.get("heronitePlayniteSettled"), Some(&json!(true)), "{title}");
        // Its status: Playnite's, as one of this app's, linked to it.
        let (pid, name) = t.status.clone().unwrap();
        assert_eq!(e.status_id, status_id(&name, &pid), "{title}");
        assert_eq!(m.playnite_completion_status_id.as_deref(), Some(pid.as_str()), "{title}");
        let linked = statuses["statuses"].as_array().unwrap().iter().find(|s| s["id"] == json!(e.status_id)).unwrap();
        // A built-in one lists the ids of Playnite's linked to it; one of
        // Playnite's own made here carries its id.
        let ids = linked["playniteIds"].as_array().cloned().unwrap_or_else(|| vec![linked["playniteId"].clone()]);
        assert!(ids.contains(&json!(pid)), "{title}: {name} linked: {linked}");
        // How it starts: brought over when it can start here, else Playnite
        // (or its store's link) starts it.
        match &t.start {
            Some(Start::Program { path, .. }) => {
                assert_eq!(
                    (e.launch_kind.as_deref(), m.remapped_executable.as_deref()),
                    (Some("executable"), Some(path.as_str())),
                    "{title}"
                );
                assert_eq!(e.game.install.executable.as_deref(), Some(path.as_str()));
            }
            Some(Start::Emulator { name, roms, .. }) => {
                assert_eq!((e.launch_kind.as_deref(), m.emulator_name.as_deref()), (Some("emulator"), Some(name.as_str())), "{title}");
                assert_eq!(m.roms.as_ref().unwrap().len(), roms.len());
            }
            None => {
                assert_eq!(e.launch_kind.as_deref(), Some(heronite_data::launchers::LAUNCH_KIND), "{title}");
                assert_eq!(m.launcher_args.as_deref(), Some(g.command.as_str()), "{title}");
            }
        }
        assert_eq!(e.game.install.install_size.is_some(), t.install_size.is_some(), "{title}");
        // Its pictures, as Playnite had them.
        assert_eq!(e.game.art_square, g.cover, "{title}");
        assert_eq!(e.game.art_background, g.banner, "{title}");
        // Play time, last play, first play (its first session, else its last
        // play), and every session.
        let ts = &timestamps[app(g)];
        if g.minutes > 0 || g.last_played.is_some() {
            assert_eq!(ts["totalPlayed"], json!(g.minutes), "{title}");
            assert_eq!(ts["lastPlayed"], json!(g.last_played.clone().unwrap_or_default()), "{title}");
            let first = g.sessions.iter().map(|s| s.started_at.clone()).min().or_else(|| g.last_played.clone()).unwrap_or_default();
            assert_eq!(ts["firstPlayed"], json!(first), "{title}");
            assert_eq!(e.playtime_minutes, g.minutes, "{title}");
        } else {
            assert!(ts.is_null(), "{title}");
        }
        let mut theirs: Vec<Value> = g.sessions.iter().map(|s| serde_json::to_value(s).unwrap()).collect();
        let mut ours: Vec<Value> = sessions["sessions"][app(g)].as_array().cloned().unwrap_or_default();
        let by_start = |v: &Value| v["startedAt"].as_str().unwrap().to_string();
        theirs.sort_by_key(by_start);
        ours.sort_by_key(by_start);
        assert_eq!(ours, theirs, "{title}: its sessions");
        // Rating, the day it was added, other actions.
        assert_eq!(ratings["ratings"][key(g)].as_u64(), g.stars.map(u64::from), "{title}");
        assert_eq!(added.get(&key(g)), t.added.as_ref(), "{title}");
        assert_eq!(actions.get(&key(g)).cloned().unwrap_or_default(), t.actions, "{title}");
        if t.favourite {
            favourites.insert(app(g));
        }
        if t.hidden {
            hidden.insert(app(g));
        }
        for c in &t.categories {
            categories.entry(c.clone()).or_default().insert(heronite_data::categories::game_ref("sideload", &app(g)));
        }

        // Its details, the pictures copied with them.
        let md = heronite_metadata::store::get_game_metadata(&paths, "sideload", &app(g)).unwrap().unwrap();
        let d = &t.details;
        assert_eq!(md.extra.get("playniteSeed"), Some(&json!(1)), "{title}");
        assert_eq!(md.description.is_some(), d.description.is_some(), "{title}");
        assert_eq!((&md.genres, &md.themes, &md.features), (&d.genres, &d.tags, &d.features), "{title}");
        assert_eq!((&md.developers, &md.publishers, &md.series), (&d.developers, &d.publishers, &d.series), "{title}");
        assert_eq!(md.release_date, d.release_date, "{title}");
        assert_eq!(md.age_ratings.len(), d.age_ratings.len(), "{title}: {:?}", d.age_ratings);
        assert_eq!(md.websites, d.links, "{title}");
        let copied = |kind: &str, from: &Option<String>| match from {
            Some(file) => {
                // Named after what its bytes are (the fixture's are PNGs, whatever their names).
                let ext = heronite_metadata::images::local_image_ext(Path::new(file)).unwrap();
                let name = format!("{kind}.{ext}");
                assert!(art.join(key(g)).join(&name).is_file(), "{title}: {name}");
                Some(format!("localart://metadata-art/{}/{name}", key(g)))
            }
            None => None,
        };
        assert_eq!(md.cover_url, copied("cover", &g.cover), "{title}");
        if d.background_image.as_deref().is_some_and(|b| b.starts_with("http")) {
            assert_eq!(md.hero_url, d.background_image, "{title}: a link stays a link");
        } else {
            assert_eq!(md.hero_url, copied("hero", &g.banner), "{title}");
        }
        if g.cover.is_some() {
            let cover = heronite_data::art::card_cover(&ctx, e);
            assert!(matches!(&cover[0], heronite_data::art::ImageRef::File(f) if f.starts_with(&art)), "{title}: {cover:?}");
        }
    }
    let names = |list: &Value| -> BTreeSet<String> {
        list.as_array().unwrap().iter().map(|g| g["appName"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(names(&store["games"]["favourites"]), favourites);
    assert_eq!(names(&store["games"]["hidden"]), hidden);
    assert_eq!(favourites.len(), 3);
    assert_eq!(hidden.len(), 2);
    let ours: std::collections::BTreeMap<String, BTreeSet<String>> =
        serde_json::from_value(store["games"]["customCategories"].clone()).unwrap();
    assert_eq!(ours, categories);
    assert_eq!(categories.len(), 6);

    // Statuses: Playnite's linked to this app's, its own made ones; one no
    // game has is not.
    let list = heronite_data::status::load_statuses(&paths).unwrap();
    let pids = |id: &str| list.iter().find(|s| s.id == id).and_then(|s| s.playnite_ids.clone()).unwrap_or_default().len();
    assert_eq!((pids("beaten"), pids("completed")), (2, 2), "Beaten and 3. Zerei; Completed and Abgeschlossen");
    for name in ["100% Platinum", "Co-op Backlog"] {
        let s = list.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no status {name}"));
        assert!(s.id.starts_with("playnite_") && s.slug == "custom", "{name}");
    }
    assert!(!list.iter().any(|s| s.name == "Never Used Custom"));

    // S1, whole: its 4K background, its description in paragraphs, its
    // details in the game's page.
    let s1 = game(&found, S1);
    let e = lib.get(&key(s1)).unwrap();
    let stage = heronite_data::art::stage_art(&ctx, e);
    match &stage[0] {
        heronite_data::art::ImageRef::File(f) => assert!(std::fs::metadata(f).unwrap().len() > 3 * 1024 * 1024, "{f:?}"),
        other => panic!("S1's stage art is {other:?}"),
    }
    let md = heronite_metadata::store::get_game_metadata(&paths, "sideload", &app(s1)).unwrap().unwrap();
    let description = md.description.clone().unwrap();
    assert!(description.len() > 11_000 && !description.contains('<'), "HTML made text");
    for part in
        ["\n\nUma aventura épica em português", "日本語の説明", "• Online co-op", "\n\nChapter 59:", "The end — or a new beginning."]
    {
        assert!(description.contains(part), "{part}");
    }
    assert_eq!((md.sort_name.as_deref(), md.critic_score.map(|s| s.get())), (Some("Elden Saga 1"), Some(92.0)));
    assert!(md.field_sources.values().all(|s| s == "playnite"));
    let page = heronite_data::focus::focus_details(&paths, e, "en", None);
    assert!(page.description.contains("日本語の説明") && page.description.contains("\n\n"), "{}", page.description);
    assert_eq!(timestamps[app(s1)]["firstPlayed"], json!("2019-03-15T19:00:00.123Z"));
    assert_eq!(actions[&key(s1)][0].name, "Official Wiki");
    // A game that runs here: its arguments with it.
    let portable = game(&found, "Portable Indie");
    let config = read_json(&paths.games_config_dir().join(format!("{}.json", app(portable))));
    assert_eq!(config[app(portable)]["launcherArgs"], json!("--windowed"));
    let entry = lib.get(&key(portable)).unwrap();
    assert_eq!(entry.game.install.install_path, portable.folder);
    // A Steam game knows its Steam app id; the size Playnite measured.
    let steam = lib.get(&key(game(&found, "Ashen Ring"))).unwrap();
    assert_eq!(steam.steam_app_id.as_deref(), Some("1245620"));
    assert_eq!(steam.game.install.install_size.as_deref(), Some("56 GiB"));
    // S8: no day it was added (MinValue).
    assert!(!added.contains_key(&key(game(&found, "Retro Year Only"))));

    // Nothing new: nothing is written.
    let before = written(&pn.dir.path().join("data"));
    assert_eq!(sync(&pn, &paths, &found, ALL), Report::default());
    assert!(written(&pn.dir.path().join("data")) == before, "a second import wrote");
}

/// The installed games of no store this app brings in itself come in by
/// default; the user's picks add the games not installed and the store
/// games (Xbox's are a store's only on Windows), and nothing of a game left
/// out is written.
#[test]
fn respects_include_filters() {
    let pn = playnite();
    let found = playnite::read(&pn.install).unwrap();
    let paths = DataPaths::at(pn.dir.path().join("data"));
    let installed = [
        "Clockwork Garden",
        S1,
        "Gran Saga Trilogy",
        "Harbor Lights",
        "Late Arrival",
        "Legacy Date Release",
        "Neon Drift Underground",
        "Pixel Garden",
        "Portable Indie",
        "Secret Garden",
        "Tiny Lighthouse",
        "Ultimate SNES Collection",
    ];
    let mut not_installed = vec!["Ancient Sentinel", "Retro Year Only", "Starfall Odyssey"];
    let stores = ["Ashen Ring", "Glacier Run", "Rogue Signal", "Velocity League"];
    let mut store_and_not_installed = vec!["Frost Legion", "Skyforge Arena", "Witchwood Tales"];
    if xbox_is_a_store() {
        // Xbox's app is a store here, and Aurora Fields is not installed.
        assert!(game(&found, "Aurora Fields").store);
        store_and_not_installed.push("Aurora Fields");
    } else {
        not_installed.push("Aurora Fields");
    }
    let only_not_installed = Include { not_installed: true, store_games: false };
    let only_stores = Include { not_installed: false, store_games: true };
    assert_eq!(found.count(Include::default()), 12);
    assert_eq!(found.count(only_not_installed), 12 + not_installed.len());
    assert_eq!(found.count(only_stores), 12 + stores.len());
    assert_eq!(found.count(ALL), 23);
    assert_eq!(installed.len() + not_installed.len() + stores.len() + store_and_not_installed.len(), 23);

    let in_collection = |paths: &DataPaths| -> BTreeSet<String> {
        Library::load_with(paths, true).unwrap().games.iter().map(|g| g.title.clone()).collect()
    };
    let titles = |lists: &[&[&str]]| -> BTreeSet<String> { lists.iter().flat_map(|l| l.iter().map(|t| t.to_string())).collect() };
    let apps_of =
        |titles: &BTreeSet<String>| -> BTreeSet<String> { found.games.iter().filter(|g| titles.contains(&g.title)).map(app).collect() };

    // The default: the installed games of no store only, and nothing of the others.
    assert_eq!(sync(&pn, &paths, &found, Include::default()).added, 12);
    let taken = titles(&[&installed]);
    assert_eq!(in_collection(&paths), taken);
    let apps = apps_of(&taken);
    let keys = |file: &Path, field: &str| -> BTreeSet<String> {
        read_json(file)[field]
            .as_object()
            .map(|o| o.keys().map(|k| k.trim_start_matches("sideload_").to_string()).collect())
            .unwrap_or_default()
    };
    for (file, field) in
        [(paths.sessions(), "sessions"), (paths.ratings(), "ratings"), (paths.added(), "added"), (paths.local_meta(), "games")]
    {
        let written = keys(&file, field);
        assert!(!written.is_empty() && written.is_subset(&apps), "{file:?}: {written:?}");
    }
    let timestamps: BTreeSet<String> = read_json(&paths.timestamps()).as_object().unwrap().keys().cloned().collect();
    assert!(timestamps.is_subset(&apps));
    let metadata: BTreeSet<String> =
        read_json(&paths.metadata())["games"].as_object().unwrap().keys().map(|k| k.trim_start_matches("sideload:").to_string()).collect();
    assert_eq!(metadata, apps);
    let store = read_json(&paths.store_config());
    let listed = |list: &str| -> Vec<String> {
        store["games"][list].as_array().unwrap().iter().map(|g| g["title"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(listed("favourites"), [S1, "Portable Indie"], "Starfall is not installed");
    assert_eq!(listed("hidden"), ["Secret Garden"], "Frost Legion is a store's, not installed");

    // The games not installed: they come in as such, with their data.
    assert_eq!(sync(&pn, &paths, &found, only_not_installed).added, not_installed.len());
    assert_eq!(in_collection(&paths), titles(&[&installed, &not_installed]));
    let lib = Library::load_with(&paths, true).unwrap();
    let starfall = lib.get(&key(game(&found, "Starfall Odyssey"))).unwrap();
    assert!(!starfall.installed && starfall.favourite);
    assert_eq!(starfall.status_id, "plan-to-play");

    // Then all.
    let report = sync(&pn, &paths, &found, ALL);
    assert_eq!(report.added, 23 - 12 - not_installed.len());
    assert_eq!(in_collection(&paths).len(), 23);
    let lib = Library::load_with(&paths, true).unwrap();
    let frost = lib.get(&key(game(&found, "Frost Legion"))).unwrap();
    assert!(frost.hidden && !frost.installed);

    // Back to the default: the games left out stay, as not installed (their
    // stores' or Playnite's), and keep what they carried.
    let report = sync(&pn, &paths, &found, Include::default());
    assert_eq!(report, Report { added: 0, updated: 4 }, "Ashen Ring, Glacier Run, Rogue Signal, Velocity League");
    let lib = Library::load_with(&paths, true).unwrap();
    assert_eq!(lib.games.len(), 23);
    for title in titles(&[&stores, &not_installed, &store_and_not_installed]) {
        assert!(!lib.get(&key(game(&found, &title))).unwrap().installed, "{title}");
    }
    let ashen = lib.get(&key(game(&found, "Ashen Ring"))).unwrap();
    assert_eq!((ashen.status_id.as_str(), ashen.playtime_minutes), ("completed", 6120));
    for title in installed {
        assert!(lib.get(&key(game(&found, title))).unwrap().installed, "{title}");
    }
}

fn write_json(file: &Path, value: &Value) {
    json_store::write(file, value).unwrap();
}

/// A library imported by v2.2.0, which brought over only the games that
/// start here: the others came in bare (no Playnite id, a status by their
/// play time, none of the user's data, their details found on the web
/// later). The user edited some since. The next import fills in what the
/// bare ones lacked and leaves the user's edits be; the one after writes
/// nothing.
#[test]
fn upgrades_v2_2_0_broken_import_preserving_manual_edits() {
    let pn = playnite();
    let found = playnite::read(&pn.install).unwrap();
    // What a fresh import gives, to compare with.
    let fresh = DataPaths::at(pn.dir.path().join("fresh"));
    sync(&pn, &fresh, &found, Include::default());
    let paths = DataPaths::at(pn.dir.path().join("data"));
    sync(&pn, &paths, &found, Include::default());

    // ---- v2.2.0's files, from today's.
    let mut metas = read_json(&paths.local_meta());
    let bare: BTreeSet<String> = metas["games"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, m)| m["launchKind"] == json!(heronite_data::launchers::LAUNCH_KIND))
        .map(|(app, _)| app.clone())
        .collect();
    let brought: BTreeSet<String> = metas["games"].as_object().unwrap().keys().filter(|a| !bare.contains(*a)).cloned().collect();
    let neon = app(game(&found, "Neon Drift Underground"));
    let pixel = app(game(&found, "Pixel Garden"));
    let harbor = app(game(&found, "Harbor Lights"));
    let portable = app(game(&found, "Portable Indie"));
    let gran = app(game(&found, "Gran Saga Trilogy"));
    for a in [&neon, &pixel, &harbor] {
        assert!(bare.contains(a), "{a} is never brought over");
    }
    for a in [&portable, &gran] {
        assert!(brought.contains(a), "{a} is brought over");
    }
    let defaults = heronite_data::status::default_statuses();
    for (a, m) in metas["games"].as_object_mut().unwrap() {
        let m = m.as_object_mut().unwrap();
        m.remove("heronitePlayniteSettled");
        if bare.contains(a) {
            let minutes = found.games.iter().find(|g| app(g) == *a).unwrap().minutes;
            m.insert("playniteId".into(), json!(""));
            m.insert("completionStatusId".into(), json!(heronite_data::status::inferred_status_id(minutes as f64, &defaults)));
            for k in ["playniteCompletionStatusId", "notes", "steamAppId"] {
                m.remove(k);
            }
        }
    }
    // The user's edits: a status picked for a bare game, notes for another;
    // for a game brought over, its status, notes and rating.
    metas["games"][&harbor]["completionStatusId"] = json!("on-hold");
    metas["games"][&pixel]["notes"] = json!("Mine.");
    let playing = game(&found, "Portable Indie").transfer.as_ref().unwrap().status.clone().unwrap();
    assert_eq!(playing.1, "Playing");
    metas["games"][&portable]["completionStatusId"] = json!("beaten");
    metas["games"][&portable]["playniteCompletionStatusId"] = json!(playing.0);
    metas["games"][&portable]["notes"] = json!("My notes.");
    write_json(&paths.local_meta(), &metas);
    let mut ratings = read_json(&paths.ratings());
    ratings["ratings"][format!("sideload_{portable}")] = json!(2);
    write_json(&paths.ratings(), &ratings);
    // v2.2.0 linked no status of Playnite's.
    std::fs::remove_file(paths.statuses()).unwrap();
    // The bare games' details came from the web; the pictures copied were
    // only the brought-over games'. The user wrote Portable's description.
    let mut metadata = read_json(&paths.metadata());
    for (k, md) in metadata["games"].as_object_mut().unwrap() {
        let a = k.trim_start_matches("sideload:");
        md.as_object_mut().unwrap().remove("playniteSeed");
        if bare.contains(a) {
            *md = json!({
                "appName": a, "runner": "sideload", "title": md["title"],
                "description": "From IGDB.", "releaseDate": "1999-01-01", "genres": ["Indie"], "developers": ["Somebody"],
                "coverUrl": "https://images.igdb.example/cover.jpg", "heroUrl": "https://images.igdb.example/hero.jpg",
                "fieldSources": {"description": "igdb", "releaseDate": "igdb", "genres": "igdb", "developers": "igdb", "cover": "igdb", "hero": "igdb"},
                "fetchedAt": "2026-06-01T12:00:00.000Z"
            });
            std::fs::remove_dir_all(paths.metadata_art_dir().join(format!("sideload_{a}"))).ok();
        }
    }
    // The web gave Elden Saga a link of its own, and one Playnite has too.
    // On Linux Elden is bare; on Windows it is brought over, and either way
    // its first seed under these rules merges Playnite's links ahead of the web's.
    let elden = app(game(&found, "Elden Saga: Chronicles of the Ashen Crown"));
    let elden_md = &mut metadata["games"][format!("sideload:{elden}")];
    elden_md["websites"] = json!(["https://igdb.example/elden", "https://eldensaga.example.com"]);
    elden_md["fieldSources"]["websites"] = json!("igdb");
    let portable_md = &mut metadata["games"][format!("sideload:{portable}")];
    portable_md["description"] = json!("My own words.");
    portable_md["fieldSources"]["description"] = json!("manual");
    write_json(&paths.metadata(), &metadata);
    // Favourites, hidden games, categories and actions were only the
    // brought-over games'; the user took Portable out of the favourites and
    // wrote its actions. The bare games' added days were the day of the
    // import.
    let mut store = read_json(&paths.store_config());
    let keep = |list: &mut Value, gone: &dyn Fn(&str) -> bool| {
        list.as_array_mut().unwrap().retain(|v| !gone(v.as_str().or_else(|| v["appName"].as_str()).unwrap()));
    };
    let is_bare = |a: &str| bare.iter().any(|b| a.starts_with(b.as_str()));
    keep(&mut store["games"]["favourites"], &|a| is_bare(a) || a == portable);
    keep(&mut store["games"]["hidden"], &is_bare);
    for list in store["games"]["customCategories"].as_object_mut().unwrap().values_mut() {
        keep(list, &is_bare);
    }
    write_json(&paths.store_config(), &store);
    let mut added = read_json(&paths.added());
    for a in &bare {
        added["added"][format!("sideload_{a}")] = json!("2026-06-01");
    }
    write_json(&paths.added(), &added);
    let mine = vec![heronite_data::game_actions::Action {
        id: "mine".into(),
        name: "Speedrun timer".into(),
        kind: heronite_data::game_actions::ActionKind::Open,
        target: "https://timer.example.com".into(),
        args: String::new(),
        counts_as_playing: false,
    }];
    let mut actions = heronite_data::game_actions::load(&paths);
    actions.retain(|k, _| !is_bare(k.trim_start_matches("sideload_")));
    for (k, list) in &actions {
        heronite_data::game_actions::save(&paths, k, list).unwrap();
    }
    write_json(&paths.game_actions(), &json!({"games": {}}));
    for (k, list) in &actions {
        heronite_data::game_actions::save(&paths, k, if *k == format!("sideload_{portable}") { &mine } else { list }).unwrap();
    }
    let v220 = written(&pn.dir.path().join("data"));

    // ---- The upgrade.
    let report = sync(&pn, &paths, &found, Include::default());
    assert_eq!(report.added, 0);
    assert!(written(&pn.dir.path().join("data")) != v220);

    // The bare games: as a fresh import has them, but the user's edits.
    let get = |p: &DataPaths, file: fn(&DataPaths) -> PathBuf| read_json(&file(p));
    let (metas, fresh_metas) = (get(&paths, DataPaths::local_meta), get(&fresh, DataPaths::local_meta));
    let without_fetch = |mut v: Value| {
        v.as_object_mut().unwrap().remove("fetchedAt");
        v
    };
    let (metadata, fresh_metadata) = (get(&paths, DataPaths::metadata), get(&fresh, DataPaths::metadata));
    let (added, fresh_added) = (heronite_data::added::load(&paths), heronite_data::added::load(&fresh));
    let (actions, fresh_actions) = (heronite_data::game_actions::load(&paths), heronite_data::game_actions::load(&fresh));
    for a in &bare {
        let k = format!("sideload_{a}");
        let mut ours = metas["games"][a].clone();
        let theirs = fresh_metas["games"][a].clone();
        if *a == harbor {
            assert_eq!(ours["completionStatusId"], json!("on-hold"), "the user's pick");
            ours["completionStatusId"] = theirs["completionStatusId"].clone();
        }
        if *a == pixel {
            assert_eq!(ours["notes"], json!("Mine."), "the user's notes");
            ours["notes"] = theirs["notes"].clone();
        }
        assert_eq!(ours, theirs, "{a}: its entry");
        let md = |m: &Value| without_fetch(m["games"][format!("sideload:{a}")].clone());
        let (mut ours, theirs) = (md(&metadata), md(&fresh_metadata));
        // What Playnite has not (a game without a background): the web's stays.
        let web: Vec<String> =
            ours["fieldSources"].as_object().unwrap().iter().filter(|(_, s)| *s == "igdb").map(|(f, _)| f.clone()).collect();
        for field in web {
            let name = match field.as_str() {
                "cover" | "hero" => format!("{field}Url"),
                _ => field.clone(),
            };
            let none = theirs.get(&name).is_none_or(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty));
            assert!(none, "{a}: the web's {field} stayed over Playnite's");
            ours[&name] = theirs.get(&name).cloned().unwrap_or_default();
            if theirs.get(&name).is_none() {
                ours.as_object_mut().unwrap().remove(&name);
            }
            ours["fieldSources"].as_object_mut().unwrap().remove(&field);
        }
        if *a == elden {
            ours["websites"] = theirs["websites"].clone();
        }
        assert_eq!(ours, theirs, "{a}: its details");
        assert_eq!(added.get(&k), fresh_added.get(&k), "{a}: the day it was added");
        assert_eq!(actions.get(&k), fresh_actions.get(&k), "{a}: its actions");
    }
    // Playnite's links come ahead of the web's own (both bare on Linux and
    // brought over on Windows).
    let elden_ours = &metadata["games"][format!("sideload:{elden}")];
    let elden_theirs = &fresh_metadata["games"][format!("sideload:{elden}")];
    let mut want = elden_theirs["websites"].as_array().unwrap().clone();
    assert_eq!(want.len(), 3);
    want.push(json!("https://igdb.example/elden"));
    assert_eq!(elden_ours["websites"], json!(want), "elden: its links");
    assert_eq!(elden_ours["fieldSources"]["websites"], json!("playnite"));
    let neon_md = &metadata["games"][format!("sideload:{neon}")];
    let neon_text = neon_md["description"].as_str().unwrap();
    assert!(neon_text.starts_with("Neon Drift Underground, part 1:") && neon_text.matches("\n\n").count() == 59, "Playnite's, whole");
    assert!(neon_md["coverUrl"].as_str().unwrap().starts_with("localart://"));
    assert_eq!(neon_md["ageRatings"].as_array().unwrap().len(), 2);
    assert_eq!(metas["games"][&neon]["completionStatusId"], json!("playing"));
    assert_eq!(metas["games"][&neon]["notes"], json!("Cloud only."));
    // Favourites, hidden games and categories: a fresh import's, but
    // Portable, taken out of the favourites.
    let (store, fresh_store) = (get(&paths, DataPaths::store_config), get(&fresh, DataPaths::store_config));
    let set = |v: &Value| -> BTreeSet<String> {
        v.as_array().unwrap().iter().map(|g| g["appName"].as_str().unwrap().to_string()).filter(|a| *a != portable).collect()
    };
    assert_eq!(set(&store["games"]["favourites"]), set(&fresh_store["games"]["favourites"]));
    assert!(!store["games"]["favourites"].to_string().contains(&portable));
    assert_eq!(set(&store["games"]["hidden"]), set(&fresh_store["games"]["hidden"]));
    let categories = |v: &Value| -> std::collections::BTreeMap<String, BTreeSet<String>> {
        serde_json::from_value(v["games"]["customCategories"].clone()).unwrap()
    };
    assert_eq!(categories(&store), categories(&fresh_store));
    assert_eq!(get(&paths, DataPaths::statuses), get(&fresh, DataPaths::statuses), "Playnite's statuses linked");

    // Portable, brought over: all the user's.
    let p = &metas["games"][&portable];
    assert_eq!((p["completionStatusId"].as_str(), p["notes"].as_str()), (Some("beaten"), Some("My notes.")));
    assert_eq!(read_json(&paths.ratings())["ratings"][format!("sideload_{portable}")], json!(2));
    let p_md = &metadata["games"][format!("sideload:{portable}")];
    assert_eq!((p_md["description"].as_str(), p_md["fieldSources"]["description"].as_str()), (Some("My own words."), Some("manual")));
    assert_eq!(p_md["playniteSeed"], json!(1));
    assert_eq!(actions[&format!("sideload_{portable}")], mine);
    let lib = Library::load_with(&paths, true).unwrap();
    let entry = lib.get(&format!("sideload_{portable}")).unwrap();
    assert_eq!((entry.launch_kind.as_deref(), entry.favourite, entry.status_id.as_str()), (Some("executable"), false, "beaten"));
    // Gran Saga, brought over and not edited: as a fresh import has it.
    assert_eq!(metas["games"][&gran], fresh_metas["games"][&gran]);

    // Nothing new: nothing is written.
    let after = written(&pn.dir.path().join("data"));
    assert_eq!(sync(&pn, &paths, &found, Include::default()), Report::default());
    assert!(written(&pn.dir.path().join("data")) == after, "a third import wrote");
}

/// The games v2.2.0 brought over took "not played" for a status of
/// Playnite's it did not know (a translated name, one of Playnite's own):
/// the upgrade gives them theirs, once; a game whose status v2.2.0 knew and
/// the user set to "not played" since stays so. A status of Playnite's the
/// user deletes here stays deleted at every import after.
#[test]
fn upgrade_repairs_statuses_v2_2_could_not_match_and_keeps_the_users() {
    let pn = playnite();
    let mut found = playnite::read(&pn.install).unwrap();
    let status_of = |found: &heronite_import::Found, title: &str| game(found, title).transfer.as_ref().unwrap().status.clone().unwrap();
    let german = status_of(&found, "Clockwork Garden");
    let beaten = status_of(&found, "Gran Saga Trilogy");
    assert_eq!((german.1.as_str(), beaten.1.as_str()), ("Abgeschlossen", "Beaten"));
    // Both brought over by v2.2.0: Gran Saga is "Abgeschlossen" in Playnite,
    // Portable "Beaten".
    let set = |found: &mut heronite_import::Found, title: &str, status: &(String, String)| {
        let g = found.games.iter_mut().find(|g| g.title == title).unwrap();
        g.transfer.as_mut().unwrap().status = Some(status.clone());
    };
    set(&mut found, "Gran Saga Trilogy", &german);
    set(&mut found, "Portable Indie", &beaten);
    let paths = DataPaths::at(pn.dir.path().join("data"));
    sync(&pn, &paths, &found, Include::default());
    let (gran, portable) = (app(game(&found, "Gran Saga Trilogy")), app(game(&found, "Portable Indie")));

    // ---- v2.2.0's files: no status of Playnite's linked; Gran Saga's
    // German name unknown ("not played" stood in), Portable's "Beaten" known
    // and set to "not played" by the user since.
    let mut metas = read_json(&paths.local_meta());
    for (a, pid) in [(&gran, &german.0), (&portable, &beaten.0)] {
        metas["games"][a]["completionStatusId"] = json!("not-played");
        metas["games"][a]["playniteCompletionStatusId"] = json!(pid);
    }
    write_json(&paths.local_meta(), &metas);
    std::fs::remove_file(paths.statuses()).unwrap();

    sync(&pn, &paths, &found, Include::default());
    let status = |app: &str| read_json(&paths.local_meta())["games"][app]["completionStatusId"].clone();
    assert_eq!(status(&gran), json!("completed"), "repaired");
    assert_eq!(status(&portable), json!("not-played"), "the user's");
    // Once: the user's change after the repair stays.
    heronite_data::status::set_game_status(&paths, &gran, "not-played", &Default::default()).unwrap();
    sync(&pn, &paths, &found, Include::default());
    assert_eq!((status(&gran), status(&portable)), (json!("not-played"), json!("not-played")));

    // ---- A status of Playnite's own, deleted here.
    let elden = app(game(&found, "Elden Saga: Chronicles of the Ashen Crown"));
    let platinum = status_of(&found, "Elden Saga: Chronicles of the Ashen Crown");
    assert_eq!(platinum.1, "100% Platinum");
    let platinum_id = status(&elden).as_str().unwrap().to_string();
    assert!(platinum_id.starts_with("playnite_"), "{platinum_id}");
    heronite_data::status::delete_status(&paths, &platinum_id).unwrap();
    assert_eq!(status(&elden), json!("not-played"));
    let gone = |paths: &DataPaths| {
        let list = heronite_data::status::load_statuses(paths).unwrap();
        assert!(list.iter().all(|s| s.id != platinum_id && s.name != "100% Platinum"), "added again");
        let not_played = list.iter().find(|s| s.id == "not-played").unwrap();
        assert!(not_played.playnite_ids.as_ref().is_some_and(|ids| ids.contains(&platinum.0)), "{:?}", not_played.playnite_ids);
    };
    gone(&paths);
    for _ in 0..2 {
        sync(&pn, &paths, &found, Include::default());
        gone(&paths);
        assert_eq!(status(&elden), json!("not-played"), "its game stays where it went");
    }
    let after = written(&pn.dir.path().join("data"));
    assert_eq!(sync(&pn, &paths, &found, Include::default()), Report::default());
    assert!(written(&pn.dir.path().join("data")) == after, "an import after the deletion wrote");
}

/// An installed Playnite keeps its library in AppData and its own pictures
/// (`{PlayniteDir}`) in its program's folder: they come over all the same.
#[test]
fn pictures_of_an_installed_playnites_folder_come_over() {
    let pn = playnite();
    let appdata = pn.dir.path().join("AppData");
    copy_dir(&pn.install.library, &appdata.join("Playnite").join("library"));
    std::fs::remove_dir_all(&pn.install.library).unwrap();
    std::fs::write(pn.program.join("unins000.exe"), b"").unwrap();
    std::fs::remove_file(pn.program.join("config.json")).ok();
    let install = playnite::install(&pn.program, Some(&appdata)).expect("an installed Playnite");
    assert_eq!(install.library, appdata.join("Playnite").join("library"));
    let found = playnite::read(&install).unwrap();
    let paths = DataPaths::at(pn.dir.path().join("data"));
    sync(&pn, &paths, &found, ALL);
    let sentinel = game(&found, "Ancient Sentinel");
    let md = &read_json(&paths.metadata())["games"][format!("sideload:{}", app(sentinel))];
    assert!(md["coverUrl"].as_str().is_some_and(|u| u.starts_with("localart://")), "{}", md["coverUrl"]);
    assert_eq!(md["fieldSources"]["cover"], json!("playnite"));
}

// ---------------------------------------------------------------- libraries made here

use heronite_import::litedb::write::{file as litedb_file, guid_bytes};
use heronite_metadata::store::get_game_metadata;

fn bguid(text: &str) -> Bson {
    Bson::Binary(4, guid_bytes(text))
}

fn bs(text: &str) -> Bson {
    Bson::String(text.into())
}

fn bdoc(fields: Vec<(&str, Bson)>) -> Document {
    Document(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn bids(list: &[&str]) -> Bson {
    Bson::Array(list.iter().map(|i| bguid(i)).collect())
}

/// A Guid of its own for item `n` of kind `kind`.
fn uid(kind: u32, n: u32) -> String {
    format!("{kind:08x}-0000-4000-8000-{n:012x}")
}

/// A small JPEG's first bytes: what a picture is is read from them.
fn jpeg(seed: u8, len: usize) -> Vec<u8> {
    let mut bytes = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01".to_vec();
    bytes.resize(len, seed);
    bytes
}

/// Game Activity's add-on id (`playnite::activity`).
const GAME_ACTIVITY: &str = "afbb1a0d-04a1-4d0c-9afa-c6e42ca855b4";

/// A portable Playnite made in a folder of its own: `games.db`, the files of
/// named items (`(kind, [(id, name)])`), pictures under `library/files`.
struct Made {
    dir: tempfile::TempDir,
    install: Install,
}

impl Made {
    fn new(games: &[Document], named: &[(&str, Vec<(String, String)>)]) -> Made {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Playnite");
        let install = Install { library: program.join("library"), config: program.clone(), program };
        std::fs::create_dir_all(&install.library).unwrap();
        let made = Made { dir, install };
        made.write_games(games);
        for (kind, items) in named {
            let docs: Vec<Document> = items.iter().map(|(id, name)| bdoc(vec![("_id", bguid(id)), ("Name", bs(name))])).collect();
            std::fs::write(made.install.library.join(format!("{kind}.db")), litedb_file(&docs)).unwrap();
        }
        made
    }

    fn write_games(&self, games: &[Document]) {
        std::fs::write(self.install.library.join("games.db"), litedb_file(games)).unwrap();
    }

    fn picture(&self, relative: &str, bytes: &[u8]) {
        let file = self.install.library.join("files").join(relative);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        // A new file, as Playnite writes one: never the old one changed in place.
        let _ = std::fs::remove_file(&file);
        std::fs::write(file, bytes).unwrap();
    }

    /// Game Activity's sessions of game `id`: `(start, seconds)`.
    fn sessions(&self, id: &str, sessions: &[(&str, u64)]) {
        let dir = self.install.config.join("ExtensionsData").join(GAME_ACTIVITY).join("GameActivity");
        std::fs::create_dir_all(&dir).unwrap();
        let items: Vec<Value> = sessions.iter().map(|(at, secs)| json!({"DateSession": at, "ElapsedSeconds": secs})).collect();
        std::fs::write(dir.join(format!("{id}.json")), json!({"Id": id, "Items": items}).to_string()).unwrap();
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn import(&self, paths: &DataPaths) -> (heronite_import::Found, Report) {
        let found = playnite::read(&self.install).unwrap();
        let report = heronite_import::sync(paths, &self.home(), &found, &Default::default(), false, ALL).unwrap();
        (found, report)
    }
}

fn mtime(file: &Path) -> std::time::SystemTime {
    std::fs::metadata(file).unwrap().modified().unwrap()
}

/// The Collection title of the game `app` and its entry's.
fn titles(paths: &DataPaths, app: &str) -> (String, String, Option<String>) {
    let lib = Library::load(paths).unwrap();
    let e = lib.get(&format!("sideload_{app}")).unwrap_or_else(|| panic!("{app} is not in the Collection"));
    let md = get_game_metadata(paths, "sideload", app).unwrap();
    (e.title.clone(), e.meta.as_ref().unwrap().title.clone(), md.and_then(|m| m.title))
}

/// Playnite libraries as users have them, odd corners included: games
/// Playnite knows nothing or part of, features that are game modes, renames
/// on both sides, pictures of every kind (and broken ones), age ratings
/// spelled oddly, play time only Game Activity knows, names in every
/// script, `Guid.Empty` ids, missing and broken files of named items, a game
/// installed later and the library taken out and brought in again.
#[test]
fn uncommon_and_hostile_library_scenarios() {
    const EMPTY_ID: &str = "00000000-0000-0000-0000-000000000000";
    let game_id = |n: u32| uid(1, n);
    let (single, coop, multi, split, pad) = (uid(2, 1), uid(2, 2), uid(2, 3), uid(2, 4), uid(2, 5));
    let (cero, esrb, pegi, grac) = (uid(3, 1), uid(3, 2), uid(3, 3), uid(3, 4));
    let (action, dev, beaten, couch) = (uid(4, 1), uid(5, 1), uid(6, 1), uid(7, 1));
    let named = [
        (
            "features",
            vec![
                (single.clone(), "Single Player".to_string()),
                (coop.clone(), "Co-Operative".into()),
                (multi.clone(), "Multiplayer".into()),
                (split.clone(), "Split Screen".into()),
                (pad.clone(), "Full Controller Support".into()),
            ],
        ),
        (
            "ageratings",
            vec![
                (cero.clone(), "CERO Z (18+)".to_string()),
                (esrb.clone(), "ESRB M (Mature 17+)".into()),
                (pegi.clone(), "PEGI Eighteen".into()),
                (grac.clone(), "GRAC Twelve".into()),
            ],
        ),
        ("genres", vec![(action.clone(), "Action".to_string())]),
        ("companies", vec![(dev.clone(), "Dev Studio".to_string())]),
        ("completionstatuses", vec![(beaten.clone(), "Beaten".to_string())]),
        ("categories", vec![(couch.clone(), "Couch".to_string())]),
    ];
    let base = |n: u32, name: &str, installed: bool, extra: Vec<(&str, Bson)>| {
        let mut fields = vec![("_id", bguid(&game_id(n))), ("Name", bs(name)), ("IsInstalled", Bson::Bool(installed))];
        fields.extend(extra);
        bdoc(fields)
    };
    const BLANK: u32 = 1;
    const PARTIAL: u32 = 2;
    const MODES: u32 = 3;
    const RENAMED: u32 = 4;
    const MINE: u32 = 5;
    const JFIF: u32 = 6;
    const BARE: u32 = 7;
    const EMPTY_COVER: u32 = 8;
    const ICON: u32 = 9;
    const RATED: u32 = 10;
    const SESSIONS: u32 = 11;
    const EMPTY_IDS: u32 = 12;
    const LATER: u32 = 13;
    let hostile = [
        (20, "🎮 Emoji Quest ✨"),
        (21, "لعبة المغامرة"),
        (22, "משחק הרפתקאות"),
        (23, r#"Quote "the" 'Game' \ back"#),
        (24, "Tab\tand\nNewline"),
        (25, "Twin"),
        (26, "Twin"),
    ];
    let later_dir = if cfg!(windows) { r"C:\games\later" } else { "/games/later" };
    let later_exe = if cfg!(windows) { r"{InstallDir}\later.exe" } else { "{InstallDir}/later.exe" };
    let games = |renamed: bool, later_installed: bool| -> Vec<Document> {
        let mut list = vec![
            base(BLANK, "Blank Game", false, vec![]),
            base(PARTIAL, "Partial Game", false, vec![("Description", bs("<p>Only this.</p>")), ("CoverImage", bs("p\\cover.jpg"))]),
            base(
                MODES,
                "Coop Game",
                false,
                vec![("Description", bs("Together.")), ("FeatureIds", bids(&[&single, &coop, &multi, &split, &pad]))],
            ),
            base(RENAMED, if renamed { "New Name" } else { "Old Name" }, false, vec![("Description", bs("Renamed."))]),
            base(MINE, if renamed { "Keep Name 2" } else { "Keep Name" }, false, vec![("Description", bs("Mine."))]),
            base(JFIF, "Jfif Game", false, vec![("Description", bs("d")), ("CoverImage", bs("j\\cover.jfif"))]),
            base(BARE, "Bare Game", false, vec![("Description", bs("d")), ("CoverImage", bs("b\\0a1b2c3d"))]),
            base(EMPTY_COVER, "Empty Cover", false, vec![("Description", bs("d")), ("CoverImage", bs("e\\cover.jpg"))]),
            base(ICON, "Icon Cover", false, vec![("Description", bs("d")), ("CoverImage", bs("i\\cover.ico"))]),
            base(RATED, "Rated Game", false, vec![("AgeRatingIds", bids(&[&cero, &esrb, &pegi, &grac]))]),
            base(SESSIONS, "Session Game", false, vec![("Playtime", Bson::Int64(0))]),
            base(
                EMPTY_IDS,
                "Empty Ids",
                false,
                vec![
                    ("CompletionStatusId", bguid(EMPTY_ID)),
                    ("GenreIds", bids(&[EMPTY_ID, &action])),
                    ("DeveloperIds", bids(&[EMPTY_ID])),
                ],
            ),
        ];
        let mut later = vec![
            ("CompletionStatusId", bguid(&beaten)),
            ("CategoryIds", bids(&[&couch])),
            ("Notes", bs("Notes from Playnite")),
            ("Description", bs("Installed later.")),
            ("Playtime", Bson::Int64(7200)),
            (
                "GameActions",
                Bson::Array(vec![Bson::Document(bdoc(vec![
                    ("Name", bs("Play")),
                    ("Type", bs("File")),
                    ("Path", bs(later_exe)),
                    ("IsPlayAction", Bson::Bool(true)),
                ]))]),
            ),
        ];
        if later_installed {
            later.push(("InstallDirectory", bs(later_dir)));
        }
        list.push(base(LATER, "Later Installed", later_installed, later));
        list.extend(hostile.iter().map(|(n, name)| base(*n, name, false, vec![("Description", bs(name))])));
        list
    };
    let pn = Made::new(&games(false, false), &named);
    pn.picture("p/cover.jpg", &jpeg(1, 64));
    pn.picture("j/cover.jfif", &jpeg(2, 64));
    pn.picture("b/0a1b2c3d", &jpeg(3, 64));
    pn.picture("e/cover.jpg", b"");
    pn.picture("i/cover.ico", b"\x00\x00\x01\x00\x01\x00 an icon");
    pn.sessions(&game_id(SESSIONS), &[("2024-03-01T20:00:00Z", 3600), ("2024-03-09T20:00:00Z", 5430)]);
    pn.sessions(&game_id(LATER), &[("2024-01-01T10:00:00Z", 600)]);
    // Files of named items that are missing, empty or not LiteDB at all.
    std::fs::write(pn.install.library.join("series.db"), b"").unwrap();
    std::fs::write(pn.install.library.join("platforms.db"), b"not a LiteDB file at all").unwrap();

    let paths = DataPaths::at(pn.dir.path().join("data"));
    let (found, report) = pn.import(&paths);
    assert_eq!(found.games.len(), 20);
    assert_eq!(report.added, 20);
    let app = |n: u32| format!("playnite_{}", game_id(n));
    let md = |n: u32| get_game_metadata(&paths, "sideload", &app(n)).unwrap();
    let art = paths.metadata_art_dir();
    let art_of = |n: u32, name: &str| art.join(format!("sideload_{}", app(n))).join(name);

    // Nothing to seed: no record, so the idle fill looks it up.
    assert!(md(BLANK).is_none(), "no shell record for a game Playnite knows nothing of");
    // In part: seeded, and the idle fill completes it once.
    let partial = md(PARTIAL).unwrap();
    assert_eq!(partial.description.as_deref(), Some("Only this."));
    assert!(partial.cover_url.as_deref().is_some_and(|u| u.starts_with("localart://")));
    assert!(heronite_metadata::service::needs_playnite_fill(&partial));
    // Features that are game modes are both.
    let modes = md(MODES).unwrap();
    assert_eq!(modes.game_modes, ["Single Player", "Co-Operative", "Multiplayer", "Split Screen"]);
    assert_eq!(modes.features.len(), 5);
    // Pictures: by their bytes; the broken ones left out.
    assert_eq!(md(JFIF).unwrap().cover_url.unwrap(), format!("localart://metadata-art/sideload_{}/cover.jpg", app(JFIF)));
    assert_eq!(md(BARE).unwrap().cover_url.unwrap(), format!("localart://metadata-art/sideload_{}/cover.jpg", app(BARE)));
    assert_eq!(std::fs::read(art_of(BARE, "cover.jpg")).unwrap(), jpeg(3, 64));
    for broken in [EMPTY_COVER, ICON] {
        let record = md(broken).unwrap();
        assert_eq!((record.cover_url.as_deref(), record.description.as_deref()), (None, Some("d")));
    }
    // Age ratings however Playnite's sources spelled them.
    let ratings: Vec<(String, String)> = md(RATED).unwrap().age_ratings.into_iter().map(|r| (r.system, r.rating)).collect();
    let want = [("cero", "Z"), ("esrb", "M"), ("pegi", "18"), ("grac", "12")].map(|(s, r)| (s.to_string(), r.to_string()));
    assert_eq!(ratings, want);
    // Play time Playnite lost, from Game Activity.
    let times = read_json(&paths.timestamps());
    let t = &times[app(SESSIONS)];
    assert_eq!(t["totalPlayed"], json!(151));
    assert_eq!(t["firstPlayed"], json!("2024-03-01T20:00:00.000Z"));
    assert_eq!(t["lastPlayed"], json!("2024-03-09T21:30:30.000Z"));
    // Empty ids are none: no genre, no status of Playnite's.
    let empty = md(EMPTY_IDS);
    assert_eq!(empty.as_ref().map(|m| m.genres.clone()), Some(vec!["Action".to_string()]));
    assert!(empty.unwrap().developers.is_empty());
    let lib = Library::load(&paths).unwrap();
    assert_eq!(lib.get(&format!("sideload_{}", app(EMPTY_IDS))).unwrap().status_id, "not-played");
    // Every name as it is, twins apart.
    for (n, name) in hostile {
        assert_eq!(titles(&paths, &app(n)).0, name.trim(), "{name}");
        // As text: the description's tab is a space.
        let spaced = name.trim().replace('\t', " ");
        assert_eq!(md(n).unwrap().description.as_deref(), Some(spaced.as_str()), "{name}");
    }

    // ---- The user renames one here and changes another game's status.
    heronite_metadata::edit::update_collection_game_details(
        &paths,
        &heronite_metadata::DetailsPatch {
            app_name: app(MINE),
            runner: "sideload".into(),
            title: Some("My Title".into()),
            ..Default::default()
        },
    )
    .unwrap();
    heronite_data::status::set_game_status(&paths, &app(LATER), "on-hold", &Default::default()).unwrap();

    // ---- A second import with nothing new: nothing written, broken pictures not tried again.
    let watched = [paths.metadata(), paths.local_meta(), paths.sideload_library(), paths.game_actions(), paths.store_config()];
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400);
    for f in watched.iter().filter(|f| f.exists()) {
        std::fs::File::options().write(true).open(f).unwrap().set_modified(old).unwrap();
    }
    let before = written(&pn.dir.path().join("data"));
    let (_, report) = pn.import(&paths);
    assert_eq!(report, Report::default());
    assert_eq!(written(&pn.dir.path().join("data")), before, "not one byte changed");
    for f in watched.iter().filter(|f| f.exists()) {
        assert_eq!(mtime(f), old, "{} not written", f.display());
    }

    // ---- Renamed in Playnite, a cover changed, a game installed.
    pn.write_games(&games(true, true));
    pn.picture("j/cover.jfif", &jpeg(9, 96));
    let (found, _) = pn.import(&paths);
    assert_eq!(titles(&paths, &app(RENAMED)), ("New Name".into(), "New Name".into(), Some("New Name".into())));
    assert_eq!(titles(&paths, &app(MINE)), ("My Title".into(), "My Title".into(), Some("My Title".into())), "the user's name stays");
    assert_eq!(std::fs::read(art_of(JFIF, "cover.jpg")).unwrap(), jpeg(9, 96), "the new cover");
    // Installed now, it starts here and keeps what the user had.
    let lib = Library::load(&paths).unwrap();
    let later = lib.get(&format!("sideload_{}", app(LATER))).unwrap();
    assert_eq!(later.launch_kind.as_deref(), Some("executable"));
    assert!(later.installed);
    assert_eq!(later.status_id, "on-hold", "the user's status");
    let m = later.meta.as_ref().unwrap();
    assert_eq!(m.notes.as_deref(), Some("Notes from Playnite"));
    assert!(m.remapped_executable.as_deref().is_some_and(|p| p.ends_with("later.exe")));
    let sessions = read_json(&paths.sessions());
    assert_eq!(sessions["sessions"][app(LATER)].as_array().map(Vec::len), Some(1));
    let store = read_json(&paths.store_config());
    let couch_games = store["games"]["customCategories"]["Couch"].as_array().unwrap().clone();
    assert!(couch_games.contains(&json!(heronite_data::categories::game_ref("sideload", &app(LATER)))));
    assert_eq!(found.games.iter().filter(|g| g.transfer.as_ref().is_some_and(|t| t.start.is_some())).count(), 1);

    // ---- Taken out of the Collection and brought in again: whole again.
    assert_eq!(heronite_import::collection::remove(&paths, heronite_data::launchers::Launcher::Playnite).unwrap(), 20);
    assert!(Library::load(&paths).unwrap().get(&format!("sideload_{}", app(RENAMED))).is_none());
    let (_, report) = pn.import(&paths);
    assert_eq!(report.added, 20);
    let lib = Library::load(&paths).unwrap();
    assert_eq!(lib.get(&format!("sideload_{}", app(RENAMED))).unwrap().title, "New Name");
    assert_eq!(lib.get(&format!("sideload_{}", app(MINE))).unwrap().title, "My Title", "its details stayed");
    let (_, report) = pn.import(&paths);
    assert_eq!(report, Report::default());
}

/// A library of a thousand games (installed, not installed, store games,
/// with categories, actions, ratings, details, pictures and Game Activity
/// sessions) comes over whole and fast, and a second import writes
/// nothing.
#[test]
fn large_library_1000_games_scale_and_idempotency() {
    const GAMES: u32 = 1000;
    const STEAM: &str = "cb91dfc9-b977-43bf-8e70-55f46e410fab";
    let genres: Vec<(String, String)> = (0..20).map(|i| (uid(2, i), format!("Genre {i}"))).collect();
    let companies: Vec<(String, String)> = (0..50).map(|i| (uid(3, i), format!("Studio {i}"))).collect();
    let categories: Vec<(String, String)> = (0..5).map(|i| (uid(4, i), format!("Category {i}"))).collect();
    let features: Vec<(String, String)> =
        ["Single Player", "Co-op", "Full Controller Support"].iter().enumerate().map(|(i, n)| (uid(5, i as u32), n.to_string())).collect();
    let ratings: Vec<(String, String)> =
        ["PEGI 3", "PEGI 12", "ESRB T", "USK 16"].iter().enumerate().map(|(i, n)| (uid(6, i as u32), n.to_string())).collect();
    let statuses: Vec<(String, String)> =
        ["Playing", "Beaten", "Plan to Play"].iter().enumerate().map(|(i, n)| (uid(7, i as u32), n.to_string())).collect();
    let named = [
        ("genres", genres.clone()),
        ("companies", companies.clone()),
        ("categories", categories.clone()),
        ("features", features.clone()),
        ("ageratings", ratings.clone()),
        ("completionstatuses", statuses.clone()),
    ];
    let id = |i: u32| uid(1, i);
    let docs: Vec<Document> = (0..GAMES)
        .map(|i| {
            let installed = i % 4 != 1;
            let mut fields = vec![
                ("_id", bguid(&id(i))),
                ("Name", bs(&format!("Game {i:04} — Édition «{}»", i % 7))),
                ("IsInstalled", Bson::Bool(installed)),
                ("Description", bs(&format!("<p>Game number {i}.</p><p>{}</p>", "Lore. ".repeat((i % 9) as usize)))),
                ("ReleaseDate", bs(&format!("{}-{}-{}", 1990 + i % 35, 1 + i % 12, 1 + i % 28))),
                ("GenreIds", bids(&[&genres[(i % 20) as usize].0, &genres[((i + 3) % 20) as usize].0])),
                ("DeveloperIds", bids(&[&companies[(i % 50) as usize].0])),
                ("PublisherIds", bids(&[&companies[((i + 7) % 50) as usize].0])),
                ("FeatureIds", bids(&[&features[(i % 3) as usize].0])),
                ("AgeRatingIds", bids(&[&ratings[(i % 4) as usize].0])),
                ("CategoryIds", bids(&[&categories[(i % 5) as usize].0])),
                ("CompletionStatusId", bguid(&statuses[(i % 3) as usize].0)),
                ("Favorite", Bson::Bool(i % 7 == 0)),
                ("Hidden", Bson::Bool(i % 11 == 0)),
                ("UserScore", Bson::Int32((i % 101) as i32)),
                ("CriticScore", Bson::Int32((i * 7 % 101) as i32)),
                ("Playtime", Bson::Int64(i64::from(i) * 60)),
                ("Added", Bson::DateTime(1_600_000_000_000 + i64::from(i) * 86_400_000)),
                (
                    "Links",
                    Bson::Array(vec![Bson::Document(bdoc(vec![("Name", bs("Site")), ("Url", bs(&format!("https://example.com/{i}")))]))]),
                ),
            ];
            if i % 3 == 0 {
                fields.push(("CoverImage", bs(&format!("{}\\cover.jpg", id(i)))));
            }
            if i > 0 && i % 4 != 3 {
                fields.push(("LastActivity", Bson::DateTime(1_700_000_000_000 + i64::from(i) * 3_600_000)));
            }
            match i % 4 {
                // Starts here: its program.
                0 => {
                    let dir = if cfg!(windows) { format!(r"C:\games\g{i}") } else { format!("/games/g{i}") };
                    let exe = if cfg!(windows) { r"{InstallDir}\game.exe" } else { "{InstallDir}/game.exe" };
                    fields.push(("InstallDirectory", bs(&dir)));
                    fields.push((
                        "GameActions",
                        Bson::Array(vec![
                            Bson::Document(bdoc(vec![
                                ("Name", bs("Play")),
                                ("Type", bs("File")),
                                ("Path", bs(exe)),
                                ("Arguments", bs("-windowed")),
                                ("IsPlayAction", Bson::Bool(true)),
                            ])),
                            Bson::Document(bdoc(vec![
                                ("Name", bs("Manual")),
                                ("Type", bs("URL")),
                                ("Path", bs(&format!("https://manual.example/{i}"))),
                            ])),
                        ]),
                    ));
                }
                // A store's game.
                2 => {
                    fields.push(("PluginId", bguid(STEAM)));
                    fields.push(("GameId", bs(&format!("{}", 100_000 + i))));
                }
                // Asks Playnite to start it.
                3 => {
                    let dir = if cfg!(windows) { format!(r"C:\games\g{i}") } else { format!("/games/g{i}") };
                    fields.push(("InstallDirectory", bs(&dir)));
                }
                _ => {}
            }
            bdoc(fields)
        })
        .collect();
    let pn = Made::new(&docs, &named);
    for i in (0..GAMES).filter(|i| i % 3 == 0) {
        pn.picture(&format!("{}/cover.jpg", id(i)), &jpeg((i % 251) as u8, 2048));
    }
    for i in (0..GAMES).filter(|i| i % 5 == 0) {
        let day = 1 + i % 27;
        pn.sessions(
            &id(i),
            &[
                (&format!("2024-02-{day:02}T18:00:00Z"), 1800),
                (&format!("2024-03-{day:02}T18:00:00Z"), 3600),
                (&format!("2024-04-{day:02}T18:00:00Z"), 5400),
            ],
        );
    }
    let paths = DataPaths::at(pn.dir.path().join("data"));

    let started = std::time::Instant::now();
    let (found, report) = pn.import(&paths);
    let first = started.elapsed();
    assert_eq!(found.games.len(), GAMES as usize);
    assert_eq!(report.added, GAMES as usize);

    let lib = Library::load_with(&paths, true).unwrap();
    let all = heronite_metadata::store::get_all_game_metadata(&paths).unwrap();
    let actions = heronite_data::game_actions::load(&paths);
    let times = read_json(&paths.timestamps());
    let sessions = read_json(&paths.sessions());
    let ratings_here = heronite_data::ratings::load(&paths);
    for i in 0..GAMES {
        let g = &found.games.iter().find(|g| g.id == id(i)).unwrap();
        let app = format!("playnite_{}", id(i));
        let key = format!("sideload_{app}");
        let e = lib.get(&key).unwrap_or_else(|| panic!("game {i} is not in the Collection"));
        assert_eq!(e.title, g.title);
        assert_eq!(e.installed, i % 4 != 1, "{i}");
        assert_eq!((e.favourite, e.hidden), (i % 7 == 0, i % 11 == 0), "{i}");
        assert_eq!(e.launch_kind.as_deref(), Some(if i % 4 == 0 { "executable" } else { "launcher" }), "{i}");
        let md = all.get(&format!("sideload:{app}")).unwrap_or_else(|| panic!("game {i} has no details"));
        assert_eq!(md.description.as_deref().map(|d| d.starts_with(&format!("Game number {i}."))), Some(true));
        assert_eq!(md.genres.len(), 2, "{i}");
        assert_eq!(md.age_ratings.len(), 1, "{i}");
        assert_eq!(md.game_modes.len(), usize::from(i % 3 != 2), "{i}: {:?}", md.features);
        assert_eq!(md.cover_url.is_some(), i % 3 == 0, "{i}");
        assert_eq!(md.websites, [format!("https://example.com/{i}")]);
        assert_eq!(ratings_here.get(&key).copied(), transfer_stars((i % 101) as i64), "{i}");
        assert_eq!(actions.get(&key).map(Vec::len), (i % 4 == 0).then_some(1), "{i}: the manual");
        let total = times.get(&app).and_then(|t| t["totalPlayed"].as_u64()).unwrap_or(0);
        let session_minutes = if i % 5 == 0 { 180 } else { 0 };
        assert_eq!(total, u64::from(i).max(session_minutes), "{i}");
        let n = sessions["sessions"].get(&app).and_then(Value::as_array).map_or(0, Vec::len);
        assert_eq!(n, if i % 5 == 0 { 3 } else { 0 }, "{i}");
    }
    let store = read_json(&paths.store_config());
    let in_category: usize =
        (0..5).map(|c| store["games"]["customCategories"][format!("Category {c}")].as_array().map_or(0, Vec::len)).sum();
    assert_eq!(in_category, GAMES as usize);

    // ---- Again: nothing new, nothing written.
    let data = pn.dir.path().join("data");
    let watched =
        [paths.metadata(), paths.local_meta(), paths.sideload_library(), paths.game_actions(), paths.store_config(), paths.timestamps()];
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400);
    for f in &watched {
        std::fs::File::options().write(true).open(f).unwrap().set_modified(old).unwrap();
    }
    let before = written(&data);
    let started = std::time::Instant::now();
    let (_, report) = pn.import(&paths);
    let second = started.elapsed();
    assert_eq!((report.added, report.updated), (0, 0));
    assert_eq!(written(&data), before, "not one byte changed");
    for f in &watched {
        assert_eq!(mtime(f), old, "{} not written", f.display());
    }
    eprintln!("1,000 games: first import {first:?}, second import {second:?}");
    // Generous for a debug build on a slow machine: the work is linear.
    assert!(first < std::time::Duration::from_secs(60) && second < std::time::Duration::from_secs(30), "{first:?} / {second:?}");
}

fn transfer_stars(score: i64) -> Option<u8> {
    heronite_import::transfer::stars(score)
}
