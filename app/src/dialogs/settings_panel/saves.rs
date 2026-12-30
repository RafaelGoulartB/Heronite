use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_epic::saves;
use heronite_gog::saves::{self as gog_saves, SaveLocation};
use heronite_launch::cloud::Mode;
use serde_json::Value;

use super::layout::Setting;
use super::parts::{column, danger_text, heading, help, hint, rows};
use super::{Notice, SettingsPanel};
use crate::services::downloads::BusyKind;
use crate::theme;
use crate::ui::fields::field_label;
use heronite_i18n::{n_, tr};

pub const MODES: [(&str, Mode); 3] = [
    (n_!("Sync (download and upload)"), Mode::Both),
    (n_!("Force Download"), Mode::ForceDownload),
    (n_!("Force Upload"), Mode::ForceUpload),
];

impl SettingsPanel {
    /// Heroic guesses the saves folder when they are shown with none set.
    pub(super) fn maybe_detect_saves(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saves.detect_tried || !self.is_game() || !self.has(Setting::CloudSaves) || !self.shows_cloud_saves() {
            return;
        }
        self.saves.detect_tried = true;
        if self.is_gog() {
            self.load_gog_locations(false, cx);
            return;
        }
        if self.text("savesPath").is_empty() && self.facts().is_some_and(|f| f.cloud_saves) {
            self.detect_saves(window, cx);
        }
    }

    pub(super) fn detect_saves(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.facts().map(|f| f.app_name.clone()) else { return };
        if self.saves.detecting {
            return;
        }
        let original = self.text("savesPath");
        self.saves.detecting = true;
        let paths = self.paths.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx.background_spawn(async move { saves::detect_path(&paths, &app) }).await;
            this.update_in(cx, |this, window, cx| {
                this.saves.detecting = false;
                if this.text("savesPath") != original {
                    cx.notify();
                    return;
                }
                match res {
                    Ok(Some(path)) => {
                        this.set_input("savesPath", &path, window, cx);
                        this.set_all(vec![("savesPath", Value::String(path.clone())), (saves::DETECTED_PATH, Value::String(path))], cx);
                    }
                    Ok(None) => {}
                    Err(err) => {
                        this.notice = Some(Notice {
                            text: tr!("Could not detect the saves folder: {error}", error = format!("{err:#}")).into(),
                            error: true,
                        })
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn sync_saves(&mut self, cx: &mut Context<Self>) {
        self.saves_action(MODES[self.saves.mode].1, cx);
    }

    pub(super) fn restore_saves(&mut self, cx: &mut Context<Self>) {
        self.saves_action(Mode::Restore, cx);
    }

    fn saves_action(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let Some(facts) = self.facts() else { return };
        let path = (!self.is_gog()).then(|| self.text("savesPath"));
        let service = crate::services::downloads(cx);
        service.update(cx, |s, cx| s.sync_saves(&facts.runner, &facts.app_name, &facts.title, path, mode, cx));
    }

    fn sync_card(&self, has_path: bool, cx: &mut Context<Self>) -> Div {
        let activity = self.game_activity(cx);
        let idle = activity.is_none();
        let mode = self.saves.mode;
        let select = self.select_row(
            "saves-mode",
            Some(tr!("Sync now")),
            tr(MODES[mode].0).to_string(),
            MODES.iter().enumerate().map(|(i, (l, _))| (SharedString::from(tr(l)), i == mode)).collect(),
            !has_path || !idle,
            cx,
            |this, i, _, cx| {
                this.saves.mode = i;
                cx.notify();
            },
        );
        let sync = div().flex().items_end().gap(px(12.)).child(div().flex_1().min_w_0().child(select)).child(self.outline_button(
            "saves-sync",
            if activity == Some(BusyKind::SaveSync) { tr!("Syncing") } else { tr!("Sync") },
            has_path && idle,
            cx,
            |this, _, cx| this.sync_saves(cx),
        ));
        let restore = self.outline_button(
            "saves-restore",
            if activity == Some(BusyKind::SaveRestore) { tr!("Restoring\u{2026}") } else { tr!("Restore protected saves") },
            idle && (has_path || self.is_gog()),
            cx,
            |this, _, cx| this.restore_saves(cx),
        );
        rows()
            .field_help(
                sync,
                vec![help(tr!("Sync sends and gets what changed; Force download or upload replaces one side with the other."))],
            )
            .field_help(
                div().flex().child(restore),
                vec![help(tr!("Restoring affects only this PC. Heronite backs up your current saves first."))],
            )
            .card()
    }

    pub(super) fn saves_tab(&mut self, cx: &mut Context<Self>) -> Div {
        if self.is_gog() {
            return self.gog_saves_tab(cx);
        }
        if !self.facts().is_some_and(|f| f.cloud_saves) {
            return column().child(hint(tr!("This game has no cloud saves.")));
        }
        let has_path = !self.text("savesPath").is_empty();
        let mut col = column().child(hint(tr!("Heronite protects both copies before replacing saves and asks you to resolve conflicts.")));
        if self.saves.detecting {
            return col.child(help(tr!("Trying to detect the correct save folder\u{2026}")).px(px(6.)));
        }
        let retry = div()
            .id("saves-retry")
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(theme::accent())
            .child(if has_path {
                tr!("Please check twice if the path is correct (click to retry)")
            } else {
                tr!("Save folder not found, please select it manually (click to retry)")
            })
            .on_click(cx.listener(|this, _, window, cx| this.detect_saves(window, cx)));
        let mut notes = vec![div().child(retry), help(tr!("Found by itself in most games; change it above if it is wrong."))];
        if self.runs_in_wine() {
            notes.push(help(tr!("If you change the Wine or Proton prefix, clear this path and detect the save folder again.")));
        }
        let folder = rows()
            .field_help(self.path_row("savesPath", Some(tr!("Saves folder")), true, tr!("Choose the saves directory"), true, cx), notes);
        col = col.child(heading(tr!("Location"))).child(folder.card());

        col = col.child(heading(tr!("Sync"))).child(self.sync_card(has_path, cx));

        let mut auto = rows().child(self.toggle_row(
            "autosync",
            "autoSyncSaves",
            false,
            tr!("Sync automatically"),
            Some(tr!("Syncs when the game starts and after it exits.")),
            !has_path,
            cx,
        ));
        if has_path {
            auto = auto.child(self.toggle_row(
                "quick-saves",
                "enableQuickSavesMenu",
                false,
                tr!("Quick sync menu on the game page"),
                None,
                false,
                cx,
            ));
        }
        col.child(heading(tr!("Automatic"))).child(auto.card())
    }
}

impl SettingsPanel {
    fn runs_in_wine(&self) -> bool {
        self.facts().is_some_and(|f| f.run_kind == super::logic::RunKind::Wine)
    }
}

impl SettingsPanel {
    pub(super) fn is_gog(&self) -> bool {
        self.facts().is_some_and(|f| f.is_gog())
    }

    /// Reads the save folders in the background; `force` asks GOG again.
    pub(super) fn load_gog_locations(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(app) = self.facts().map(|f| f.app_name.clone()) else { return };
        if self.saves.gog.loading {
            return;
        }
        self.saves.gog.loading = true;
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    if force {
                        gog_saves::refresh_locations(&paths, &app)
                    } else {
                        gog_saves::locations(&paths, &app)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.saves.gog.loading = false;
                this.saves.gog.locations = Some(res.map_err(|e| format!("{e:#}")));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The folders once loaded; empty while loading, on errors and for games
    /// without cloud saves.
    pub(super) fn gog_locations(&self) -> &[SaveLocation] {
        match &self.saves.gog.locations {
            Some(Ok(list)) => list,
            _ => &[],
        }
    }

    /// Other operations also lock the game, but do not sync saves.
    pub(super) fn game_activity(&self, cx: &App) -> Option<BusyKind> {
        let app = &self.facts()?.app_name;
        crate::services::downloads_started(cx)?.read(cx).busy_of(app).map(|task| task.kind)
    }

    fn gog_location_row(location: &SaveLocation) -> Div {
        let name = if location.name == "__default" { tr!("Default folder").to_string() } else { location.name.clone() };
        div().flex().flex_col().py(px(12.)).child(field_label(name)).child(
            div()
                .font_family(theme::FONT_MONO)
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(theme::text_muted())
                .child(location.location.clone()),
        )
    }

    fn gog_saves_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let loading = self.saves.gog.loading;
        let mut places = rows();
        match &self.saves.gog.locations {
            None => places = places.child(div().py(px(12.)).child(help(tr!("Loading the save folders\u{2026}")))),
            Some(Err(err)) => {
                places = places.child(div().py(px(12.)).child(danger_text(&tr!("Could not load the save folders: {error}", error = err))))
            }
            Some(Ok(list)) if list.is_empty() => places = places.child(div().py(px(12.)).child(help(tr!("This game has no cloud saves.")))),
            Some(Ok(list)) => {
                for location in list {
                    places = places.child(Self::gog_location_row(location));
                }
            }
        }
        let refresh = self.outline_button(
            "gog-saves-refresh",
            if loading { tr!("Loading\u{2026}") } else { tr!("Refresh locations") },
            !loading,
            cx,
            |this, _, cx| this.load_gog_locations(true, cx),
        );
        places = places.field_help(
            div().flex().child(refresh),
            vec![help(if self.runs_in_wine() {
                tr!("Heronite uses GOG’s folder list with the current Wine or Proton prefix. Refresh to check for changes at GOG.")
            } else {
                tr!("GOG lists these folders. They are kept in the game's settings (gogSaves).")
            })],
        );

        let has_places = !self.gog_locations().is_empty();
        // Offline or unreadable: the launcher still tries around a launch.
        let no_cloud = matches!(&self.saves.gog.locations, Some(Ok(list)) if list.is_empty());
        let auto = rows().child(self.toggle_row(
            "autosync",
            "autoSyncSaves",
            false,
            tr!("Sync automatically"),
            Some(tr!("Syncs when the game starts and after it exits.")),
            no_cloud,
            cx,
        ));
        column()
            .child(hint(tr!("Heronite protects both copies before replacing saves and asks you to resolve conflicts.")))
            .child(heading(tr!("Location")))
            .child(places.card())
            .child(heading(tr!("Sync")))
            .child(self.sync_card(has_places, cx))
            .child(heading(tr!("Automatic")))
            .child(auto.card())
    }
}
