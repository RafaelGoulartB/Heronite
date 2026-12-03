//! Against itch.io itself, with butler downloaded and a real account:
//!
//! ```text
//! HERONITE_ITCH_LIVE_KEY_FILE=<a file holding an API key> \
//! HERONITE_ITCH_LIVE_DATA=<a data folder to use> \
//!   cargo test -p heronite-itch --test live -- --ignored --nocapture
//! ```
//!
//! It signs in (butler keeps the key in the data folder's `itch_config`),
//! reads the library and asks what installing its first game takes (when
//! that one is not installed yet: butler plans no install of an installed
//! game). With `HERONITE_ITCH_LIVE_UNINSTALL=1` an installed first game is
//! uninstalled instead; with `HERONITE_ITCH_LIVE_LOGOUT=1` it signs out at
//! the end (the installed games stay).

use heronite_data::DataPaths;
use heronite_itch::butler::Butler;
use heronite_itch::{library, ops, user};

#[test]
#[ignore = "talks to itch.io with a real account"]
fn signs_in_and_reads_the_library() {
    let key_file = std::env::var("HERONITE_ITCH_LIVE_KEY_FILE").expect("HERONITE_ITCH_LIVE_KEY_FILE");
    let data = std::env::var("HERONITE_ITCH_LIVE_DATA").expect("HERONITE_ITCH_LIVE_DATA");
    let paths = DataPaths::at(std::path::Path::new(&data));
    let key = std::fs::read_to_string(key_file).expect("the key file");

    let butler = Butler::locate_or_install(&paths).expect("butler");
    let account = user::login(&paths, &butler, &key).expect("signing in");
    assert!(user::is_logged_in(&paths));
    println!("signed in as {}", account.name());

    let games = library::refresh(&paths, &butler).expect("refreshing the library");
    let stats = library::stats(&paths);
    println!("{games} game(s) in the library, {} installed", stats.installed);
    assert_eq!(stats.owned, games);

    let raw = heronite_data::json_store::read_value(&paths.itch_library()).unwrap();
    let first = raw["library"].as_array().and_then(|l| l.first()).cloned().expect("a game in the library");
    let app = first["app_name"].as_str().unwrap().to_string();
    let asked = |var: &str| std::env::var(var).is_ok_and(|v| v == "1");
    if first["is_installed"] == true {
        println!("{} ({app}) is installed: {}", first["title"], first["install"]);
        if asked("HERONITE_ITCH_LIVE_UNINSTALL") {
            let folder = first["install"]["install_path"].as_str().unwrap().to_string();
            ops::uninstall(&paths, &app).expect("uninstalling");
            assert!(!std::path::Path::new(&folder).exists(), "butler deletes its files");
            assert_eq!(library::stats(&paths).installed, stats.installed - 1);
            println!("uninstalled, {folder} is gone");
        }
    } else {
        let info = ops::install_info(&paths, &app).expect("the install plan");
        println!("{} ({app}): {info:?}", first["title"]);
        assert!(info.download_size > 0 && info.disk_size >= info.download_size);
    }
    if asked("HERONITE_ITCH_LIVE_LOGOUT") {
        let installed = library::stats(&paths).installed;
        user::logout(&paths).expect("signing out");
        assert!(!user::is_logged_in(&paths));
        assert_eq!(library::stats(&paths), library::Stats { owned: installed, installed });
        println!("signed out; {installed} installed game(s) stay");
    }
}
