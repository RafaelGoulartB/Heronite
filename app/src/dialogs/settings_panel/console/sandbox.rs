use gpui_kit::SharedString;
use heronite_i18n::tr;
use heronite_launch::sandbox::filesystem::{Access, FilesystemPolicy, KEY};
use heronite_launch::sandbox::Exception;

use super::{item, Act, Item};
use crate::console::list::Row;
use crate::dialogs::settings_panel::sandbox::{exception_id, exception_text, sandbox_description, system_home_text, system_home_warning};
use crate::dialogs::settings_panel::SettingsPanel;
use crate::icons::Icon;

impl SettingsPanel {
    pub(super) fn c_sandbox(&self) -> Vec<Item> {
        let s = self.sandbox();
        let policy = FilesystemPolicy::from_value(self.settings.get(KEY));
        let unavailable = self.sandbox_host.clone().flatten().filter(|_| s.enabled);
        let enabled = s.enabled && unavailable.is_none();
        let mut v =
            vec![item(Row::toggle("t:sandbox", tr!("Run in a sandbox"), s.enabled).desc(sandbox_description()), Act::Sandbox(None))];
        if let Some(why) = unavailable {
            v.push(Self::c_info("sandbox-missing", tr!("Cannot run"), why));
        }
        if let Some(error) = policy.error() {
            v.push(Self::c_info("sandbox-policy", tr!("Sandbox paths"), error));
        } else if let Some(home) = self.sandbox_home().filter(|_| enabled) {
            let open = home.clone();
            let create = !s.system_home;
            v.push(
                Self::c_do("sandbox-home", tr!("Open its home folder"), Icon::FolderOpen, true, move |this, _, cx| {
                    this.open_sandbox_path(open.clone(), create, cx);
                })
                .desc_item(&home),
            );
        }
        v.push(Self::c_header(tr!("Exceptions")));
        let (label, description) = system_home_text();
        let home = Row::toggle("t:sandbox-system-home", label, s.system_home)
            .desc(if s.system_home { system_home_warning() } else { description })
            .enabled(enabled);
        v.push(item(home, Act::SandboxSystemHome));
        for e in Exception::ALL {
            let (label, fixes, risk) = exception_text(e);
            let on = if e == Exception::GameFolder { policy.installation_access(s.game_folder) == Access::ReadWrite } else { s.allows(e) };
            let row = Row::toggle(SharedString::from(format!("t:{}", exception_id(e))), label.to_string(), on)
                .desc(format!("{fixes} {}", tr!("Risk: {risk}", risk)))
                .enabled(enabled && (e != Exception::GameFolder || policy.error().is_none()));
            v.push(item(row, Act::Sandbox(Some(e))));
        }
        v
    }
}
