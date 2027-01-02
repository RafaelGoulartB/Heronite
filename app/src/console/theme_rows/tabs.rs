//! Both controller views use the same collapsible tab editor.
use crate::console::list::{ListNav, Outcome, Row, Value};
use gpui_kit::SharedString;
use heronite_i18n::tr;

#[derive(Clone, Copy)]
pub enum TabMove {
    Up(usize),
    Remove(usize),
}

pub fn tab_move(outcome: &Outcome) -> Option<TabMove> {
    let Outcome::Activate(id) = outcome else { return None };
    move_for(id)
}

pub(super) fn move_for(id: &str) -> Option<TabMove> {
    let (n, what) = id.strip_prefix("tab.")?.split_once('.')?;
    let n = n.parse().ok()?;
    match what {
        "up" => Some(TabMove::Up(n)),
        "remove" => Some(TabMove::Remove(n)),
        _ => None,
    }
}

/// Follow this particular tab through a reorder or removal. Renames,
/// changes to the source and saving the theme preserve the index.
pub(super) fn shelf_target(current: Option<usize>, id: &str) -> Option<usize> {
    let at = current?;
    match move_for(id) {
        Some(TabMove::Up(n)) if at == n => at.checked_sub(1),
        Some(TabMove::Up(n)) if at + 1 == n => Some(n),
        Some(TabMove::Remove(n)) if at == n => None,
        Some(TabMove::Remove(n)) if at > n => Some(at - 1),
        _ if matches!(id, "theme.use" | "theme.revert" | "theme.reset") => None,
        _ => Some(at),
    }
}

/// After a tab moved or went away: its group keeps being open (or closed)
/// under its new place, and the focus follows the tab.
pub fn follow_tab(list: &mut ListNav, rows: &[Row], m: TabMove, before: usize, after: usize) {
    let key = |n: usize| SharedString::from(format!("tab.{n}"));
    let open = list.open_groups();
    let was = |n: usize| open.contains(&key(n));
    let mut now: std::collections::HashSet<SharedString> = open.iter().filter(|k| !k.starts_with("tab.")).cloned().collect();
    let focus = match m {
        TabMove::Up(n) if n > 0 && after == before => {
            for k in 0..before {
                let from = if k == n - 1 {
                    n
                } else if k == n {
                    n - 1
                } else {
                    k
                };
                if was(from) {
                    now.insert(key(k));
                }
            }
            if n - 1 > 0 {
                format!("tab.{}.up", n - 1)
            } else {
                format!("tab.{}", n - 1)
            }
        }
        TabMove::Remove(n) if after + 1 == before => {
            for k in 0..after {
                if was(if k < n { k } else { k + 1 }) {
                    now.insert(key(k));
                }
            }
            format!("tab.{}", n.min(after.saturating_sub(1)))
        }
        _ => {
            list.set_open_groups(open);
            return;
        }
    };
    list.set_open_groups(now);
    list.focus_id(rows, &focus);
}

/// Each tab's rows (`tab.<n>.*`, under their "Tab n" heading) as a group:
/// closed, it shows the name, layout, games and any custom order.
pub fn group_tabs(rows: Vec<Row>) -> Vec<Row> {
    let tab_of = |id: &str| id.strip_prefix("tab.").and_then(|r| r.split_once('.')).map(|(n, _)| n.to_string());
    let mut out: Vec<Row> = Vec::with_capacity(rows.len() + 4);
    let mut current: Option<String> = None;
    for r in rows {
        match tab_of(&r.id) {
            Some(n) => {
                if current.as_deref() != Some(n.as_str()) {
                    if out.last().is_some_and(|h| h.value == Value::Header) {
                        out.pop();
                    }
                    let parent = format!("tab.{n}");
                    let number = n.parse::<usize>().map_or(0, |i| i + 1);
                    // "Tab 1 · Installed": the name is in the label, not the summary.
                    let label = match &r.value {
                        Value::Text(name) if r.id.ends_with(".name") && !name.is_empty() => {
                            format!("{} \u{b7} {name}", tr!("Tab {n}", n = number))
                        }
                        _ => tr!("Tab {n}", n = number),
                    };
                    out.push(Row::group(parent, label));
                    current = Some(n.clone());
                }
                out.push(r.child_of(format!("tab.{n}")));
            }
            None => {
                current = None;
                out.push(r);
            }
        }
    }
    for i in 0..out.len() {
        if out[i].parent.is_none() && out[i].id.starts_with("tab.") && i + 1 < out.len() && out[i + 1].parent.as_ref() == Some(&out[i].id) {
            let kids: Vec<String> = out[i + 1..]
                .iter()
                .take_while(|k| k.parent.as_ref() == Some(&out[i].id))
                .filter_map(|k| match &k.value {
                    Value::Choice { index: 0, .. } if k.id.ends_with(".sort") => None,
                    Value::Choice { options, index } => options.get(*index).map(|o| o.to_string()),
                    _ => None,
                })
                .collect();
            out[i].summary = Some(kids.join(" \u{b7} ").into());
        }
    }
    out
}
