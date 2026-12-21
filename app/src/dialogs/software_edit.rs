use std::path::Path;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::software::{Launch, Tool};
use heronite_i18n::tr;

use super::{text_of, DialogEvent};
use crate::theme;
use crate::ui::controls::{button, help_text, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{choose_path, new_input, path_field, text_field};

/// Adds a program by hand, or edits a tool of the list. The page reads
/// [`Self::saved`] when it closes.
pub struct SoftwareEditDialog {
    tool: Option<Tool>,
    name: Entity<InputState>,
    program: Entity<InputState>,
    arguments: Entity<InputState>,
    folder: Entity<InputState>,
    error: Option<SharedString>,
    /// The name and start to save.
    pub saved: Option<(String, Launch)>,
}

impl EventEmitter<DialogEvent> for SoftwareEditDialog {}

/// `base` started with what the user typed: its menu entry stands for the
/// command it came with, so it stays only while that is unchanged.
fn typed_launch(base: Option<&Launch>, program: &str, arguments: &str, folder: &str) -> Launch {
    let typed = Launch {
        target: program.trim().trim_matches('"').trim().to_string(),
        arguments: arguments.trim().to_string(),
        working_dir: Some(folder.trim().trim_matches('"').to_string()).filter(|f| !f.is_empty()),
        ..Default::default()
    };
    match base {
        Some(b) if b.app_id.is_some() => b.clone(),
        Some(b) if b.target == typed.target && b.arguments == typed.arguments && b.working_dir == typed.working_dir => b.clone(),
        _ => typed,
    }
}

/// What is wrong with the start, for the user.
fn problem(launch: &Launch) -> Option<String> {
    let target = launch.target.as_str();
    if launch.app_id.is_some() || launch.entry.is_some() {
        return None;
    }
    if target.is_empty() {
        return Some(tr!("Choose the program to open").into());
    }
    if !cfg!(windows) && target.to_ascii_lowercase().ends_with(".exe") {
        return Some(tr!("Windows programs need Wine: add it with Add game instead").into());
    }
    // Inside Heronite's Flatpak the host's programs cannot be seen.
    let path = Path::new(target);
    if path.is_absolute() && !path.exists() && !heronite_platform::flatpak::active() {
        return Some(tr!("{path} was not found", path = target));
    }
    None
}

impl SoftwareEditDialog {
    pub fn new(tool: Option<Tool>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (name, launch) = tool.as_ref().map(|t| (t.name.clone(), t.launch.clone())).unwrap_or_default();
        let example = if cfg!(windows) { r"C:\Program Files\Tool\tool.exe" } else { "/usr/bin/tool" };
        Self {
            name: new_input(window, cx, &name, tr!("Name")),
            program: new_input(window, cx, &launch.target, example),
            arguments: new_input(window, cx, &launch.arguments, ""),
            folder: new_input(window, cx, launch.working_dir.as_deref().unwrap_or(""), tr!("The program's own folder")),
            tool,
            error: None,
            saved: None,
        }
    }

    fn of_the_store(&self) -> bool {
        self.tool.as_ref().is_some_and(|t| t.launch.app_id.is_some())
    }

    fn browse_program(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        choose_path(window, cx, false, tr!("Choose the program"), |this: &mut Self, path, window, cx| {
            if text_of(&this.name, cx).is_empty() {
                let stem = Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                this.name.update(cx, |s, cx| s.set_value(stem, window, cx));
            }
            this.program.update(cx, |s, cx| s.set_value(path, window, cx));
            this.error = None;
            cx.notify();
        });
    }

    fn browse_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        choose_path(window, cx, true, tr!("Choose the folder"), |this: &mut Self, path, window, cx| {
            this.folder.update(cx, |s, cx| s.set_value(path, window, cx));
            cx.notify();
        });
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = text_of(&self.name, cx);
        let base = self.tool.as_ref().map(|t| &t.launch);
        let launch = typed_launch(base, &text_of(&self.program, cx), &text_of(&self.arguments, cx), &text_of(&self.folder, cx));
        self.error = if name.is_empty() { Some(tr!("Give it a name").into()) } else { problem(&launch).map(Into::into) };
        if self.error.is_none() {
            self.saved = Some((name, launch));
            cx.emit(DialogEvent::ChangedAndClose);
        }
        cx.notify();
    }
}

impl Render for SoftwareEditDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap(px(14.)).child(text_field(tr!("Name"), &self.name));
        if self.of_the_store() {
            body = body.child(help_text(tr!("An app from the Microsoft Store: Windows knows how to open it, only its name can change.")));
        } else {
            let (has_program, has_folder) = (!text_of(&self.program, cx).is_empty(), !text_of(&self.folder, cx).is_empty());
            let program = path_field(
                "software-program",
                Some(tr!("Program")),
                &self.program,
                has_program,
                false,
                cx.listener(move |this, _, window, cx| match has_program {
                    true => this.program.update(cx, |s, cx| s.set_value("", window, cx)),
                    false => this.browse_program(window, cx),
                }),
            );
            let folder = path_field(
                "software-folder",
                Some(tr!("Start in (optional)")),
                &self.folder,
                has_folder,
                false,
                cx.listener(move |this, _, window, cx| match has_folder {
                    true => this.folder.update(cx, |s, cx| s.set_value("", window, cx)),
                    false => this.browse_folder(window, cx),
                }),
            );
            body = body.child(program).child(text_field(tr!("Arguments (optional)"), &self.arguments)).child(folder);
        }
        let body = body.children(self.error.clone().map(|e| div().text_size(px(12.5)).text_color(theme::danger_text()).child(e)));
        let title = if self.tool.is_some() { tr!("Edit software") } else { tr!("Add a program") };
        let save = if self.tool.is_some() { tr!("Save") } else { tr!("Add") };
        let footer = div()
            .flex()
            .gap(px(8.))
            .child(
                button("software-cancel", ButtonKind::Ghost, tr!("Cancel"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DialogEvent::Close))),
            )
            .child(button("software-save", ButtonKind::Primary, save).on_click(cx.listener(|this, _, _, cx| this.save(cx))));
        let entity = cx.entity().downgrade();
        dialog(
            DialogProps { id: "software-edit".into(), title: title.into(), width: 540., height: None },
            body.into_any_element(),
            Some(footer.into_any_element()),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{problem, typed_launch, Launch};

    #[test]
    fn the_menu_entry_stays_until_the_command_changes() {
        let base = Launch { target: "/usr/bin/obs".into(), entry: Some("/a/obs.desktop".into()), ..Default::default() };
        assert_eq!(typed_launch(Some(&base), " /usr/bin/obs ", "", ""), base);
        let edited = typed_launch(Some(&base), "/usr/bin/obs", "--startreplaybuffer", "");
        assert_eq!((edited.entry, edited.arguments.as_str()), (None, "--startreplaybuffer"));
        let store = Launch { app_id: Some("A_b!App".into()), ..Default::default() };
        assert_eq!(typed_launch(Some(&store), "", "", ""), store);
    }

    #[test]
    fn a_pasted_path_loses_its_quotes_and_a_missing_program_is_told() {
        let typed = typed_launch(None, "\"/no/such dir/tool\"", "", "");
        assert_eq!(typed.target, "/no/such dir/tool");
        assert!(problem(&Launch::default()).is_some());
        assert!(problem(&Launch { target: "obs".into(), ..Default::default() }).is_none(), "a command on PATH");
        let missing = if cfg!(windows) { r"C:\no\such\tool.exe" } else { "/no/such/tool" };
        assert!(problem(&Launch { target: missing.into(), ..Default::default() }).is_some());
    }
}
