//! Resolve each add-on to one complete release when reading its list.
//!
//! Older clients only know the original array (one item per id). The
//! optional top-level `releases` array can add newer versions or new ids.
//! Resolve before caching results in memory so the gallery, installer and
//! update checks always use the same files, permissions and previews.

use std::collections::{HashMap, HashSet};
use std::fmt::Display;

use semver::Version;
use serde_json::Value;

/// The two arrays in a single list. Releases never cross list boundaries.
pub struct Catalog<'a> {
    pub primary: &'a [Value],
    pub releases: Option<&'a Value>,
    pub limit: usize,
    /// The field name (`api` or `format`) and the newest supported value.
    pub contract: (&'static str, u32),
}

/// Extensions can lose their first choice to a revocation from a
/// different list after the individual catalogs have been parsed.
pub struct Selection<T> {
    pub entries: Vec<T>,
    pub alternatives: Vec<T>,
}

impl Catalog<'_> {
    /// Each kind retains its own schema and compatibility checks. General
    /// extensions collect warnings and skip bad rows, the other lists are
    /// strict. Keep an unsupported primary visible as before if nothing
    /// replaces it. Incompatible extra releases are never offered.
    pub fn select<T, E: Display>(
        &self,
        read: impl Fn(&Value, usize) -> Result<T, E>,
        describe: impl Fn(&T) -> (&str, &Version, bool),
        mut warnings: Option<&mut Vec<String>>,
    ) -> Result<Selection<T>, String> {
        let extra = match self.releases {
            None => &[][..],
            Some(Value::Array(rows)) => rows.as_slice(),
            Some(_) => return Err("releases must be an array".into()),
        };
        if self.primary.len() + extra.len() > self.limit {
            return Err(format!("more than {} entries including releases", self.limit));
        }
        let host = Version::parse(env!("CARGO_PKG_VERSION")).expect("the package version is semver");
        let mut entries = Vec::new();
        let mut alternatives = Vec::new();
        let mut positions = HashMap::new();
        let mut seen = HashSet::new();
        for (i, row) in self.primary.iter().chain(extra).enumerate() {
            let additional = i >= self.primary.len();
            // A future contract can introduce fields this parser cannot
            // understand. Check its envelope before reading the payload.
            if additional && row.get(self.contract.0).and_then(Value::as_u64).is_some_and(|n| n > u64::from(self.contract.1)) {
                continue;
            }
            let candidate = meets_minimum(row, &host).and_then(|eligible| {
                if !eligible {
                    return Ok(None);
                }
                let entry = read(row, i).map_err(|e| e.to_string())?;
                let (id, version, supported) = describe(&entry);
                if !additional && positions.contains_key(id) {
                    return Err(format!("{id}: listed twice"));
                }
                let mut precedence = version.clone();
                precedence.build = semver::BuildMetadata::EMPTY;
                if !seen.insert((id.to_owned(), precedence)) {
                    return Err(format!("{id} {version}: listed twice"));
                }
                if additional && !supported {
                    return Ok(None);
                }
                Ok(Some(entry))
            });
            let item = match candidate {
                Ok(Some(item)) => item,
                Ok(None) => continue,
                Err(reason) => {
                    let Some(warnings) = &mut warnings else { return Err(reason) };
                    let at = row.get("id").and_then(Value::as_str).map_or_else(|| format!("entry {}", i + 1), crate::id::one_line);
                    warnings.push(format!("{at}: {reason}"));
                    continue;
                }
            };
            let (id, version, _) = describe(&item);
            if let Some(&pos) = positions.get(id) {
                let (_, current, supported) = describe(&entries[pos]);
                if !supported {
                    entries[pos] = item;
                } else if version.cmp_precedence(current).is_gt() {
                    alternatives.push(std::mem::replace(&mut entries[pos], item));
                } else {
                    alternatives.push(item);
                }
            } else {
                positions.insert(id.to_owned(), entries.len());
                entries.push(item);
            }
        }
        Ok(Selection { entries, alternatives })
    }
}

fn meets_minimum(row: &Value, host: &Version) -> Result<bool, String> {
    let Some(raw) = row.get("minHeronite") else { return Ok(true) };
    let text = raw.as_str().ok_or("minHeronite must be a version")?;
    let min = Version::parse(text).map_err(|e| format!("minHeronite: {e}"))?;
    Ok(!host.cmp_precedence(&min).is_lt())
}
