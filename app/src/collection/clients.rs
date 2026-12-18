use gpui_kit::*;
use heronite_data::clients::Client;
use heronite_i18n::trn;

use super::CollectionView;
use crate::services::clients::{Clients, ClientsEvent};

impl CollectionView {
    pub(super) fn watch_clients(&mut self, cx: &mut Context<Self>) {
        let svc = crate::services::clients(cx);
        cx.subscribe(&svc, |this, _, ev: &ClientsEvent, cx| match ev {
            ClientsEvent::Synced(client, report) => {
                if report.added > 0 {
                    // Same words as the other launchers' toast.
                    let text =
                        trn!(report.added, "Added {n} game from {launcher}", "Added {n} games from {launcher}", launcher = client.name());
                    this.show_toast(text, false, cx);
                }
                if report.added + report.updated > 0 {
                    this.reload(cx);
                }
            }
            ClientsEvent::Removed(removed) => {
                if *removed > 0 {
                    this.reload(cx);
                }
            }
        })
        .detach();
        // Only a change in what they show repaints the Collection: a
        // setup's progress, a look or a poll would repaint it all for nothing.
        let mut shown = None;
        cx.observe(&svc, move |_, svc, cx| {
            let now = shown_facts(svc.read(cx));
            if shown.replace(now) != Some(now) {
                cx.notify();
            }
        })
        .detach();
    }
}

fn shown_facts(svc: &Clients) -> ([bool; 4], usize) {
    (Client::ALL.map(|c| svc.state(c).installed()), svc.signed_in())
}
