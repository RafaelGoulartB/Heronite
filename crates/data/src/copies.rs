use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::json_store;
use crate::library::CollectionGame;
use crate::models::Extra;
use crate::paths::DataPaths;
use crate::steam_owned::title_key;
use crate::store_libraries::usable_epic_app_name;

/// `copies.json`. Every list holds Collection keys (`runner_appName`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CopiesFile {
    /// Groups linked by hand, whatever their titles or ids.
    #[serde(default)]
    pub links: Vec<Vec<String>>,
    /// Pairs the user ungrouped: never linked again by themselves.
    #[serde(default)]
    pub apart: Vec<[String; 2]>,
    #[serde(default)]
    pub preferred: Vec<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl CopiesFile {
    /// The user's decisions; a missing or broken file has none.
    pub fn read(paths: &DataPaths) -> Self {
        json_store::read(&paths.copies()).unwrap_or_else(|e| {
            log::warn!("{}: {e:#}", paths.copies().display());
            Self::default()
        })
    }

    fn is_apart(&self, a: &str, b: &str) -> bool {
        self.apart.iter().any(|[x, y]| (x == a && y == b) || (x == b && y == a))
    }

    /// A batch row must describe the entire group it would create. Otherwise a
    /// previous link could pull in unseen copies, or bridge two different rows.
    fn blocked_versions(&self, groups: &[Vec<String>]) -> HashSet<usize> {
        let mut rows = HashMap::new();
        let mut blocked = HashSet::new();
        for (i, group) in groups.iter().enumerate() {
            for key in group {
                if let Some(other) = rows.insert(key, i) {
                    blocked.extend([i, other]);
                }
            }
        }
        for link in &self.links {
            let mut members = link.iter().map(|key| rows.get(key));
            let Some(first) = members.next() else { continue };
            if members.any(|row| row != first) {
                blocked.extend(link.iter().filter_map(|key| rows.get(key)));
            }
        }
        for [a, b] in &self.apart {
            let Some(&i) = rows.get(a) else { continue };
            if rows.get(b) == Some(&i) {
                blocked.insert(i);
            }
        }
        blocked
    }
}

/// Links `keys` as copies of one game (with the groups they are already in).
pub fn link(paths: &DataPaths, keys: &[String]) -> Result<()> {
    if keys.len() < 2 {
        return Ok(());
    }
    json_store::update::<CopiesFile, _>(&paths.copies(), |file| {
        file.apart.retain(|[a, b]| !(keys.contains(a) && keys.contains(b)));
        let mut merged: BTreeSet<String> = keys.iter().cloned().collect();
        file.links.retain(|group| {
            let touches = group.iter().any(|k| merged.contains(k));
            if touches {
                merged.extend(group.iter().cloned());
            }
            !touches
        });
        file.links.push(merged.into_iter().collect());
        Ok(())
    })
}

/// Save only the relationships shown in the dialog. Recheck under the write
/// lock in case the user separated copies since opening it. Return the undo state.
pub fn link_versions(paths: &DataPaths, groups: &[Vec<String>]) -> Result<CopiesFile> {
    json_store::update::<CopiesFile, _>(&paths.copies(), |file| {
        if !file.blocked_versions(groups).is_empty() {
            anyhow::bail!(heronite_i18n::tr!("The copies have changed. Review the ROM versions again."));
        }
        let before = file.clone();
        let selected: HashSet<_> = groups.iter().filter(|g| g.len() > 1).flatten().collect();
        file.links.retain(|link| !link.iter().any(|key| selected.contains(key)));
        file.links.extend(groups.iter().filter(|g| g.len() > 1).cloned());
        Ok(before)
    })
}

/// `keys` are different games: they are not suggested as copies of one another
/// again. Those already linked stay so.
pub fn keep_apart(paths: &DataPaths, keys: &[String]) -> Result<()> {
    json_store::update::<CopiesFile, _>(&paths.copies(), |file| {
        for (i, a) in keys.iter().enumerate() {
            for b in &keys[i + 1..] {
                let linked = file.links.iter().any(|group| group.contains(a) && group.contains(b));
                if !linked && !file.is_apart(a, b) {
                    file.apart.push([a.clone(), b.clone()]);
                }
            }
        }
        Ok(())
    })
}

/// Ungroups `members` (a whole group): each becomes a game of its own again,
/// and no two of them link by themselves any more. Their records are not touched.
pub fn unlink(paths: &DataPaths, members: &[String]) -> Result<()> {
    json_store::update::<CopiesFile, _>(&paths.copies(), |file| {
        for group in &mut file.links {
            group.retain(|k| !members.contains(k));
        }
        file.links.retain(|g| g.len() > 1);
        file.preferred.retain(|k| !members.contains(k));
        for (i, a) in members.iter().enumerate() {
            for b in &members[i + 1..] {
                if !file.is_apart(a, b) {
                    file.apart.push([a.clone(), b.clone()]);
                }
            }
        }
        Ok(())
    })
}

/// Takes `key` out of its group (`members`): it becomes a game of its own
/// and never links by itself to the others again. The others stay grouped
/// when linked by hand (every ROM group); an automatic group stays only
/// where they still share an id.
pub fn detach(paths: &DataPaths, key: &str, members: &[String]) -> Result<()> {
    json_store::update::<CopiesFile, _>(&paths.copies(), |file| {
        for group in &mut file.links {
            group.retain(|k| k != key);
        }
        file.links.retain(|g| g.len() > 1);
        file.preferred.retain(|k| k != key);
        for other in members.iter().filter(|m| *m != key) {
            if !file.is_apart(key, other) {
                file.apart.push([key.to_owned(), other.clone()]);
            }
        }
        Ok(())
    })
}

/// Puts back the decisions read before a change (the Undo of a link).
pub fn restore(paths: &DataPaths, before: &CopiesFile) -> Result<()> {
    json_store::update::<CopiesFile, _>(&paths.copies(), |file| {
        *file = before.clone();
        Ok(())
    })
}

/// Makes `key` the default copy of its group (`members`).
pub fn set_preferred(paths: &DataPaths, key: &str, members: &[String]) -> Result<()> {
    json_store::update::<CopiesFile, _>(&paths.copies(), |file| {
        file.preferred.retain(|k| !members.contains(k));
        file.preferred.push(key.to_owned());
        Ok(())
    })
}

/// The store a copy comes from, as groups compare them (`steam` for every
/// Steam entry, whatever imported it).
pub fn store_of(game: &CollectionGame) -> &str {
    if game.meta.as_deref().is_some_and(|m| m.launch_kind == "steam-uri") {
        return "steam";
    }
    match game.meta.as_deref().map(|m| m.source.as_str()).filter(|s| !s.is_empty()) {
        Some(source) => source,
        None => game.runner.as_str(),
    }
}

fn store_rank(store: &str) -> usize {
    ["steam", "gog", "epic", "legendary", "amazon", "nile", "xbox"].iter().position(|s| *s == store).unwrap_or(usize::MAX)
}

fn stores(game: &CollectionGame) -> BTreeSet<&str> {
    let mut out = BTreeSet::from([store_of(game)]);
    if game.steam_link.is_some() {
        out.insert("steam");
    }
    out
}

/// Whether the user unlinked the game from Steam: it is no copy of a Steam game, whatever
/// title and id it shares with one (#606), unless the user links them by hand.
fn unlinked_from_steam(game: &CollectionGame) -> bool {
    game.metadata.as_deref().is_some_and(crate::library::not_on_steam)
}

/// Emulated and browser games, and software, never link by themselves (same rule as Steam twins).
fn joinable(game: &CollectionGame) -> bool {
    let browser = game.game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("browser"));
    !browser && !game.is_software() && game.launch_kind.as_deref() != Some("emulator")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EpicCopyKind {
    Native,
    Playnite,
}

/// The exact Epic AppName, from Epic's own library cache or the official
/// Playnite Epic plugin provenance. Neither a title nor a sideload's app name
/// is a store ID.
fn epic_copy(game: &CollectionGame) -> Option<(&str, EpicCopyKind)> {
    let (id, kind) = if game.native_epic && game.runner == "legendary" {
        (game.app_name.as_str(), EpicCopyKind::Native)
    } else if game.runner == "sideload" {
        let meta = game.meta.as_deref().filter(|m| m.source == "playnite")?;
        (meta.playnite_epic_app_name.as_deref()?, EpicCopyKind::Playnite)
    } else {
        return None;
    };
    usable_epic_app_name(id).then_some((id, kind))
}

/// Unique native/Playnite pairs; multiple imports of one AppName are
/// ambiguous. A rename does not change an exact store ID.
fn epic_pairs(games: &[Arc<CollectionGame>]) -> Vec<[usize; 2]> {
    let mut by_id: HashMap<&str, Vec<(usize, EpicCopyKind)>> = HashMap::new();
    for (i, game) in games.iter().enumerate().filter(|(_, game)| joinable(game)) {
        if let Some((id, kind)) = epic_copy(game) {
            by_id.entry(id).or_default().push((i, kind));
        }
    }
    let mut pairs: Vec<[usize; 2]> = by_id
        .values()
        .filter_map(|bucket| match bucket.as_slice() {
            [(a, a_kind), (b, b_kind)] if a_kind != b_kind => Some([*a, *b]),
            _ => None,
        })
        .collect();
    pairs.sort_unstable();
    pairs
}

fn ids(game: &CollectionGame) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(id) = game.metadata.as_deref().and_then(|m| m.igdb_id).map(|n| n.get()).filter(|n| *n >= 1.0) {
        out.push(format!("igdb:{}", id as i64));
    }
    // A link to a Steam page (by hand, or found by name) is metadata: it does not make copies, nor
    // does the id of a record unlinked from Steam (#606).
    let record_id = game
        .metadata
        .as_deref()
        .filter(|m| !crate::library::steam_id_is_a_link(m) && !crate::library::not_on_steam(m))
        .and_then(|m| m.steam_app_id.as_deref());
    let steam = [game.meta.as_deref().and_then(|m| m.steam_app_id.as_deref()), record_id];
    for id in steam.into_iter().flatten().map(str::trim).filter(|s| !s.is_empty()) {
        let id = format!("steam:{id}");
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// One game's copies, the default first, then the others in the order they
/// would play: installed first, the most recently played, the most played,
/// then by store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyGroup {
    pub members: Vec<String>,
    /// The user chose the default copy (otherwise it follows the order).
    pub chosen: bool,
    pub manual: bool,
}

/// The groups of a loaded Collection.
#[derive(Debug, Clone, Default)]
pub struct CopyGroups {
    pub groups: Vec<CopyGroup>,
    by_key: HashMap<String, usize>,
    suggestions: HashMap<String, Vec<String>>,
    /// The ROMs that look like versions of one game and are not all linked, a
    /// list per game. One with a pair the user keeps apart is left out: linking
    /// it whole would undo that.
    pub versions: Vec<Vec<String>>,
}

impl CopyGroups {
    /// The group of a game, if it has other copies.
    pub fn get(&self, key: &str) -> Option<&CopyGroup> {
        self.by_key.get(key).map(|i| &self.groups[*i])
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// The possible copies of the game `key` (or of its group) that are not in it.
    pub fn suggested(&self, key: &str) -> Vec<String> {
        let own: Vec<String> = self.get(key).map_or_else(|| vec![key.to_owned()], |g| g.members.clone());
        let mut out: Vec<String> = Vec::new();
        for k in own.iter().flat_map(|k| self.suggestions.get(k).into_iter().flatten()) {
            if !own.contains(k) && !out.contains(k) {
                out.push(k.clone());
            }
        }
        out
    }

    /// `games` (the Collection's) with every copy dated by the last time any
    /// copy of its game was played: a game played on another store counts
    /// as played then, so its default copy can stand for it among recent games.
    pub fn with_latest_play(&self, games: &[Arc<CollectionGame>]) -> Vec<Arc<CollectionGame>> {
        let mut latest: Vec<Option<&str>> = vec![None; self.groups.len()];
        for g in games {
            if let Some(&i) = self.by_key.get(&g.key) {
                latest[i] = latest[i].max(g.last_played.as_deref());
            }
        }
        games
            .iter()
            .map(|g| match self.by_key.get(&g.key).and_then(|&i| latest[i]) {
                Some(last) if g.last_played.as_deref() != Some(last) => {
                    Arc::new(CollectionGame { last_played: Some(last.to_owned()), ..CollectionGame::clone(g) })
                }
                _ => g.clone(),
            })
            .collect()
    }

    /// The list with each group's copies shown once: by its first copy (in
    /// the group's order) that is in `filtered`, at that copy's place. So a
    /// filter that only one copy matches ("Store: GOG", "Installed") still
    /// shows that copy.
    pub fn collapse<G: Borrow<CollectionGame>>(&self, filtered: Vec<G>) -> Vec<G> {
        if self.groups.is_empty() {
            return filtered;
        }
        let shown: HashSet<&str> = filtered.iter().map(|g| g.borrow().key.as_str()).collect();
        let representative: HashMap<usize, &str> = self
            .groups
            .iter()
            .enumerate()
            .filter_map(|(i, g)| g.members.iter().find(|k| shown.contains(k.as_str())).map(|k| (i, k.as_str())))
            .collect();
        let keep: HashSet<String> = filtered
            .iter()
            .map(|g| g.borrow())
            .filter(|g| self.by_key.get(&g.key).is_none_or(|i| representative.get(i) == Some(&g.key.as_str())))
            .map(|g| g.key.clone())
            .collect();
        filtered.into_iter().filter(|g| keep.contains(&g.borrow().key)).collect()
    }
}

struct Sets<'a> {
    parent: Vec<usize>,
    members: Vec<Vec<usize>>,
    stores: Vec<BTreeSet<&'a str>>,
    manual: Vec<bool>,
    /// The set holds a game unlinked from Steam.
    not_on_steam: Vec<bool>,
}

impl Sets<'_> {
    fn find(&mut self, i: usize) -> usize {
        let mut root = i;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        let mut i = i;
        while self.parent[i] != root {
            let next = self.parent[i];
            self.parent[i] = root;
            i = next;
        }
        root
    }

    fn join(&mut self, ra: usize, rb: usize, manual: bool) {
        if ra == rb {
            return;
        }
        let stores = std::mem::take(&mut self.stores[rb]);
        self.stores[ra].extend(stores);
        let members = std::mem::take(&mut self.members[rb]);
        self.members[ra].extend(members);
        self.manual[ra] |= self.manual[rb] | manual;
        self.not_on_steam[ra] |= self.not_on_steam[rb];
        self.parent[rb] = ra;
    }

    /// Whether one set holds a game unlinked from Steam and the other a Steam copy: they never
    /// link by themselves.
    fn steam_apart(&self, ra: usize, rb: usize) -> bool {
        (self.not_on_steam[ra] && self.stores[rb].contains("steam")) || (self.not_on_steam[rb] && self.stores[ra].contains("steam"))
    }

    /// Different known Epic AppNames must not be bridged by weaker metadata
    /// evidence, including through an existing group.
    fn epic_apart(&self, ra: usize, rb: usize, games: &[Arc<CollectionGame>]) -> bool {
        self.members[ra]
            .iter()
            .filter_map(|&i| epic_copy(&games[i]))
            .any(|(a, _)| self.members[rb].iter().filter_map(|&i| epic_copy(&games[i])).any(|(b, _)| a != b))
    }

    /// A user separation between any members also separates their groups.
    fn user_apart(&self, ra: usize, rb: usize, games: &[Arc<CollectionGame>], file: &CopiesFile) -> bool {
        self.members[ra].iter().any(|&x| self.members[rb].iter().any(|&y| file.is_apart(&games[x].key, &games[y].key)))
    }

    fn join_automatically(&mut self, a: usize, b: usize, games: &[Arc<CollectionGame>], file: &CopiesFile) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb || !self.stores[ra].is_disjoint(&self.stores[rb]) || self.steam_apart(ra, rb) || self.epic_apart(ra, rb, games) {
            return;
        }
        if !self.user_apart(ra, rb, games, file) {
            self.join(ra, rb, false);
        }
    }
}

/// Finds the groups among `games` (the loaded Collection) with the user's
/// decisions in `file`.
pub fn groups(games: &[Arc<CollectionGame>], file: &CopiesFile) -> CopyGroups {
    let index: HashMap<&str, usize> = games.iter().enumerate().map(|(i, g)| (g.key.as_str(), i)).collect();
    let mut sets = Sets {
        parent: (0..games.len()).collect(),
        members: (0..games.len()).map(|i| vec![i]).collect(),
        stores: games.iter().map(|g| stores(g)).collect(),
        manual: vec![false; games.len()],
        not_on_steam: games.iter().map(|g| unlinked_from_steam(g)).collect(),
    };

    for link in &file.links {
        let present: Vec<usize> = link.iter().filter_map(|k| index.get(k.as_str()).copied()).collect();
        for pair in present.windows(2) {
            let (ra, rb) = (sets.find(pair[0]), sets.find(pair[1]));
            sets.join(ra, rb, true);
        }
    }

    // A verified store ID is stronger than a shared title and third-party
    // metadata. Manual decisions above still take precedence.
    for [a, b] in epic_pairs(games) {
        sets.join_automatically(a, b, games, file);
    }

    // Candidates by (title, id); entries of one store sharing a title and id
    // are ambiguous (maybe two editions) and link nothing.
    let mut buckets: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, g) in games.iter().enumerate().filter(|(_, g)| joinable(g)) {
        let title = title_key(&g.title);
        if title.is_empty() {
            continue;
        }
        for id in ids(g) {
            buckets.entry((title.clone(), id)).or_default().push(i);
        }
    }
    let mut bucket_list: Vec<Vec<usize>> = buckets.into_values().filter(|b| b.len() > 1).collect();
    bucket_list.sort();
    for bucket in bucket_list {
        let mut seen = HashSet::new();
        if !bucket.iter().all(|i| seen.insert(store_of(&games[*i]))) {
            continue;
        }
        for &b in &bucket[1..] {
            sets.join_automatically(bucket[0], b, games, file);
        }
    }

    let preferred: HashSet<&str> = file.preferred.iter().map(String::as_str).collect();
    let (suggestions, versions) = suggestions(games, &mut sets, file);
    let mut out = CopyGroups { suggestions, versions, ..Default::default() };
    for root in 0..games.len() {
        if sets.parent[root] != root || sets.members[root].len() < 2 {
            continue;
        }
        let mut members = std::mem::take(&mut sets.members[root]);
        members.sort_by(|a, b| play_order(&games[*a], &games[*b], &preferred));
        let chosen = preferred.contains(games[members[0]].key.as_str());
        let group = CopyGroup { members: members.iter().map(|i| games[*i].key.clone()).collect(), chosen, manual: sets.manual[root] };
        for k in &group.members {
            out.by_key.insert(k.clone(), out.groups.len());
        }
        out.groups.push(group);
    }
    out
}

/// The possible copies of each game, and [`CopyGroups::versions`].
fn suggestions(games: &[Arc<CollectionGame>], sets: &mut Sets<'_>, file: &CopiesFile) -> (HashMap<String, Vec<String>>, Vec<Vec<String>>) {
    let mut by_id: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, g) in games.iter().enumerate().filter(|(_, g)| joinable(g)) {
        for id in ids(g) {
            by_id.entry(id).or_default().push(i);
        }
    }
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let mut offer = |a: &String, b: &String| {
        for (from, to) in [(a, b), (b, a)] {
            let list = out.entry(from.clone()).or_default();
            if !list.contains(to) {
                list.push(to.clone());
            }
        }
    };
    for ids in by_id.values().filter(|v| (2..=4).contains(&v.len())) {
        for (n, &a) in ids.iter().enumerate() {
            for &b in &ids[n + 1..] {
                let (ka, kb) = (&games[a].key, &games[b].key);
                let (ra, rb) = (sets.find(a), sets.find(b));
                if store_of(&games[a]) == store_of(&games[b])
                    || ra == rb
                    || sets.user_apart(ra, rb, games, file)
                    || sets.steam_apart(ra, rb)
                    || sets.epic_apart(ra, rb, games)
                {
                    continue;
                }
                offer(ka, kb);
            }
        }
    }
    // Versions of one ROM. A dozen is plenty for one game's hacks and
    // regions; more share a title too vague to tell ("Tetris").
    let mut versions = HashMap::<_, Vec<usize>>::new();
    for (i, g) in games.iter().enumerate().filter(|(_, g)| !g.hidden) {
        if let Some(system) = rom_system(g) {
            let title = title_key(&rom_base_title(&g.title));
            if !title.is_empty() {
                versions.entry((system, title)).or_default().push(i);
            }
        }
    }
    let mut by_game: Vec<Vec<usize>> = versions.into_values().collect();
    by_game.sort();
    let mut mergeable = Vec::new();
    for roms in by_game {
        // Counted in groups: versions linked already are one.
        let roots: BTreeSet<usize> = roms.iter().map(|&i| sets.find(i)).collect();
        if !(2..=12).contains(&roots.len()) {
            continue;
        }
        mergeable.push(roms.iter().map(|&i| games[i].key.clone()).collect());
        for (n, &a) in roms.iter().enumerate() {
            for &b in &roms[n + 1..] {
                let (ka, kb) = (&games[a].key, &games[b].key);
                if sets.find(a) != sets.find(b) && !file.is_apart(ka, kb) {
                    offer(ka, kb);
                }
            }
        }
    }
    let blocked = file.blocked_versions(&mergeable);
    let versions = mergeable.into_iter().enumerate().filter_map(|(i, row)| (!blocked.contains(&i)).then_some(row)).collect();
    (out, versions)
}

/// A multi-system emulator alone cannot identify a console. Older imports
/// without a platform can still match within the same emulator profile.
fn rom_system(game: &CollectionGame) -> Option<(&str, Option<&str>)> {
    let meta = game.meta.as_deref().filter(|m| m.launch_kind == "emulator")?;
    // Scanning discs separately strips the disc tag from the displayed title.
    let disc = |path: &str| has_disc_tag(path.rsplit(['/', '\\']).next().unwrap_or(path));
    if has_disc_tag(&game.title)
        || meta.selected_rom_path.as_deref().is_some_and(disc)
        || meta
            .roms
            .iter()
            .flatten()
            .any(|r| disc(&r.path) || r.name.as_deref().is_some_and(|name| name != game.title && is_disc_label(name)))
    {
        return None;
    }
    if let Some(id) = meta.platform_id.as_deref().map(str::trim).filter(|p| !p.is_empty() && *p != "other") {
        return Some((id, None));
    }
    let emulator = meta.emulator_id.as_deref()?.trim();
    let profile = meta.emulator_profile_id.as_deref()?.trim();
    (!emulator.is_empty() && !profile.is_empty()).then_some((emulator, Some(profile)))
}

/// A ROM's title without what tells its versions apart (`(Hack)`, `[T-En]`).
pub fn rom_base_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut depth = 0usize;
    for c in title.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

fn is_disc_label(label: &str) -> bool {
    let lower = label.trim().to_ascii_lowercase();
    ["disc", "disk", "side", "cd"].iter().any(|word| {
        lower.strip_prefix(word).is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit() || c.is_whitespace() || c == '-'))
    })
}

fn has_disc_tag(title: &str) -> bool {
    title.split(['(', '[']).skip(1).any(|tag| tag.split([')', ']']).next().unwrap_or_default().split(',').any(is_disc_label))
}

fn play_order(a: &CollectionGame, b: &CollectionGame, preferred: &HashSet<&str>) -> Ordering {
    let chosen = |g: &CollectionGame| preferred.contains(g.key.as_str());
    chosen(b)
        .cmp(&chosen(a))
        .then(b.installed.cmp(&a.installed))
        .then(a.family.is_some().cmp(&b.family.is_some()))
        // ISO 8601 dates of one format sort as text.
        .then_with(|| b.last_played.cmp(&a.last_played))
        .then(b.playtime_minutes.cmp(&a.playtime_minutes))
        .then_with(|| store_rank(store_of(a)).cmp(&store_rank(store_of(b))))
        .then_with(|| a.key.cmp(&b.key))
}

/// The name a copy's store goes by in the Copies list: the emulator's for a
/// ROM ("mGBA"), else the library's ("GOG", "Epic").
pub fn store_label(game: &CollectionGame) -> &str {
    game.meta
        .as_deref()
        .filter(|m| m.launch_kind == "emulator")
        .and_then(|m| m.emulator_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(game.source_label)
}

/// The title a copy goes by in its store (the Collection's when the store has none).
pub fn own_title(game: &CollectionGame) -> &str {
    Some(game.game.title.trim()).filter(|t| !t.is_empty()).unwrap_or(&game.title)
}

fn rom_file(game: &CollectionGame) -> Option<String> {
    let meta = game.meta.as_deref().filter(|m| m.launch_kind == "emulator")?;
    let path = meta.selected_rom_path.as_deref().or_else(|| meta.roms.as_ref()?.first().map(|r| r.path.as_str()))?;
    let name = std::path::Path::new(path.trim()).file_name()?.to_string_lossy().into_owned();
    Some(name).filter(|n| !n.is_empty())
}

pub fn copy_details(copies: &[&CollectionGame]) -> Vec<Option<String>> {
    let keys: Vec<String> = copies.iter().map(|g| title_key(own_title(g))).collect();
    let titles_differ = keys.iter().any(|k| *k != keys[0]);
    copies
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let shared = keys.iter().enumerate().any(|(j, k)| j != i && *k == keys[i]);
            match rom_file(g).filter(|_| shared) {
                Some(file) => Some(file),
                None => titles_differ.then(|| own_title(g).to_string()),
            }
        })
        .collect()
}

/// The figures of a group as one game.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Totals {
    pub playtime_minutes: u64,
    pub last_played: Option<String>,
    pub first_played: Option<String>,
}

/// Sums the copies' own figures. Copies that start the same Steam install
/// count once (the larger), so one play is never counted twice.
pub fn totals<'a>(copies: impl IntoIterator<Item = &'a CollectionGame>) -> Totals {
    let mut by_install: HashMap<String, u64> = HashMap::new();
    let mut t = Totals::default();
    for g in copies {
        let install = g.steam_launch_id.as_ref().map_or_else(|| g.key.clone(), |id| format!("steam:{id}"));
        let minutes = by_install.entry(install).or_default();
        *minutes = (*minutes).max(g.playtime_minutes);
        if g.last_played > t.last_played {
            t.last_played = g.last_played.clone();
        }
        if let Some(first) = &g.first_played {
            if t.first_played.as_ref().is_none_or(|f| first < f) {
                t.first_played = Some(first.clone());
            }
        }
    }
    t.playtime_minutes = by_install.values().sum();
    t
}

#[cfg(test)]
mod tests;
