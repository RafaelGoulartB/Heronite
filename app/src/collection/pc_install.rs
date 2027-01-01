//! The extension describes the available downloads or a store page. Heronite
//! owns the choices, the confirmation and any launch of a local copy.

use gpui_kit::*;
use heronite_data::collection::Game;
use heronite_data::steam_owned::SteamOwnedFile;
use heronite_data::{CollectionGame, Library};
use heronite_ext::store_sync::InstallPlan;
use heronite_i18n::tr;

use super::{epic::Request, CollectionView};
use crate::dialogs::epic_confirm::{Confirm, EpicConfirmDialog};
use crate::dialogs::pc_install::{self, PcInstallDialog};
use crate::services::extensions::{pc_download_allowed, pc_handoff_allowed, pc_plan};

/// Only the store's own entry can answer a handoff. Steam ids also appear
/// on unrelated metadata, linked copies, and games shared by a family.
fn owned_copy(lib: &Library, plan: &InstallPlan) -> Option<Game> {
    let InstallPlan::Handoff { provider: Some(provider), product_id: Some(id), .. } = plan else { return None };
    if !id.bytes().all(|b| b.is_ascii_digit()) || !id.parse::<u64>().is_ok_and(|n| n > 0) {
        return None;
    }
    match provider.as_str() {
        // The GOG runner's entries come from the user's owned library.
        "gog" => lib.get(&format!("gog_{id}")).cloned(),
        "steam" => {
            let g = lib.get(&format!("sideload_steam_{id}"))?;
            let meta = g.meta.as_deref()?;
            if meta.source != "steam" || meta.launch_kind != "steam-uri" || g.steam_launch_id.as_ref() != Some(id) || g.family.is_some() {
                return None;
            }
            let owned = SteamOwnedFile::read(&lib.paths);
            (owned.known() && owned.get(id).is_some()).then(|| g.clone())
        }
        _ => None,
    }
}

fn owner(game: &CollectionGame) -> Option<&str> {
    game.meta.as_deref()?.plugin_id.as_deref().filter(|s| !s.is_empty())
}

/// A store may explain a key's platform or redemption state. Keep this
/// untrusted text on its own line, apart from the actual target and action.
fn handoff_note(label: Option<&str>) -> Option<String> {
    let label = label.filter(|s| heronite_package::id::check_text("label", s, 64, false).is_ok())?.trim();
    (!label.is_empty()).then(|| tr!("The extension says “{label}”.", label))
}

impl CollectionView {
    /// The console shortcut, the store action and `launch.install` all come here.
    pub(super) fn open_pc_install(&mut self, game: &Game, requester: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if game.installed || self.is_running(&game.key) {
            return false;
        }
        let Some(plan) = pc_plan(game) else { return false };
        let Some(extension) = owner(game) else { return false };
        let source = match requester {
            Some(id) if id != extension => tr!("{extension} (requested by {id})", extension, id),
            _ => extension.to_string(),
        };
        match &plan {
            InstallPlan::PcDownload { .. } => {
                if !self.pc_download_ready(game, cx) || self.continue_pc_install(game, window, cx) {
                    return true;
                }
                self.show_pc_download(game, plan, source, window, cx);
            }
            InstallPlan::Handoff { .. } => self.confirm_pc_handoff(game, plan, source, window, cx),
            _ => return false,
        }
        true
    }

    fn pc_download_ready(&mut self, game: &CollectionGame, cx: &mut Context<Self>) -> bool {
        if self.epic_service(cx).read(cx).queued(&game.app_name).is_some() {
            self.epic.pending = Some(Request::OpenDownloads);
            cx.notify();
            return false;
        }
        if !pc_download_allowed(game) {
            self.show_toast(tr!("The store is disabled or no longer has permission to install this game."), true, cx);
            return false;
        }
        true
    }

    /// After looking for an existing install, do not start detection again.
    pub(super) fn prompt_pc_download(&mut self, game: &CollectionGame, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(plan @ InstallPlan::PcDownload { .. }), Some(id)) = (pc_plan(game), owner(game)) else { return };
        let Some(game) = self.reviewed_game(game, &plan) else {
            self.show_toast(tr!("The game changed. Open Install again."), true, cx);
            return;
        };
        if self.pc_download_ready(&game, cx) {
            self.show_pc_download(&game, plan, id.to_string(), window, cx);
        }
    }

    /// A sync can change the extension, the plan, or the install state while
    /// the dialog is open. The answer applies only to what it showed.
    fn reviewed_game(&self, shown: &CollectionGame, plan: &InstallPlan) -> Option<Game> {
        let game = self.game_for(&shown.key)?;
        let (before, now) = (shown.meta.as_deref()?, game.meta.as_deref()?);
        (!game.installed
            && !self.is_running(&game.key)
            && game.title == shown.title
            && now.plugin_id == before.plugin_id
            && now.store_game_id == before.store_game_id
            && now.source == before.source
            && pc_plan(&game).as_ref() == Some(plan))
        .then_some(game)
    }

    fn show_pc_download(&mut self, game: &Game, plan: InstallPlan, source: String, window: &mut Window, cx: &mut Context<Self>) {
        let InstallPlan::PcDownload { platforms } = &plan else { return };
        let supported = pc_install::platforms_for(platforms, cfg!(target_os = "linux"));
        if supported.is_empty() {
            self.show_toast(tr!("This game has no download for this operating system."), true, cx);
            return;
        }
        let shown = game.clone();
        let weak = cx.weak_entity();
        let view = cx.new(|cx| {
            PcInstallDialog::new(
                &self.data_paths,
                game,
                source,
                supported,
                move |choice, cx| {
                    weak.update(cx, |this, cx| {
                        let Some(game) = this.reviewed_game(&shown, &plan) else {
                            this.show_toast(tr!("The game changed. Open Install again."), true, cx);
                            return;
                        };
                        if !this.pc_download_ready(&game, cx) {
                            return;
                        }
                        if let Err(err) = choice.save_wine(&this.data_paths, &game.app_name) {
                            this.show_toast(tr!("Could not save Wine settings: {error}", error = err.to_string()), true, cx);
                            return;
                        }
                        this.epic_service(cx).update(cx, |s, cx| s.queue_pc_download(&game, &choice.folder, choice.platform, cx));
                    })
                    .ok();
                },
                window,
                cx,
            )
        });
        self.open_dialog(view.clone(), cx);
        self.dialog_hook = Some(crate::console::PadHook::new(&view));
    }

    fn confirm_pc_handoff(&mut self, game: &Game, plan: InstallPlan, source: String, window: &mut Window, cx: &mut Context<Self>) {
        let InstallPlan::Handoff { uri, label, .. } = &plan else { return };
        let target = self.lib.as_deref().and_then(|lib| owned_copy(lib, &plan));
        // Neither the extension's label nor the game's title identifies the
        // destination. Show the actual library game or the full address.
        let (message, action) = if let Some(g) = &target {
            let store = if g.runner == "gog" { "GOG" } else { "Steam" };
            (
                tr!("{source} linked this game to your copy of “{title}” on {store}.", source, title = g.title, store),
                if g.store_installed() { tr!("Play") } else { tr!("Install") },
            )
        } else {
            if !pc_handoff_allowed(game) {
                self.show_toast(tr!("This store link is unavailable."), true, cx);
                return;
            }
            let prompt = tr!("Open this page from {source} in your browser?", source);
            (format!("{prompt}\n{uri}"), tr!("Open in browser"))
        };
        let message = match handoff_note(label.as_deref()) {
            Some(note) => format!("{note}\n{message}"),
            None => message,
        };
        let mut spec = Confirm::new("pc-handoff", crate::ui::dialog::title_of(tr!("Install"), &game.title).to_string(), message);
        spec.confirm = Some(action.to_string());
        spec.width = 620.;
        let original = game.clone();
        let weak = cx.weak_entity();
        let view = cx.new(|cx| {
            EpicConfirmDialog::new(
                spec,
                move |_, cx| {
                    weak.update(cx, |this, cx| {
                        let Some(game) = this.reviewed_game(&original, &plan) else {
                            this.show_toast(tr!("The game changed. Open Install again."), true, cx);
                            return;
                        };
                        if let Some(shown) = &target {
                            let current = this.lib.as_deref().and_then(|lib| owned_copy(lib, &plan));
                            let Some(g) = current
                                .filter(|g| g.key == shown.key && g.title == shown.title && g.store_installed() == shown.store_installed())
                            else {
                                this.show_toast(tr!("The game changed. Open Install again."), true, cx);
                                return;
                            };
                            if this.is_running(&g.key) {
                                this.show_toast(tr!("{title} is already running.", title = g.title), true, cx);
                            } else if g.via_steam {
                                // The user owns it on GOG, but only its Steam twin is installed.
                                this.epic.pending = Some(Request::Install { key: g.key.clone(), import: false });
                                cx.notify();
                            } else {
                                this.primary_action_on(&g, cx);
                            }
                        } else if let InstallPlan::Handoff { uri, .. } = &plan {
                            if pc_handoff_allowed(&game) {
                                this.open_url(uri.clone(), cx);
                            } else {
                                this.show_toast(tr!("This store link is unavailable."), true, cx);
                            }
                        }
                    })
                    .ok();
                },
                window,
                cx,
            )
        });
        self.open_dialog(view, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collection::install_options::{has_more_ways, store_install_label};
    use core::prelude::v1::test;
    use heronite_data::{json_store, DataPaths};
    use serde_json::json;

    fn handoff(provider: &str, id: &str) -> InstallPlan {
        InstallPlan::Handoff {
            uri: "https://example.org/library".into(),
            label: Some("Install with Steam".into()),
            provider: Some(provider.into()),
            product_id: Some(id.into()),
        }
    }

    #[test]
    fn only_short_single_line_extension_context_is_shown() {
        assert!(handoff_note(Some("  Store key · Windows  ")).unwrap().contains("Store key · Windows"));
        for text in [None, Some("   "), Some("Open\nhttps://other.example"), Some("Steam\u{202e}GOG"), Some("x".repeat(65).as_str())] {
            assert!(handoff_note(text).is_none());
        }
    }

    #[test]
    fn pc_install_is_a_store_action_and_keeps_the_manual_alternative() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let app = heronite_ext::ext_store_app_name("example", "1");
        json_store::write(&paths.sideload_library(), &json!({"games":[{"runner":"sideload","app_name":app,"title":"Game"}]})).unwrap();
        for (plan, label) in [
            (InstallPlan::PcDownload { platforms: vec!["windows".into()] }, tr!("Download")),
            (handoff("gog", "12"), tr!("Continue with the store")),
        ] {
            json_store::write(
                &paths.local_meta(),
                &json!({"games":{(app.clone()):{
                    "appName":app,"runner":"sideload","source":"ext:example","storeGameId":"1","pluginId":"example-store",
                    "extInstallPlan":plan
                }}}),
            )
            .unwrap();
            let lib = Library::load(&paths).unwrap();
            let game = lib.get(&format!("sideload_{app}")).unwrap();
            assert_eq!(store_install_label(game), Some(label));
            assert!(has_more_ways(game));
            let mut installed = (**game).clone();
            installed.installed = true;
            assert_eq!(store_install_label(&installed), None);
            assert!(!has_more_ways(&installed));
        }
    }

    #[test]
    fn handoff_requires_the_exact_product_and_its_own_store() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        json_store::write(
            &paths.gog_library(),
            &json!({
                "__timestamp":{"games":"1"}, "games":[{"runner":"gog","app_name":"12","title":"Game"}]
            }),
        )
        .unwrap();
        json_store::write(
            &paths.sideload_library(),
            &json!({"games":[
                {"runner":"sideload","app_name":"steam_34","title":"Steam game"},
                {"runner":"sideload","app_name":"steam_56","title":"Manual game"}
            ]}),
        )
        .unwrap();
        json_store::write(
            &paths.local_meta(),
            &json!({"games":{
                "steam_34":{"runner":"sideload","appName":"steam_34","source":"steam","launchKind":"steam-uri","steamAppId":"34"},
                "steam_56":{"runner":"sideload","appName":"steam_56","source":"manual","launchKind":"executable","steamAppId":"56"}
            }}),
        )
        .unwrap();
        json_store::write(
            &paths.steam_owned(),
            &json!({
                "updatedAt":"2026-01-01", "games":[{"appId":"56","name":"Manual game"}],
                "family":[{"appId":"34","name":"Steam game","share":{"ownerId":"1"}}]
            }),
        )
        .unwrap();
        let lib = Library::load(&paths).unwrap();
        assert_eq!(owned_copy(&lib, &handoff("gog", "12")).unwrap().key, "gog_12");
        for (provider, id) in [("steam", "12"), ("gog", "012"), ("gog", "34"), ("steam", "34"), ("steam", "56"), ("other", "12")] {
            assert!(owned_copy(&lib, &handoff(provider, id)).is_none(), "{provider}/{id}");
        }

        json_store::write(&paths.steam_owned(), &json!({"updatedAt":"2026-01-01", "games":[{"appId":"34","name":"Steam game"}]})).unwrap();
        let lib = Library::load(&paths).unwrap();
        let steam = handoff("steam", "34");
        assert_eq!(owned_copy(&lib, &steam).unwrap().key, "sideload_steam_34");
        json_store::write(&paths.steam_owned(), &json!({"updatedAt":"2026-01-02","games":[]})).unwrap();
        assert!(owned_copy(&lib, &steam).is_none(), "ownership changed while the dialog was open");
    }
}
