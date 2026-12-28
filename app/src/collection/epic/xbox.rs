use gpui_kit::{AppContext, Context, Window};
use heronite_data::{game_config, store_folders, xbox};
use heronite_epic::util::file_size_local;
use heronite_i18n::tr;
use heronite_xbox::pc;

use crate::collection::{install_options::InstallAction, CollectionView};
use crate::dialogs::epic_confirm::{Confirm, EpicConfirmDialog};
use crate::ui::dialog::title_of;

impl CollectionView {
    pub(super) fn open_xbox_install(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (paths, key) = (self.data_paths.clone(), key.to_string());
        cx.spawn_in(window, async move |this, cx| {
            let folder = cx
                .background_spawn(async move {
                    let home = crate::env::home().unwrap_or_default();
                    let global = game_config::load_global(&paths, &home);
                    store_folders::install_dir(&global, xbox::SOURCE, &home)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                if this.dialog.is_some() {
                    return;
                }
                let Some(game) = this.epic_game(&key).filter(|g| g.is_xbox_pc() && !g.installed) else { return };
                if matches!(game.xbox_transfer(), Some("cleanup" | "offline")) {
                    return this.primary_action_on(&game, cx);
                }
                let partial = super::xbox_partial_dir(&game).map(str::to_owned);
                let mut message = tr!("This game requires Xodus Wine or Proton.").to_string();
                if let Some(bytes) = game.meta.as_deref().and_then(pc::download_bytes).filter(|_| partial.is_none()) {
                    message = format!("{} · {}\n{message}", tr!("Download size"), file_size_local(bytes as f64));
                }
                let (label, _) = InstallAction::of(&game).button();
                let mut spec = Confirm::new("xbox-install", title_of(label, &game.title).to_string(), message);
                if partial.is_some() {
                    spec.text = partial.clone();
                } else {
                    spec.path = Some((tr!("Install folder").into(), folder, tr!("Choose a folder").into()));
                }
                spec.confirm = Some(label.into());
                let view = cx.new(|cx| {
                    EpicConfirmDialog::new(
                        spec,
                        move |choice, cx| {
                            let path = partial.clone().unwrap_or(choice.path);
                            crate::services::downloads(cx).update(cx, |s, cx| s.queue_xbox(&game, Some(path), cx));
                        },
                        window,
                        cx,
                    )
                });
                this.open_dialog(view, cx);
            })
            .ok();
        })
        .detach();
    }
}
