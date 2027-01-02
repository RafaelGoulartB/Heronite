//! Manual compatibility check against the full Ludusavi manifest.
//!
//! Run with a local copy of
//! <https://raw.githubusercontent.com/mtkennerly/ludusavi-manifest/data/data/manifest.yaml>:
//! `HERONITE_LUDUSAVI_MANIFEST=/path/to/manifest.yaml cargo test -p heronite-saves --features manual-tests --test real_manifest -- --nocapture`

use std::path::PathBuf;

use heronite_saves::model::GameRef;
use heronite_saves::resolver::manifest::parse_manifest;

#[test]
fn parses_and_looks_up_the_real_ludusavi_manifest() {
    let Some(path) = std::env::var_os("HERONITE_LUDUSAVI_MANIFEST").map(PathBuf::from) else {
        eprintln!("HERONITE_LUDUSAVI_MANIFEST not set; skipping");
        return;
    };
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    let started = std::time::Instant::now();
    let manifest = parse_manifest(&text).expect("the real manifest parses");
    eprintln!("parsed {} games in {:?}", manifest.len(), started.elapsed());
    assert!(manifest.len() > 10_000, "expected the full manifest, got {} games", manifest.len());

    let celeste = manifest.get("Celeste").expect("Celeste entry");
    assert!(celeste.steam_ids.iter().any(|id| id == "504230"), "{:?}", celeste.steam_ids);
    assert!(celeste.save_files().any(|(path, _)| path == "<xdgData>/Celeste/Saves/*.celeste"));
    let by_steam = GameRef { steam_app_id: Some("504230".into()), ..Default::default() };
    assert_eq!(manifest.find(&by_steam).map(|(title, _)| title), Some("Celeste"));

    let hollow = manifest.get("Hollow Knight").expect("Hollow Knight entry");
    assert!(hollow.registry.contains_key("HKEY_CURRENT_USER/Software/Team Cherry/Hollow Knight"));
    assert!(hollow.save_registry().next().is_none(), "Hollow Knight's registry key is config only");
    let by_gog = GameRef { gog_id: Some("1308320804".into()), ..Default::default() };
    assert_eq!(manifest.find(&by_gog).map(|(title, _)| title), Some("Hollow Knight"));

    let stardew = manifest.get("Stardew Valley").expect("Stardew Valley entry");
    assert!(stardew.steam_ids.iter().any(|id| id == "413150"), "{:?}", stardew.steam_ids);
    assert!(stardew.save_files().any(|(path, _)| path == "<winAppData>/StardewValley/Saves"));

    assert!(manifest.entries().any(|(_, entry)| entry.save_registry().next().is_some()), "the manifest has registry saves");
}
