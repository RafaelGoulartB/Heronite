use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

fn main() {
    let manifest_dir = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).to_path_buf();
    let out_dir = Path::new(&std::env::var("OUT_DIR").unwrap()).to_path_buf();
    let root = manifest_dir.join("locales");
    println!("cargo:rerun-if-changed={}", root.display());

    let mut langs: Vec<_> =
        std::fs::read_dir(&root).expect("locales").filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_dir()).collect();
    langs.sort();

    let mut all_keys: BTreeSet<String> = BTreeSet::new();
    let mut per_lang: Vec<(String, String, BTreeMap<String, String>)> = Vec::with_capacity(langs.len());

    for dir in &langs {
        println!("cargo:rerun-if-changed={}", dir.display());
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        files.sort();

        let code = dir.file_name().unwrap().to_string_lossy().into_owned();
        let const_name = code.to_ascii_uppercase().replace('-', "_");
        let mut map: BTreeMap<String, String> = BTreeMap::new();
        for f in &files {
            println!("cargo:rerun-if-changed={}", f.display());
            let text = std::fs::read_to_string(f).unwrap_or_else(|e| panic!("reading {}: {e}", f.display()));
            if let Ok(parsed) = serde_json::from_str::<BTreeMap<String, String>>(&text) {
                for (k, v) in parsed {
                    assert!(!k.contains('\0'), "NUL byte in i18n key {k:?}");
                    assert!(!v.contains('\0'), "NUL byte in i18n value for {k:?} ({code})");
                    if !v.is_empty() {
                        all_keys.insert(k.clone());
                        map.insert(k, v);
                    }
                }
            }
        }
        per_lang.push((code, const_name, map));
    }

    // Store English keys once and each language's translations as NUL-separated
    // UTF-8 strings in matching order. Keeping the deduplicated tables
    // uncompressed lets outer package compressors (zstd, xz, LZMA2, Deflate)
    // share matches across languages while avoiding duplicate keys and
    // runtime JSON parsing.
    let keys: Vec<String> = all_keys.into_iter().collect();
    let keys_path = out_dir.join("keys.txt");
    std::fs::write(&keys_path, keys.join("\0")).expect("write keys.txt");

    let mut out = String::new();
    writeln!(out, "pub(crate) const KEYS_TABLE: &str = include_str!({:?});", keys_path.display().to_string()).unwrap();

    for (code, const_name, map) in &per_lang {
        let mut buf = String::new();
        for (i, k) in keys.iter().enumerate() {
            if i > 0 {
                buf.push('\0');
            }
            if let Some(v) = map.get(k) {
                buf.push_str(v);
            }
        }
        let lang_path = out_dir.join(format!("{code}.txt"));
        std::fs::write(&lang_path, &buf).expect("write lang table");
        writeln!(out, "pub(crate) const {const_name}_TABLE: &str = include_str!({:?});", lang_path.display().to_string()).unwrap();
    }

    for code in ["pl", "uk"] {
        let src = manifest_dir.join(format!("plurals/{code}.json"));
        println!("cargo:rerun-if-changed={}", src.display());
        let text = std::fs::read_to_string(&src).unwrap_or_else(|e| panic!("reading {}: {e}", src.display()));
        let catalog: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("parsing {}: {e}", src.display()));
        let path = out_dir.join(format!("{code}_plurals.min.json"));
        std::fs::write(&path, serde_json::to_vec(&catalog).unwrap()).expect("write plural catalog");
        let name = code.to_ascii_uppercase();
        writeln!(out, "pub(crate) const {name}_PLURALS_JSON: &str = include_str!({:?});", path.display().to_string()).unwrap();
    }

    std::fs::write(out_dir.join("locales.rs"), out).unwrap();
}
