use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_launch::sandbox::filesystem::{Access, FilesystemPolicy, Resource, KEY as FILESYSTEM};
use heronite_launch::sandbox::{self, Exception, Owner, Sandbox};
use heronite_launch::settings::GameSettings;
use serde_json::Value;

use super::desktop::more_options_card;
use super::logic::RunKind;
use super::parts::{column, help, hint, rows};
use super::SettingsPanel;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::toggle;
use crate::ui::icon;

/// What an exception is for and what it costs.
pub(super) fn exception_text(e: Exception) -> (&'static str, &'static str, &'static str) {
    match e {
        Exception::Network => (
            tr!("Internet and local network"),
            tr!("For online games, activations and launchers that sign in."),
            tr!("A program could send out what it can read (its prefix and game folder) and reach other devices and services on your network."),
        ),
        Exception::GameFolder => (
            tr!("Write to the game's folder"),
            tr!("For games that save, update or keep settings in their own folder."),
            tr!("A program could change or delete the game's files."),
        ),
        Exception::SharedFolders => (
            tr!("Folders visible to Proton"),
            tr!("The folders chosen in Compatibility (mods, other drives), writable."),
            tr!("A program could read, change or delete what is in them."),
        ),
        Exception::Devices => (
            tr!("Every device"),
            tr!("For VR headsets, wheels, webcams and controllers plugged in while playing."),
            tr!("A program could use the webcam and, when your user is in the input group, read the keyboard."),
        ),
    }
}

impl SettingsPanel {
    /// Looks at bubblewrap off the UI thread (it runs it once).
    pub(super) fn load_sandbox_host(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let state = cx.background_spawn(async move { sandbox::unavailable(&heronite_launch::SystemProbe) }).await;
            this.update(cx, |this, cx| {
                this.sandbox_host = Some(state);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn sandbox(&self) -> Sandbox {
        Sandbox::from_map(&self.settings)
    }

    fn set_sandbox(&mut self, value: Sandbox, cx: &mut Context<Self>) {
        if self.facts().is_none() {
            return self.set(sandbox::KEY, value.to_value(), cx);
        }
        let previous = self.sandbox().to_value();
        let next = value.to_value();
        for (key, v) in next.as_object().expect("sandbox object") {
            if previous.get(key) != Some(v) {
                self.sandbox_local.insert(key.clone(), v.clone());
            }
        }
        self.settings.insert(sandbox::KEY.into(), next);
        self.queue.push((sandbox::KEY.into(), Value::Object(self.sandbox_local.clone())));
        self.flush(cx);
        self.refresh_preview(cx);
        cx.notify();
    }

    pub(super) fn inherit_sandbox(&mut self, cx: &mut Context<Self>) {
        self.sandbox_local.clear();
        let inherited = self.inherited.as_ref().and_then(|base| base.get(sandbox::KEY));
        self.settings.insert(sandbox::KEY.into(), Sandbox::from_value(inherited).to_value());
        self.queue.push((sandbox::KEY.into(), Value::Object(Default::default())));
        self.flush(cx);
        self.refresh_preview(cx);
        cx.notify();
    }

    /// Flips the sandbox (`None`) or one of its exceptions.
    pub(super) fn toggle_sandbox(&mut self, exception: Option<Exception>, cx: &mut Context<Self>) {
        let s = self.sandbox();
        if exception == Some(Exception::GameFolder) {
            let key = FILESYSTEM;
            let mut policy = FilesystemPolicy::from_value(self.settings.get(key));
            if policy.error().is_some() {
                return;
            }
            let writable = policy.installation_access(s.game_folder) == Access::ReadWrite;
            // Fold the old dropdown setting into the switch on first edit.
            if policy.access(Resource::GameInstallation) != Access::ReadOnly {
                policy.set_access(Resource::GameInstallation, Access::ReadOnly);
                let value = policy.to_value();
                self.settings.insert(key.into(), value.clone());
                self.queue.push((key.into(), value));
                if self.facts().is_some() {
                    self.sandbox_local.insert(Exception::GameFolder.key().into(), Value::Bool(!writable));
                }
            }
            self.set_sandbox(s.with(Exception::GameFolder, !writable), cx);
            self.flush(cx);
            return;
        }
        let s = match exception {
            None => Sandbox { enabled: !s.enabled, ..s },
            Some(e) => s.with(e, !s.allows(e)),
        };
        self.set_sandbox(s, cx);
    }

    /// The folder the game sees as its home.
    pub(super) fn sandbox_home(&self) -> Option<String> {
        let f = self.facts()?;
        if self.sandbox().system_home {
            return Some(self.home.clone());
        }
        Some(match f.run_kind {
            RunKind::Native => sandbox::private_home(&self.paths, Owner::Game(&f.app_name)),
            _ => {
                let prefix = GameSettings::from_map(&self.settings, &self.home).wine_prefix;
                sandbox::private_home(&self.paths, Owner::Prefix(&prefix))
            }
        })
    }

    /// The other games of this game's prefix (Windows games).
    pub(super) fn prefix_neighbours(&self) -> usize {
        let Some(f) = self.facts().filter(|f| f.run_kind == RunKind::Wine) else { return 0 };
        let prefix = GameSettings::from_map(&self.settings, &self.home).wine_prefix;
        let prefix = prefix.trim_end_matches('/');
        self.prefix_list
            .iter()
            .flatten()
            .find(|p| p.path.to_string_lossy().trim_end_matches('/') == prefix)
            .map_or(0, |p| p.games.iter().filter(|g| **g != f.app_name).count())
    }

    pub(super) fn sandbox_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let s = self.sandbox();
        let global = self.facts().is_none();
        let unavailable = self.sandbox_host.clone().flatten().filter(|_| s.enabled);
        let disabled = !s.enabled || unavailable.is_some();
        let policy = FilesystemPolicy::from_value(self.settings.get(FILESYSTEM));
        let mut card = rows().child(self.sandbox_switch(
            "sandbox",
            tr!("Run in a sandbox"),
            sandbox_description(),
            s.enabled,
            false,
            None,
            |this, cx| this.toggle_sandbox(None, cx),
            cx,
        ));
        let state = if unavailable.is_some() || (s.enabled && policy.error().is_some()) {
            tr!("Unavailable")
        } else if s.enabled {
            tr!("Enabled")
        } else {
            tr!("Disabled")
        };
        card = card.field_help(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().text_size(px(12.)).text_color(theme::text_dim()).child(tr!("Game isolation status")))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(if unavailable.is_some() { theme::accent() } else { theme::text_primary() })
                        .child(state.to_string()),
                ),
            vec![help(tr!("If the sandbox cannot start, Heronite stops the launch and shows an error."))],
        );
        if let Some(why) = &unavailable {
            card = card.child(warning(why));
        }
        if let Some(error) = policy.error() {
            card = card.child(warning(error));
        }
        let mut col = column().child(card.card());
        if global {
            col = col
                .child(hint(tr!("Games inherit these settings unless overridden. Steam launches its games outside Heronite's sandbox.")));
        } else {
            col = col.child(self.outline_button("sandbox-inherit", tr!("Use global sandbox switches"), true, cx, |this, _, cx| {
                this.inherit_sandbox(cx);
            }));
        }
        if unavailable.is_some() {
            col = col.child(hint(tr!(
                "Install bubblewrap from your distribution: sudo pacman -S bubblewrap · sudo apt install bubblewrap · sudo dnf install bubblewrap"
            )));
        }

        col = col.child(self.sandbox_advanced_header(cx));
        if self.sandbox_advanced_open {
            let mut exceptions = rows().child(self.home_switch(disabled, cx));
            let native = self.facts().is_some_and(|f| f.run_kind == RunKind::Native);
            for e in Exception::ALL {
                let (label, description, risk) = exception_text(e);
                let on =
                    if e == Exception::GameFolder { policy.installation_access(s.game_folder) == Access::ReadWrite } else { s.allows(e) };
                exceptions = exceptions.child(self.sandbox_switch(
                    exception_id(e),
                    label,
                    description,
                    on,
                    disabled || (native && e == Exception::SharedFolders) || (e == Exception::GameFolder && policy.error().is_some()),
                    Some((Icon::InfoOutlined, risk)),
                    move |this, cx| this.toggle_sandbox(Some(e), cx),
                    cx,
                ));
            }
            col = col.child(exceptions.card());
            if !global && policy.error().is_none() {
                col = col.child(self.sandbox_paths(&policy, disabled, cx));
            }
            col = col.child(self.additional_paths(&policy, disabled, cx));
        }
        let neighbours = self.prefix_neighbours();
        if s.enabled && neighbours > 0 {
            col = col.child(hint(&trn!(
                neighbours,
                "Another game uses this prefix. What this game installs in it reaches that game, which runs outside the sandbox unless it is on there too. A prefix of its own keeps it apart.",
                "{n} other games use this prefix. What this game installs in it reaches them, and they run outside the sandbox unless it is on for them too. A prefix of its own keeps it apart."
            )));
        }
        col.child(div().px(px(6.)).pt(px(8.)).child(help(tr!(
            "Outside the sandbox, as before: your scripts before and after launch, cloud saves and the store's own tools (legendary, gogdl, nile)."
        ))))
    }

    fn sandbox_advanced_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = tr!("Advanced sandbox settings");
        more_options_card("sandbox-advanced-toggle", self.sandbox_advanced_open, summary, None)
            .relative()
            .children(crate::ui::find::flash(summary, 6.))
            .on_click(cx.listener(|this, _, _, cx| {
                this.sandbox_advanced_open = !this.sandbox_advanced_open;
                this.sandbox_path_open = None;
                cx.notify();
            }))
    }

    fn home_switch(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let on = self.sandbox().system_home;
        let tooltip = if on {
            (Icon::Warning, system_home_warning())
        } else {
            (Icon::InfoOutlined, tr!("The sandbox stores the game's home separately from your system home directory."))
        };
        let (label, description) = system_home_text();
        self.sandbox_switch("sandbox-system-home", label, description, on, disabled, Some(tooltip), Self::toggle_system_home, cx)
    }

    pub(super) fn toggle_system_home(&mut self, cx: &mut Context<Self>) {
        let s = self.sandbox();
        self.set_sandbox(Sandbox { system_home: !s.system_home, ..s }, cx);
    }

    fn sandbox_switch(
        &self,
        id: &'static str,
        label: &str,
        about: &str,
        on: bool,
        disabled: bool,
        info: Option<(Icon, &str)>,
        on_toggle: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().text_size(px(14.)).text_color(theme::text_primary()).child(label.to_string()))
                    .when_some(info, |d, (symbol, text)| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("{id}-risk")))
                                .child(icon(
                                    symbol,
                                    px(13.),
                                    if matches!(symbol, Icon::Warning) { theme::accent() } else { theme::text_muted() },
                                ))
                                .tooltip(crate::ui::tooltip(text.to_string())),
                        )
                    }),
            )
            .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::text_dim()).child(about.to_string()));
        let row = div()
            .id(id)
            .relative()
            .children(crate::ui::find::flash(label, 6.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .py(px(11.))
            .child(text)
            .child(div().flex_none().child(toggle(SharedString::from(format!("{id}-sw")), on, disabled)));
        match disabled {
            true => row.opacity(0.4).cursor_not_allowed().into_any_element(),
            false => row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| on_toggle(this, cx))).into_any_element(),
        }
    }
}

pub(super) fn exception_id(e: Exception) -> &'static str {
    match e {
        Exception::Network => "sandbox-network",
        Exception::GameFolder => "sandbox-game-folder",
        Exception::SharedFolders => "sandbox-shared-folders",
        Exception::Devices => "sandbox-devices",
    }
}

fn warning(text: &str) -> Div {
    div().flex().items_start().gap(px(8.)).py(px(11.)).child(div().flex_none().child(icon(Icon::Warning, px(15.), theme::accent()))).child(
        div()
            .flex_1()
            .min_w_0()
            .whitespace_normal()
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme::accent())
            .child(text.to_string()),
    )
}

pub(super) fn sandbox_description() -> &'static str {
    tr!("Restricts access to files, the network and devices.")
}

/// The install dialogs cannot promise an isolated home or offline launch
/// when the user has made exceptions in Game defaults.
pub(in crate::dialogs) fn exception_notice(s: Sandbox) -> Option<&'static str> {
    if s.system_home {
        Some(system_home_warning())
    } else if s.network {
        Some(exception_text(Exception::Network).2)
    } else {
        None
    }
}

pub(super) fn system_home_text() -> (&'static str, &'static str) {
    (tr!("Use system home directory"), tr!("Off uses the game's private home directory."))
}

pub(super) fn system_home_warning() -> &'static str {
    tr!("The game and its sandboxed processes can read and modify files throughout your system home directory, including personal files and credentials.")
}
