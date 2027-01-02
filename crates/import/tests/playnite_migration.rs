use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use heronite_data::ratings::whole_stars;
use heronite_import::litedb::{self, Bson, Document};
use heronite_import::playnite::{self, Install};
use serde_json::{json, Value};

#[path = "playnite_migration/backup.rs"]
mod backup;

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

fn expected() -> Value {
    serde_json::from_slice(&std::fs::read(fixture().join("expected.json")).unwrap()).unwrap()
}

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

fn png(width: u32, height: u32, seed: u8) -> Vec<u8> {
    let row = 1 + width as usize * 3;
    let mut raw = Vec::with_capacity(row * height as usize);
    for y in 0..height {
        raw.push(0);
        for x in 0..width {
            raw.extend([seed ^ x as u8, (y as u8).wrapping_add(seed), (x ^ y) as u8]);
        }
    }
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

const BIG_BACKGROUND: &str = "bg_4k.png";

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

fn xbox_is_a_store() -> bool {
    heronite_platform::supported(heronite_platform::Feature::XboxStore)
}

const S1: &str = "Elden Saga: Chronicles of the Ashen Crown";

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
        let mut ours: Vec<String> = litedb::documents(&bytes).unwrap().iter().map(|d| doc_json(d).to_string()).collect();
        ours.sort();
        all.sort();
        assert_eq!(ours, all, "{file}: every document of the file");
    }
    let docs = games_of(&expected["files"]["library/games.db"]["Game"]);
    assert_eq!(docs.len(), 24);
    assert!(text(docs.iter().find(|d| text(d, "Name") == Some(S1)).unwrap(), "Description").unwrap().len() > 12_000);

    let found = playnite::read(&pn.install).unwrap();
    assert_eq!(found.launcher, heronite_data::launchers::Launcher::Playnite);
    assert!(!found.in_use && !found.flatpak && found.heroic.is_none());
    assert_eq!(found.location, pn.install.library);
    let mut titles: Vec<&str> = docs.iter().filter_map(|d| text(d, "Name")).collect();
    titles.sort_by_key(|t| t.to_lowercase());
    let got: Vec<&str> = found.games.iter().map(|g| g.title.as_str()).collect();
    assert_eq!(got, titles);
    assert_eq!(got.len(), 23);
    assert!(!got.iter().any(|t| t.starts_with("Deleted")));

    let lookups = Lookups(expected.clone());
    for doc in docs.iter().filter(|d| text(d, "Name").is_some()) {
        let title = text(doc, "Name").unwrap();
        let g = game(&found, title);
        let t = g.transfer.as_ref().unwrap();
        let id = doc["_id"]["$guid"].as_str().unwrap();
        assert_eq!(g.id, id);
        assert_eq!(g.not_installed, doc["IsInstalled"] != json!(true), "{title}");
        assert_eq!(g.minutes, (int(doc, "Playtime").unwrap() as f64 / 60.0).round() as u64, "{title}");
        assert_eq!(g.rating, int(doc, "UserScore").and_then(heronite_import::transfer::rating), "{title}");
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

    let s1 = game(&found, S1);
    let t = s1.transfer.as_ref().unwrap();
    assert!(!s1.not_installed && !s1.store);
    assert_eq!((s1.minutes, s1.rating.map(whole_stars), s1.last_played.as_deref()), (2058, Some(5), Some("2024-11-30T09:30:00.000Z")));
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
        assert_eq!((s1.folder.as_deref(), t.start.as_ref()), (None, None));
        assert_eq!(names, ["Official Wiki"]);
    }
    assert_eq!(s1.command, format!("explorer.exe playnite://playnite/start/{}", s1.id));

    let s2 = game(&found, "Starfall Odyssey");
    let t = s2.transfer.as_ref().unwrap();
    assert!(s2.not_installed && !s2.store && t.start.is_none() && s2.folder.is_none());
    assert_eq!(t.details.release_date.as_deref(), Some("2024-09"));
    assert_eq!(t.details.age_ratings, ["PEGI 12", "ESRB T"]);
    assert_eq!((t.status.as_ref().unwrap().1.as_str(), t.favourite, s2.rating.map(whole_stars)), ("Plan to Play", true, Some(4)));

    let s3a = game(&found, "Neon Drift Underground");
    assert_eq!(s3a.command, "rundll32.exe url.dll,FileProtocolHandler https://neondrift.example.com/play?mode=cloud");
    assert!(!s3a.not_installed && s3a.folder.is_none() && s3a.transfer.as_ref().unwrap().start.is_none());
    let s3b = game(&found, "Pixel Garden");
    let t = s3b.transfer.as_ref().unwrap();
    assert!(!s3b.not_installed && s3b.folder.is_none() && t.start.is_none() && t.actions.is_empty() && s3b.runs_from.is_none());
    assert_eq!(s3b.command, format!("explorer.exe playnite://playnite/start/{}", s3b.id));
    assert_eq!((t.details.age_ratings.as_slice(), s3b.rating), (["PEGI 5".to_string()].as_slice(), None), "UserScore 0 is none");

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

    let status = |title: &str| game(&found, title).transfer.as_ref().unwrap().status.as_ref().unwrap().1.clone();
    for (title, name) in [
        ("Witchwood Tales", "On Hold"),
        ("Skyforge Arena", "Abandoned"),
        ("Clockwork Garden", "Abgeschlossen"),
        ("Harbor Lights", "Co-op Backlog"),
        ("Glacier Run", "Played"),
        ("Rogue Signal", "Not Played"),
        ("Retro Year Only", "Played"),
        ("Frost Legion", "Not Played"),
    ] {
        assert_eq!(status(title), name, "{title}");
    }

    assert!(game(&found, "Secret Garden").transfer.as_ref().unwrap().hidden);
    assert!(game(&found, "Frost Legion").transfer.as_ref().unwrap().hidden);

    let retro = game(&found, "Retro Year Only");
    let t = retro.transfer.as_ref().unwrap();
    assert_eq!((t.details.release_date.as_deref(), t.added.as_deref(), retro.last_played.as_deref()), (Some("1998"), None, None));
    assert_eq!(
        (t.details.description.as_deref(), t.notes.as_deref(), retro.cover.as_deref(), retro.rating.map(whole_stars)),
        (None, None, None, Some(1))
    );
    let legacy = game(&found, "Legacy Date Release");
    assert_eq!(
        (legacy.transfer.as_ref().unwrap().details.release_date.as_deref(), legacy.rating.map(whole_stars)),
        (Some("2003-10-15"), Some(3))
    );
    let sentinel = game(&found, "Ancient Sentinel");
    assert_eq!((sentinel.transfer.as_ref().unwrap().details.release_date.as_deref(), sentinel.rating.map(whole_stars)), (None, Some(5)));
    assert!(same_path(sentinel.cover.as_deref(), &pn.program.join("ExtraMetadata/covers/sentinel.png")), "{{PlayniteDir}}");
    assert_eq!(sentinel.banner, None, "a link Playnite has not downloaded");
    assert_eq!(game(&found, "Rogue Signal").cover, None, "its file is missing");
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

#[test]
fn syncs_full_multi_year_library_end_to_end() {
    let pn = playnite();
    let found = playnite::read(&pn.install).unwrap();
    let paths = DataPaths::at(pn.dir.path().join("data"));
    assert_eq!(sync(&pn, &paths, &found, ALL), Report { added: 23, updated: 0 });

    let lib = Library::load_with(&paths, true).unwrap();
    let statuses: Value = read_json(&paths.statuses());
    let timestamps: Value = read_json(&paths.timestamps());
    let rated = heronite_data::ratings::load(&paths);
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
        assert_eq!(m.playnite_epic_app_name, t.epic_app_name, "{title}");
        assert_eq!(m.playnite_epic_identity_from_live, t.epic_app_name.is_some(), "{title}");
        assert_eq!(m.extra.get("heronitePlayniteSettled"), Some(&json!(true)), "{title}");
        let (pid, name) = t.status.clone().unwrap();
        assert_eq!(e.status_id, status_id(&name, &pid), "{title}");
        assert_eq!(m.playnite_completion_status_id.as_deref(), Some(pid.as_str()), "{title}");
        let linked = statuses["statuses"].as_array().unwrap().iter().find(|s| s["id"] == json!(e.status_id)).unwrap();
        let ids = linked["playniteIds"].as_array().cloned().unwrap_or_else(|| vec![linked["playniteId"].clone()]);
        assert!(ids.contains(&json!(pid)), "{title}: {name} linked: {linked}");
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
        assert_eq!(e.game.art_square, g.cover, "{title}");
        assert_eq!(e.game.art_background, g.banner, "{title}");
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
        assert_eq!(rated.get(&key(g)).copied(), g.rating, "{title}: the score out of 100, as it was");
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

    let list = heronite_data::status::load_statuses(&paths).unwrap();
    let pids = |id: &str| list.iter().find(|s| s.id == id).and_then(|s| s.playnite_ids.clone()).unwrap_or_default().len();
    assert_eq!((pids("beaten"), pids("completed")), (2, 2), "Beaten and 3. Zerei; Completed and Abgeschlossen");
    for name in ["100% Platinum", "Co-op Backlog"] {
        let s = list.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no status {name}"));
        assert!(s.id.starts_with("playnite_") && s.slug == "custom", "{name}");
    }
    assert!(!list.iter().any(|s| s.name == "Never Used Custom"));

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
    let portable = game(&found, "Portable Indie");
    let config = read_json(&paths.games_config_dir().join(format!("{}.json", app(portable))));
    assert_eq!(config[app(portable)]["launcherArgs"], json!("--windowed"));
    let entry = lib.get(&key(portable)).unwrap();
    assert_eq!(entry.game.install.install_path, portable.folder);
    let steam = lib.get(&key(game(&found, "Ashen Ring"))).unwrap();
    assert_eq!(steam.steam_app_id.as_deref(), Some("1245620"));
    assert_eq!(steam.game.install.install_size.as_deref(), Some("56 GiB"));
    assert!(!added.contains_key(&key(game(&found, "Retro Year Only"))));

    let before = written(&pn.dir.path().join("data"));
    assert_eq!(sync(&pn, &paths, &found, ALL), Report::default());
    assert!(written(&pn.dir.path().join("data")) == before, "a second import wrote");
}
