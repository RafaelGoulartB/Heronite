//! Both theme editors edit one set of rows at a time. The command names
//! carry the tab too, so an outstanding text edit always has an explicit target.

use super::*;

pub struct ShelfEditor<'a> {
    pub controls: Vec<Row>,
    pub tab: Option<usize>,
    pub rows: Option<&'a [ShelfSpec]>,
}

pub(super) fn targets(t: &ConsoleTheme) -> impl Iterator<Item = usize> + '_ {
    t.tabs.iter().enumerate().filter(|(_, tab)| SHELF_LAYOUTS.contains(&tab.layout)).map(|(i, _)| i)
}

/// Shared shelves can already be visible on several tabs. Don't switch
/// away from the one the user opened the editor on if it still qualifies.
pub fn shelf_preview_tab(cx: &Ctx, current: Option<usize>) -> Option<usize> {
    let t = &cx.prefs.theme;
    selected(cx)
        .or_else(|| current.filter(|&i| t.tabs.get(i).is_some_and(|tab| SHELF_LAYOUTS.contains(&tab.layout) && tab.shelves.is_none())))
        .or_else(|| targets(t).find(|&i| t.tabs[i].shelves.is_none()))
}

// Keep the choice while a tab uses a layout without shelves. In the
// meantime the editor (including Undo and Redo) acts on the shared list.
fn active_target(theme: &ConsoleTheme, tab: Option<usize>) -> Option<usize> {
    tab.filter(|&i| theme.tabs.get(i).is_some_and(|t| SHELF_LAYOUTS.contains(&t.layout)))
}

/// Undoing an edit on another tab should leave the preview there.
pub(super) fn rows_changed(before: &ConsoleTheme, after: &ConsoleTheme, tab: Option<usize>) -> bool {
    match (active_target(before, tab), active_target(after, tab)) {
        (None, None) => before.shelves != after.shelves,
        (Some(a), Some(b)) => before.tabs[a].shelves != after.tabs[b].shelves,
        _ => true,
    }
}

fn selected(cx: &Ctx) -> Option<usize> {
    active_target(&cx.prefs.theme, cx.data.shelf_tab)
}

pub(super) fn editable_shelves<'a>(cx: &Ctx<'a>) -> Option<&'a [ShelfSpec]> {
    let t = &cx.prefs.theme;
    match selected(cx) {
        Some(i) => t.tabs[i].shelves.as_deref(),
        None => Some(&t.shelves),
    }
}

pub fn shelf_editor<'a>(cx: &Ctx<'a>) -> ShelfEditor<'a> {
    let t = &cx.prefs.theme;
    let tab = selected(cx);
    let rows = editable_shelves(cx);
    let mut controls = Vec::new();
    let mut labels = vec![SharedString::from(tr!("Shared shelves"))];
    let mut at = 0;
    for i in targets(t) {
        if tab == Some(i) {
            at = labels.len();
        }
        labels.push(format!("{} · {}", i + 1, tr(&t.tabs[i].name)).into());
    }
    if labels.len() > 1 {
        controls.push(Row::choice("shelf.target", tr!("Edit shelves for"), labels, at));
    }
    if let Some(i) = tab {
        controls.push(
            Row::toggle(format!("shelf.{i}.custom"), tr!("Custom shelves"), rows.is_some())
                .desc(tr!("Turn on to copy the shared shelves. Turn off to discard this tab’s changes.")),
        );
    }
    ShelfEditor { controls, tab, rows }
}

pub fn shelf_id(tab: Option<usize>, item: impl std::fmt::Display) -> String {
    match tab {
        None => format!("shelf.{item}"),
        Some(i) => format!("shelf.{i}.{item}"),
    }
}

pub(super) fn shelf_rows(cx: &Ctx) -> Vec<Row> {
    let ShelfEditor { mut controls, tab, rows } = shelf_editor(cx);
    if let Some(rows) = rows {
        controls.extend(
            rows.iter().enumerate().map(|(i, s)| {
                Row::toggle(shelf_id(tab, i), shelf_title(s, |k| cx.data.facts.status_name(k)), s.on).desc(kind_group(&s.kind))
            }),
        );
        controls.push(Row::action(shelf_id(tab, "add"), tr!("Add a shelf…")).icon(Icon::Add));
    }
    controls
}

pub(super) fn parse(id: &str) -> Option<(Option<usize>, &str)> {
    let suffix = id.strip_prefix("shelf.")?;
    match suffix.split_once('.') {
        Some((tab, item)) => Some((Some(tab.parse().ok()?), item)),
        None => Some((None, suffix)),
    }
}

pub(super) fn apply(t: &mut ConsoleTheme, tab: Option<usize>, item: &str, arg: &Arg) {
    let shelves = if let Some(i) = tab {
        let Some(tab) = t.tabs.get_mut(i) else { return };
        if let ("custom", Arg::Value(Value::Toggle(on))) = (item, arg) {
            if *on && tab.shelves.is_none() {
                tab.shelves = Some(t.shelves.clone());
            } else if !on {
                tab.shelves = None;
            }
            return;
        }
        let Some(rows) = &mut tab.shelves else { return };
        rows
    } else {
        &mut t.shelves
    };
    if let ("add", Arg::Pick(kind)) = (item, arg) {
        if !shelves.iter().any(|s| s.kind == *kind) {
            shelves.push(ShelfSpec::new(kind, true));
        }
        return;
    }
    let Ok(i) = item.parse::<usize>() else { return };
    let Some(s) = shelves.get_mut(i) else { return };
    match arg {
        Arg::Value(Value::Toggle(on)) => s.on = *on,
        Arg::Text(title) => s.title = title.trim().chars().take(32).collect(),
        Arg::Move(dir) => {
            shift(shelves, i, *dir);
        }
        Arg::Remove => {
            shelves.remove(i);
        }
        _ => {}
    }
}
