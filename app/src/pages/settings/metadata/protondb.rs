use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};

use super::super::SettingsPage;
use super::{download, hub};
use crate::icons::Icon;
use crate::ui::controls::{action_button, icon_action_button, ButtonKind};
use crate::ui::fields::meta_text;

pub(super) fn block(cx: &mut Context<SettingsPage>) -> Div {
    let entity = hub(cx);
    let progress = entity.read(cx).protondb_progress();
    let mut col = div().flex().flex_col().gap(px(10.));
    if progress.running {
        let fraction = if progress.total > 0 { Some((progress.done as f32 / progress.total as f32).clamp(0.0, 1.0)) } else { None };
        let text = if progress.total > 0 {
            tr!("Downloading ratings… {done} of {total}", done = progress.done, total = progress.total)
        } else {
            tr!("Checking your library…").to_string()
        };
        let cancel = action_button(
            "md-protondb-cancel",
            ButtonKind::Ghost,
            tr!("Cancel"),
            true,
            cx.listener(|_, _, _, cx| hub(cx).update(cx, |h, cx| h.cancel_protondb(cx))),
        );
        return col.child(download::bar(fraction)).child(div().flex().items_center().gap(px(12.)).child(meta_text(text)).child(cancel));
    }

    let stats = entity.read(cx).protondb_stats();
    let mut buttons = div().flex().flex_wrap().gap(px(8.)).child(icon_action_button(
        "md-protondb-refresh",
        ButtonKind::Glass,
        Icon::Refresh,
        tr!("Refresh now"),
        cx.listener(|_, _, _, cx| hub(cx).update(cx, |h, cx| h.refresh_protondb(true, cx))),
    ));
    if stats.checked > 0 {
        let text = if stats.checked > stats.rated {
            tr!("{rated} rated · {checked} checked", rated = stats.rated, checked = stats.checked)
        } else {
            trn!(stats.rated, "{n} game rated", "{n} games rated")
        };
        col = col.child(download::ready_line(text));
        buttons = buttons.child(action_button(
            "md-protondb-clear",
            ButtonKind::Ghost,
            tr!("Clear cache"),
            true,
            cx.listener(|_, _, _, cx| hub(cx).update(cx, |h, cx| h.clear_protondb_cache(cx))),
        ));
    }
    col = col.child(buttons);
    if progress.rate_limited {
        col = col.child(meta_text(tr!("ProtonDB was busy. Remaining games will be fetched later.")));
    } else if progress.unreachable {
        col = col.child(meta_text(tr!("Could not reach ProtonDB. Remaining games will be fetched later.")));
    }
    col
}
