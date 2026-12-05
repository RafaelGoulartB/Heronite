//! HUI declarative side-effect executor and `heronite-epic-login --store ext`
//! web-login bridge.
//!
//! All file pickers, web-login child processes, timers, background jobs and
//! folder moves (`moves`) execute off the UI thread and deliver their results back into the active
//! surface via `ExtensionsService::send_surface_msg` (or show a toast for
//! standalone `RequestWebLogin` actions).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_ext::hui::HuiEffect;
use heronite_ext::library_host::WebLoginRequest;
use heronite_ext::manifest::FileGrantTarget;
use heronite_ext::net_broker::StoredCookie;
use heronite_ext::{ExtManager, GrantedPick};
use heronite_i18n::tr;
use serde_json::{json, Value};

use super::moves::{start_move, MoveRequest};
use super::{ext_display_name, finish_active_job, register_active_job, ActiveExtJob};
use crate::pages::store::{login_helper, no_webview_notice, LOGIN_NO_WEBVIEW};
use crate::services::extensions::{self, ActiveSurfaceId, ExtensionsService};

/// Maximum timer delay an extension's `Schedule` effect may request (60 s).
const MAX_SCHEDULE_MS: u64 = 60_000;

/// Exit code `heronite-epic-login` returns when the user closes the window.
const LOGIN_CLOSED: i32 = 4;

fn parse_captured_cookies(raw: &str) -> Result<Vec<StoredCookie>, String> {
    let doc: Value = serde_json::from_str(raw.trim()).map_err(|e| e.to_string())?;
    let arr = doc.get("cookies").and_then(Value::as_array).ok_or_else(|| "missing cookies array".to_owned())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(obj) = item.as_object() else { continue };
        let (Some(name), Some(value)) = (obj.get("name").and_then(Value::as_str), obj.get("value").and_then(Value::as_str)) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        out.push(StoredCookie {
            name: name.to_owned(),
            value: value.to_owned(),
            domain: obj.get("domain").and_then(Value::as_str).map(str::to_owned),
            path: obj.get("path").and_then(Value::as_str).unwrap_or("/").to_owned(),
            secure: obj.get("secure").and_then(Value::as_bool).unwrap_or(true),
            http_only: obj.get("http_only").or_else(|| obj.get("httpOnly")).and_then(Value::as_bool).unwrap_or(false),
            expires_at: None,
        });
    }
    Ok(out)
}

/// Outcome of running `heronite-epic-login --store ext` and storing the
/// captured cookies into the extension's sealed [`CookieJarStore`].
#[derive(Clone, Debug)]
pub enum WebLoginOutcome {
    SignedIn { count: usize },
    Cancelled,
    Failed(String),
}

/// Spawns `heronite-epic-login --store ext` on a background thread with an
/// isolated profile directory, parses the captured cookies JSON from stdout,
/// and seals them into `manager.cookies()` (never exposing cookies to JS).
pub fn spawn_web_login(
    ext_id: String,
    ext_name: String,
    spec: WebLoginRequest,
    data_paths: DataPaths,
    manager: Arc<ExtManager>,
    cx: &App,
) -> Task<WebLoginOutcome> {
    let Some(helper) = login_helper() else {
        return Task::ready(WebLoginOutcome::Failed(
            tr!("The login window (heronite-epic-login) was not found next to the app.").to_string(),
        ));
    };
    let profile = data_paths.general_extensions_cache_dir().join("web-login").join(&ext_id).join(&spec.login_id);
    let title = tr!("{name} \u{2014} Sign in", name = ext_name);
    cx.background_spawn(async move { run_web_login_blocking(helper, profile, title, ext_id, spec, manager) })
}

fn run_web_login_blocking(
    helper: PathBuf,
    profile: PathBuf,
    title: String,
    ext_id: String,
    spec: WebLoginRequest,
    manager: Arc<ExtManager>,
) -> WebLoginOutcome {
    let mut cmd = Command::new(helper);
    cmd.arg("--store")
        .arg("ext")
        .arg("--url")
        .arg(&spec.start_url)
        .arg("--cookies-for")
        .arg(&spec.session_for)
        .arg("--profile")
        .arg(&profile)
        .arg("--title")
        .arg(&title);
    if !spec.done_url.trim().is_empty() {
        cmd.arg("--done-prefix").arg(&spec.done_url);
    }
    cmd.stdin(Stdio::null());
    let output = match heronite_data::proc::guard(&mut cmd).output() {
        Ok(o) => o,
        Err(err) => return WebLoginOutcome::Failed(tr!("Could not open the login window: {err}", err).to_string()),
    };
    if output.status.code() == Some(LOGIN_CLOSED) {
        return WebLoginOutcome::Cancelled;
    }
    if !cfg!(windows) && output.status.code() == Some(127) {
        return WebLoginOutcome::Failed(tr!("The login window needs WebKitGTK 4.1, which is not installed.").to_string());
    }
    if cfg!(windows) && output.status.code() == Some(LOGIN_NO_WEBVIEW) {
        return WebLoginOutcome::Failed(no_webview_notice().to_string());
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        log::warn!("extension {ext_id}: login helper failed ({}): {stderr}", output.status);
        return WebLoginOutcome::Failed(tr!("The login window stopped unexpectedly.").to_string());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let cookies = match parse_captured_cookies(&stdout) {
        Ok(c) => c,
        Err(err) => {
            log::warn!("extension {ext_id}: invalid cookie JSON from login helper: {err}");
            return WebLoginOutcome::Failed(tr!("Could not read the sign-in session.").to_string());
        }
    };
    let count = cookies.len();
    match manager.cookies().save_session(&ext_id, &spec.login_id, &spec.session_for, cookies) {
        Ok(()) => WebLoginOutcome::SignedIn { count },
        Err(err) => WebLoginOutcome::Failed(err.to_string()),
    }
}

/// Drains and executes any pending renderer-side [`HuiEffect`]s queued on
/// `surface_id` (pickers, `AuthWebSignIn`, `Schedule`, `StartJob`, `Http`).
pub fn drain_pending_effects(surface_id: ActiveSurfaceId, svc: &Entity<ExtensionsService>, cx: &mut App) {
    let (ext_id, effects) = svc.update(cx, |s, _| {
        let ext_id = s.surface(surface_id).map(|a| a.ext_id.clone());
        let effects = s.take_pending_effects(surface_id);
        (ext_id, effects)
    });
    let Some(ext_id) = ext_id else { return };
    for effect in effects {
        execute_effect(surface_id, &ext_id, effect, svc, cx);
    }
}

/// Whether the picked `path` is what the pick asked for: a folder for a
/// folder pick, a file (with one of the `filters` extensions, when it has any)
/// for a file pick. `None` when it is; else what to tell the surface.
pub fn pick_problem(is_dir: bool, is_file: bool, directory: bool, filters: &[String], path: &Path) -> Option<String> {
    if directory {
        return (!is_dir).then(|| tr!("Pick a folder, not a file.").to_string());
    }
    if !is_file {
        return Some(tr!("Pick a file, not a folder.").to_string());
    }
    if filters.is_empty() {
        return None;
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let ok = filters.iter().any(|f| {
        let f = f.trim().trim_start_matches('.').trim_start_matches("*.");
        f == "*" || f.eq_ignore_ascii_case(&ext)
    });
    (!ok).then(|| tr!("Allowed file types: {types}", types = filters.join(", ")).to_string())
}

/// The picker's prompt: a `grant = "parent"` pick says that the file's
/// whole folder is what gets shared.
pub fn pick_prompt(directory: bool, grant_parent: bool) -> &'static str {
    match (directory, grant_parent) {
        (true, _) => tr!("Select folder"),
        (false, false) => tr!("Select file"),
        (false, true) => tr!("Select file (its whole folder is shared)"),
    }
}

/// Whether `pick_id` of `ext_id` grants the folder of the file picked.
pub fn pick_grants_parent(svc: &Entity<ExtensionsService>, ext_id: &str, pick_id: &str, cx: &App) -> bool {
    svc.read(cx)
        .installed_ext(ext_id)
        .and_then(|e| e.manifest.as_ref())
        .and_then(|m| m.permissions.files.pick(pick_id))
        .is_some_and(|p| p.grant == FileGrantTarget::Parent)
}

/// The message that answers a pick: `{ handleId, display }`, with `rel` (the
/// file inside the granted folder) for a `grant = "parent"` pick, or
/// `{ error }`.
pub fn pick_result_msg(on_result: &str, pick_id: &str, display: &str, granted: Result<GrantedPick, String>) -> Value {
    match granted {
        Ok(g) => {
            let mut msg = json!({ "action": on_result, "pickId": pick_id, "handleId": g.handle.0, "display": display });
            if let Some(rel) = g.rel {
                msg["rel"] = json!(rel);
            }
            msg
        }
        Err(error) => json!({ "action": on_result, "pickId": pick_id, "error": error }),
    }
}

/// Launches a native folder or file picker, grants the chosen path via
/// `grant_folder_or_file`, and sends the opaque handle id back to `surface_id`.
pub fn trigger_path_pick(
    surface_id: ActiveSurfaceId,
    ext_id: String,
    pick_id: String,
    directory: bool,
    on_result: String,
    svc: Entity<ExtensionsService>,
    cx: &mut App,
) {
    trigger_path_pick_with(surface_id, ext_id, pick_id, directory, Vec::new(), on_result, svc, cx);
}

/// [`trigger_path_pick`] for a file pick with `filters` (extensions): the
/// native dialog cannot filter, so what is picked is checked afterwards and
/// a path of another kind is answered as an error, never granted.
#[allow(clippy::too_many_arguments)]
pub fn trigger_path_pick_with(
    surface_id: ActiveSurfaceId,
    ext_id: String,
    pick_id: String,
    directory: bool,
    filters: Vec<String>,
    on_result: String,
    svc: Entity<ExtensionsService>,
    cx: &mut App,
) {
    // The system's chooser cannot be driven by a controller: console mode's
    // surface opens its own browser and grants what is picked.
    if crate::console::active() {
        crate::console::ext_surface::picks::request_pick(surface_id, ext_id, pick_id, directory, filters, on_result, svc, cx);
        return;
    }
    let prompt = pick_prompt(directory, !directory && pick_grants_parent(&svc, &ext_id, &pick_id, cx));
    let rx =
        cx.prompt_for_paths(PathPromptOptions { files: !directory, directories: directory, multiple: false, prompt: Some(prompt.into()) });
    cx.spawn(async move |cx| {
        let picked = rx.await.ok().and_then(Result::ok).flatten().and_then(|mut v| v.drain(..).next());
        let Some(path) = picked else {
            svc.update(cx, |s, cx| {
                let _ = s.send_surface_event(surface_id, json!({ "action": on_result, "pickId": pick_id, "cancelled": true }), false, cx);
            });
            return;
        };
        let display = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned());
        // What the path is, off the UI thread.
        let kind_path = path.clone();
        let (is_dir, is_file) = cx.background_spawn(async move { (kind_path.is_dir(), kind_path.is_file()) }).await;
        let msg = match pick_problem(is_dir, is_file, directory, &filters, &path) {
            Some(error) => json!({ "action": on_result, "pickId": pick_id, "error": error }),
            None => {
                let grant_task = svc.update(cx, |s, cx| s.grant_folder_or_file(&ext_id, &pick_id, path, None, None, cx));
                pick_result_msg(&on_result, &pick_id, &display, grant_task.await)
            }
        };
        svc.update(cx, |s, cx| {
            let _ = s.send_surface_event(surface_id, msg, true, cx);
        });
    })
    .detach();
}

/// The `action` of the message that answers the `http` effect `request_id`.
pub fn http_result_action(request_id: &str) -> String {
    format!("http:{request_id}")
}

/// The message that answers an `http` effect: `{ ok, status, headers, body,
/// url }`, or `{ ok: false, error }`.
pub fn http_result_msg(request_id: &str, result: Result<Value, String>) -> Value {
    let mut msg = json!({ "action": http_result_action(request_id), "requestId": request_id });
    let fields = match result {
        Ok(resp) => {
            let status = resp.get("status").and_then(Value::as_u64).unwrap_or(0);
            json!({
                "ok": (200..300).contains(&status),
                "status": status,
                "headers": resp.get("headers").cloned().unwrap_or_else(|| json!({})),
                "body": resp.get("body").cloned().unwrap_or(Value::Null),
                "url": resp.get("url").cloned().unwrap_or(Value::Null),
            })
        }
        Err(error) => json!({ "ok": false, "error": error }),
    };
    if let (Some(m), Some(f)) = (msg.as_object_mut(), fields.as_object()) {
        m.extend(f.clone());
    }
    msg
}

fn execute_effect(surface_id: ActiveSurfaceId, ext_id: &str, effect: HuiEffect, svc: &Entity<ExtensionsService>, cx: &mut App) {
    match effect {
        HuiEffect::PickFolder { pick_id, on_result } => {
            trigger_path_pick(surface_id, ext_id.to_owned(), pick_id, true, on_result, svc.clone(), cx);
        }
        HuiEffect::PickFile { pick_id, on_result, filters } => {
            trigger_path_pick_with(surface_id, ext_id.to_owned(), pick_id, false, filters, on_result, svc.clone(), cx);
        }
        HuiEffect::AuthWebSignIn { login_id, on_complete } => {
            let read = svc.read(cx);
            let spec = read.installed_ext(ext_id).and_then(|e| e.manifest.as_ref()).and_then(|m| {
                m.permissions.auth.web_login.iter().find(|w| w.id == login_id).map(|w| WebLoginRequest {
                    login_id: w.id.clone(),
                    start_url: w.start.clone(),
                    done_url: w.done.clone(),
                    session_for: w.session_for.clone(),
                })
            });
            let data_paths = read.data_paths().clone();
            let manager = read.manager().cloned();
            let (Some(spec), Some(manager)) = (spec, manager) else {
                svc.update(cx, |s, cx| {
                    let _ = s.send_surface_event(
                        surface_id,
                        json!({ "action": on_complete, "loginId": login_id, "ok": false, "error": "web login is not declared" }),
                        false,
                        cx,
                    );
                });
                return;
            };
            let ext_name = ext_display_name(ext_id);
            let task = spawn_web_login(ext_id.to_owned(), ext_name, spec, data_paths, manager, cx);
            let svc = svc.clone();
            cx.spawn(async move |cx| {
                let outcome = task.await;
                // The user finished the sign-in herself: that is a gesture.
                let gesture = matches!(outcome, WebLoginOutcome::SignedIn { .. });
                let msg = match outcome {
                    WebLoginOutcome::SignedIn { count } => {
                        json!({ "action": on_complete, "loginId": login_id, "ok": true, "cookies": count })
                    }
                    WebLoginOutcome::Cancelled => {
                        json!({ "action": on_complete, "loginId": login_id, "ok": false, "cancelled": true })
                    }
                    WebLoginOutcome::Failed(err) => {
                        json!({ "action": on_complete, "loginId": login_id, "ok": false, "error": err })
                    }
                };
                svc.update(cx, |s, cx| {
                    let _ = s.send_surface_event(surface_id, msg, gesture, cx);
                });
            })
            .detach();
        }
        HuiEffect::Schedule { delay_ms, action } => {
            let delay = Duration::from_millis(delay_ms.min(MAX_SCHEDULE_MS));
            let svc = svc.clone();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(delay).await;
                svc.update(cx, |s, cx| {
                    if s.surface(surface_id).is_some() {
                        let _ = s.send_surface_event(surface_id, json!({ "action": action }), false, cx);
                    }
                });
            })
            .detach();
        }
        HuiEffect::StartJob { job_id, handler, args } => {
            let ext_id = ext_id.to_owned();
            let ext_name = ext_display_name(&ext_id);
            register_active_job(ActiveExtJob {
                ext_id: ext_id.clone(),
                ext_name: ext_name.clone(),
                job_id: job_id.clone(),
                label: handler.clone(),
            });
            let manager = svc.read(cx).manager().cloned();
            let svc = svc.clone();
            cx.spawn(async move |cx| {
                let result = match manager {
                    Some(m) => {
                        let (eid, h) = (ext_id.clone(), handler.clone());
                        cx.background_spawn(async move {
                            m.invoke(&eid, &h, args, heronite_ext::supervisor::InvokeOptions::job()).map_err(|e| e.to_string())
                        })
                        .await
                    }
                    None => Err("extensions are disabled".into()),
                };
                finish_active_job(&ext_id, &job_id);
                svc.update(cx, |s, cx| {
                    if s.surface(surface_id).is_some() {
                        let msg = match result {
                            Ok(val) => json!({ "action": format!("job:{job_id}"), "jobId": job_id, "ok": true, "result": val }),
                            Err(err) => json!({ "action": format!("job:{job_id}"), "jobId": job_id, "ok": false, "error": err }),
                        };
                        let _ = s.send_surface_event(surface_id, msg, false, cx);
                    }
                    cx.emit(extensions::ExtensionsEvent::Changed);
                    cx.notify();
                });
            })
            .detach();
        }
        HuiEffect::Http { request_id, method, url, headers, body, local, .. } => {
            let manager = svc.read(cx).manager().cloned();
            let ext_id = ext_id.to_owned();
            let svc = svc.clone();
            cx.spawn(async move |cx| {
                let result = match manager {
                    _ if local => Err("a surface cannot reach the local network".to_owned()),
                    None => Err("extensions are disabled".to_owned()),
                    Some(m) => {
                        let request = json!({ "url": url, "method": method, "headers": headers, "body": body });
                        cx.background_spawn(async move { m.broker().effect_http(&ext_id, request) }).await
                    }
                };
                let msg = http_result_msg(&request_id, result);
                svc.update(cx, |s, cx| {
                    let _ = s.send_surface_event(surface_id, msg, false, cx);
                });
            })
            .detach();
        }
        HuiEffect::MoveDir { move_id, src_handle, src_rel, dest_handle, dest_name, on_progress, on_done } => {
            let req = MoveRequest { move_id, src_handle, src_rel, dest_handle, dest_name, on_progress, on_done };
            start_move(surface_id, ext_id, req, svc, cx);
        }
        // Handled immediately by `ExtensionsService::apply_effects`.
        HuiEffect::Toast { .. }
        | HuiEffect::Close
        | HuiEffect::Navigate { .. }
        | HuiEffect::OpenMetadataEditor { .. }
        | HuiEffect::OpenCovers { .. }
        | HuiEffect::OpenGameSettings { .. }
        | HuiEffect::OpenSurface { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use heronite_ext::{GrantedPick, HandleId};

    use super::{http_result_msg, parse_captured_cookies, pick_problem, pick_result_msg};

    #[test]
    fn a_parent_pick_answers_the_file_inside_the_granted_folder() {
        let own = GrantedPick { handle: HandleId("h1".into()), rel: None };
        let msg = pick_result_msg("picked", "exe", "game.exe", Ok(own));
        assert_eq!(msg, json!({ "action": "picked", "pickId": "exe", "handleId": "h1", "display": "game.exe" }));
        let parent = GrantedPick { handle: HandleId("h2".into()), rel: Some("game.exe".into()) };
        let msg = pick_result_msg("picked", "exe", "game.exe", Ok(parent));
        assert_eq!(msg, json!({ "action": "picked", "pickId": "exe", "handleId": "h2", "rel": "game.exe", "display": "game.exe" }));
        let err = pick_result_msg("picked", "exe", "game.exe", Err("the file is directly in your home folder".into()));
        assert_eq!(err, json!({ "action": "picked", "pickId": "exe", "error": "the file is directly in your home folder" }));
    }

    #[test]
    fn a_pick_must_be_of_the_kind_asked() {
        let p = Path::new("/x/save.JSON");
        assert!(pick_problem(false, true, false, &[], p).is_none());
        assert!(pick_problem(false, true, false, &["json".into()], p).is_none());
        assert!(pick_problem(false, true, false, &[".json".into()], p).is_none());
        assert!(pick_problem(false, true, false, &["png".into(), "jpg".into()], p).is_some());
        assert!(pick_problem(true, false, false, &[], Path::new("/x")).is_some(), "a folder for a file pick");
        assert!(pick_problem(false, true, true, &[], p).is_some(), "a file for a folder pick");
        assert!(pick_problem(true, false, true, &[], Path::new("/x")).is_none());
    }

    #[test]
    fn http_answers_carry_the_outcome() {
        let ok = http_result_msg("r1", Ok(json!({ "status": 200, "headers": { "a": "b" }, "body": "hi", "url": "https://x/" })));
        assert_eq!(ok["action"], "http:r1");
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["status"], 200);
        assert_eq!(ok["body"], "hi");
        let not_found = http_result_msg("r2", Ok(json!({ "status": 404, "headers": {}, "body": "" })));
        assert_eq!(not_found["ok"], false);
        assert_eq!(not_found["status"], 404);
        let err = http_result_msg("r3", Err("host not allowed".into()));
        assert_eq!(err["ok"], false);
        assert_eq!(err["error"], "host not allowed");
        assert!(err.get("status").is_none());
    }

    #[test]
    fn parse_captured_cookies_maps_fields_and_skips_empty_names() {
        let json = r#"{"cookies":[
            {"name":"sid","value":"abc","domain":"example.com","path":"/app","secure":true,"http_only":true},
            {"name":"","value":"ignored","domain":"example.com"}
        ]}"#;
        let out = parse_captured_cookies(json).expect("valid payload");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "sid");
        assert_eq!(out[0].value, "abc");
        assert_eq!(out[0].domain.as_deref(), Some("example.com"));
        assert_eq!(out[0].path, "/app");
        assert!(out[0].secure);
        assert!(out[0].http_only);
    }

    #[test]
    fn parse_captured_cookies_applies_sensible_defaults() {
        let json = r#"{"cookies":[{"name":"tok","value":"xyz","httpOnly":true}]}"#;
        let out = parse_captured_cookies(json).expect("valid payload");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].domain, None);
        assert_eq!(out[0].path, "/");
        assert!(out[0].secure);
        assert!(out[0].http_only);
    }
}
