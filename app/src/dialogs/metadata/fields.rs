use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::models::CollectionGameMetadata;
use heronite_data::rich_text;
use heronite_i18n::tr;

use super::found_as::busy_line;
use super::{field_label, format_value, is_picture, Busy, MetadataDialog, KEEP, ROM_TITLE};
use crate::icons::Icon;
use crate::pages::settings::metadata_labels as labels;
use crate::theme;
use crate::ui::controls::caption;
use crate::ui::icon;

const ROW_H: f32 = 50.;
const PREVIEW_H: f32 = 2. * 17.;

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(px(theme::r_card()))
        .bg(theme::card_fill())
        .border_1()
        .border_color(theme::card_border())
        .overflow_hidden()
}
const LABEL_W: f32 = 110.;
const SOURCE_W: f32 = 270.;
const LOCK_W: f32 = 28.;

/// Allow room for a two-line preview between the label, sources and actions.
pub(super) const TABLE_W: f32 = LABEL_W + SOURCE_W + 2. * LOCK_W + 3. * 12. + 2. * 14. + 140.;

pub(super) fn field_layout(label: Div, value: Div, source: Div, actions: Div, compact: bool) -> Div {
    let row = div().flex().flex_none().py(px(6.)).px(px(14.)).border_b_1().border_color(theme::row_separator());
    if compact {
        // A fixed-width source picker must not squeeze the preview to zero or hide the lock.
        return row
            .flex_col()
            .gap(px(4.))
            .child(div().flex().items_center().gap(px(8.)).child(label.flex_1().min_w_0()).child(actions))
            .child(value.min_w_0())
            .child(source.max_w_full());
    }
    row.items_center().gap(px(12.)).child(label.w(px(LABEL_W)).flex_none()).child(value.flex_1().min_w_0()).child(source).child(actions)
}

/// One value of a field and who has it: source ids, and [`KEEP`] when the
/// game has it now.
pub(super) struct Choice {
    pub(super) ids: Vec<String>,
    /// The id a click picks: the merge's pick when it is one of `ids`, else
    /// the first source, else [`KEEP`].
    pub(super) pick: String,
}

impl Choice {
    pub(super) fn keeps(&self) -> bool {
        self.ids.iter().any(|id| id == KEEP)
    }

    pub(super) fn sources(&self) -> impl Iterator<Item = &String> {
        self.ids.iter().filter(|id| *id != KEEP)
    }
}

// Keep the original markup for comparing choices. The two-line preview only needs the words.
fn preview_value(md: Option<&CollectionGameMetadata>, field: &str) -> String {
    match (field, md.and_then(CollectionGameMetadata::extension_html)) {
        ("description", Some(html)) => {
            rich_text::plain(&rich_text::html::parse_text(html)).split_whitespace().collect::<Vec<_>>().join(" ")
        }
        ("releaseDate", _) => heronite_data::text::format_timestamp(&format_value(md, field), heronite_data::text::DateLocale::current()),
        _ => format_value(md, field),
    }
}

impl MetadataDialog {
    /// The values `field` can take, in the order of the sources, what the
    /// game has last; sources with the same value are one choice.
    pub(super) fn choices(&self, field: &str) -> Vec<Choice> {
        let mut ids: Vec<String> = self
            .preview
            .as_ref()
            .map(|p| {
                if field == ROM_TITLE {
                    return p.rom_titles.keys().cloned().collect();
                }
                p.candidates.iter().filter(|c| !format_value(Some(&c.metadata), field).is_empty()).map(|c| c.source.clone()).collect()
            })
            .unwrap_or_default();
        // An unconfirmed series must be an explicit choice, even for a
        // game with no series yet (a single source otherwise has no picker).
        let unconfirmed = field == "series"
            && self.preview.as_ref().is_some_and(|p| p.candidates.iter().any(|c| c.series_needs_review && c.metadata.series.is_some()));
        if field == ROM_TITLE || unconfirmed || !format_value(self.current(), field).is_empty() {
            ids.push(KEEP.to_string());
        }
        let mut groups: Vec<((String, bool), Vec<String>)> = Vec::new();
        for id in ids {
            let md = self.metadata_of(&id);
            let value =
                (self.value_of(field, &id), field == "description" && md.and_then(CollectionGameMetadata::extension_html).is_some());
            match groups.iter_mut().find(|(v, _)| *v == value) {
                Some((_, members)) => members.push(id),
                None => groups.push((value, vec![id])),
            }
        }
        let default = self.default_pick(field);
        groups
            .into_iter()
            .map(|(_, ids)| {
                let pick = if ids.contains(&default) {
                    default.clone()
                } else {
                    ids.iter().find(|id| *id != KEEP).cloned().unwrap_or_else(|| KEEP.to_string())
                };
                Choice { ids, pick }
            })
            .collect()
    }

    fn names(&self, field: &str, choice: &Choice, sep: &str) -> String {
        choice
            .sources()
            .map(|id| {
                let name = self.source_name(id);
                if field == "series"
                    && self.preview.as_ref().is_some_and(|p| p.candidates.iter().any(|c| &c.source == id && c.series_needs_review))
                {
                    format!("{name} · {}", tr!("Review"))
                } else {
                    name
                }
            })
            .collect::<Vec<_>>()
            .join(sep)
    }

    fn segment(&self, field: &'static str, choice: &Choice, picked: bool, frozen: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let names = self.names(field, choice, " + ");
        let only_keep = names.is_empty();
        let source = choice.pick.clone();
        let (hover_field, hover_source) = (field, source.clone());
        let accent: Hsla = theme::accent().into();
        div()
            .id(SharedString::from(format!("md-seg-{field}-{source}")))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(26.))
            .px(px(10.))
            .rounded_full()
            .border_1()
            .text_size(px(12.5))
            .whitespace_nowrap()
            .border_color(if picked { Hsla { a: 0.55, ..accent } } else { theme::ink_a(0.0) })
            .when(picked, |d| d.bg(theme::accent_alpha(0.16)).text_color(theme::text_bright()))
            .when(!picked, |d| d.text_color(theme::ink_a(0.68)))
            .when(!frozen, |d| {
                d.cursor_pointer()
                    .when(!picked, |d| d.hover(|s| s.text_color(theme::text_bright()).bg(theme::ink_a(0.05))))
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        let me = (hover_field, hover_source.clone());
                        if *over {
                            this.hover = Some(me);
                        } else if this.hover.as_ref() == Some(&me) {
                            this.hover = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_pick(field, &source);
                        cx.notify();
                    }))
            })
            .child(if only_keep { tr!("Keep current").to_string() } else { names })
            .when(!only_keep && choice.keeps(), |d| {
                d.child(div().text_color(theme::text_dim()).child(format!("\u{b7} {}", tr!("current"))))
            })
    }

    fn source_picker(&self, field: &'static str, cx: &mut Context<Self>) -> Div {
        let choices = self.choices(field);
        let column = div().flex().items_center().w(px(SOURCE_W)).flex_none().min_w_0();
        if choices.len() > 1 {
            let picked = self.pick(field);
            let frozen = self.frozen(field);
            let mut track =
                div().flex().flex_wrap().items_center().gap(px(2.)).p(px(3.)).max_w_full().rounded(px(16.)).bg(theme::ink_a(0.06));
            for choice in &choices {
                let on = choice.ids.contains(&picked);
                track = track.child(self.segment(field, choice, on, frozen, cx));
            }
            return column.child(track.when(frozen, |d| d.opacity(0.4)));
        }
        let Some(choice) = choices.first() else { return column };
        let names = self.names(field, choice, ", ");
        let line = match (choice.sources().count(), choice.keeps()) {
            (0, true) => self.kept_from(field).unwrap_or_else(|| tr!("No source has it").to_string()),
            (0, _) => tr!("No source has it").to_string(),
            (1, false) => tr!("Only {source}", source = names),
            _ => names,
        };
        let mut row = div().flex().items_center().gap(px(5.)).min_w_0().text_size(px(12.)).text_color(theme::text_muted());
        for id in choice.sources() {
            row = row.child(labels::mark(id, &self.source_name(id), 16.));
        }
        row = row.child(div().min_w_0().truncate().child(line));
        if choice.keeps() && choice.sources().count() > 0 {
            row = row.child(div().flex_none().text_color(theme::text_dim()).child(format!("\u{b7} {}", tr!("same as now"))));
        }
        column.child(row)
    }

    /// The value shown in the middle: the segment under the pointer's,
    /// else the pick's.
    fn shown_value(&self, field: &'static str) -> AnyElement {
        let source = match &self.hover {
            Some((f, s)) if *f == field => s.clone(),
            _ => self.pick(field),
        };
        let value = if field == ROM_TITLE { self.value_of(field, &source) } else { preview_value(self.metadata_of(&source), field) };
        if value.is_empty() {
            return div().text_size(px(12.5)).text_color(theme::text_dim()).child(tr!("Empty")).into_any_element();
        }
        div()
            .text_size(px(13.))
            .line_height(px(17.))
            .max_h(px(PREVIEW_H))
            .overflow_hidden()
            .text_color(theme::text_primary())
            .child(value)
            .into_any_element()
    }

    /// "Empty": saves `field` empty (a second click takes it back). Blank
    /// where there is nothing to empty, so the column stays.
    pub(super) fn clear_button(&self, field: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let cleared = self.cleared(field);
        let button = div().id(SharedString::from(format!("md-clear-{field}"))).flex_none().size(px(LOCK_W));
        if !cleared && !self.can_clear(field) {
            return button;
        }
        button
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .when(cleared, |d| d.bg(theme::accent_alpha(0.16)))
            .hover(|s| s.bg(theme::ink_a(0.08)))
            .tooltip(crate::ui::tooltip(if cleared { tr!("Saved empty. Click to keep a value.") } else { tr!("Save this field empty") }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.busy.is_none() {
                    this.toggle_clear(field);
                    cx.notify();
                }
            }))
            .child(icon(Icon::Cancel, px(13.), if cleared { theme::accent().into() } else { theme::ink_a(0.3) }))
    }

    pub(super) fn lock_button(&self, field: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let locked = self.locked(field);
        let warn: Hsla = theme::warning().into();
        div()
            .id(SharedString::from(format!("md-lock-{field}")))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(LOCK_W))
            .rounded(px(8.))
            .cursor_pointer()
            .when(locked, |d| d.bg(Hsla { a: 0.18, ..warn }))
            .hover(|s| s.bg(theme::ink_a(0.08)))
            .tooltip(crate::ui::tooltip(if locked {
                tr!("Locked: later updates leave this field as it is. Click to unlock.")
            } else {
                tr!("Lock this field")
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.busy.is_none() {
                    this.toggle_lock(field);
                    cx.notify();
                }
            }))
            .child(icon(Icon::Lock, px(13.), if locked { theme::readable(warn) } else { theme::ink_a(0.3) }))
    }

    fn field_row(&self, field: &'static str, compact: bool, cx: &mut Context<Self>) -> Div {
        let label = div().truncate().text_size(px(12.5)).text_color(theme::text_muted()).child(field_label(field));
        // In a stack the picker sits below the preview. Keep it in place
        // when hovering a source changes a one-line value to two lines.
        let value = div().flex().items_center().when(compact, |d| d.h(px(PREVIEW_H))).child(self.shown_value(field));
        let source = self.source_picker(field, cx);
        let actions = div().flex().flex_none().child(self.clear_button(field, cx)).child(self.lock_button(field, cx));
        field_layout(label, value, source, actions, compact).min_h(px(ROW_H))
    }

    pub(super) fn render_fields(&mut self, compact: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let head = |text: &'static str| div().text_size(px(11.5)).text_color(theme::text_dim()).child(text);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(30.))
            .px(px(14.))
            .border_b_1()
            .border_color(theme::row_separator())
            .child(head(tr!("Field")).w(px(LABEL_W)).flex_none())
            .child(head(tr!("What will be saved")).flex_1())
            .child(head(tr!("Source")).w(px(SOURCE_W)).flex_none())
            .child(div().w(px(2. * LOCK_W)).flex_none());
        let fields = self.visible_fields();
        let mut list = div().id("md-fields").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.fields_scroll);
        if self.preview.is_none() {
            if self.busy == Some(Busy::Preview) {
                list = list.child(busy_line(tr!("The fields appear when the sources answered.")));
            }
        } else if fields.is_empty() {
            list = list.child(
                card()
                    .p(px(16.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(theme::text_muted())
                    .child(tr!("No source found this game, and it has no details yet. Search a source by another name, on the left.")),
            );
        } else {
            let pictures = Self::picture_fields(&fields);
            let first = pictures.is_empty();
            if !pictures.is_empty() {
                let mut rows = div().flex().flex_col().mb(px(-1.));
                for field in pictures {
                    rows = rows.child(self.picture_row(field, compact, window, cx));
                }
                list = list.child(caption(tr!("Pictures")).mt(px(0.))).child(card().child(rows));
            }
            let details: Vec<&'static str> = fields.into_iter().filter(|f| !is_picture(f)).collect();
            if !details.is_empty() {
                let mut rows = div().flex().flex_col().mb(px(-1.)).when(!compact, |d| d.child(header));
                for field in details {
                    rows = rows.child(self.field_row(field, compact, cx));
                }
                list = list.child(caption(tr!("Details")).when(first, |d| d.mt(px(0.)))).child(card().child(rows));
            }
        }
        div().flex().flex_col().flex_1().min_w_0().min_h_0().child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::{format_value, preview_value, CollectionGameMetadata};

    #[test]
    fn description_preview_hides_markup_without_changing_the_choice() {
        let html = "<div><h2>Story</h2><p>A <b>bold</b> idea &amp; more.</p></div>";
        let mut md = CollectionGameMetadata { description: Some(html.into()), description_is_html: true, ..Default::default() };
        assert_eq!(preview_value(Some(&md), "description"), "Story A bold idea & more.");
        assert_eq!(format_value(Some(&md), "description"), html);
        md.description_is_html = false;
        assert_eq!(preview_value(Some(&md), "description"), html);
    }
}
