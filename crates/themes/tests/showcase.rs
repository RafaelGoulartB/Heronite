use std::path::{Path, PathBuf};

use heronite_themes::index;
use heronite_themes::package::{self, ThemePackage};

const THEMES: [&str; 3] = ["bento-grid", "classic-client", "frosted-glass"];

fn themes_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/showcase").canonicalize().unwrap()
}

fn read(id: &str) -> ThemePackage {
    package::read(&themes_dir().join(id)).unwrap_or_else(|e| panic!("{id}: {e}"))
}

#[test]
fn the_showcase_themes_read_clean_and_match_the_list() {
    let body = std::fs::read(themes_dir().join("index.json")).unwrap();
    let list = index::parse(&body).unwrap();
    for id in THEMES {
        let pkg = read(id);
        assert!(pkg.warnings.is_empty(), "{id}: {:?}", pkg.warnings);
        let m = &pkg.manifest;
        let entry = list.get(id).unwrap();
        assert_eq!((m.name.as_str(), &m.version, m.base), (entry.name.as_str(), &entry.version, entry.base), "{id}");
        assert_eq!(m.schemes, entry.schemes, "{id}");
        assert_eq!(pkg.layouts.keys().copied().collect::<Vec<_>>().len(), entry.layouts.len(), "{id}");
        for t in &entry.layouts {
            assert!(pkg.layouts.contains_key(t), "{id}: {t:?}");
        }
        assert_eq!(
            m.variants.iter().map(|v| (&v.id, &v.name)).collect::<Vec<_>>(),
            entry.variants.iter().map(|v| (&v.id, &v.name)).collect::<Vec<_>>()
        );
        for (o, e) in m.options.iter().zip(&entry.options) {
            assert_eq!(
                (o.id(), o.label(), o.type_name(), o.default_value()),
                (e.id.as_str(), e.label.as_str(), e.kind.as_str(), e.default.clone())
            );
        }
        assert_eq!(pkg.icons.len(), m.icons.len(), "{id}");
        assert!(pkg.preview.is_some(), "{id}");
        assert_eq!(pkg.preview_light.is_some(), entry.preview_light.is_some(), "{id}");
        assert_eq!(heronite_package::id::sha256_hex(pkg.preview.as_ref().unwrap()), entry.preview.sha256, "{id}");
        assert!(pkg.license_text().is_some(), "{id}");
    }
}
