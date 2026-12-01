//! What a list says about extensions it no longer stands behind
//! ([`RevokedEntry`], its `revoked` array), and the digest a list gives of
//! an entry's permissions ([`permissions_digest`]), so an update that asks
//! for more than what was approved is noticed before it is installed.

use serde::{Deserialize, Serialize};

use crate::id::sha256_hex;

/// One entry of a list's `revoked` array.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokedEntry {
    /// The extension's id.
    pub id: String,
    /// The versions revoked, exactly as the manifests write them; empty =
    /// every version.
    #[serde(default)]
    pub versions: Vec<String>,
    /// Why, for the author and the user (shown as given, one line).
    #[serde(default)]
    pub reason: String,
}

impl RevokedEntry {
    /// Whether this entry revokes `version` of extension `id`.
    pub fn covers(&self, id: &str, version: &str) -> bool {
        self.id == id && (self.versions.is_empty() || self.versions.iter().any(|v| v == version))
    }
}

/// The first entry of `list` that revokes `version` of extension `id`.
pub fn revoked<'a>(list: &'a [RevokedEntry], id: &str, version: &str) -> Option<&'a RevokedEntry> {
    list.iter().find(|r| r.covers(id, version))
}

/// `value` as canonical JSON: object keys sorted (by their UTF-8 bytes) at
/// every depth, no whitespace, strings and numbers as `serde_json` writes
/// them. Two values equal as data give the same text, whatever order their
/// keys were written or kept in (the workspace keeps insertion order).
pub fn canonical_json(value: &serde_json::Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &serde_json::Value, out: &mut String) {
    use serde_json::Value as J;
    match value {
        J::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&J::String(key.clone()).to_string());
                out.push(':');
                write_canonical(&map[key], out);
            }
            out.push('}');
        }
        J::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

/// The SHA-256 of [`canonical_json`] of `value`, lowercase hex.
pub fn sha256_canonical_json(value: &serde_json::Value) -> String {
    sha256_hex(canonical_json(value).as_bytes())
}

/// The digest a list writes as an entry's `permissionsDigest`:
/// [`sha256_canonical_json`] of the permissions as JSON.
pub fn permissions_digest<T: Serialize + ?Sized>(permissions: &T) -> Result<String, serde_json::Error> {
    Ok(sha256_canonical_json(&serde_json::to_value(permissions)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_entry_revokes_its_versions_or_all() {
        let some: RevokedEntry =
            serde_json::from_value(json!({ "id": "acme.rss", "versions": ["1.0.0", "1.0.1"], "reason": "leaks a key" })).unwrap();
        assert!(some.covers("acme.rss", "1.0.1"));
        assert!(!some.covers("acme.rss", "1.1.0"));
        assert!(!some.covers("acme.other", "1.0.0"));
        let all: RevokedEntry = serde_json::from_value(json!({ "id": "acme.rss" })).unwrap();
        assert!(all.versions.is_empty() && all.reason.is_empty());
        assert!(all.covers("acme.rss", "9.9.9"));
        let list = [some.clone(), all];
        assert_eq!(revoked(&list, "acme.rss", "1.0.0"), Some(&some));
        assert_eq!(revoked(&list, "acme.rss", "2.0.0").map(|r| r.versions.len()), Some(0));
        assert_eq!(revoked(&list, "nobody", "1.0.0"), None);
        assert_eq!(serde_json::to_value(&some).unwrap()["versions"], json!(["1.0.0", "1.0.1"]));
    }

    #[test]
    fn canonical_json_sorts_keys_at_every_depth() {
        let a = json!({ "b": 1, "a": { "z": [true, null, "x\"y"], "c": 2.5 } });
        assert_eq!(canonical_json(&a), r#"{"a":{"c":2.5,"z":[true,null,"x\"y"]},"b":1}"#);
        let b: serde_json::Value = serde_json::from_str(r#"{ "a": { "c": 2.5, "z": [true, null, "x\"y"] }, "b": 1 }"#).unwrap();
        assert_eq!(sha256_canonical_json(&a), sha256_canonical_json(&b));
        assert_eq!(sha256_canonical_json(&a).len(), 64);
        assert_ne!(sha256_canonical_json(&a), sha256_canonical_json(&json!({ "b": 2 })));
    }

    #[test]
    fn the_permissions_digest_ignores_key_order() {
        #[derive(Serialize)]
        struct Permissions {
            network: Vec<&'static str>,
            library: &'static str,
        }
        let typed = permissions_digest(&Permissions { network: vec!["api.example.org"], library: "read" }).unwrap();
        let untyped = permissions_digest(&json!({ "library": "read", "network": ["api.example.org"] })).unwrap();
        assert_eq!(typed, untyped);
        // The digest of `{}`, written out: the rule is the same everywhere.
        assert_eq!(permissions_digest(&json!({})).unwrap(), "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a");
    }
}
