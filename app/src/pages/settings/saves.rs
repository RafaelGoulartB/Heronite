use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::models::SavesMode;
use heronite_data::settings::EffectiveSettings;
use heronite_emulation::saves::roots;
use heronite_emulation::settings_ext::{set_saves_settings, SavesSettingsPatch};
use heronite_i18n::{n_, tr};

use super::backup::format_time;
use super::SettingsPage;
use crate::pages::PageCtx;
use crate::theme;
use crate::ui::controls::{caption, card, card_box, help_text, segmented, toggle_row};
use crate::ui::fields::{choose_path, meta_text, new_input, on_commit, path_field, select_field};

const INTERVALS: [(Option<u32>, &str); 5] = [
    (None, n_!("Off")),
    (Some(15), n_!("Every 15 minutes")),
    (Some(30), n_!("Every 30 minutes")),
    (Some(60), n_!("Every hour")),
    (Some(120), n_!("Every 2 hours")),
];

/// The label of an interval, also of one typed into `settings.json`.
fn interval_label(minutes: Option<u32>) -> String {
    match INTERVALS.iter().find(|(m, _)| *m == minutes) {
        Some((_, l)) => tr(l).to_string(),
        // At least 5 (`SAVES_INTERVAL_RANGE`): never singular.
        None => tr!("Every {n} minutes", n = minutes.unwrap_or_default()),
    }
}

pub struct State {
    folder: Entity<InputState>,
    interval_open: bool,
}

impl State {
    pub fn new(ctx: &PageCtx, s: &EffectiveSettings, window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let home = crate::env::home().unwrap_or_default();
        let default = roots::backup_root(&ctx.data_paths, &s.saves, &home).display().to_string();
        let folder = new_input(window, cx, &s.saves.backup_path, &default);
        on_commit(&folder, window, cx, |d: &mut SettingsPage, v, _, cx| {
            if v != d.settings.saves.backup_path {
                save(d, SavesSettingsPatch { backup_path: Some(v), ..Default::default() }, cx);
            }
        });
        Self { folder, interval_open: crate::env::flag("HERONITE_DEBUG_SAVES_INTERVAL_OPEN") }
    }
}

/// Sets where new save backups go (also from the restore card).
pub(super) fn set_backup_folder(d: &mut SettingsPage, path: String, window: &mut Window, cx: &mut Context<SettingsPage>) {
    d.saves.folder.update(cx, |s, cx| s.set_value(path.clone(), window, cx));
    save(d, SavesSettingsPatch { backup_path: Some(path), ..Default::default() }, cx);
}

pub(super) fn save(d: &mut SettingsPage, patch: SavesSettingsPatch, cx: &mut Context<SettingsPage>) {
    let res = set_saves_settings(&d.ctx.data_paths, &patch);
    d.saved(res, cx);
}

pub fn render(d: &mut SettingsPage, _window: &mut Window, cx: &mut Context<SettingsPage>) -> AnyElement {
    let l = d.settings.saves.clone();
    let mode = l.mode();
    let entity = cx.entity().downgrade();
    let modes = segmented(
        "saves-mode",
        &[(SavesMode::Auto, tr!("Automatic")), (SavesMode::Manual, tr!("Manual")), (SavesMode::Off, tr!("Off"))],
        mode,
        true,
        move |m, _, cx| {
            entity.update(cx, |d, cx| save(d, SavesSettingsPatch { mode: Some(m.as_str().into()), ..Default::default() }, cx)).ok();
        },
    );

    let has_dir = !l.backup_path.is_empty();
    let folder = path_field(
        "saves-folder-pick",
        Some(tr!("Backup folder")),
        &d.saves.folder,
        has_dir,
        false,
        cx.listener(move |d, _, window, cx| {
            if has_dir {
                set_backup_folder(d, String::new(), window, cx);
            } else {
                choose_path(window, cx, true, tr!("Save backup folder"), |d: &mut SettingsPage, p, window, cx| {
                    set_backup_folder(d, p, window, cx);
                });
            }
        }),
    );
    let notify = toggle_row(
        "saves-notify-failures",
        tr!("Only notify when a backup fails"),
        Some(tr!("Hide notifications when an automatic save backup succeeds.")),
        l.notify_only_on_failure,
    )
    .on_click(cx.listener(|d, _, _, cx| {
        let on = !d.settings.saves.notify_only_on_failure;
        save(d, SavesSettingsPatch { notify_only_on_failure: Some(on), ..Default::default() }, cx);
    }));

    let realtime = toggle_row(
        "saves-realtime-learning",
        tr!("Learn save locations while the game runs"),
        Some(tr!("Watch the game's folders for changes (inotify) in addition to comparing them before and after play.")),
        l.realtime_learning,
    )
    .on_click(cx.listener(|d, _, _, cx| {
        let on = !d.settings.saves.realtime_learning;
        save(d, SavesSettingsPatch { realtime_learning: Some(on), ..Default::default() }, cx);
    }));

    let any_auto = l.any_auto_backup();
    let interval = card_box()
        .py(px(12.))
        .gap(px(8.))
        .child(select_field(
            "saves-interval",
            Some(tr!("Also back up while playing")),
            interval_label(l.interval_minutes),
            !any_auto,
            d.saves.interval_open && any_auto,
            INTERVALS.iter().map(|(m, lbl)| (tr(lbl).into(), *m == l.interval_minutes)).collect(),
            cx,
            |d: &mut SettingsPage, _, cx| {
                d.saves.interval_open = !d.saves.interval_open;
                cx.notify();
            },
            |d: &mut SettingsPage, i, _, cx| {
                d.saves.interval_open = false;
                save(d, SavesSettingsPatch { interval_minutes: Some(INTERVALS[i].0), ..Default::default() }, cx);
            },
        ))
        .child(help_text(tr(INTERVAL_HELP)));

    let mut last = match &l.last_backup_at {
        Some(at) => tr!("Last save backup: {when}", when = format_time(at)),
        None => tr!("Last save backup: Never").to_string(),
    };
    if let Some(g) = &l.last_backup_game {
        last.push_str(&format!(" · {g}"));
    }
    if let Some(p) = &l.last_backup_path {
        last.push_str(&format!(" · {p}"));
    }

    div()
        .flex()
        .flex_col()
        .child(caption(tr!("Save backups")))
        .child(
            div().px(px(6.)).pb(px(8.)).child(meta_text(tr!(
                "Automatic backs up saves after a game closes, Manual only when you ask, and Off stops new backups."
            ))),
        )
        .child(card_box().py(px(12.)).gap(px(8.)).child(modes))
        .child(div().mt(px(10.)).child(card([notify.into_any_element(), folder.into_any_element(), realtime.into_any_element()])))
        .child(div().mt(px(10.)).child(interval))
        .child(div().mt(px(12.)).mx(px(6.)).child(meta_text(last)))
        .children(l.last_error.clone().map(|e| {
            div()
                .mt(px(8.))
                .mx(px(6.))
                .text_color(theme::danger_text())
                .text_size(px(13.))
                .child(tr!("Save backup failed: {error}", error = e))
        }))
        .into_any_element()
}

const INTERVAL_HELP: &str = n_!("Starts with the next game you launch. A game saving during the copy can leave a mixed backup, so the backup after the game closes is the one to trust. Nothing is restored on its own.");

/// Console mode rows of Saves: the engine's settings, then restoring.
pub(super) fn console_rows(d: &SettingsPage, _cx: &App) -> Vec<crate::console::list::Row> {
    use crate::console::list::Row;
    use crate::icons::Icon;
    let l = &d.settings.saves;
    let modes = [SavesMode::Auto, SavesMode::Manual, SavesMode::Off];
    let mode_index = modes.iter().position(|m| *m == l.mode()).unwrap_or(0);
    let folder = if l.backup_path.trim().is_empty() {
        let home = crate::env::home().unwrap_or_default();
        roots::backup_root(&d.ctx.data_paths, l, &home).display().to_string()
    } else {
        l.backup_path.clone()
    };
    let mut rows = vec![
        Row::header(tr!("Save backups")),
        Row::choice("sv-mode", tr!("Back up saves"), vec![tr!("Automatic").into(), tr!("Manual").into(), tr!("Off").into()], mode_index),
        Row::toggle("sv-notify-failures", tr!("Only notify when a backup fails"), l.notify_only_on_failure)
            .desc(tr!("Hide notifications when an automatic save backup succeeds.")),
        Row::toggle("sv-realtime-learning", tr!("Learn save locations while the game runs"), l.realtime_learning)
            .desc(tr!("Watch the game's folders for changes (inotify) in addition to comparing them before and after play.")),
        Row::choice(
            "sv-interval",
            tr!("Also back up while playing"),
            INTERVALS.iter().map(|(_, x)| SharedString::from(tr(x))).collect(),
            INTERVALS.iter().position(|(m, _)| *m == l.interval_minutes).unwrap_or(0),
        )
        .enabled(l.any_auto_backup())
        .desc(tr(INTERVAL_HELP)),
        Row::text("sv-folder", tr!("Backup folder"), folder).icon(Icon::FolderOpen),
    ];
    if let Some(e) = &l.last_error {
        rows.push(Row::info("sv-error", e.clone(), "").danger());
    }
    rows.extend(super::saves_restore::console_rows(d));
    rows
}

pub(super) fn console_apply(
    d: &mut SettingsPage,
    outcome: crate::console::list::Outcome,
    window: &mut Window,
    cx: &mut Context<SettingsPage>,
) {
    use crate::console::browser::PickKind;
    use crate::console::list::{Outcome, Value};
    let modes = [SavesMode::Auto, SavesMode::Manual, SavesMode::Off];
    match &outcome {
        Outcome::Changed(id, Value::Toggle(on)) if id.as_ref() == "sv-notify-failures" => {
            save(d, SavesSettingsPatch { notify_only_on_failure: Some(*on), ..Default::default() }, cx);
        }
        Outcome::Changed(id, Value::Toggle(on)) if id.as_ref() == "sv-realtime-learning" => {
            save(d, SavesSettingsPatch { realtime_learning: Some(*on), ..Default::default() }, cx);
        }
        Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == "sv-mode" => {
            if let Some(m) = modes.get(*index) {
                save(d, SavesSettingsPatch { mode: Some(m.as_str().into()), ..Default::default() }, cx);
            }
        }
        Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == "sv-interval" => {
            if let Some((m, _)) = INTERVALS.get(*index) {
                save(d, SavesSettingsPatch { interval_minutes: Some(*m), ..Default::default() }, cx);
            }
        }
        Outcome::Activate(id) if id.as_ref() == "sv-folder" => {
            let home = crate::env::home().unwrap_or_default();
            let start = Some(roots::backup_root(&d.ctx.data_paths, &d.settings.saves, &home));
            d.console_browse(tr!("Save backup folder"), PickKind::Folder, start, window, cx, |d, path, window, cx| {
                set_backup_folder(d, path, window, cx)
            });
        }
        _ => {
            super::saves_restore::console_apply(d, &outcome, window, cx);
        }
    }
    cx.notify();
}
