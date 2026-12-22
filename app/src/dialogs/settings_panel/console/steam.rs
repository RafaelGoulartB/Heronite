use std::rc::Rc;

use gpui_kit::*;
use heronite_i18n::tr;
use heronite_launch::wine_tools::WineTool;

use super::super::protondb::{not_found_text, tier_advice, tier_name, ProtonDb, Recommendation};
use super::super::steam::Restart;
use super::{grouped, item, prefix_tools_summary, Act, Item, SettingsPanel};
use crate::console::list::Row;
use crate::icons::Icon;

impl SettingsPanel {
    /// Steam's state keeps something from being set (or could not be read).
    /// While it is read again, as it was: the rows about it stay in place.
    pub(super) fn steam_needs_attention(&self) -> bool {
        self.steam.as_ref().is_some_and(|s| if s.snapshot.is_some() { self.steam_blocks() } else { s.attention })
    }

    fn steam_blocks(&self) -> bool {
        self.steam_locked().is_some() || !self.steam.as_ref().is_some_and(|s| s.editable)
    }

    pub(super) fn note_steam_attention(&mut self) {
        let attention = self.steam_needs_attention();
        self.steam.iter_mut().for_each(|s| s.attention = attention);
    }

    /// Where the settings go, or why they cannot change, plus "read again".
    pub(super) fn c_steam_status(&self) -> Vec<Item> {
        let (text, error) = self.steam_status();
        let mut status = Self::c_do("steam-reload", if error { tr!("Problem") } else { "Steam" }, Icon::Refresh, true, |this, _, cx| {
            this.notice = None;
            this.load_steam(cx)
        });
        status.row = status.row.desc(text).verb(tr!("Read again"));
        let mut v = vec![status];
        if !self.steam.as_ref().is_some_and(|s| s.editable) {
            v.push(Self::c_info(
                "steam-shell",
                tr!("Launch options"),
                tr!("They use shell syntax; edit them as text in Start \u{2192} Steam launch options"),
            ));
        }
        let read_only = self.steam_locked().is_some_and(|w| w == heronite_steam::read_only_message());
        if read_only {
            v.extend(self.c_restart());
        }
        v
    }

    fn c_restart(&self) -> Vec<Item> {
        if !self.steam.as_ref().is_some_and(|s| s.can_restart) {
            return Vec::new();
        }
        match self.steam.as_ref().map(|s| s.restart).unwrap_or_default() {
            Restart::Idle => vec![Self::c_do("steam-restart", tr!("Restart Steam"), Icon::Refresh, true, |this, _, cx| {
                this.steam_restart_state(Restart::Confirm, cx)
            })],
            Restart::Confirm => vec![
                Self::c_do(
                    "steam-restart-yes",
                    tr!("Restart now: games running from Steam will close"),
                    Icon::Refresh,
                    true,
                    |this, _, cx| this.restart_steam(cx),
                ),
                Self::c_do("steam-restart-no", tr!("Cancel"), Icon::Close, true, |this, _, cx| this.steam_restart_state(Restart::Idle, cx)),
            ],
            Restart::Running(_) => vec![Self::c_info("steam-restart", "Steam", tr!("Restarting Steam\u{2026}"))],
        }
    }

    /// The ProtonDB tier and a row that picks the suggested build.
    pub(super) fn c_protondb(&self, rec: Option<Recommendation>, pick: fn(&mut Self, usize, &mut Context<Self>)) -> Vec<Item> {
        let mut v = Vec::new();
        match &self.protondb {
            ProtonDb::Off => {}
            ProtonDb::Loading => v.push(Self::c_info("protondb", "ProtonDB", tr!("Asking ProtonDB\u{2026}"))),
            ProtonDb::Tier(t) => v.push(Self::c_info("protondb", "ProtonDB", format!("{}: {}", tier_name(t), tier_advice(t)))),
            ProtonDb::NotFound => v.push(Self::c_info("protondb", "ProtonDB", not_found_text())),
        }
        if let Some(rec) = rec {
            match (rec.in_use, rec.index) {
                (true, _) => v.push(Self::c_info("protondb-rec", tr!("Recommended"), tr!("{build} (in use)", build = rec.label))),
                (false, Some(i)) => v.push(Self::c_do(
                    "protondb-use",
                    &tr!("Use the recommended build: {build}", build = rec.label),
                    Icon::WineBar,
                    true,
                    move |this, _, cx| pick(this, i, cx),
                )),
                (false, None) => {
                    v.push(Self::c_info("protondb-rec", tr!("Recommended"), tr!("{build}, from the Wine Manager", build = rec.label)))
                }
            }
        }
        v
    }

    /// Steam's compatibility tool and what ProtonDB suggests.
    pub(super) fn c_proton_tool(&self) -> Vec<Item> {
        let mut v = Vec::new();
        let options = self.steam_tool_options();
        let current = self.steam_current_tool();
        let names = options
            .iter()
            .map(|o| {
                SharedString::from(match o.note {
                    Some(note) => format!("{} \u{b7} {note}", o.label),
                    None => o.label.clone(),
                })
            })
            .collect();
        let selected = options.iter().position(|o| o.name == current).unwrap_or(0);
        if let Some(text) = self.steam_unseen_text() {
            v.push(Self::c_info("steam-unseen", tr!("New builds"), text));
            if !self.steam_locked().is_some_and(|w| w == heronite_steam::read_only_message()) {
                v.extend(self.c_restart());
            }
        }
        v.push(item(
            Row::choice("c:steam-tool", tr!("Compatibility tool"), names, selected)
                .icon(Icon::WineBar)
                .desc(tr!("Steam only sees a new build after it restarts"))
                .enabled(self.steam_locked().is_none()),
            Act::Choice(Rc::new(|this, i, cx| this.pick_steam_tool(i, cx))),
        ));
        let rec = self.steam_recommendation(&options).filter(|_| self.steam_locked().is_none());
        v.extend(self.c_protondb(rec, |this, i, cx| this.pick_steam_tool(i, cx)));
        v
    }

    /// Steam's prefix: its tools, once there is one.
    pub(super) fn c_steam_prefix(&self) -> Vec<Item> {
        let mut v = Vec::new();
        let prefix = self.steam_drive_c();
        if prefix.is_none() {
            v.push(Self::c_info("steam-pfx", tr!("Prefix"), tr!("Created when Steam first runs the game")));
            return v;
        }
        let can_run = self.tool_busy.is_none() && self.steam_tool_settings().is_some();
        v.extend([
            item(Row::group("grp:prefix-tools", tr!("Tools")).summary(prefix_tools_summary()), Act::None),
            Self::c_do("steam-winecfg", "Winecfg", Icon::Tune, can_run, |this, _, cx| this.run_tool("winecfg", WineTool::Winecfg, cx)),
            Self::c_do("steam-winetricks", "Winetricks", Icon::Build, can_run, |this, window, cx| this.open_winetricks(window, cx)),
            self.c_run_exe("steam-runexe", can_run),
            Self::c_do("steam-openpfx", tr!("Open prefix folder"), Icon::FolderOpen, true, |this, _, cx| this.open_steam_prefix(cx)),
        ]);
        grouped(v)
    }
}
