//! Text and sort keys read the same game and the same value. Only visible
//! cells need formatted text. A multi-value sort reads the first item.

use chrono::Datelike;
use heronite_i18n::tr;

use super::Column;
use crate::collection::{self, FacetKind};
use crate::hltb::{format_hours, WikiCache};
use crate::organize::{self, Organize, SortValue};
use crate::status::{display_status, status_label};
use crate::text::{facet_key, format_timestamp, DateLocale};
use crate::{CollectionGame, Library};

pub struct TableGame<'a> {
    pub game: &'a CollectionGame,
    pub lib: &'a Library,
    pub organize: &'a Organize<'a>,
    pub wiki: &'a WikiCache,
}

fn facet(field: &Column) -> Option<FacetKind> {
    use Column::*;
    Some(match field {
        Store => FacetKind::Store,
        Genres => FacetKind::Genre,
        Developers => FacetKind::Developer,
        Publishers => FacetKind::Publisher,
        Platforms => FacetKind::Platform,
        Series => FacetKind::Series,
        Themes => FacetKind::Theme,
        GameModes => FacetKind::GameMode,
        Features => FacetKind::Feature,
        SteamTags => FacetKind::Tag,
        _ => return None,
    })
}

impl TableGame<'_> {
    fn copies(&self) -> usize {
        self.lib.copies.get(&self.game.key).map_or(1, |group| group.members.len())
    }

    fn flag(&self, field: &Column) -> Option<bool> {
        use Column::*;
        let g = self.game;
        Some(match field {
            Installed => g.installed,
            Favourite => g.favourite,
            Hidden => g.hidden,
            Recent => g.recent,
            LinuxNative => g.game.is_linux_native?,
            Offline => collection::runs_offline(g),
            _ => return self.missing(field),
        })
    }

    /// Only missing-value columns are highlighted when their flag is true.
    pub fn missing(&self, field: &Column) -> Option<bool> {
        use Column::*;
        let g = self.game;
        Some(match field {
            NoCover => !crate::art::has_cover_source(g),
            NoRating => self.organize.rating(g).is_none(),
            NoPlaytime => g.playtime_minutes == 0,
            NoReleaseDate => organize::release_year(g).is_none(),
            NoGenre => g.facets.get(FacetKind::Genre).is_empty(),
            NoDeveloper => g.facets.get(FacetKind::Developer).is_empty(),
            NoPublisher => g.facets.get(FacetKind::Publisher).is_empty(),
            NoCriticScore => g.critic_score().filter(|s| *s > 0.).is_none(),
            NoPlatforms => g.facets.get(FacetKind::Platform).is_empty(),
            NoDescription => crate::focus::description_source(&g.game, g.metadata.as_deref(), None).is_none_or(|s| s.trim().is_empty()),
            NoInstallSize => !g.installed || self.organize.size(g).is_none(),
            _ => return None,
        })
    }

    /// Fields common to the display and the extra orders.
    fn plain(&self, field: &Column, first: bool) -> Option<String> {
        use Column::*;
        let g = self.game;
        let metadata = g.metadata.as_deref();
        let meta = g.meta.as_deref();
        let text = match field {
            Title => &g.title,
            OriginalTitle => &g.game.title,
            SortName => metadata?.sort_name.as_deref()?,
            Status => status_label(&display_status(g.status_raw.as_deref(), &self.lib.statuses)?.name),
            Family => g.family.as_deref()?.owner_name.as_str(),
            Categories => {
                let names = self.organize.categories?.of_game(&g.runner, &g.app_name);
                return if first { names.first().map(|s| s.to_string()) } else { Some(names.join(", ")) };
            }
            ItchCollections => {
                let names = crate::focus::itch_collections(&g.game);
                return if first { names.into_iter().next() } else { Some(names.join(", ")) };
            }
            LaunchKind => g.launch_kind.as_deref()?,
            System => return Some(self.organize.platform(g)),
            Emulator => {
                self.organize.extras.and_then(|e| e.emulators.get(&g.key)).map(String::as_str).or_else(|| meta?.emulator_name.as_deref())?
            }
            RomPath => meta?.selected_rom_path.as_deref()?,
            RunAs => meta?.run_as.as_deref()?,
            InstallPath => g.install_path()?,
            FolderName => {
                let path = g
                    .game
                    .folder_name
                    .as_deref()
                    .or(g.game.install.install_path.as_deref())
                    .or_else(|| meta?.windows_install_directory.as_deref())?;
                path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()?
            }
            OtherInstalls => {
                let paths = g.game.other_installs();
                return if first { paths.first().map(|s| s.to_string()) } else { Some(paths.join(", ")) };
            }
            LaunchArguments => meta?.launcher_args.as_deref()?,
            Executable => meta
                .and_then(|m| m.remapped_executable.as_deref())
                .or(g.game.install.executable.as_deref())
                .or_else(|| meta?.windows_executable.as_deref())?,
            Websites => {
                let urls = &metadata?.websites;
                return if first { urls.first().cloned() } else { Some(urls.join(", ")) };
            }
            SteamId => g.tag_steam_id()?,
            SteamLaunchId => g.steam_launch_id.as_deref()?,
            IgdbId => return Some(metadata?.igdb_id?.get().to_string()),
            IgdbSlug => metadata?.igdb_slug.as_deref()?,
            LutrisSlug => metadata?.lutris_slug.as_deref()?,
            StoreId => meta?.store_game_id.as_deref()?,
            PlayniteId => &meta?.playnite_id,
            PluginId => meta?.plugin_id.as_deref()?,
            PlatformId => meta?.platform_id.as_deref()?,
            EmulatorId => meta?.emulator_id.as_deref()?,
            EmulatorProfileId => meta?.emulator_profile_id.as_deref()?,
            GameKey => &g.key,
            Runner => &g.runner,
            AppName => &g.app_name,
            Custom(id) => self.lib.custom_fields.value(&g.key, id),
            _ => return None,
        };
        Some(text.trim().to_owned())
    }

    /// Used only for orders outside the built-in Sort menu.
    pub fn sort_key(&self, field: &Column) -> Option<SortValue> {
        use Column::*;
        use SortValue::{Num, Text};
        let g = self.game;
        if let Some(kind) = facet(field) {
            return g.facets.get(kind).first().map(|v| Text(v.key.to_string()));
        }
        if let Some(b) = self.flag(field) {
            return Some(Num(i64::from(b)));
        }
        match field {
            Copies => Some(Num(self.copies() as i64)),
            Hltb(time) => self.wiki.hours(&g.title, &g.game.title, *time).map(|hours| Num((hours * 60.).round() as i64)),
            FirstPlayed => g.first_played.as_deref().and_then(organize::played_time),
            Acquired => g.game.acquired.as_deref().and_then(organize::played_time),
            AgeRating => g.age_rating.as_ref()?.min_age().map(|n| Num(i64::from(n))),
            SteamId | SteamLaunchId | IgdbId => self.plain(field, true)?.parse().ok().map(Num),
            _ => self.plain(field, true).filter(|s| !s.is_empty()).map(|s| Text(facet_key(&s))),
        }
    }

    /// Plain cell text. Covers and localized byte sizes are drawn by the client.
    pub fn text(&self, field: &Column, locale: DateLocale) -> Option<String> {
        use Column::*;
        let g = self.game;
        let o = self.organize;
        let date = |raw: &str| format_timestamp(raw, locale);
        let value = match field {
            Cover | InstallSize => return None,
            Copies => self.copies().to_string(),
            FirstPlayed => date(g.first_played.as_deref()?),
            LastPlayed => date(g.last_played.as_deref()?),
            TimesPlayed => Some(organize::times_played(g)).filter(|n| *n > 0)?.to_string(),
            Playtime => (g.playtime_minutes > 0).then(|| collection::playtime_label(g.playtime_minutes))?,
            Hltb(time) => format_hours(self.wiki.hours(&g.title, &g.game.title, *time)?),
            RecentActivity => {
                let at = organize::last_activity(g, o)?;
                locale.format(at.year(), at.month(), at.day())
            }
            DateAdded => date(o.added(g)?),
            Acquired => date(g.game.acquired.as_deref()?),
            Rating => crate::ratings::scale().text(o.rating(g)?),
            ProtonDb => o.protondb(g)?.label().to_owned(),
            CriticScore => format!("{:.0}", g.critic_score().filter(|s| *s > 0.)?),
            ReleaseDate => date(g.release_date().filter(|v| organize::release_ymd(v).is_some())?),
            AgeRating => {
                let age = g.age_rating.as_deref()?;
                format!("{} {}", age.board().map_or(&*age.system, |b| b.name()), age.badge())
            }
            Description => g.details().description,
            Notes => g.notes()?.to_owned(),
            _ => {
                if let Some(kind) = facet(field) {
                    g.facets.get(kind).iter().map(|v| v.value.as_ref()).collect::<Vec<_>>().join(", ")
                } else if let Some(flag) = self.flag(field) {
                    if flag { tr!("Yes") } else { tr!("No") }.to_owned()
                } else {
                    self.plain(field, false)?
                }
            }
        };
        (!value.trim().is_empty()).then_some(value)
    }
}
