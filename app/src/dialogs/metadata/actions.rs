use heronite_data::models::CollectionGameMetadata;
use heronite_data::settings::METADATA_FIELDS;
use heronite_metadata::{MetadataApplyArgs, MetadataPreview, SourceAnswer};
use indexmap::IndexMap;

use gpui_kit::*;

use heronite_i18n::tr;

use super::{format_value, Busy, MetadataDialog, CLEAR, KEEP, ROM_TITLE, STORE_SOURCE};
use crate::dialogs::metadata_update::words;
use crate::dialogs::DialogEvent;

impl MetadataDialog {
    fn args(&self) -> MetadataApplyArgs {
        MetadataApplyArgs {
            app_name: self.game.app_name.clone(),
            runner: self.runner.clone(),
            title: self.title.clone(),
            steam_app_id: self.game.steam_app_id.clone(),
            source: Some("auto".into()),
            overwrite_existing: Some(true),
            preserve_manual: Some(false),
            pins: (!self.pins.is_empty()).then(|| self.pins.clone()),
            unlinks: (!self.unlinks.is_empty()).then(|| self.unlinks.clone()),
            ..Default::default()
        }
    }

    /// Asks every source (with the pins changed here) off the UI thread.
    pub(super) fn run_preview(&mut self, cx: &mut Context<Self>) {
        if self.busy == Some(Busy::Apply) {
            return;
        }
        self.busy = Some(Busy::Preview);
        self.error = None;
        if let Some(fake) = &self.fake {
            let preview = fake.preview(&self.game, &self.pins, &self.unlinks);
            self.previewed(Ok(preview));
            self.read_sizes(cx);
            return;
        }
        let service = self.service.clone();
        let args = self.args();
        self.preview_task = Some(cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { service.preview_game_metadata(&args) }).await;
            this.update(cx, |this, cx| {
                this.previewed(res);
                this.read_sizes(cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn previewed(&mut self, res: anyhow::Result<MetadataPreview>) {
        self.busy = None;
        match res {
            Ok(p) => {
                // A pick of a source that no longer has a value goes back
                // to what the merge proposes.
                self.chosen.retain(|field, source| {
                    if field == ROM_TITLE {
                        return source == KEEP || p.rom_titles.contains_key(source);
                    }
                    source == KEEP
                        || source == CLEAR
                        || p.candidates.iter().any(|c| &c.source == source && !format_value(Some(&c.metadata), field).is_empty())
                });
                self.preview = Some(p);
            }
            Err(err) => self.error = Some(format!("{err:#}")),
        }
    }

    /// The record locks `field` and it was not changed here: what the game
    /// has stays, whatever is picked.
    pub(super) fn frozen(&self, field: &str) -> bool {
        !self.locks.contains_key(field) && self.preview.as_ref().is_some_and(|p| p.locks.iter().any(|f| f == field))
    }

    pub(super) fn locked(&self, field: &str) -> bool {
        self.locks.get(field).copied().unwrap_or_else(|| self.preview.as_ref().is_some_and(|p| p.locks.iter().any(|f| f == field)))
    }

    pub(super) fn toggle_lock(&mut self, field: &str) {
        let now = !self.locked(field);
        let saved = self.preview.as_ref().is_some_and(|p| p.locks.iter().any(|f| f == field));
        if now == saved {
            self.locks.shift_remove(field);
        } else {
            self.locks.insert(field.to_owned(), now);
        }
    }

    /// What the merge proposes for `field`: its source, else keeping what
    /// the game has.
    pub(super) fn default_pick(&self, field: &str) -> String {
        let Some(p) = &self.preview else { return KEEP.into() };
        if field == ROM_TITLE {
            if p.proposed.title.as_deref() != Some(&self.title) {
                if let Some(id) = p.proposed.field_sources.get(field).filter(|id| p.rom_titles.get(*id) == p.proposed.title.as_ref()) {
                    return id.clone();
                }
            }
            return KEEP.into();
        }
        // GameDB must not replace manual values by default in the
        // per-game dialog. The user can still choose their value.
        if self.current().and_then(|m| m.field_sources.get(field)).is_some_and(|s| s == "manual")
            && p.proposed.field_sources.get(field).is_some_and(|s| s == "gamedb")
        {
            return KEEP.into();
        }
        match p.proposed.field_sources.get(field) {
            Some(source)
                if p.candidates.iter().any(|c| {
                    &c.source == source
                        && !format_value(Some(&c.metadata), field).is_empty()
                        && !(field == "series" && c.series_needs_review)
                }) =>
            {
                source.clone()
            }
            _ => KEEP.into(),
        }
    }

    /// The pick of `field`: [`KEEP`], [`CLEAR`] or a source id.
    pub(super) fn pick(&self, field: &str) -> String {
        if self.frozen(field) {
            return KEEP.into();
        }
        self.chosen.get(field).cloned().unwrap_or_else(|| self.default_pick(field))
    }

    pub(super) fn set_pick(&mut self, field: &str, source: &str) {
        if source == self.default_pick(field) {
            self.chosen.shift_remove(field);
        } else {
            self.chosen.insert(field.to_owned(), source.to_owned());
        }
    }

    pub(super) fn metadata_of(&self, source: &str) -> Option<&CollectionGameMetadata> {
        if source == KEEP {
            return self.current();
        }
        self.preview.as_ref()?.candidates.iter().find(|c| c.source == source).map(|c| &c.metadata)
    }

    /// The value `source` ([`KEEP`]: the game) has for `field`.
    pub(super) fn value_of(&self, field: &str, source: &str) -> String {
        if field == ROM_TITLE {
            if source == KEEP {
                return self.title.clone();
            }
            return self.preview.as_ref().and_then(|p| p.rom_titles.get(source)).cloned().unwrap_or_default();
        }
        format_value(self.metadata_of(source), field)
    }

    /// The fields with a value now or from some source, in the usual order,
    /// with a cover row per kept family after the tall one (always shown:
    /// "More options…" sits there).
    pub(super) fn visible_fields(&self) -> Vec<&'static str> {
        let Some(p) = &self.preview else { return Vec::new() };
        let mut out = Vec::new();
        if !p.rom_titles.is_empty() || p.locks.iter().any(|f| f == ROM_TITLE) {
            out.push(ROM_TITLE);
        }
        for f in METADATA_FIELDS {
            if f == "cover" {
                out.extend(self.kept.iter().map(|family| family.field()));
                continue;
            }
            let has = !format_value(p.current.as_ref(), f).is_empty()
                || p.candidates.iter().any(|c| !format_value(Some(&c.metadata), f).is_empty());
            if has {
                out.push(f);
            }
        }
        out
    }

    /// The sources "Everything from…" offers: those that found the game.
    pub(super) fn everything_sources(&self) -> Vec<(String, String)> {
        let Some(p) = &self.preview else { return Vec::new() };
        p.candidates.iter().map(|c| (c.source.clone(), self.source_name(&c.source))).collect()
    }

    /// Picks `source` for every field it has (locked fields stay).
    pub(super) fn take_everything_from(&mut self, source: &str) {
        for field in self.visible_fields() {
            if !self.frozen(field) && !self.value_of(field, source).is_empty() {
                self.set_pick(field, source);
            }
        }
    }

    /// Whether `field` is emptied on Apply.
    pub(super) fn cleared(&self, field: &str) -> bool {
        self.pick(field) == CLEAR
    }

    /// Empties `field` on Apply, or takes that back.
    pub(super) fn toggle_clear(&mut self, field: &str) {
        let pick = if self.cleared(field) { self.default_pick(field) } else { CLEAR.to_owned() };
        self.set_pick(field, &pick);
    }

    /// Whether `field` has something that "Empty" would take away: what the
    /// game has, or what the merge would save.
    pub(super) fn can_clear(&self, field: &str) -> bool {
        field != ROM_TITLE
            && !self.frozen(field)
            && (!self.value_of(field, KEEP).is_empty() || !self.value_of(field, &self.default_pick(field)).is_empty())
    }

    /// Pins `id` as the game of `source` (`None`: find it again by itself)
    /// and asks the sources again.
    pub(super) fn pin(&mut self, source: &str, id: Option<String>, cx: &mut Context<Self>) {
        self.unlinks.retain(|s| s != source);
        self.pins.insert(source.to_owned(), id);
        self.change = None;
        self.run_preview(cx);
    }

    /// "Unlink": the game is not on `source`, which is not asked for it
    /// until one of its games is picked; then asks the sources again.
    pub(super) fn unlink(&mut self, source: &str, cx: &mut Context<Self>) {
        self.pins.shift_remove(source);
        if !self.unlinks.iter().any(|s| s == source) {
            self.unlinks.push(source.to_owned());
        }
        self.change = None;
        self.run_preview(cx);
    }

    /// A source's name as the dialog shows it. "Store" is the game's own entry in the library of
    /// the store it comes from, named after that store ("Store (Epic)", #606), so it does not
    /// read as another game's store.
    pub(super) fn source_name(&self, id: &str) -> String {
        if id == STORE_SOURCE {
            return tr!("Store ({store})", store = self.game.source_label);
        }
        words::source_name(&self.service, id)
    }

    /// Which source gave the value the game has for `field`, for a value none of them has now:
    /// says where a wrong one came from (that source may be off). `None`: not from a source.
    pub(super) fn kept_from(&self, field: &str) -> Option<String> {
        let source = self.current()?.field_sources.get(field)?;
        self.service.sources().get(source)?;
        Some(tr!("Kept from {source}", source = self.source_name(source)))
    }

    /// Whether `source`'s match is pinned (here or in the record).
    pub(super) fn pinned(&self, source: &str) -> bool {
        match self.pins.get(source) {
            Some(pin) => pin.is_some(),
            None => self
                .preview
                .as_ref()
                .and_then(|p| p.sources.iter().find(|s| s.source == source))
                .is_some_and(|s| matches!(s.answer, SourceAnswer::Found { pinned: true, .. })),
        }
    }

    fn has_fetch(&self) -> bool {
        self.preview.as_ref().is_some_and(|p| !p.offline && !p.candidates.is_empty())
    }

    fn cleared_fields(&self) -> Vec<String> {
        self.visible_fields().into_iter().filter(|f| self.cleared(f)).map(str::to_owned).collect()
    }

    pub(super) fn can_apply(&self) -> bool {
        self.busy.is_none() && (self.has_fetch() || !self.locks.is_empty() || !self.unlinks.is_empty() || !self.cleared_fields().is_empty())
    }

    /// Saves what is on screen and closes.
    pub(super) fn apply(&mut self, cx: &mut Context<Self>) {
        if !self.can_apply() {
            return;
        }
        if self.fake.is_some() {
            cx.emit(DialogEvent::Close);
            return;
        }
        let Some(preview) = self.preview.clone() else { return };
        self.busy = Some(Busy::Apply);
        self.error = None;
        let service = self.service.clone();
        let mut args = self.args();
        let fields = self.visible_fields();
        args.field_picks = Some(
            fields
                .iter()
                .filter(|f| {
                    // Keeping an empty series by default is not a manual edit.
                    **f != "series"
                        || self.pick(f) != KEEP
                        || !format_value(self.current(), f).is_empty()
                        || !preview.candidates.iter().any(|c| c.series_needs_review && c.metadata.series.is_some())
                })
                .map(|f| (f.to_string(), self.pick(f)))
                .collect(),
        );
        args.locks = (!self.locks.is_empty()).then(|| self.locks.clone());
        let fetched = self.has_fetch();
        let locks: IndexMap<String, bool> = self.locks.clone();
        let unlinked = self.unlinks.clone();
        let cleared = self.cleared_fields();
        // Saves the preview the user is looking at; asking the sources again
        // could answer differently, or not at all.
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    if fetched {
                        service.apply_preview(&preview, &args).map(Some)
                    } else {
                        // Nothing found to save: unlink, apply unlocks before clearing (so unlock+empty works), then lock.
                        let (relocks, unlocks): (IndexMap<String, bool>, IndexMap<String, bool>) =
                            locks.into_iter().partition(|(_, locked)| *locked);
                        service.unlink_sources(&args.runner, &args.app_name, &unlinked)?;
                        if !unlocks.is_empty() {
                            service.set_field_locks(&args.runner, &args.app_name, &unlocks)?;
                        }
                        let mut saved = service.clear_fields(&args.runner, &args.app_name, &cleared)?;
                        if !relocks.is_empty() {
                            saved = service.set_field_locks(&args.runner, &args.app_name, &relocks)?;
                        }
                        Ok(saved)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match res {
                    Ok(md) => {
                        this.applied = md;
                        cx.emit(DialogEvent::ChangedAndClose);
                    }
                    Err(err) => this.error = Some(format!("{err:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// `HERONITE_DEBUG_DIALOG=metadata:<state>` (on the made-up preview):
    /// `change` opens "Change" on the first source that can be searched,
    /// `link-change` on Steam.
    pub(super) fn debug_state(&mut self, state: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(fake) = &self.fake {
            for (field, source) in fake.picks() {
                self.set_pick(field, source);
            }
        }
        if state == "link-change" {
            self.open_change("steam", window, cx);
        }
        if state == "change" {
            let first = self.preview.as_ref().and_then(|p| p.sources.first()).map(|s| s.source.clone());
            if let Some(source) = first {
                self.open_change(&source, window, cx);
            }
        }
    }
}
