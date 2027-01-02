use std::fs;

use heronite_data::paths::DataPaths;
use heronite_metadata::art::{get_collection_game_art, set_collection_game_art, set_collection_game_art_from_url};
use heronite_metadata::{ArtKind, Http};

use super::common::{Resp, Server};

const JXL: &[u8] = include_bytes!("../../../images/tests/fixtures/opaque-4x3.jxl");

#[test]
fn undecodable_jxl_never_replaces_a_working_picture() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("cfg"));
    let source = dir.path().join("art.jxl");
    let set = |path: &std::path::Path| set_collection_game_art(&paths, "sideload", "game", ArtKind::Hero, path.to_str().unwrap());
    fs::write(&source, JXL).unwrap();
    let old = set(&source).unwrap().hero_url.unwrap();
    let saved = paths.resolve_localart(&old, None).unwrap();
    let check_old = || {
        let current = get_collection_game_art(&paths, "sideload", "game").unwrap();
        assert_eq!(current.hero_url.as_deref(), Some(old.as_str()));
        assert_eq!(fs::read(&saved).unwrap(), JXL);
        assert_eq!(fs::read_dir(saved.parent().unwrap()).unwrap().count(), 1);
    };

    // The header and dimensions are valid, but the frame is incomplete.
    let truncated = &JXL[..JXL.len() - 1];
    assert_eq!(heronite_images::source_size(truncated).unwrap(), (4, 3));
    for path in [source, dir.path().join("renamed.png")] {
        fs::write(&path, truncated).unwrap();
        assert!(set(&path).unwrap_err().to_string().contains("JPEG XL"));
        check_old();
    }

    let server = Server::start(move |req| {
        let mut resp = Resp::image(if req.path() == "/thumb" { JXL } else { truncated }.to_vec());
        resp.content_type = "image/jxl";
        resp
    });
    let url = format!("{}/art", server.base);
    let download = |thumb| set_collection_game_art_from_url(&paths, &Http::default(), "sideload", "game", ArtKind::Hero, &url, thumb);
    assert!(download(None).unwrap_err().to_string().contains("JPEG XL"));
    check_old();

    let new = download(Some(&format!("{}/thumb", server.base))).unwrap().hero_url.unwrap();
    assert_ne!(old, new);
    assert!(!saved.exists());
    assert_eq!(fs::read(paths.resolve_localart(&new, None).unwrap()).unwrap(), JXL);
}
