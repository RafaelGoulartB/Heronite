//! Browse the year's achievement captures independently of the current
//! screenshots folder. Only the selected picture or poster needs decoding.

use std::path::PathBuf;

use chrono::{DateTime, Local, NaiveDateTime};
use heronite_data::journal::{self, Entry};

use super::*;

#[derive(Clone)]
pub(super) struct Moment {
    at: NaiveDateTime,
    game: String,
    names: String,
    pub(super) path: PathBuf,
    replay: bool,
}

pub(super) fn load(lib: &Library, year: i32) -> Vec<Moment> {
    for_year(journal::achievement_moments(&lib.paths), year, |key| lib.get(key).filter(|g| !g.hidden).map(|g| g.title.clone()))
}

fn for_year(entries: impl Iterator<Item = (String, Entry)>, year: i32, title: impl Fn(&str) -> Option<String>) -> Vec<Moment> {
    let mut moments: Vec<_> = entries
        .filter_map(|(key, entry)| {
            let at = DateTime::parse_from_rfc3339(&entry.at).ok()?.with_timezone(&Local).naive_local();
            if at.year() != year {
                return None;
            }
            Some(Moment {
                at,
                game: title(&key)?,
                names: entry.achievement_names(),
                path: entry.moment_media()?,
                replay: entry.clip.is_some(),
            })
        })
        .collect();
    moments.sort_by_key(|m| std::cmp::Reverse(m.at));
    moments
}

impl StatsPage {
    pub(super) fn step_moment(&mut self, next: bool, cx: &mut Context<Self>) -> bool {
        let Some(r) = self.review.as_mut().filter(|r| r.slide == WRAP && r.moments.len() > 1) else { return false };
        let n = r.moments.len();
        r.selected_moment = (r.selected_moment + if next { 1 } else { n - 1 }) % n;
        cx.notify();
        true
    }

    pub(super) fn slide_moments(&mut self, z: Z, epoch: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let r = self.review.as_ref().expect("review open");
        let (i, n) = (r.selected_moment, r.moments.len());
        let m = r.moments[i].clone();
        let (w, h) = (864., 486.);
        let (ic, label, action) =
            if m.replay { (Icon::PlayArrow, tr!("Replay"), tr!("Watch")) } else { (Icon::PhotoCamera, tr!("Screenshot"), tr!("View")) };
        let src = if m.replay {
            self.shot(&m.path, w * z.0, h * z.0, window, cx)
        } else {
            self.covers.get_file(&m.path, w * z.0, h * z.0, window.scale_factor())
        };
        let badge = chip(z)
            .absolute()
            .left(z.p(18.))
            .top(z.p(18.))
            .text_color(theme::white_a(1.))
            .child(icon(ic, z.p(19.), theme::white_a(1.)))
            .child(label);
        let missing_preview = src.is_none();
        let poster = cover_img(src, w, h, 22., z)
            .relative()
            .when(missing_preview, |d| d.flex().items_center().justify_center().child(icon(ic, z.p(96.), theme::ink_a(0.24))))
            .child(badge);
        let at = format!("{} · {}", short_date(m.at.date()), m.at.format(heronite_i18n::time_pattern()));
        let open = div()
            .flex()
            .items_center()
            .gap(z.p(10.))
            .text_color(theme::accent())
            .text_size(z.p(24.))
            .font_weight(theme::W_BOLD)
            .child(icon(ic, z.p(28.), theme::accent()))
            .child(action);
        let info = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_center()
            .gap(z.p(18.))
            .child(div().text_color(theme::text_muted()).text_size(z.p(24.)).child(at))
            .child(heading(m.names, 45., z).line_clamp(5).text_ellipsis())
            .child(div().font_weight(theme::W_BOLD).text_size(z.p(27.)).line_clamp(2).text_ellipsis().child(m.game))
            .child(open.mt(z.p(18.)));
        let card = div()
            .id("year-moment")
            .flex()
            .items_center()
            .gap(z.p(38.))
            .p(z.p(22.))
            .rounded(z.p(36.))
            .bg(theme::ink_a(0.05))
            .border_1()
            .border_color(theme::ink_a(0.1))
            .cursor_pointer()
            .hover(|s| s.bg(theme::ink_a(0.09)))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(PageEvent::OpenMoment(m.path.clone()))))
            .child(poster)
            .child(info);
        let arrow = |next, ic, cx: &mut Context<Self>| {
            div()
                .id(if next { "moment-next" } else { "moment-prev" })
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .size(z.p(56.))
                .bg(theme::ink_a(0.08))
                .cursor_pointer()
                .hover(|s| s.bg(theme::accent_tint()))
                .child(icon(ic, z.p(30.), theme::text_primary()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.step_moment(next, cx);
                }))
        };
        let header = div()
            .flex()
            .items_center()
            .gap(z.p(16.))
            .child(icon(Icon::Trophy, z.p(52.), theme::readable(theme::achievement_gold())))
            .child(heading(tr!("Achievement moments"), 58., z).flex_1().min_w_0().truncate())
            .when(n > 1, |d| {
                d.child(arrow(false, Icon::ArrowUpward, cx))
                    .child(div().text_size(z.p(26.)).child(format!("{} / {n}", i + 1)))
                    .child(arrow(true, Icon::ArrowDownward, cx))
            });
        Self::col(z, 112., 210., None)
            .gap(z.p(36.))
            .child(rise(("moment-heading", epoch), header, 0, z))
            .child(rise(("moment-card", epoch), div().child(card), 130, z))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::{Local, TimeZone, Utc};
    use heronite_data::journal::{self, AchievementLink, Entry, SOURCE_ACHIEVEMENT, SOURCE_APP};
    use heronite_data::DataPaths;

    use super::for_year;

    #[test]
    fn the_review_uses_local_unlock_dates_and_only_files_of_visible_games() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let save = |key: &str, year, name: &str, replay: bool| {
            let at = Local.with_ymd_and_hms(year, 1, 1, 0, 0, 1).single().unwrap().with_timezone(&Utc);
            let file = dir.path().join(format!("{name}.{}", if replay { "mp4" } else { "png" }));
            fs::write(&file, b"media").unwrap();
            let mut entry = Entry::new(Some(at), "", None, SOURCE_ACHIEVEMENT);
            let path = Some(file.to_string_lossy().into_owned());
            if replay {
                entry.clip = path;
            } else {
                entry.shot = path;
            }
            entry.achievements.push(AchievementLink { source: "epic".into(), id: name.into(), name: name.into(), unlocked_at: at });
            journal::add_moment(&paths, key, &entry).unwrap();
            file
        };
        let clip = save("a", 2026, "Take flight", true);
        let shot = save("b", 2026, "Sky", false);
        save("a", 2025, "Last year", false);
        save("removed", 2026, "Not in the library", false);
        journal::add(&paths, "a", &Entry::new(None, "Manual", None, SOURCE_APP)).unwrap();
        let read = || {
            for_year(journal::achievement_moments(&paths), 2026, |k| match k {
                "a" => Some("Wings".into()),
                "b" => Some("Clouds".into()),
                _ => None,
            })
        };
        let moments = read();
        assert_eq!(moments.len(), 2);
        assert!(moments.iter().any(|m| m.replay && m.game == "Wings" && m.names == "Take flight" && m.path == clip));
        assert!(moments.iter().any(|m| !m.replay && m.path == shot && m.game == "Clouds"));
        fs::remove_file(clip).unwrap();
        fs::remove_file(shot).unwrap();
        assert!(read().is_empty());
    }
}
