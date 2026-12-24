use std::collections::HashMap;

use heronite_data::install_size::SizeCache;
use heronite_data::launchers::{managed_in, managed_paths};
use heronite_data::{game_config, Library};
use heronite_wine::prefixes::{self, PrefixKind};

use crate::{Ctx, Group, Item, Kind, State};

pub(crate) fn items(ctx: &Ctx, lib: &Library, walked: &SizeCache) -> Vec<Item> {
    // App name -> (key, installed). A prefix names its games by app name.
    let games: HashMap<&str, (&str, bool)> = lib.games.iter().map(|g| (g.app_name.as_str(), (g.key.as_str(), g.installed))).collect();
    let shared = std::path::PathBuf::from(game_config::shared_wine_prefix(&ctx.home_str()));
    let managed = managed_paths(&ctx.data_paths, &ctx.home_str());
    prefixes::list(&ctx.data_paths, &ctx.home_str())
        .into_iter()
        .filter(|p| matches!(p.kind, PrefixKind::Proton | PrefixKind::Wine))
        .map(|p| {
            let mut installed: Vec<String> = p
                .games
                .iter()
                .filter_map(|app| games.get(app.as_str()))
                .filter(|(_, installed)| *installed)
                .map(|(key, _)| key.to_string())
                .collect();
            let keepers = managed_in(&managed, &p.path);
            for (key, _) in keepers.iter().filter_map(|m| games.get(m.app_name.as_str())) {
                if !installed.iter().any(|k| k == key) {
                    installed.push(key.to_string());
                }
            }
            let default = p.default || p.path == shared;
            let state = if default || !keepers.is_empty() || !installed.is_empty() { State::InUse } else { State::Unused };
            let size = walked.get(&p.path);
            let mut item = Item::new(Group::Prefixes, Kind::Prefix { default }, state, p.name, p.path);
            item.size = size;
            item.needs_walk = size.is_none();
            item.games = installed;
            item.clients = keepers.iter().filter(|m| m.app_name.is_empty()).map(|m| m.owner.to_string()).collect();
            item
        })
        .collect()
}
