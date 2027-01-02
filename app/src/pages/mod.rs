//! Pages reachable from the ☰ menu in the header.

pub mod clients;
pub mod commands;
pub mod downloads;
pub mod emulators;
pub mod epic;
pub mod ext_page;
mod launcher_choice;
pub mod methods;
pub mod recomps;
pub mod settings;
pub mod shelf;
pub mod side_nav;
pub mod software;
pub mod stats;
pub mod steam;
pub mod store;
pub mod store_folder;
pub(crate) mod store_reading;
pub mod stores;
pub mod wine_manager;
pub mod xbox;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::{AppPaths, DataPaths};
use heronite_i18n::tr;

use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{close_button, help_text, page_heading};
use crate::ui::{glass, icon};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Page {
    Collection,
    Downloads,
    WineManager,
    Epic,
    Gog,
    Amazon,
    Itch,
    Steam,
    Xbox,
    BattleNet,
    Ea,
    Ubisoft,
    Rockstar,
    Emulators,
    Recomps,
    /// The software tools of the user, listed with the stores.
    Software,
    Statistics,
    Settings,
    Ext(ext_page::ExtPage),
}

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Page::Collection => tr!("Collection"),
            Page::Downloads => tr!("Downloads"),
            Page::WineManager => tr!("Wine Manager"),
            Page::Epic => tr!("Epic Games"),
            Page::Gog => "GOG",
            Page::Amazon => "Amazon Games",
            Page::Itch => "itch.io",
            Page::Steam => "Steam",
            Page::Xbox => "Xbox",
            Page::BattleNet => "Battle.net",
            Page::Ea => "EA app",
            Page::Ubisoft => "Ubisoft Connect",
            Page::Rockstar => "Rockstar Games",
            Page::Emulators => tr!("Emulators"),
            Page::Recomps => tr!("Recomps"),
            Page::Software => tr!("Software"),
            Page::Statistics => tr!("Statistics"),
            Page::Settings => tr!("Settings"),
            Page::Ext(p) => p.title(),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Page::Collection => Icon::GridView,
            Page::Downloads => Icon::Download,
            Page::WineManager => Icon::WineBar,
            Page::Epic => Icon::BrandEpicGames,
            Page::Gog => Icon::BrandGog,
            Page::Amazon => Icon::BrandAmazon,
            Page::Itch => Icon::BrandItch,
            Page::Steam => Icon::BrandSteam,
            Page::Xbox => Icon::ShoppingBag,
            Page::BattleNet => Icon::BrandBattleNet,
            Page::Ea => Icon::BrandEa,
            Page::Ubisoft => Icon::BrandUbisoft,
            Page::Rockstar => Icon::BrandRockstar,
            Page::Emulators => Icon::SportsEsports,
            Page::Recomps => Icon::DeveloperBoard,
            Page::Software => Icon::Build,
            Page::Statistics => Icon::BarChart,
            Page::Settings => Icon::Settings,
            Page::Ext(p) => p.icon(),
        }
    }

    /// Whether this system has what the page needs (`heronite_platform::features`).
    pub fn available(self) -> bool {
        use heronite_platform::{supported, Feature};
        match self {
            Page::Collection | Page::Software | Page::Statistics | Page::Settings | Page::Steam => true,
            Page::Downloads => heronite_platform::features::any_store(),
            Page::Epic => supported(Feature::EpicStore),
            Page::Gog => supported(Feature::GogStore),
            Page::Amazon => supported(Feature::AmazonStore),
            Page::Itch => supported(Feature::ItchStore),
            Page::Xbox => supported(Feature::XboxStore),
            Page::BattleNet | Page::Ea | Page::Ubisoft | Page::Rockstar => supported(Feature::StoreClients),
            Page::WineManager => supported(Feature::Wine),
            Page::Emulators | Page::Recomps => supported(Feature::Emulation),
            Page::Ext(p) => p.available(),
        }
    }

    /// The page of a store client run by Wine.
    pub fn of_client(client: heronite_data::clients::Client) -> Page {
        use heronite_data::clients::Client;
        match client {
            Client::BattleNet => Page::BattleNet,
            Client::Ea => Page::Ea,
            Client::Ubisoft => Page::Ubisoft,
            Client::Rockstar => Page::Rockstar,
        }
    }

    /// The page a route of Heronite names (a header tab's `route`).
    pub fn of_route(route: heronite_package::ui_parts::Route) -> Page {
        use heronite_package::ui_parts::Route;
        match route {
            Route::Collection => Page::Collection,
            Route::Downloads => Page::Downloads,
            Route::Stats => Page::Statistics,
            Route::Wine => Page::WineManager,
            Route::Emulators => Page::Emulators,
            Route::Recomps => Page::Recomps,
            Route::Software => Page::Software,
            Route::Epic => Page::Epic,
            Route::Gog => Page::Gog,
            Route::Amazon => Page::Amazon,
            Route::Itch => Page::Itch,
            Route::Steam => Page::Steam,
            Route::Xbox => Page::Xbox,
            Route::BattleNet => Page::BattleNet,
            Route::Ea => Page::Ea,
            Route::Ubisoft => Page::Ubisoft,
            Route::Rockstar => Page::Rockstar,
            Route::Settings => Page::Settings,
        }
    }

    /// The route of a page of Heronite ([`Self::of_route`] takes it back);
    /// none for an extension's page.
    pub fn as_route(self) -> Option<heronite_package::ui_parts::Route> {
        heronite_package::ui_parts::Route::parse(&self.route())
    }

    /// The page's route name, which [`Self::from_debug`] takes back: what
    /// `page.changed` and `app.info` tell an extension.
    pub fn route(self) -> String {
        let id = match self {
            Page::Collection => "collection",
            Page::Downloads => "downloads",
            Page::WineManager => "wine",
            Page::Epic => "epic",
            Page::Gog => "gog",
            Page::Amazon => "amazon",
            Page::Itch => "itch",
            Page::Steam => "steam",
            Page::Xbox => "xbox",
            Page::BattleNet => "battlenet",
            Page::Ea => "ea",
            Page::Ubisoft => "ubisoft",
            Page::Rockstar => "rockstar",
            Page::Emulators => "emulators",
            Page::Recomps => "recomps",
            Page::Software => "software",
            Page::Statistics => "stats",
            Page::Settings => "settings",
            Page::Ext(p) => {
                return p
                    .ids()
                    .map_or_else(|| heronite_ext::events::OTHER_EXTENSION_ROUTE.to_owned(), |(ext, page)| format!("ext:{ext}/{page}"))
            }
        };
        id.to_owned()
    }

    /// Parses a `HERONITE_DEBUG_PAGE` value, which is also a route
    /// `app.navigate` takes (the same names as a header tab's).
    pub fn from_debug(s: &str) -> Option<Page> {
        match s {
            "collection" => Some(Page::Collection),
            "downloads" => Some(Page::Downloads),
            "wine" => Some(Page::WineManager),
            "epic" => Some(Page::Epic),
            "gog" => Some(Page::Gog),
            "amazon" => Some(Page::Amazon),
            "itch" => Some(Page::Itch),
            "steam" => Some(Page::Steam),
            "xbox" => Some(Page::Xbox),
            "battlenet" => Some(Page::BattleNet),
            "ea" => Some(Page::Ea),
            "ubisoft" => Some(Page::Ubisoft),
            "rockstar" => Some(Page::Rockstar),
            "emulators" => Some(Page::Emulators),
            "recomps" => Some(Page::Recomps),
            "software" => Some(Page::Software),
            s if s == "stats" || s.starts_with("stats:") => Some(Page::Statistics),
            s if s == "settings" || s.starts_with("settings:") => Some(Page::Settings),
            // `ext:<extension id>/<page id>`: a page an extension contributes.
            s if s.starts_with("ext:") => ext_page::ExtPage::from_route(s).map(Page::Ext),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct PageCtx {
    pub data_paths: DataPaths,
    pub app: AppPaths,
}

#[derive(Clone, Debug)]
pub enum PageEvent {
    LibraryChanged,
    Toast(String, bool),
    Navigate(Page),
    ScanRoms(crate::dialogs::scan_roms::ScanInitial),
    ShowHidden(bool),
    HiddenPin(crate::dialogs::hidden_pin::PinMode),
    RestoreRemoved,
    CustomFields,
    OpenStores,
    ShowGame(String),
    OpenMoment(std::path::PathBuf),
    /// The Collection with only the games of a page's shelf.
    ShowGames(shelf::Of),
    Play(String),
    Uninstall(String),
    ResetPanelWidths,
    AppearanceChanged,
    /// The settings as just saved, with another look of the background.
    BackgroundChanged(Box<heronite_data::settings::EffectiveSettings>),
    ConsoleStartOptionsChanged,
    OpenConsoleExtensions,
    OpenExtensions,
    BrowseExtensions,
}

/// Round close button of a [`sheet`]: goes back to the Collection.
pub fn page_close<V: EventEmitter<PageEvent> + 'static>(cx: &mut Context<V>) -> Stateful<Div> {
    close_button("page-close").on_click(cx.listener(|_, _, _, cx| cx.emit(PageEvent::Navigate(Page::Collection))))
}

/// Horizontal room for a [`sheet`]'s content: the window minus the sheet's
/// inset (12px each side) and the body padding (32px each side).
pub fn content_width(window: &Window) -> f32 {
    f32::from(crate::ui::content_size(window).width) - 24. - 64.
}

/// Glass sheet floating over the (dimmed) Collection: title (Rubik 26, none
/// when empty) + lead on the left, `actions` on the right, then a scrolling body.
pub fn sheet(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    lead: Option<SharedString>,
    actions: Option<AnyElement>,
    max_w: f32,
    window: &Window,
    close: Stateful<Div>,
    column: impl IntoElement,
) -> Div {
    let id: ElementId = id.into();
    let title: SharedString = title.into();
    // Keep the actions clear of the close button once the column reaches it.
    let room = content_width(window);
    let clear_close = (room - max_w) / 2. < 40.;
    let header = div().flex_none().px(px(32.)).pt(px(24.)).pb(px(8.)).child(
        div()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(16.))
            .w_full()
            .max_w(px(max_w))
            .mx_auto()
            .when(clear_close, |d| d.pr(px(44.)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .min_w_0()
                    .when(!title.is_empty(), |d| d.child(page_heading(title)))
                    .children(lead.map(help_text)),
            )
            .child(div().flex().flex_none().items_center().gap(px(10.)).children(actions)),
    );
    let body = div()
        .id(id)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(32.))
        .pt(px(10.))
        .pb(px(28.))
        .child(div().flex().flex_col().w_full().max_w(px(max_w)).mx_auto().child(column));
    div().size_full().p(px(12.)).pt(px(2.)).child(
        glass::glass_panel(theme::R_SHEET)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .text_color(theme::text_primary())
            .font_family(theme::font_body())
            .child(header)
            .child(body)
            .child(close.absolute().top(px(20.)).right(px(20.))),
    )
}

/// Columns of equal width side by side, top-aligned, when `wide`; otherwise
/// the same blocks stacked in order.
pub fn columns(wide: bool, blocks: impl IntoIterator<Item = Div>) -> Div {
    let mut row = div().flex().w_full();
    row = if wide { row.items_start().gap(px(24.)) } else { row.flex_col() };
    for b in blocks {
        row = row.child(b.flex().flex_col().min_w_0().when(wide, |b| b.flex_basis(px(0.)).flex_grow(1.)));
    }
    row
}

/// One row of a list card: optional leading element (cover, icon), the
/// content (grows) and trailing controls.
pub fn list_item(leading: Option<AnyElement>, content: impl IntoElement, trailing: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(14.))
        .py(px(12.))
        .children(leading)
        .child(div().flex().flex_col().flex_1().min_w_0().gap(px(3.)).child(content))
        .child(div().flex().flex_none().items_center().gap(px(6.)).child(trailing))
}

/// Round 32px icon button for list rows (pause, remove, move up...).
pub fn icon_action(id: impl Into<ElementId>, ic: Icon, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(32.))
        .rounded_full()
        .bg(theme::ink_a(0.08))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(theme::ink_a(0.14))))
        .when(!enabled, |d| d.opacity(0.35))
        .child(icon(ic, px(16.), theme::text_primary()))
}

/// Small tinted status pill ("Ready", "Installed", "Native"): `color` text on
/// a 16% tint of the same colour.
pub fn status_pill(text: impl Into<SharedString>, color: Rgba) -> Div {
    let c: Hsla = color.into();
    div()
        .flex_none()
        .px(px(9.))
        .py(px(2.))
        .rounded_full()
        .bg(Hsla { a: 0.16, ..c })
        .text_size(px(12.))
        .text_color(theme::readable(color))
        .whitespace_nowrap()
        .child(text.into())
}

/// Neutral pill (platform names, launch kind).
pub fn tag_pill(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(9.))
        .py(px(2.))
        .rounded_full()
        .bg(theme::ink_a(0.08))
        .text_size(px(12.))
        .text_color(theme::text_muted())
        .whitespace_nowrap()
        .child(text.into())
}

/// Caption with an action on the right ("Completed" + "Clear list").
pub fn caption_with(text: impl Into<SharedString>, action: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .mt(px(14.))
        .mb(px(8.))
        .child(crate::ui::controls::caption(text).mt_0().mb_0())
        .child(action)
}

/// A caption with a button at its end: as tall as the button, and clear of
/// the card under it ([`caption_with`] is for a line of text).
pub fn caption_button(text: impl Into<SharedString>, button: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .mt(px(14.))
        .mb(px(10.))
        .child(crate::ui::controls::caption(text).mt_0().mb_0())
        .child(button)
}

/// Empty / info row inside a card.
pub fn empty_row(text: impl Into<SharedString>) -> Div {
    div().py(px(14.)).text_size(px(13.)).text_color(theme::text_dim()).child(text.into())
}

#[cfg(test)]
mod tests {
    use super::Page;

    #[test]
    fn every_route_opens_the_page_app_navigate_opens() {
        for &route in heronite_package::ui_parts::Route::ALL {
            assert_eq!(Page::from_debug(route.id()), Some(Page::of_route(route)), "{}", route.id());
        }
    }

    #[test]
    fn a_page_s_route_opens_the_same_page_again() {
        for &route in heronite_package::ui_parts::Route::ALL {
            let page = Page::of_route(route);
            assert_eq!(page.route(), route.id());
            assert_eq!(Page::from_debug(&page.route()), Some(page));
            assert_eq!(page.as_route(), Some(route));
        }
    }
}
