use std::collections::BTreeMap;
use std::path::Path;

use heronite_data::{AppPaths, DataPaths};

use crate::catalog::{self, Class, Left, Part, Side};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    /// Files and bytes of each part as they are now.
    pub parts: BTreeMap<Part, (usize, u64)>,
    /// Bytes left out, by reason (the app's caches folder counts as images).
    pub left: BTreeMap<Left, u64>,
}

impl Usage {
    pub fn part_bytes(&self, part: Part) -> u64 {
        self.parts.get(&part).map(|p| p.1).unwrap_or(0)
    }
}

/// Walks the data folder, the app state and the app caches. Takes a moment
/// with Wine builds installed (tens of thousands of files).
pub fn measure(data: &DataPaths, app: &AppPaths) -> Usage {
    let mut usage = Usage::default();
    for (side, root) in [(Side::Data, &data.root), (Side::Config, &app.config)] {
        for found in catalog::walk(root, side, true) {
            match found.class {
                Class::In(part) => {
                    let e = usage.parts.entry(part).or_default();
                    e.0 += 1;
                    e.1 += found.size;
                }
                Class::Out(left) => *usage.left.entry(left).or_default() += found.size,
            }
        }
    }
    *usage.left.entry(Left::Images).or_default() += tree_bytes(&app.cache);
    usage
}

fn tree_bytes(dir: &Path) -> u64 {
    catalog::walk(dir, Side::Data, true).iter().map(|f| f.size).sum()
}
