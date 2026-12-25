//! The panel on the desktop: a category's blocks with its less used settings
//! folded at the end, "Changed" and the search results.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::advanced::{ENV, WRAPPERS};
use super::available::Shown;
use super::layout::Setting;
use super::logic::Section;
use super::parts::{captioned, column, field_help, heading, help, rows, Rows};
use super::{PanelEvent, SettingsPanel, View};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::card_box;
use crate::ui::icon;

/// A setting drawn for the card of its block.
enum Piece {
    Rows(Rows),
    /// Rows, and what goes under the card (a note, a missing part).
    Noted(Rows, AnyElement),
    /// Cards of its own.
    Cards(AnyElement),
}

fn one(row: impl IntoElement) -> Piece {
    Piece::Rows(rows().child(row))
}

impl From<(Rows, AnyElement)> for Piece {
    fn from((rows, below): (Rows, AnyElement)) -> Self {
        Piece::Noted(rows, below)
    }
}

impl SettingsPanel {
    pub(super) fn section_view(&mut self, cx: &mut Context<Self>) -> Div {
        self.raise_changed();
        let (main, more) = self.folded_blocks(self.section);
        let mut col = column().children(self.banner(cx));
        for shown in main {
            col = col.child(self.block(shown, None, cx));
        }
        if more.is_empty() {
            return col;
        }
        col = col.child(self.more_row(&more, cx));
        if self.more_open {
            for shown in more {
                col = col.child(self.block(shown, None, cx));
            }
        }
        col
    }

    /// "Changed" and the search: settings of every category, each block under
    /// where it is.
    pub(super) fn flat_view(&mut self, cx: &mut Context<Self>) -> Div {
        if self.view == View::Changed {
            self.raise_changed();
        }
        let (found, title, text) = match &self.view {
            View::Search(query) => (self.found(query), tr!("No matches"), tr!("Try another word: the search looks in every category.")),
            _ => (
                self.changed_blocks(),
                tr!("Nothing changed"),
                if self.is_game() {
                    tr!("This game uses the values of Settings → Game defaults.")
                } else {
                    tr!("Every default is as Heronite ships it.")
                },
            ),
        };
        if found.is_empty() {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .text_center()
                .gap(px(4.))
                .px(px(24.))
                .py(px(56.))
                .child(div().text_size(px(14.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(title))
                .child(div().text_size(px(13.)).line_height(px(18.)).text_color(theme::text_muted()).child(text));
        }
        let mut col = column().children(self.banner(cx));
        for (section, shown) in found {
            col = col.child(self.block(shown, Some(section), cx));
        }
        col
    }

    /// Where a Steam game's settings go.
    fn banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let shown = self.is_steam() || (self.steam_line_only() && self.section == Section::Start);
        shown.then(|| self.steam_banner(cx))
    }

    /// A caption and the card of its settings. `place`: the caption says its
    /// category too, as a link to it.
    fn block(&mut self, (title, settings): Shown, place: Option<Section>, cx: &mut Context<Self>) -> Div {
        let mark = settings.iter().find_map(|s| s.caption_mark());
        let caption = match place {
            Some(section) => self.place_caption(section, title, mark, cx),
            None => match mark {
                Some(id) => self.marked_heading(heronite_i18n::tr(title), id, cx),
                None => heading(heronite_i18n::tr(title)),
            },
        };
        let beside = settings.contains(&Setting::Env).then(|| self.env_as_text_button(cx)).flatten();
        let caption = match beside {
            Some(b) => div().flex().items_end().justify_between().child(caption).child(div().mb(px(4.)).child(b)),
            None => caption,
        };
        let mut card = rows();
        let mut after: Vec<AnyElement> = Vec::new();
        for s in settings {
            match self.piece(s, cx) {
                Piece::Rows(r) => card = card.extend(r),
                Piece::Noted(r, below) => {
                    card = card.extend(r);
                    after.push(below);
                }
                Piece::Cards(c) => after.push(c),
            }
        }
        let main = captioned().child(caption).when(!card.is_empty(), |d| d.child(card.card()));
        column().child(main).children(after)
    }

    /// "Graphics › Screen", its category a link.
    fn place_caption(&self, section: Section, title: &'static str, mark: Option<&'static str>, cx: &mut Context<Self>) -> Div {
        let block = heronite_i18n::tr(title);
        let link = div()
            .id(SharedString::from(format!("place-{section:?}-{title}")))
            .flex()
            .items_center()
            .gap(px(5.))
            .cursor_pointer()
            .text_color(theme::accent())
            .hover(|s| s.text_color(theme::accent_overlay()))
            .child(icon(section.icon(), px(14.), theme::accent()))
            .child(section.label())
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Open(section))));
        heading("")
            .flex()
            .items_center()
            .gap(px(5.))
            .child(link)
            .when(block != section.label(), |d| d.child("\u{203a}").child(block))
            .children(mark.and_then(|id| self.reset_button(id, cx)))
    }

    /// "More options": how many less used settings are under it, by name.
    fn more_row(&self, more: &[Shown], cx: &mut Context<Self>) -> Stateful<Div> {
        let list: Vec<Setting> = more.iter().flat_map(|(_, s)| s.iter().copied()).collect();
        let names = list.iter().map(|s| s.name()).collect::<Vec<_>>().join(", ");
        more_options_card("more-options", self.more_open, &names, Some(list.len())).on_click(cx.listener(|this, _, _, cx| {
            this.more_open = !this.more_open;
            cx.notify();
        }))
    }

    /// The rows of `setting`, one this game has ([`Self::has`]).
    fn piece(&mut self, setting: Setting, cx: &mut Context<Self>) -> Piece {
        use Setting as S;
        // A Steam game whose launch options cannot change now.
        let off = self.is_steam() && !self.steam_fields_editable();
        match setting {
            S::LaunchOption => one(field_help(self.launch_option_select(cx), vec![help(tr!("A mode the game offers, or a playable DLC"))])),
            S::Args => one(self.args_field(cx)),
            S::Offline => one(self.toggle_row(
                "offline",
                "offlineMode",
                false,
                tr!("Play offline"),
                Some(tr!("Starts without signing in to Epic")),
                false,
                cx,
            )),
            S::IgnoreUpdates => one(self.toggle_row(
                "ignore-updates",
                "ignoreGameUpdates",
                false,
                tr!("Ignore updates"),
                Some(tr!("Play even when an update is waiting")),
                false,
                cx,
            )),
            S::Language => one(field_help(
                self.text_row("language", Some(tr!("Game language")), None, cx),
                vec![help(tr!("A code like en or pt-BR; empty: the app's language. Not every game reads it."))],
            )),
            S::TargetExe => one(field_help(
                self.path_row("targetExe", Some(tr!("Alternative executable")), false, tr!("Select EXE"), true, cx),
                Vec::new(),
            )),
            S::Env => self.pair_rows(ENV, cx).into(),
            S::Wrappers => self.pair_rows(WRAPPERS, cx).into(),
            S::SteamLine => one(self.steam_line_field(cx)),
            S::Scripts => Piece::Rows(self.scripts_rows(cx)),
            S::Companions => self.companions_rows(cx).into(),
            S::Presets => Piece::Rows(self.presets_rows(off, cx)),
            S::Logs if self.is_steam() => one(self.toggle_row(
                "p-log",
                "verboseLogs",
                false,
                tr!("Proton logs"),
                Some(tr!("Writes steam-<app id>.log in your home folder")),
                off,
                cx,
            )),
            S::Logs => one(self.toggle_row(
                "verbose",
                "verboseLogs",
                true,
                tr!("Detailed logs"),
                Some(tr!("More detail in the game's log, for troubleshooting")),
                false,
                cx,
            )),
            S::SteamRuntime => one(field_help(
                self.steam_runtime_field(cx),
                vec![help(tr!("Steam's libraries for Linux games; can help a game that misses some"))],
            )),
            S::Preview => Piece::Rows(self.preview_rows(cx)),
            S::Wine => {
                let mut r = rows().field(self.wine_version_field(cx));
                if self.wine_version().kind == "crossover" {
                    r = r.field(self.text_row("crossoverBottle", Some(tr!("CrossOver bottle")), None, cx));
                }
                Piece::Rows(r)
            }
            S::ProtonTool => Piece::Rows(self.proton_tool_rows(cx)),
            S::Prefix if self.is_steam() => Piece::Rows(self.steam_prefix_rows(cx)),
            S::Prefix => Piece::Rows(self.prefix_rows(cx)),
            S::SharedFolders => self.shared_folders_rows(cx).into(),
            S::Nvapi if self.is_steam() => one(self.toggle_row(
                "p-nvapi",
                heronite_steam::options::KEY_NVAPI,
                false,
                "NVAPI",
                Some(tr!("DLSS and other NVIDIA features")),
                off,
                cx,
            )),
            S::Dxvk | S::Vkd3d | S::Nvapi => one(self.dxvk_row(setting, cx)),
            S::WineD3d => one(self.toggle_row(
                "p-wined3d",
                heronite_steam::options::KEY_WINED3D,
                false,
                "WineD3D",
                Some(tr!("OpenGL instead of DXVK and VKD3D: slower, but can help games that misbehave on Vulkan")),
                off,
                cx,
            )),
            S::SystemLibs => one(self.toggle_row(
                "system-libs",
                "preferSystemLibs",
                false,
                tr!("Prefer system libraries"),
                Some(tr!("Uses this computer's libraries instead of the ones shipped with this Wine build")),
                false,
                cx,
            )),
            S::AntiCheat => Piece::Rows(self.anticheat_rows(cx)),
            S::UmuId => one(self.umu_id_field(cx)),
            S::DisableUmu => one(self.toggle_row(
                "disable-umu",
                "disableUMU",
                false,
                tr!("Disable umu"),
                Some(tr!("Runs Proton directly, without umu and its game fixes")),
                false,
                cx,
            )),
            S::Sync => one(field_help(
                self.sync_select(off, cx),
                vec![help(tr!("Auto lets the runner choose. NTSync needs kernel and runner support."))],
            )),
            S::Wow64 => one(self.toggle_row(
                "wow64",
                "enableWoW64",
                false,
                "WoW64",
                Some(tr!("32-bit games on 64-bit Wine; can break older games")),
                off,
                cx,
            )),
            S::Wayland => one(self.wayland_row(off, cx)),
            S::GpuDevice
            | S::GpuVendor
            | S::GpuVram
            | S::Vsync
            | S::Dlss
            | S::Fsr4
            | S::Xess
            | S::SmoothMotion
            | S::Reflex
            | S::AntiLag
            | S::ShaderCache
            | S::ThreadedGl => one(self.gpu_piece(setting, off, cx)),
            S::WineFsr => one(self.fsr_rows(cx)),
            S::Gamescope => one(self.gamescope_row(off, cx)),
            S::ReShade => Piece::Cards(self.reshade_section(cx).into_any_element()),
            S::FpsLimit => Piece::Rows(self.fps_rows(off, cx)),
            S::FrameGen => match self.frame_gen_piece(off, cx) {
                (r, Some(below)) => Piece::Noted(r, below),
                (r, None) => Piece::Rows(r),
            },
            S::FpsCounter => one(self.toggle_row(
                "show-fps",
                "showFps",
                false,
                tr!("FPS counter"),
                Some(tr!("A small counter for DirectX 9 to 11 games")),
                off,
                cx,
            )),
            S::MangoHud => one(self.mangohud_rows(off, cx)),
            S::Replay => Piece::Rows(self.replay_row(cx).map_or_else(rows, |r| rows().child(r))),
            S::GameMode => one(self.toggle_row(
                "gamemode",
                "useGameMode",
                false,
                "GameMode",
                Some(tr!("System tweaks while the game runs (needs GameMode)")),
                off,
                cx,
            )),
            S::KeepAwake => one(self.toggle_row(
                "keep-awake",
                heronite_launch::keep_awake::KEY,
                true,
                tr!("Keep the computer awake"),
                Some(tr!("A controller does not count as activity, so the computer could sleep mid-game")),
                off,
                cx,
            )),
            S::Sdl => one(self.sdl_row(off, cx)),
            S::AntiMicroX => self.antimicrox_rows(cx).into(),
            S::CloudSaves => Piece::Cards(self.saves_tab(cx).into_any_element()),
            S::Sandbox => Piece::Cards(self.sandbox_tab(cx).into_any_element()),
        }
    }
}

/// The desktop settings disclosure shared by "More options" and sandbox settings.
pub(super) fn more_options_card(id: &'static str, open: bool, summary: &str, count: Option<usize>) -> Stateful<Div> {
    card_box()
        .id(id)
        .mt(px(14.))
        .py(px(12.))
        .flex_row()
        .items_center()
        .gap(px(12.))
        .border_dashed()
        .border_color(theme::ink_a(0.16))
        .cursor_pointer()
        .hover(|s| s.bg(theme::ink_a(0.08)))
        .child(div().flex_none().size(px(28.)).rounded(px(8.)).bg(theme::accent_tint()).flex().items_center().justify_center().child(icon(
            Icon::Tune,
            px(15.),
            theme::accent(),
        )))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(1.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(14.))
                        .text_color(theme::text_primary())
                        .child(tr!("More options"))
                        .when_some(count, |d, count| {
                            d.child(div().text_size(px(13.)).text_color(theme::text_muted()).child(count.to_string()))
                        }),
                )
                .child(help(summary).line_clamp(2).text_ellipsis()),
        )
        .child(icon(if open { Icon::ExpandLess } else { Icon::ExpandMore }, px(18.), theme::text_muted()))
}
