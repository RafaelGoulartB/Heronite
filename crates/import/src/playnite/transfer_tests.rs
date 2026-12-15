//! Reading what Playnite's games carry over, with this system's paths (the
//! rest of Playnite's tests use Windows' own).

use std::path::{Path, PathBuf, MAIN_SEPARATOR as SEP};

use heronite_data::game_actions::ActionKind;

use super::*;
use crate::litedb::write::{file, guid_bytes};
use crate::transfer::{Rom, Start};

fn guid(text: &str) -> Bson {
    Bson::Binary(4, guid_bytes(text))
}

fn s(text: &str) -> Bson {
    Bson::String(text.into())
}

fn doc(fields: Vec<(&str, Bson)>) -> Document {
    Document(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn named(id: &str, name: &str) -> Document {
    doc(vec![("_id", guid(id)), ("Name", s(name))])
}

fn action(fields: Vec<(&str, Bson)>) -> Bson {
    Bson::Document(doc(fields))
}

fn game(id: &str, name: &str, extra: Vec<(&str, Bson)>) -> Document {
    let mut fields = vec![("_id", guid(id)), ("Name", s(name)), ("IsInstalled", Bson::Bool(true))];
    fields.extend(extra);
    doc(fields)
}

const DUCK: &str = "b289681d-4922-4bc4-b54f-9fb0cf2525dc";
const PCSX2: &str = "c289681d-4922-4bc4-b54f-9fb0cf2525dc";
const RPG: &str = "10000000-0000-0000-0000-000000000001";
const CDPR: &str = "20000000-0000-0000-0000-000000000001";
const BEATEN: &str = "30000000-0000-0000-0000-000000000001";
const COUCH: &str = "40000000-0000-0000-0000-000000000001";
const PS1: &str = "50000000-0000-0000-0000-000000000001";

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A Playnite in `root` with an emulator of each kind of profile.
fn playnite(root: &Path, games: &[Document]) -> Install {
    let install = Install { program: root.join("Playnite"), library: root.join("Playnite").join("library"), config: root.join("Playnite") };
    let lib = &install.library;
    write(&lib.join("games.db"), &file(games));
    write(&lib.join("genres.db"), &file(&[named(RPG, "Role Playing")]));
    write(&lib.join("companies.db"), &file(&[named(CDPR, "CD PROJEKT RED")]));
    write(&lib.join("completionstatuses.db"), &file(&[named(BEATEN, "Beaten")]));
    write(&lib.join("categories.db"), &file(&[named(COUCH, "Couch")]));
    write(&lib.join("platforms.db"), &file(&[named(PS1, "Sony PlayStation")]));
    let duck_dir = root.join("emu").join("duck");
    let pcsx2_dir = root.join("emu").join("pcsx2");
    write(&duck_dir.join("bin").join("DuckStation-Qt-x64-ReleaseLTCG.exe"), b"");
    write(&pcsx2_dir.join("pcsx2-qt.exe"), b"");
    let emulators = [
        doc(vec![
            ("_id", guid(DUCK)),
            ("Name", s("DuckStation")),
            ("InstallDir", s(&duck_dir.to_string_lossy())),
            ("BuiltInConfigId", s("duckstation")),
            (
                "BuiltinProfiles",
                Bson::Array(vec![action(vec![("_id", s("#builtin_1")), ("Name", s("Default")), ("BuiltInProfileName", s("Default"))])]),
            ),
        ]),
        doc(vec![
            ("_id", guid(PCSX2)),
            ("Name", s("PCSX2")),
            ("InstallDir", s(&pcsx2_dir.to_string_lossy())),
            (
                "CustomProfiles",
                Bson::Array(vec![action(vec![
                    ("_id", s("#custom_1")),
                    ("Name", s("Fullscreen")),
                    ("Executable", s(&format!("{{EmulatorDir}}{SEP}pcsx2-qt.exe"))),
                    ("Arguments", s(r#"-fullscreen "{ImagePath}""#)),
                ])]),
            ),
        ]),
    ];
    write(&lib.join("emulators.db"), &file(&emulators));
    let yaml = "Id: duckstation\nName: DuckStation\nProfiles:\n  - Name: Default\n    StartupArguments: '-batch -fullscreen \"{ImagePath}\"'\n    StartupExecutable: ^duckstation-qt-x64-ReleaseLTCG\\.exe$\n";
    write(&install.program.join("Emulation").join("Emulators").join("DuckStation").join("emulator.yaml"), yaml.as_bytes());
    install
}

fn path(root: &Path, parts: &[&str]) -> PathBuf {
    parts.iter().fold(root.to_path_buf(), |p, part| p.join(part))
}

#[test]
fn its_games_come_with_how_they_start_and_what_they_carry() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let witcher_dir = path(root, &["Games", "Witcher 3"]);
    let sotn_dir = path(root, &["ROMs", "PS1"]);
    let games = [
        game(
            "00000001-0000-0000-0000-000000000001",
            "The Witcher 3",
            vec![
                ("InstallDirectory", s(&witcher_dir.to_string_lossy())),
                ("Hidden", Bson::Bool(true)),
                ("Favorite", Bson::Bool(true)),
                ("UserScore", Bson::Int32(90)),
                ("CriticScore", Bson::Int32(93)),
                ("CompletionStatusId", guid(BEATEN)),
                ("CategoryIds", Bson::Array(vec![guid(COUCH)])),
                ("GenreIds", Bson::Array(vec![guid(RPG)])),
                ("DeveloperIds", Bson::Array(vec![guid(CDPR)])),
                ("ReleaseDate", s("2015-5-19")),
                // Noon UTC: the same day on every computer's calendar.
                ("Added", Bson::DateTime(1_622_548_800_000)),
                ("Notes", s("Blood and Wine next")),
                ("Description", s("<p>Geralt.</p>")),
                ("Links", Bson::Array(vec![action(vec![("Name", s("Store")), ("Url", s("https://example.com/w3"))])])),
                (
                    "GameActions",
                    Bson::Array(vec![
                        action(vec![("Name", s("Wiki")), ("Type", s("URL")), ("Path", s("https://witcher.example"))]),
                        action(vec![
                            ("Name", s("Play")),
                            ("Type", s("File")),
                            ("Path", s(&format!("{{InstallDir}}{SEP}bin{SEP}witcher3.exe"))),
                            ("Arguments", s("-skipintro")),
                            ("WorkingDir", s("{InstallDir}")),
                            ("IsPlayAction", Bson::Bool(true)),
                        ]),
                        action(vec![("Name", s("Settings")), ("Type", s("File")), ("Path", s(&format!("{{InstallDir}}{SEP}config.exe")))]),
                    ]),
                ),
            ],
        ),
        game(
            "00000002-0000-0000-0000-000000000002",
            "Castlevania",
            vec![
                ("InstallDirectory", s(&sotn_dir.to_string_lossy())),
                ("PlatformIds", Bson::Array(vec![guid(PS1)])),
                ("Roms", Bson::Array(vec![action(vec![("Name", s("Disc")), ("Path", s(&format!("{{InstallDir}}{SEP}sotn.cue")))])])),
                (
                    "GameActions",
                    Bson::Array(vec![action(vec![
                        ("Type", s("Emulator")),
                        ("EmulatorId", guid(DUCK)),
                        ("EmulatorProfileId", s("#builtin_1")),
                        ("AdditionalArguments", s("-nogui")),
                        ("IsPlayAction", Bson::Bool(true)),
                    ])]),
                ),
            ],
        ),
        game(
            "00000003-0000-0000-0000-000000000003",
            "Okami",
            vec![
                ("Roms", Bson::Array(vec![action(vec![("Path", s(&path(root, &["ROMs", "okami.iso"]).to_string_lossy()))])])),
                (
                    "GameActions",
                    Bson::Array(vec![action(vec![
                        ("Type", s("Emulator")),
                        ("EmulatorId", guid(PCSX2)),
                        ("EmulatorProfileId", s("#custom_1")),
                        ("OverrideDefaultArgs", Bson::Bool(true)),
                        ("Arguments", s(r#"-batch -- "{ImagePath}""#)),
                        ("IsPlayAction", Bson::Bool(true)),
                    ])]),
                ),
            ],
        ),
        // Started by a link, and a hidden game only Playnite can start.
        game(
            "00000004-0000-0000-0000-000000000004",
            "Linked",
            vec![(
                "GameActions",
                Bson::Array(vec![action(vec![("Type", s("URL")), ("Path", s("steam://run/1")), ("IsPlayAction", Bson::Bool(true))])]),
            )],
        ),
        game("00000005-0000-0000-0000-000000000005", "Hidden", vec![("Hidden", Bson::Bool(true))]),
    ];
    let install = playnite(root, &games);
    let found = read(&install).unwrap();
    let titles: Vec<_> = found.games.iter().map(|g| g.title.as_str()).collect();
    assert_eq!(titles, ["Castlevania", "Hidden", "Linked", "Okami", "The Witcher 3"]);
    let by = |title: &str| found.games.iter().find(|g| g.title == title).unwrap();

    // Only Playnite or a link starts them: they still carry what Playnite knew.
    let linked = by("Linked");
    assert!(linked.transfer.as_ref().unwrap().start.is_none());
    let hidden = by("Hidden").transfer.as_deref().unwrap();
    assert!(hidden.hidden && hidden.start.is_none());
    // Its link opens without Playnite.
    assert_eq!(linked.command, "rundll32.exe url.dll,FileProtocolHandler steam://run/1");

    let witcher = by("The Witcher 3").transfer.as_deref().unwrap();
    assert_eq!(
        witcher.start,
        Some(Start::Program {
            path: path(&witcher_dir, &["bin", "witcher3.exe"]).to_string_lossy().into_owned(),
            args: "-skipintro".into(),
            working_dir: Some(witcher_dir.to_string_lossy().into_owned()),
        })
    );
    assert!(witcher.favourite && witcher.hidden);
    assert_eq!(by("The Witcher 3").stars, Some(5));
    assert_eq!(witcher.status, Some((BEATEN.to_string(), "Beaten".to_string())));
    assert_eq!((witcher.categories.as_slice(), witcher.notes.as_deref()), (&["Couch".to_string()][..], Some("Blood and Wine next")));
    assert_eq!(witcher.added.as_deref(), Some("2021-06-01"));
    assert_eq!(witcher.library, install.library);
    let details = &witcher.details;
    assert_eq!(
        (details.genres.as_slice(), details.developers.as_slice()),
        (&["Role Playing".to_string()][..], &["CD PROJEKT RED".to_string()][..])
    );
    assert_eq!((details.release_date.as_deref(), details.critic_score), (Some("2015-05-19"), Some(93)));
    assert_eq!(
        (details.links.as_slice(), details.description.as_deref()),
        (&["https://example.com/w3".to_string()][..], Some("<p>Geralt.</p>"))
    );
    let actions: Vec<_> = witcher.actions.iter().map(|a| (a.name.as_str(), a.kind, a.target.as_str())).collect();
    let settings = path(&witcher_dir, &["config.exe"]).to_string_lossy().into_owned();
    assert_eq!(actions, [("Wiki", ActionKind::Open, "https://witcher.example"), ("Settings", ActionKind::Program, settings.as_str())]);
    assert!(witcher.actions[0].id != witcher.actions[1].id);

    let sotn = by("Castlevania").transfer.as_deref().unwrap();
    let duck = path(root, &["emu", "duck", "bin", "DuckStation-Qt-x64-ReleaseLTCG.exe"]);
    let rom = Rom { name: Some("Disc".into()), path: path(&sotn_dir, &["sotn.cue"]).to_string_lossy().into_owned() };
    let args = start::shlex_literal(r#"-batch -fullscreen "{ImagePath}" -nogui"#);
    assert_eq!(
        sotn.start,
        Some(Start::Emulator { name: "DuckStation".into(), program: duck.to_string_lossy().into_owned(), args, roms: vec![rom] })
    );
    assert_eq!(sotn.details.platforms, ["Sony PlayStation"]);

    let okami = by("Okami").transfer.as_deref().unwrap();
    let Some(Start::Emulator { program, args, .. }) = &okami.start else { panic!("{:?}", okami.start) };
    assert_eq!(Path::new(program), path(root, &["emu", "pcsx2", "pcsx2-qt.exe"]));
    assert_eq!(args, r#"-batch -- "{ImagePath}""#);
}

/// Its games not installed and its store games are read too, flagged for
/// the user's picks ([`crate::Include`]); every game has the user's rating.
#[test]
fn games_not_installed_and_of_stores_are_read_flagged() {
    const STEAM: &str = "cb91dfc9-b977-43bf-8e70-55f46e410fab";
    const EPIC: &str = "00000002-dbd1-46c6-b5d0-b1ba559d10e4";
    const GOG: &str = "aebe8b7c-6dc3-4a66-af31-e7375c6b5e9e";
    let url_play = |url: &str| Bson::Array(vec![action(vec![("Type", s("URL")), ("Path", s(url)), ("IsPlayAction", Bson::Bool(true))])]);
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let gone_dir = path(root, &["Games", "Gone"]);
    let gone_play =
        action(vec![("Type", s("File")), ("Path", s(&format!("{{InstallDir}}{SEP}gone.exe"))), ("IsPlayAction", Bson::Bool(true))]);
    let games = [
        game("00000001-0000-0000-0000-000000000001", "Linked", vec![("UserScore", Bson::Int32(60))]),
        doc(vec![
            ("_id", guid("00000002-0000-0000-0000-000000000002")),
            ("Name", s("Gone")),
            ("IsInstalled", Bson::Bool(false)),
            ("InstallDirectory", s(&gone_dir.to_string_lossy())),
            ("GameActions", Bson::Array(vec![gone_play])),
            ("UserScore", Bson::Int32(100)),
        ]),
        game(
            "00000003-0000-0000-0000-000000000003",
            "Portal",
            vec![("PluginId", guid(STEAM)), ("GameId", s("620")), ("UserScore", Bson::Int32(5))],
        ),
        game("00000004-0000-0000-0000-000000000004", "Hades", vec![("PluginId", guid(EPIC)), ("GameId", s("Min"))]),
        game("00000005-0000-0000-0000-000000000005", "Gwent", vec![("PluginId", guid(GOG)), ("GameId", s("1971477531"))]),
        game("00000006-0000-0000-0000-000000000006", "Spaced", vec![("GameActions", url_play("https://x.example/a b"))]),
        game("00000007-0000-0000-0000-000000000007", "Quoted", vec![("GameActions", url_play("https://x.example/a'b"))]),
        game("00000008-0000-0000-0000-000000000008", "Local", vec![("GameActions", url_play(r"file:///C:\Games\x.html"))]),
        // The user turned the store's own action off for it: theirs comes first.
        game(
            "00000009-0000-0000-0000-000000000009",
            "Own link",
            vec![
                ("PluginId", guid(STEAM)),
                ("GameId", s("70")),
                ("IncludeLibraryPluginAction", Bson::Bool(false)),
                ("GameActions", url_play("steam://run/70//-console")),
            ],
        ),
    ];
    let found = read(&playnite(root, &games)).unwrap();
    let by = |title: &str| found.games.iter().find(|g| g.title == title).unwrap();
    let flags = |g: &Game| (g.not_installed, g.store, g.stars);
    assert_eq!(flags(by("Linked")), (false, false, Some(3)));
    assert_eq!(flags(by("Portal")), (false, true, Some(1)), "a low score is one star");
    let gone = by("Gone");
    assert_eq!(flags(gone), (true, false, Some(5)));
    // Not installed, it never starts here, and has no folder.
    assert!(gone.transfer.as_ref().unwrap().start.is_none() && gone.folder.is_none() && gone.runs_from.is_none());
    // A Steam game knows its Steam app id; the others have none.
    let steam_id = |title: &str| by(title).transfer.as_ref().unwrap().steam_app_id.clone();
    assert_eq!((steam_id("Portal").as_deref(), steam_id("Hades"), steam_id("Linked")), (Some("620"), None, None));

    let count = |not_installed, store_games| found.count(crate::Include { not_installed, store_games });
    assert_eq!((count(false, false), count(true, false), count(false, true), count(true, true)), (4, 5, 8, 9));

    // A store game starts through its store's link, without Playnite, where
    // the store has one; the rest ask Playnite.
    // The words the launch runs (it splits the line as shell words).
    let command = |title: &str| shlex::split(&by(title).command).unwrap();
    let opened = |link: &str| ["rundll32.exe", "url.dll,FileProtocolHandler", link].map(String::from).to_vec();
    assert_eq!(command("Portal"), opened("steam://rungameid/620"));
    assert_eq!(command("Hades"), opened("com.epicgames.launcher://apps/Min?action=launch&silent=true"));
    assert_eq!(command("Local"), opened(r"file:///C:\Games\x.html"), "its backslashes are kept");
    assert_eq!(command("Own link"), opened("steam://run/70//-console"));
    let playnite =
        |n: u8| ["explorer.exe".to_string(), format!("playnite://playnite/start/00000{n:03}-0000-0000-0000-000000000{n:03}")].to_vec();
    assert_eq!(command("Gwent"), playnite(5), "GOG Galaxy has no such link");
    assert_eq!(command("Spaced"), playnite(6), "a link that is not one word");
    assert_eq!(command("Quoted"), playnite(7));
    assert_eq!(command("Linked"), playnite(1));
    assert_eq!(command("Gone"), playnite(2));
}

/// Playnite's real completion statuses file (two collections: the statuses
/// and their settings), the Playnite 10 fixture's.
const STATUSES_DB: &[u8] = include_bytes!("../../tests/fixtures/playnite10/library/completionstatuses.db");

/// The id of the status of the fixture named `name`, and its settings'
/// `(DefaultStatus, PlayedStatus)`.
fn fixture_status(name: &str) -> String {
    let all = litedb::collection_documents(STATUSES_DB, "CompletionStatus").unwrap();
    all.iter().find(|d| d.str("Name") == Some(name)).and_then(|d| d.guid("_id")).unwrap()
}

/// A game with no status of its own gets the one Playnite's settings give it
/// (played or not); every game carries its age ratings, sorting name and size.
#[test]
fn statuses_ages_sorting_names_and_sizes_come_with_every_game() {
    const PEGI16: &str = "60000000-0000-0000-0000-000000000001";
    const NO_ID: &str = "00000000-0000-0000-0000-000000000000";
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let beaten = fixture_status("Beaten");
    let games = [
        game(
            "00000001-0000-0000-0000-000000000001",
            "The Witcher 3",
            vec![
                ("CompletionStatusId", guid(&beaten)),
                ("AgeRatingIds", Bson::Array(vec![guid(PEGI16)])),
                ("SortingName", s("Witcher 3")),
                ("InstallSize", Bson::Int64(52_000_000_000)),
            ],
        ),
        game("00000002-0000-0000-0000-000000000002", "Played", vec![("Playtime", Bson::Int64(3600))]),
        game("00000003-0000-0000-0000-000000000003", "Never", vec![("CompletionStatusId", guid(NO_ID)), ("SortingName", s("Never"))]),
        // Its status was deleted in Playnite.
        game("00000004-0000-0000-0000-000000000004", "Gone status", vec![("CompletionStatusId", guid(BEATEN))]),
    ];
    let install = playnite(root, &games);
    write(&install.library.join("completionstatuses.db"), STATUSES_DB);
    write(&install.library.join("ageratings.db"), &file(&[named(PEGI16, "PEGI 16")]));
    let found = read(&install).unwrap();
    let by = |title: &str| found.games.iter().find(|g| g.title == title).unwrap().transfer.as_deref().unwrap();
    let status = |title: &str| by(title).status.clone().map(|(_, name)| name);

    let witcher = by("The Witcher 3");
    assert_eq!(witcher.status, Some((beaten, "Beaten".to_string())));
    assert_eq!(witcher.details.age_ratings, ["PEGI 16"]);
    assert_eq!(witcher.details.sort_name.as_deref(), Some("Witcher 3"));
    assert_eq!(witcher.install_size, Some(52_000_000_000));
    // Playnite's settings in the fixture: "Played" for a game played, "Not Played" else.
    assert_eq!(status("Played").as_deref(), Some("Played"));
    assert_eq!(status("Never").as_deref(), Some("Not Played"));
    assert_eq!(status("Gone status").as_deref(), Some("Not Played"));
    assert_eq!(by("Never").details.sort_name, None, "the same as its name");
    assert_eq!(by("Played").install_size, None);
}

/// A game Playnite has no folder for never starts from a path made of its
/// `{InstallDir}` (the drive's root): it keeps asking Playnite.
#[test]
fn a_game_without_its_folder_never_starts_from_the_drives_root() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let rom = path(root, &["ROMs", "okami.iso"]);
    let in_folder = |file: &str| s(&format!("{{InstallDir}}{SEP}{file}"));
    let emulated = |roms: Bson| {
        vec![
            ("Roms", roms),
            (
                "GameActions",
                Bson::Array(vec![
                    action(vec![
                        ("Type", s("Emulator")),
                        ("EmulatorId", guid(PCSX2)),
                        ("EmulatorProfileId", s("#custom_1")),
                        ("IsPlayAction", Bson::Bool(true)),
                    ]),
                    action(vec![("Name", s("Settings")), ("Type", s("File")), ("Path", in_folder("config.exe"))]),
                    action(vec![("Name", s("Manual")), ("Type", s("URL")), ("Path", s("https://example.com/manual"))]),
                ]),
            ),
        ]
    };
    let games = [
        game(
            "00000001-0000-0000-0000-000000000001",
            "Folderless ROM",
            emulated(Bson::Array(vec![action(vec![("Path", in_folder("rom.iso"))])])),
        ),
        game(
            "00000002-0000-0000-0000-000000000002",
            "Full path ROM",
            emulated(Bson::Array(vec![action(vec![("Path", s(&rom.to_string_lossy()))])])),
        ),
        game(
            "00000003-0000-0000-0000-000000000003",
            "Folderless program",
            vec![(
                "GameActions",
                Bson::Array(vec![action(vec![
                    ("Type", s("File")),
                    ("Path", in_folder("game.exe")),
                    ("WorkingDir", s("{InstallDir}")),
                    ("IsPlayAction", Bson::Bool(true)),
                ])]),
            )],
        ),
    ];
    let found = read(&playnite(root, &games)).unwrap();
    let by = |title: &str| found.games.iter().find(|g| g.title == title).unwrap().transfer.as_deref().unwrap();
    let folderless = by("Folderless ROM");
    assert_eq!(folderless.start, None);
    // Its link comes over; the program of the folder it lacks does not.
    let actions: Vec<_> = folderless.actions.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(actions, ["Manual"]);
    assert_eq!(by("Folderless program").start, None);
    let Some(Start::Emulator { roms, .. }) = &by("Full path ROM").start else { panic!("{:?}", by("Full path ROM").start) };
    assert_eq!(roms[0].path, rom.to_string_lossy());
}

/// Its pictures are found the way Playnite writes their paths: `\` on
/// Windows, in its library or its own folder (`{PlayniteDir}`).
#[test]
fn pictures_are_found_however_playnite_wrote_their_path() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let install = Install { program: root.join("Playnite"), library: root.join("Library"), config: root.join("Playnite") };
    write(&path(&install.library, &["files", "0001", "cover.jpg"]), b"cover");
    write(&path(&install.library, &["0001", "logo.png"]), b"logo");
    write(&path(&install.program, &["Covers", "bg.png"]), b"bg");
    let found = |value: &str| media(value, &install).map(PathBuf::from);
    assert_eq!(found(r"0001\cover.jpg"), Some(path(&install.library, &["files", "0001", "cover.jpg"])));
    assert_eq!(found("0001/cover.jpg"), Some(path(&install.library, &["files", "0001", "cover.jpg"])));
    assert_eq!(found(r"0001\logo.png"), Some(path(&install.library, &["0001", "logo.png"])));
    assert_eq!(found(r"{PlayniteDir}\Covers\bg.png"), Some(path(&install.program, &["Covers", "bg.png"])));
    assert_eq!(found(r"{playnitedir}/Covers/bg.png"), Some(path(&install.program, &["Covers", "bg.png"])));
    let full = path(&install.program, &["Covers", "bg.png"]);
    assert_eq!(found(&full.to_string_lossy()), Some(full.clone()));
    assert_eq!(found("https://example.com/bg.png"), None, "a link Playnite has not downloaded");
    assert_eq!(found(r"0001\missing.jpg"), None);
    assert_eq!(found("  "), None);
}

/// An installed Playnite keeps its library in AppData and its own pictures
/// (`{PlayniteDir}`) in its program's folder: the details name their files.
#[test]
fn pictures_of_playnites_folder_are_found_away_from_its_library() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let games = [game(
        "00000001-0000-0000-0000-000000000001",
        "Sentinel",
        vec![
            ("CoverImage", s(r"{PlayniteDir}\ExtraMetadata\covers\sentinel.png")),
            ("BackgroundImage", s(r"{PlayniteDir}\ExtraMetadata\missing.png")),
        ],
    )];
    let portable = playnite(root, &games);
    let library = path(root, &["AppData", "Playnite", "library"]);
    std::fs::create_dir_all(library.parent().unwrap()).unwrap();
    std::fs::rename(&portable.library, &library).unwrap();
    let install = Install { program: portable.program.clone(), library, config: path(root, &["AppData", "Playnite"]) };
    let cover = path(&install.program, &["ExtraMetadata", "covers", "sentinel.png"]);
    write(&cover, b"cover");
    let found = read(&install).unwrap();
    let details = &found.games[0].transfer.as_deref().unwrap().details;
    assert_eq!(details.cover_image.as_deref().map(PathBuf::from), Some(cover.clone()));
    assert_eq!(details.background_image.as_deref(), Some(r"{PlayniteDir}\ExtraMetadata\missing.png"), "none there: as written");
    let md = heronite_metadata::providers::metadata_from_playnite_game("a", "sideload", details, &install.library);
    assert_eq!(md.cover_url.as_deref().map(PathBuf::from), Some(cover));
    assert_eq!(md.hero_url, None);
}

/// Read and brought into the Collection: every game comes with what
/// Playnite knew, whether it starts here or not; what the user changes here
/// afterwards stays.
#[test]
fn every_game_comes_into_the_collection_with_what_playnite_knew() {
    use heronite_data::launchers::LAUNCH_KIND;
    use heronite_data::{json_store, DataPaths, Library};
    const STEAM: &str = "cb91dfc9-b977-43bf-8e70-55f46e410fab";
    const REPLAYING: &str = "30000000-0000-0000-0000-000000000002";
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let witcher_dir = path(root, &["Games", "Witcher 3"]);
    write(&path(root, &["Playnite", "library", "files", "0001", "cover.jpg"]), b"cover");
    write(&path(root, &["Playnite", "library", "files", "0001", "bg.jpg"]), b"bg");
    let games = [
        game(
            "00000001-0000-0000-0000-000000000001",
            "Linked",
            vec![
                ("Favorite", Bson::Bool(true)),
                ("CompletionStatusId", guid(BEATEN)),
                ("CategoryIds", Bson::Array(vec![guid(COUCH)])),
                ("Notes", s("Chapter 3")),
                ("Description", s("<p>First.</p><p>Second.</p>")),
                ("SortingName", s("Linked 1")),
                ("Added", Bson::DateTime(1_622_548_800_000)),
                ("InstallSize", Bson::Int64(2 * 1024 * 1024 * 1024)),
                ("CoverImage", s(r"0001\cover.jpg")),
                ("BackgroundImage", s(r"0001\bg.jpg")),
                (
                    "GameActions",
                    Bson::Array(vec![
                        action(vec![("Type", s("URL")), ("Path", s("steam://run/1")), ("IsPlayAction", Bson::Bool(true))]),
                        action(vec![("Name", s("Manual")), ("Type", s("URL")), ("Path", s("https://example.com/manual"))]),
                    ]),
                ),
            ],
        ),
        game("00000002-0000-0000-0000-000000000002", "Hidden", vec![("Hidden", Bson::Bool(true)), ("CompletionStatusId", guid(REPLAYING))]),
        game("00000003-0000-0000-0000-000000000003", "Portal", vec![("PluginId", guid(STEAM)), ("GameId", s("620"))]),
        game(
            "00000004-0000-0000-0000-000000000004",
            "The Witcher 3",
            vec![
                ("InstallDirectory", s(&witcher_dir.to_string_lossy())),
                ("Favorite", Bson::Bool(true)),
                (
                    "GameActions",
                    Bson::Array(vec![action(vec![
                        ("Type", s("File")),
                        ("Path", s(&format!("{{InstallDir}}{SEP}witcher3.exe"))),
                        ("IsPlayAction", Bson::Bool(true)),
                    ])]),
                ),
            ],
        ),
        doc(vec![
            ("_id", guid("00000005-0000-0000-0000-000000000005")),
            ("Name", s("Not installed")),
            ("IsInstalled", Bson::Bool(false)),
            ("Favorite", Bson::Bool(true)),
            ("CompletionStatusId", guid(BEATEN)),
        ]),
    ];
    let install = playnite(root, &games);
    write(&install.library.join("completionstatuses.db"), &file(&[named(BEATEN, "Beaten"), named(REPLAYING, "Replaying")]));
    let found = read(&install).unwrap();
    let paths = DataPaths::at(root.join("data"));
    let home = root.join("home");
    let include = crate::Include { not_installed: true, store_games: true };
    let sync = || crate::sync(&paths, &home, &found, &Default::default(), false, include).unwrap();
    assert_eq!(sync().added, 5);

    let lib = Library::load_with(&paths, true).unwrap();
    let get = |id: u8| lib.get(&format!("sideload_playnite_00000{id:03}-0000-0000-0000-000000000{id:03}")).unwrap().clone();
    let linked = get(1);
    // Playnite (here, the link) still starts it, with all it knew.
    assert_eq!(linked.launch_kind.as_deref(), Some(LAUNCH_KIND));
    assert!(linked.favourite && !linked.hidden && linked.installed);
    assert_eq!(linked.status_id, "beaten");
    let m = linked.meta.as_ref().unwrap();
    assert_eq!((m.playnite_id.as_str(), m.notes.as_deref()), ("00000001-0000-0000-0000-000000000001", Some("Chapter 3")));
    assert_eq!(m.playnite_completion_status_id.as_deref(), Some(BEATEN));
    assert_eq!(linked.game.install.install_size.as_deref(), Some("2 GiB"));
    let bg = path(&install.library, &["files", "0001", "bg.jpg"]).to_string_lossy().into_owned();
    assert_eq!(linked.game.art_background.as_deref(), Some(bg.as_str()));
    let key = "sideload_playnite_00000001-0000-0000-0000-000000000001";
    assert_eq!(heronite_data::added::load(&paths).get(key).map(String::as_str), Some("2021-06-01"));
    assert_eq!(heronite_data::game_actions::load(&paths)[key][0].target, "https://example.com/manual");
    let md =
        heronite_metadata::store::get_game_metadata(&paths, "sideload", "playnite_00000001-0000-0000-0000-000000000001").unwrap().unwrap();
    assert_eq!(md.description.as_deref(), Some("First.\n\nSecond."));
    assert_eq!(md.sort_name.as_deref(), Some("Linked 1"));
    let linked_ref = heronite_data::categories::game_ref("sideload", "playnite_00000001-0000-0000-0000-000000000001");
    let store: serde_json::Value = json_store::read_value(&paths.store_config()).unwrap();
    assert_eq!(store["games"]["customCategories"]["Couch"], serde_json::json!([linked_ref]));

    // Hidden, and only Playnite starts it: it comes in hidden, with
    // Playnite's own status, made one of this app's.
    let hidden = get(2);
    assert!(hidden.hidden);
    assert_eq!(hidden.status_id, "playnite_30000000-0000-0000-0000-000000000002");
    let statuses = heronite_data::status::load_statuses(&paths).unwrap();
    assert!(statuses.iter().any(|s| s.id == hidden.status_id && s.name == "Replaying"));
    // A Steam game knows its Steam app id.
    assert_eq!(get(3).meta.as_ref().unwrap().steam_app_id.as_deref(), Some("620"));
    // Brought over: it starts here.
    let witcher = get(4);
    assert_eq!(witcher.launch_kind.as_deref(), Some("executable"));
    assert!(witcher.favourite);
    let gone = get(5);
    assert!(!gone.installed && gone.favourite);
    assert_eq!((gone.launch_kind.as_deref(), gone.status_id.as_str()), (Some(LAUNCH_KIND), "beaten"));

    // The user changes them here: the next import leaves that be.
    let app = |id: u8| format!("playnite_00000{id:03}-0000-0000-0000-000000000{id:03}");
    heronite_data::config_games::set_favourites(&paths, &[(app(1), "Linked".into(), false), (app(4), "W3".into(), false)]).unwrap();
    heronite_data::config_games::set_hidden(&paths, &[(app(2), "Hidden".into(), false)]).unwrap();
    heronite_data::categories::set_many_in_category(&paths, "Couch", &[("sideload".into(), app(1), false)]).unwrap();
    heronite_data::status::set_game_status(&paths, &app(1), "playing", &Default::default()).unwrap();
    crate::sync(&paths, &home, &found, &Default::default(), false, include).unwrap();
    let lib = Library::load_with(&paths, true).unwrap();
    let get = |id: u8| lib.get(&format!("sideload_{}", app(id))).unwrap().clone();
    assert!(!get(1).favourite && !get(4).favourite && !get(2).hidden);
    assert_eq!(get(1).status_id, "playing");
    let store: serde_json::Value = json_store::read_value(&paths.store_config()).unwrap();
    assert!(store["games"]["customCategories"]["Couch"].as_array().is_none_or(|c| c.is_empty()));

    // Nothing new: nothing is written.
    let files = [paths.local_meta(), paths.sideload_library(), paths.metadata(), paths.statuses()];
    let before: Vec<_> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
    assert_eq!(crate::sync(&paths, &home, &found, &Default::default(), false, include).unwrap(), crate::Report::default());
    let after: Vec<_> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
    assert!(before == after);
}
