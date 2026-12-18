use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::*;
use heronite_ext::manifest::FileAccess;
use heronite_ext::permissions::GrantEntry;
use heronite_ext::schema::{FieldKind, SettingsSchema};
use heronite_ext::{ExtEvent, ExtManager, GrantedPick, UndoEntry};
use serde_json::Value;

use super::{disabled_error, ExtAppAction, ExtensionsEvent, ExtensionsService};

/// An extension's settings as its settings page shows them.
#[derive(Clone, Debug)]
pub struct SettingsView {
    pub schema: SettingsSchema,
    pub values: BTreeMap<String, Value>,
    /// Whether each secret field has a value (never the value itself).
    pub secrets_set: BTreeMap<String, bool>,
}

fn registered(manager: &ExtManager, id: &str) -> Result<(Arc<heronite_ext::ExtSettingsStore>, SettingsSchema), String> {
    let ctx = manager.broker().context(id).ok_or_else(|| format!("{id} is not enabled"))?;
    Ok((ctx.settings.clone(), ctx.manifest.settings.clone()))
}

impl ExtensionsService {
    /// The settings of the enabled extension `id`.
    pub fn load_settings(&self, id: &str, cx: &mut Context<Self>) -> Task<Result<SettingsView, String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let id = id.to_owned();
        cx.background_spawn(async move {
            let ctx = manager.broker().context(&id).ok_or_else(|| format!("{id} is not enabled"))?;
            let store = ctx.settings.clone();
            // Its labels in the interface's language; its keys and values are the same.
            let schema = ctx.manifest.localized(heronite_i18n::current().code()).settings;
            let values = store.all_for_view(&schema);
            let secrets_set = schema.secret_keys().into_iter().map(|k| (k.to_owned(), store.has_secret(k).unwrap_or(false))).collect();
            Ok(SettingsView { schema, values, secrets_set })
        })
    }

    /// Saves `values` and the secrets of `secret_updates` (`None` deletes one), then tells the extension which keys changed (`settings.changed`).
    pub fn save_settings(
        &mut self,
        id: &str,
        values: BTreeMap<String, Value>,
        secret_updates: BTreeMap<String, Option<String>>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let keys = cx
                .background_spawn({
                    let id = id.clone();
                    async move {
                        let (store, schema) = registered(&manager, &id)?;
                        let mut keys = Vec::new();
                        for (key, value) in values {
                            if schema.field(&key).is_some_and(|f| f.kind == FieldKind::Secret) {
                                return Err(format!("{key} is a secret"));
                            }
                            store.set(&schema, &key, value).map_err(|e| e.to_string())?;
                            keys.push(key);
                        }
                        for (key, secret) in secret_updates {
                            if !schema.field(&key).is_some_and(|f| f.kind == FieldKind::Secret) {
                                return Err(format!("{key} is not a secret"));
                            }
                            match secret {
                                Some(s) => store.set_secret(&key, &s),
                                None => store.delete_secret(&key),
                            }
                            .map_err(|e| e.to_string())?;
                            keys.push(key);
                        }
                        Ok(keys)
                    }
                })
                .await?;
            this.update(cx, |s, cx| s.dispatch_event(ExtEvent::SettingsChanged { ext_id: id, keys }, cx)).ok();
            Ok(())
        })
    }

    /// Puts every setting of `id` back to its default and deletes its secrets.
    pub fn reset_settings(&mut self, id: &str, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let keys = cx
                .background_spawn({
                    let id = id.clone();
                    async move {
                        let (store, schema) = registered(&manager, &id)?;
                        let mut keys = Vec::new();
                        for field in schema.fields.iter().filter(|f| f.kind.has_value() && f.kind != FieldKind::Secret) {
                            store.set(&schema, &field.key, Value::Null).map_err(|e| e.to_string())?;
                            keys.push(field.key.clone());
                        }
                        store.delete_all_secrets(&schema).map_err(|e| e.to_string())?;
                        keys.extend(schema.secret_keys().into_iter().map(str::to_owned));
                        Ok::<_, String>(keys)
                    }
                })
                .await?;
            this.update(cx, |s, cx| s.dispatch_event(ExtEvent::SettingsChanged { ext_id: id, keys }, cx)).ok();
            Ok(())
        })
    }

    /// What the user granted `id` at run time (in memory: nothing is read).
    pub fn grants(&self, id: &str) -> Vec<GrantEntry> {
        self.manager.as_ref().and_then(|m| m.grants(id)).map(|g| g.entries()).unwrap_or_default()
    }

    /// Grants `id` the folder or file `path` the user picked for its pick `pick_id` (with the pick's access, or `access` when less), for the setting `setting` when it is one's.
    pub fn grant_folder_or_file(
        &mut self,
        id: &str,
        pick_id: &str,
        path: PathBuf,
        access: Option<FileAccess>,
        setting: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<Result<GrantedPick, String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let (id, pick_id) = (id.to_owned(), pick_id.to_owned());
        cx.spawn(async move |this, cx| {
            let handle = cx
                .background_spawn(async move {
                    let ctx = manager.broker().context(&id).ok_or_else(|| format!("{id} is not enabled"))?;
                    ctx.grants.grant_pick(&ctx.manifest, &pick_id, &path, access, setting.as_deref()).map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |s, cx| s.refresh_installed(cx)).ok();
            handle
        })
    }

    /// Takes back the grant `grant_id` (see [`GrantEntry::id`]).
    pub fn revoke_grant(&mut self, id: &str, grant_id: &str, cx: &mut Context<Self>) -> Task<Result<bool, String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let (id, grant_id) = (id.to_owned(), grant_id.to_owned());
        cx.spawn(async move |this, cx| {
            let revoked = cx
                .background_spawn(async move {
                    // The manager's, so an optional background schedule stops too.
                    manager.revoke_grant(&id, &grant_id).map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |s, cx| s.refresh_installed(cx)).ok();
            revoked
        })
    }

    /// The last library changes of `id` that can be undone, oldest first (in memory and shared: nothing is read or copied).
    pub fn undo_entries(&self, id: &str) -> Vec<std::sync::Arc<UndoEntry>> {
        self.manager.as_ref().and_then(|m| m.broker().context(id)).map(|c| c.undo.list()).unwrap_or_default()
    }

    /// How many library changes of `id` can be undone.
    pub fn undo_count(&self, id: &str) -> usize {
        self.manager.as_ref().and_then(|m| m.broker().context(id)).map_or(0, |c| c.undo.len())
    }

    /// Undoes the last library change of `id`; gives it, `None` when there was none.
    pub fn undo_last(&mut self, id: &str, cx: &mut Context<Self>) -> Task<Result<Option<UndoEntry>, String>> {
        let Some(manager) = self.manager.clone() else { return Task::ready(Err(disabled_error())) };
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let undone = cx.background_spawn(async move { manager.undo_last_batch(&id).map_err(|e| e.to_string()) }).await;
            this.update(cx, |_, cx| {
                cx.emit(ExtensionsEvent::Action(ExtAppAction::ReloadLibrary));
                cx.emit(ExtensionsEvent::Changed);
            })
            .ok();
            undone
        })
    }
}
