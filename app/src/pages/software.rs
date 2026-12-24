//! The Software page, with the Stores: the tools the user added, whether the
//! Collection lists them too, and the programs of this computer to add.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::fuzzy::fold;
use heronite_data::software::Tool;
use heronite_i18n::tr;
use heronite_software::Program;

use super::commands::{close_dialog, CommandCtx, PageCommand, PaletteCommands};
use super::{empty_row, icon_action, list_item, stores, Page, PageCtx, PageEvent};
use crate::console::kit::{self, u};
use crate::console::list::{ListNav, Outcome, Row};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::dialogs::software_edit::SoftwareEditDialog;
use crate::dialogs::DialogEvent;
use crate::icons::Icon;
use crate::services::software::Software;
use crate::theme;
use crate::ui::controls::{button_sm, caption, card, card_box, icon_button_sm, toggle_row, ButtonKind};
use crate::ui::fields::{new_input, search_box};
use crate::ui::{icon, tooltip};

pub struct SoftwarePage {
    svc: Entity<Software>,
    search: Entity<InputState>,
    dialog: Option<AnyView>,
    dialog_sub: Option<Subscription>,
    /// The tool whose removal waits for a second press (console mode).
    removing: Option<String>,
    console_list: ListNav,
    _subs: Vec<Subscription>,
}

impl EventEmitter<PageEvent> for SoftwarePage {}

const KEYWORDS: &str = "software tools apps programs applications ferramentas programas aplicativos herramientas aplicaciones";

/// Least width of a program's tile.
const TILE_W: f32 = 228.;
const TILE_GAP: f32 = 10.;

/// The icon of the program `id`, or the page's own while it has none.
pub fn icon_of(svc: &Software, id: &str, size: Pixels) -> AnyElement {
    match svc.icon(id) {
        Some(picture) => img(ImageSource::Render(picture)).flex_none().size(size).object_fit(ObjectFit::Contain).into_any_element(),
        None => icon(Page::Software.icon(), size, theme::text_muted()).into_any_element(),
    }
}

/// A caption with a button at its end: as tall as the button, and clear of
/// the card under it (`pages::caption_with` is for a line of text).
fn heading(text: impl Into<SharedString>, button: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .mt(px(14.))
        .mb(px(10.))
        .child(caption(text).mt_0().mb_0())
        .child(button)
}

/// Whether every word of `query` (folded) is in the program's name or line.
fn matches(program: &Program, query: &str) -> bool {
    let text = format!("{} {}", fold(&program.name), fold(&program.detail));
    query.split_whitespace().all(|word| text.contains(word))
}

fn where_from(tool: &Tool) -> String {
    match &tool.launch.app_id {
        Some(_) => "Microsoft Store".to_string(),
        None => heronite_launch::software::describe(&heronite_data::software::Launch { entry: None, ..tool.launch.clone() }),
    }
}

impl SoftwarePage {
    pub fn new(_ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let svc = crate::services::software(cx);
        stores::watch(cx);
        svc.update(cx, |s, cx| s.scan(false, cx));
        let search = new_input(window, cx, "", tr!("Search the programs on this computer"));
        let subs = vec![cx.observe(&svc, |_, _, cx| cx.notify()), cx.observe(&search, |_, _, cx| cx.notify())];
        Self { svc, search, dialog: None, dialog_sub: None, removing: None, console_list: Default::default(), _subs: subs }
    }

    fn open_edit(&mut self, tool: Option<Tool>, window: &mut Window, cx: &mut Context<Self>) {
        let id = tool.as_ref().map(|t| t.id.clone());
        let view = cx.new(|cx| SoftwareEditDialog::new(tool, window, cx));
        self.dialog_sub = Some(cx.subscribe(&view, move |this, view, ev: &DialogEvent, cx| {
            if *ev == DialogEvent::Changed {
                return;
            }
            if let Some((name, launch)) = view.update(cx, |d, _| d.saved.take()) {
                this.svc.update(cx, |s, cx| match id.clone() {
                    Some(id) => s.edit(id, name, launch, cx),
                    None => s.add(name, launch, cx),
                });
            }
            this.dialog = None;
            this.dialog_sub = None;
            cx.notify();
        }));
        self.dialog = Some(view.into());
        cx.notify();
    }

    fn render_tool(&self, tool: &Tool, cx: &mut Context<Self>) -> AnyElement {
        let id = tool.id.clone();
        let named = |what: &str| SharedString::from(format!("software-{what}-{id}"));
        let content = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w_0()
            .child(div().text_size(px(14.)).text_color(theme::text_primary()).truncate().child(tool.name.clone()))
            .child(div().text_size(px(12.)).text_color(theme::text_dim()).truncate().child(where_from(tool)));
        let (open, edit, remove) = (tool.id.clone(), tool.clone(), tool.id.clone());
        let actions = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                button_sm(named("open"), ButtonKind::Glass, tr!("Open"))
                    .on_click(cx.listener(move |this, _, _, cx| this.svc.update(cx, |s, cx| s.open(&open, cx)))),
            )
            .child(
                icon_action(named("edit"), Icon::Edit, true)
                    .tooltip(tooltip(tr!("Edit")))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_edit(Some(edit.clone()), window, cx))),
            )
            .child(
                icon_action(named("remove"), Icon::DeleteOutline, true)
                    .tooltip(tooltip(tr!("Remove from Heronite. The program stays on your computer.")))
                    .on_click(cx.listener(move |this, _, _, cx| this.svc.update(cx, |s, cx| s.remove(remove.clone(), cx)))),
            );
        list_item(Some(icon_of(self.svc.read(cx), &tool.id, px(30.))), content, actions).into_any_element()
    }

    fn render_tools(&self, cx: &mut Context<Self>) -> Div {
        let tools = self.svc.read(cx).tools().to_vec();
        let add = icon_button_sm(
            "software-add",
            ButtonKind::Primary,
            Icon::Add,
            tr!("Add a program\u{2026}"),
            true,
            cx.listener(|this, _, window, cx| this.open_edit(None, window, cx)),
        );
        let rows: Vec<AnyElement> = if tools.is_empty() {
            let text = tr!("Nothing added yet. Click a program below, or add any other yourself.");
            vec![empty_row(text).into_any_element()]
        } else {
            let on = self.svc.read(cx).in_library();
            let text = tr!("Your software is listed and filtered like your games. When off, it opens from the menu (\u{2630}) only.");
            let in_library = toggle_row("software-in-library", tr!("Show in the library too"), Some(text), on)
                .on_click(cx.listener(move |this, _, _, cx| this.svc.update(cx, |s, cx| s.set_in_library(!on, cx))));
            tools.iter().map(|t| self.render_tool(t, cx)).chain([in_library.into_any_element()]).collect()
        };
        div().child(heading(format!("{} \u{b7} {}", tr!("Your software"), tools.len()), add)).child(card(rows))
    }

    /// A program of this computer: a click adds it.
    fn render_program(&self, program: &Program, cx: &mut Context<Self>) -> AnyElement {
        let svc = self.svc.read(cx);
        let added = svc.has(program);
        let trailing = if added { icon(Icon::Check, px(18.), theme::success()) } else { icon(Icon::Add, px(18.), theme::accent()) };
        let tile = div()
            .id(SharedString::from(format!("software-found-{}", program.id)))
            .flex()
            .items_center()
            .gap(px(12.))
            .min_w_0()
            .h(px(80.))
            .px(px(12.))
            .rounded(px(theme::r_card()))
            .border_1()
            .border_color(theme::card_border())
            .bg(theme::card_fill())
            .child(
                div()
                    .flex_none()
                    .flex()
                    .size(px(36.))
                    .rounded(px(10.))
                    .bg(theme::ink_a(0.05))
                    .items_center()
                    .justify_center()
                    .child(icon_of(svc, &program.id, px(22.))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(theme::W_BOLD)
                            .text_color(theme::text_primary())
                            .truncate()
                            .child(program.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(theme::text_muted())
                            .overflow_hidden()
                            .text_ellipsis()
                            .line_clamp(2)
                            .child(program.detail.clone()),
                    ),
            )
            .child(div().flex_none().child(trailing));
        let what = format!("{} · {}", program.name, program.detail);
        if added {
            return tile.tooltip(tooltip(format!("{what} · {}", tr!("Already added")))).into_any_element();
        }
        let (name, launch) = (program.name.clone(), program.launch.clone());
        tile.tooltip(tooltip(what))
            .cursor_pointer()
            .hover(|s| s.bg(theme::button_fill_hover()))
            .on_click(cx.listener(move |this, _, _, cx| {
                let (name, launch) = (name.clone(), launch.clone());
                this.svc.update(cx, |s, cx| s.add(name, launch, cx));
            }))
            .into_any_element()
    }

    fn render_found(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let svc = self.svc.read(cx);
        let (scanning, error) = (svc.scanning(), svc.error().map(str::to_owned));
        let found = svc.found().map(<[Program]>::to_vec);
        let query = fold(self.search.read(cx).value().trim());
        let refresh = icon_button_sm(
            "software-scan",
            ButtonKind::Glass,
            Icon::Refresh,
            if scanning { tr!("Looking\u{2026}") } else { tr!("Look again") },
            !scanning,
            cx.listener(|this, _, _, cx| this.svc.update(cx, |s, cx| s.scan(true, cx))),
        );
        let mut out =
            div().flex().flex_col().child(heading(tr!("On this computer"), refresh)).child(div().flex().child(search_box(&self.search)));
        let info = |text: String| card_box().child(empty_row(text));
        let Some(found) = found else {
            return out.child(info(error.unwrap_or_else(|| tr!("Looking for programs\u{2026}").into())));
        };
        let shown: Vec<&Program> = found.iter().filter(|p| matches(p, &query)).collect();
        if shown.is_empty() {
            let text = match query.is_empty() {
                true => tr!("No programs were found. Add one yourself above."),
                false => tr!("No program matches. Add it yourself above."),
            };
            return out.child(info(text.into()));
        }
        let columns = ((stores::content_width(window) + TILE_GAP) / (TILE_W + TILE_GAP)).max(1.) as u16;
        let (gaming, others): (Vec<&Program>, Vec<&Program>) = shown.into_iter().partition(|p| p.gaming);
        for (title, programs) in [(tr!("Popular with players"), gaming), (tr!("Other programs"), others)] {
            if programs.is_empty() {
                continue;
            }
            let tiles: Vec<AnyElement> = programs.iter().map(|p| self.render_program(p, cx)).collect();
            out = out
                .child(caption(format!("{title} \u{b7} {}", programs.len())))
                .child(div().grid().grid_cols(columns).gap(px(TILE_GAP)).children(tiles));
        }
        out
    }

    fn console_rows(&self, cx: &App) -> Vec<Row> {
        let svc = self.svc.read(cx);
        let mut rows = vec![Row::header(tr!("Your software"))];
        for tool in svc.tools() {
            let row = Row::action(format!("open:{}", tool.id), tool.name.clone()).picture(svc.icon(&tool.id)).verb(tr!("Open"));
            let asked = self.removing.as_ref() == Some(&tool.id);
            rows.push(row.desc(if asked { tr!("Press again to remove it from Heronite").to_string() } else { where_from(tool) }));
        }
        if svc.tools().is_empty() {
            rows.push(Row::info("none", tr!("Nothing added yet. Pick a program below."), ""));
        }
        rows.push(Row::header(tr!("Where it shows")));
        rows.push(
            Row::toggle("in-library", tr!("Show in the library too"), svc.in_library())
                .desc(tr!("Your software is listed and filtered like your games. When off, it opens from the menu (\u{2630}) only.")),
        );
        let scan = if svc.scanning() { tr!("Looking\u{2026}") } else { tr!("Look again") };
        let programs: Vec<&Program> = svc.found().unwrap_or_default().iter().filter(|p| !svc.has(p)).collect();
        let (gaming, others): (Vec<&Program>, Vec<&Program>) = programs.into_iter().partition(|p| p.gaming);
        for (title, programs) in [(tr!("Popular with players"), gaming), (tr!("Other programs"), others)] {
            if programs.is_empty() {
                continue;
            }
            rows.push(Row::header(title));
            rows.extend(programs.into_iter().map(|p| {
                Row::action(format!("add:{}", p.id), p.name.clone()).picture(svc.icon(&p.id)).desc(p.detail.clone()).verb(tr!("Add"))
            }));
        }
        rows.push(Row::header(tr!("On this computer")));
        rows.push(Row::action("scan", scan).icon(Icon::Refresh).enabled(!svc.scanning()));
        rows
    }

    fn activate(&mut self, id: &str, cx: &mut Context<Self>) {
        self.svc.update(cx, |s, cx| {
            if let Some(tool) = id.strip_prefix("open:") {
                s.open(tool, cx);
            } else if let Some(program) = id.strip_prefix("add:") {
                if let Some(p) = s.found().and_then(|f| f.iter().find(|p| p.id == program)).cloned() {
                    s.add(p.name, p.launch, cx);
                }
            } else if id == "scan" {
                s.scan(true, cx);
            }
        });
    }

    fn render_console(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.console_rows(cx);
        let list = self.console_list.render_cards("software-console", &rows, true);
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(u(76.))
                    .px(u(46.))
                    .gap(u(36.))
                    .child(kit::wordmark(&stores::title().to_uppercase()))
                    .child(stores::console_tabs(Page::Software))
                    .child(div().flex_1())
                    .child(kit::clock()),
            )
            .child(div().flex().flex_col().flex_1().min_h_0().px(u(46.)).pb(u(16.)).child(list))
            .into_any_element()
    }
}

impl Render for SoftwarePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(cx);
        }
        let body = div().flex().flex_col().gap(px(6.)).child(self.render_tools(cx)).child(self.render_found(window, cx));
        div()
            .size_full()
            .relative()
            .child(stores::sheet(
                "software-page",
                Page::Software,
                tr!("Recorders, mod managers, controller mappers: the programs you use beside your games, one click away in the menu (\u{2630})."),
                window,
                cx,
                body,
            ))
            .children(self.dialog.clone())
            .into_any_element()
    }
}

impl PadTarget for SoftwarePage {
    fn on_pad(&mut self, pad: Pad, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(next) = stores::switch(Page::Software, pad) {
            cx.emit(PageEvent::Navigate(next));
            return true;
        }
        let rows = self.console_rows(cx);
        let asked = self.removing.take();
        if pad == Pad::X {
            let tool = self.console_list.focused(&rows).and_then(|r| r.id.strip_prefix("open:")).map(str::to_owned);
            let used = tool.is_some();
            match tool {
                Some(id) if asked.as_ref() == Some(&id) => self.svc.update(cx, |s, cx| s.remove(id, cx)),
                other => self.removing = other,
            }
            cx.notify();
            return used;
        }
        let used = match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) => {
                self.activate(id.as_ref(), cx);
                true
            }
            Outcome::Changed(..) => {
                self.svc.update(cx, |s, cx| s.set_in_library(!s.in_library(), cx));
                true
            }
            Outcome::Ignored => false,
            _ => true,
        };
        cx.notify();
        used
    }

    fn hints(&self, cx: &App) -> Vec<Hint> {
        let rows = self.console_rows(cx);
        let mut out = self.console_list.hints(&rows);
        if self.console_list.focused(&rows).is_some_and(|r| r.id.starts_with("open:")) {
            out.push(hint(Btn::X, tr!("Remove")));
        }
        out
    }
}

impl PaletteCommands for SoftwarePage {
    fn palette_commands(_page: Option<&Self>, _ctx: &CommandCtx, cx: &App) -> Vec<PageCommand> {
        let mut out =
            vec![PageCommand::new("add", tr!("Add a program\u{2026}"), tr!("Open it from Heronite's menu, like your games"), Icon::Add)
                .keywords(KEYWORDS)];
        // Listed in the library, the palette finds them there.
        if let Some(svc) = crate::services::software_started(cx).filter(|s| !s.read(cx).in_library()) {
            out.extend(svc.read(cx).tools().iter().map(|t| {
                PageCommand::new(format!("open:{}", t.id), t.name.clone(), tr!("Open software"), Page::Software.icon())
                    .keywords(KEYWORDS)
                    .stay()
            }));
        }
        out
    }

    fn run_palette_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "add" => self.open_edit(None, window, cx),
            _ => self.activate(id, cx),
        }
    }

    fn page_modal(&self) -> bool {
        self.dialog.is_some()
    }

    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let closed = close_dialog(&mut self.dialog, &mut self.dialog_sub, window, cx);
        cx.notify();
        closed
    }
}

/// "Added: 3", for the list of stores and the ☰ menu.
pub fn count_line(count: usize) -> String {
    match count {
        0 => tr!("None added").to_string(),
        n => tr!("Added: {n}", n),
    }
}

#[cfg(test)]
mod tests {
    use super::{matches, Program};

    #[test]
    fn the_search_wants_every_word_in_the_name_or_its_line() {
        let obs = Program { name: "OBS Studio".into(), detail: "OBS Project".into(), ..Default::default() };
        for query in ["", "obs", "studio obs", "project"] {
            assert!(matches(&obs, query), "{query}");
        }
        assert!(!matches(&obs, "obs discord"));
    }
}
