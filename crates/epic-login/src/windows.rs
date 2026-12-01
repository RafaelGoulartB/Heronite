//! The login window on Windows: a plain Win32 window holding a WebView2 view
//! (wry's Windows backend), with the same command line, output and exit
//! statuses as the WebKitGTK window of Linux.
//!
//! * The WebView2 runtime is looked for first; without it the helper exits
//!   with [`NO_WEBVIEW`] and the app points the user to it or to the browser
//!   method.
//! * WebView2 keeps its files in a user data folder, by default next to the
//!   exe (read-only in an installed copy). It goes under Heronite's cache
//!   folder instead (inside the folder of a portable copy). The view is
//!   InPrivate like the Linux one is incognito: no cookie or session is kept
//!   from one login to the next.
//! * GOG, Amazon, Xbox and EA get WebView2's own user agent, the one of
//!   Microsoft Edge on Windows (they refuse unknown web views); Epic gets its
//!   launcher's.
//! * A popup a page opens ("Sign in with Google") gets a window of the
//!   helper's own, over the login window, closed with it or when the page
//!   closes itself; left to WebView2, it would outlive the helper.
//! * The window closes with the program that started it (the app quitting),
//!   as `PR_SET_PDEATHSIG` makes it on Linux.

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::num::NonZeroIsize;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;

use windows_sys::core::{w, PCWSTR};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_CLASS_ALREADY_EXISTS, FILETIME, HANDLE, HWND, LPARAM, LRESULT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, COLOR_WINDOW, HBRUSH, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetProcessTimes, OpenProcess, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow, GetParent, GetWindowRect, LoadCursorW,
    LoadImageW, MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow, SetTimer,
    SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, IDC_ARROW, IMAGE_ICON, LR_DEFAULTCOLOR, MINMAXINFO,
    MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SWP_NOACTIVATE, SWP_NOZORDER,
    SW_HIDE, SW_SHOWNORMAL, WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_GETMINMAXINFO, WM_PARENTNOTIFY, WM_QUIT, WM_TIMER, WNDCLASSEXW,
    WS_OVERLAPPEDWINDOW,
};
use wry::raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use wry::{
    NewWindowFeatures, NewWindowResponse, PageLoadEvent, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows,
};

use super::{
    code_from_page_text, ea_cookies_json, ea_page, ea_token_in, ext_cookies_json, ext_window_title, parse_args, CapturedCookie, EaPage,
    ExtConfig, Store, CLOSED, EA_COOKIES_URL, EA_DONE, EA_MAX_RETURNS, EA_READ_SCRIPT, EA_TOKEN_URL, EPIC_USER_AGENT, EXT_DONE,
};

/// Exit status when the WebView2 runtime is not installed (the app tells the
/// user to install it or use the browser method).
const NO_WEBVIEW: i32 = 5;
/// Exit status for a bad command line or a window that could not be made.
const FAILED: i32 = 2;

/// A code arrived: the window procedure quits the message loop with 0.
const WM_LOGIN_DONE: u32 = WM_APP + 1;
/// `--smoke`: how long the window stays open.
const SMOKE_TIMER: usize = 1;
const SMOKE_MS: u32 = 15_000;
/// `--store ext`: periodic check for `--done-cookie` or a matched `--done-prefix`.
const EXT_POLL_TIMER: usize = 2;
const EXT_POLL_MS: u32 = 700;

/// The window's client area at 100 % scale; the smallest it can be resized to.
const SIZE: (i32, i32) = (520, 720);
const MIN_SIZE: (i32, i32) = (360, 420);
/// A popup's client area when the page does not ask for a size.
const POPUP_SIZE: (i32, i32) = (500, 640);

thread_local! {
    /// The login window.
    static MAIN: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
    /// The popups the pages opened: their window and view.
    static POPUPS: RefCell<Vec<(HWND, WebView)>> = const { RefCell::new(Vec::new()) };
}

const SMOKE_PAGE: &str = "<html><body style='font-family:\"Segoe UI\",sans-serif;background:#222;color:#eee'><h2>Login helper</h2><p>Smoke test page.</p></body></html>";

/// The user agent of `store`'s page; `None` keeps WebView2's own (Microsoft
/// Edge's, with the matching client hints).
fn user_agent(store: Store) -> Option<&'static str> {
    match store {
        Store::Epic => Some(EPIC_USER_AGENT),
        Store::Gog | Store::Amazon | Store::Xbox | Store::Ea | Store::Ext => None,
    }
}

fn set_window_title(hwnd: HWND, title: &str) {
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    // SAFETY: our window handle; a stale handle simply fails.
    unsafe { SetWindowTextW(hwnd, title.as_ptr()) };
}

pub(crate) fn main() -> ! {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let smoke = args.iter().any(|a| a == "--smoke");
    let config = match parse_args(&args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(FAILED);
        }
    };
    let store = config.store;
    let start_url = config.url.clone();
    let ext = config.ext.clone();
    let initial_title = config.initial_title();

    if let Some(ref ext) = ext {
        if let Err(e) = std::fs::create_dir_all(&ext.profile) {
            eprintln!("could not create profile directory {}: {e}", ext.profile.display());
            std::process::exit(FAILED);
        }
    }

    match wry::webview_version() {
        Ok(version) => eprintln!("WebView2 runtime {version}"),
        Err(e) => {
            eprintln!("the Microsoft Edge WebView2 Runtime is not installed ({e})");
            std::process::exit(NO_WEBVIEW);
        }
    }
    let parent = Parent::watch();

    let hwnd = match create_window(&initial_title, SIZE, None) {
        Ok(hwnd) => hwnd,
        Err(e) => {
            eprintln!("could not create the window: {e}");
            std::process::exit(FAILED);
        }
    };
    MAIN.set(hwnd);
    let data_dir = match ext.as_ref() {
        Some(ext) => ext.profile.clone(),
        None => data_folder(),
    };
    let mut context = WebContext::new(Some(data_dir));

    let (tx, rx) = mpsc::channel::<String>();
    // A code: keep it and tell the loop (from any thread; handles are not
    // `Send`, their value is).
    let hwnd_value = hwnd as isize;
    // Once: a second quit would cancel the cookie read after the loop.
    let sent = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = move |code: String| {
        if sent.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let _ = tx.send(code);
        // SAFETY: posting to a window of this process; a stale handle only fails.
        unsafe { PostMessageW(hwnd_value as HWND, WM_LOGIN_DONE, 0, 0) };
    };
    let view: Rc<RefCell<Option<WebView>>> = Rc::default();
    let ext_prefix_hit = Rc::new(Cell::new(false));

    let done_nav = done.clone();
    let done_popup = done.clone();
    let ext_nav = ext.clone();
    let hit_nav = ext_prefix_hit.clone();
    let ext_popup = ext.clone();
    let hit_popup = ext_prefix_hit.clone();
    let mut builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_incognito(true)
        // The page that carries the code is not loaded: take the code and stop there.
        .with_navigation_handler(move |url| {
            if let Some(ref ext) = ext_nav {
                set_window_title(hwnd_value as HWND, &ext_window_title(ext.title.as_deref(), &url));
                if ext.matches_done_prefix(&url) {
                    hit_nav.set(true);
                }
                return true;
            }
            match store.code_from_url(&url) {
                Some(code) => {
                    done_nav(code);
                    false
                }
                None => true,
            }
        })
        // "Sign in with Google" and the like may open a popup.
        .with_new_window_req_handler(move |_, features| {
            open_popup(store, ext_popup.clone(), hit_popup.clone(), features, done_popup.clone())
        });
    if let Some(agent) = user_agent(store) {
        builder = builder.with_user_agent(agent);
    }
    builder = if smoke { builder.with_html(SMOKE_PAGE) } else { builder.with_url(&start_url) };
    let page_view = view.clone();
    let ea_returns = Cell::new(0u32);
    let ext_load = ext.clone();
    let hit_load = ext_prefix_hit.clone();
    let done_load = done.clone();
    let built = builder
        .with_on_page_load_handler(move |event, url| {
            if !matches!(event, PageLoadEvent::Finished) {
                return;
            }
            if smoke {
                println!("SMOKE-READY");
                let _ = std::io::stdout().flush();
                return;
            }
            if let Some(ref ext) = ext_load {
                set_window_title(hwnd_value as HWND, &ext_window_title(ext.title.as_deref(), &url));
                if (ext.matches_done_prefix(&url) || hit_load.get()) && ext.done_cookie.is_none() {
                    done_load(EXT_DONE.to_string());
                }
                return;
            }
            if let Some(code) = store.code_from_url(&url) {
                done_load(code);
                return;
            }
            // EA answers its token as JSON on connect/auth; another page of
            // its site (after the sign-in) asks it there.
            if store == Store::Ea {
                match ea_page(&url) {
                    EaPage::Token => {
                        if let Some(view) = page_view.borrow().as_ref() {
                            let done = done_load.clone();
                            let _ = view.evaluate_script_with_callback(EA_READ_SCRIPT, move |text| {
                                if ea_token_in(&text) {
                                    done(EA_DONE.to_string());
                                }
                            });
                        }
                    }
                    EaPage::Elsewhere if ea_returns.get() < EA_MAX_RETURNS => {
                        ea_returns.set(ea_returns.get() + 1);
                        if let Some(view) = page_view.borrow().as_ref() {
                            let _ = view.load_url(EA_TOKEN_URL);
                        }
                    }
                    _ => {}
                }
                return;
            }
            // Epic's JSON page of /id/api/redirect shows the code as text
            // (in a <pre> of its own when Edge's JSON viewer formats it).
            if store == Store::Epic && url.contains("/id/api/redirect") {
                if let Some(view) = page_view.borrow().as_ref() {
                    let done = done_load.clone();
                    let _ = view.evaluate_script_with_callback(
                        "(function(){var p=document.querySelector('pre');return p?p.innerText:(document.body?document.body.innerText:'');})()",
                        move |text| {
                            if let Some(code) = code_from_page_text(&text).or_else(|| json_in(&text).as_deref().and_then(code_from_page_text)) {
                                done(code);
                            }
                        },
                    );
                }
            }
        })
        .build(&Window(hwnd));
    match built {
        Ok(webview) => *view.borrow_mut() = Some(webview),
        Err(e) => {
            eprintln!("could not create the web view: {e}");
            // SAFETY: our window, destroyed once.
            unsafe { DestroyWindow(hwnd) };
            std::process::exit(FAILED);
        }
    }

    // SAFETY: our window.
    unsafe {
        ShowWindow(hwnd, SW_SHOWNORMAL);
        // Allowed: the app that started it is in the foreground.
        SetForegroundWindow(hwnd);
        if smoke {
            SetTimer(hwnd, SMOKE_TIMER, SMOKE_MS, None);
        } else if store == Store::Ext {
            SetTimer(hwnd, EXT_POLL_TIMER, EXT_POLL_MS, None);
        }
    }

    let poll_view = view.clone();
    let ext_poll = ext.clone();
    let hit_poll = ext_prefix_hit.clone();
    let done_poll = done.clone();
    let mut status = run_loop(parent.as_ref().map(|p| p.0), || {
        let Some(ref ext) = ext_poll else { return };
        if let Some(ref cookie_name) = ext.done_cookie {
            if let Some(v) = poll_view.borrow().as_ref() {
                if let Ok(cookies) = v.cookies_for_url(&ext.cookies_url()) {
                    if cookies.iter().any(|c| c.name() == cookie_name && !c.value().is_empty()) {
                        done_poll(EXT_DONE.to_string());
                    }
                }
            }
        } else if hit_poll.get() {
            done_poll(EXT_DONE.to_string());
        }
    });
    let mut code = rx.try_recv().ok();
    if let Some(ref ext) = ext {
        if code.is_some() {
            // SAFETY: our window.
            unsafe { ShowWindow(hwnd, SW_HIDE) };
            let cookies = view.borrow().as_ref().map(|v| v.cookies_for_url(&ext.cookies_url()));
            code = match cookies {
                Some(Ok(c)) => {
                    let captured: Vec<CapturedCookie> = c
                        .iter()
                        .map(|c| CapturedCookie {
                            name: c.name().to_string(),
                            value: c.value().to_string(),
                            domain: c.domain().map(str::to_string),
                            path: c.path().map(str::to_string),
                            secure: c.secure(),
                            http_only: c.http_only(),
                        })
                        .collect();
                    Some(ext_cookies_json(&captured))
                }
                other => {
                    let why = match other {
                        Some(Err(e)) => e.to_string(),
                        None => "no view".into(),
                        Some(Ok(_)) => unreachable!(),
                    };
                    eprintln!("could not read cookies for {} ({why})", ext.cookies_for);
                    status = 1;
                    None
                }
            };
        }
    }
    // EA's token came: what is handed over is the session, the view's
    // cookies. The window goes first: a close meanwhile would end the read.
    if store == Store::Ea && code.is_some() {
        // SAFETY: our window.
        unsafe { ShowWindow(hwnd, SW_HIDE) };
        let cookies = view.borrow().as_ref().map(|v| v.cookies_for_url(EA_COOKIES_URL));
        code = match cookies {
            Some(Ok(c)) if !c.is_empty() => Some(ea_cookies_json(c.iter().map(|c| (c.name(), c.value())))),
            other => {
                let why = match other {
                    Some(Err(e)) => e.to_string(),
                    Some(Ok(_)) => "none set".into(),
                    None => "no view".into(),
                };
                eprintln!("no EA cookies after the sign-in ({why})");
                status = 1;
                None
            }
        };
    }
    // The views first (they close their WebView2 processes), then the windows.
    for (popup, view) in POPUPS.take() {
        drop(view);
        // SAFETY: a popup window of ours, destroyed once.
        unsafe { DestroyWindow(popup) };
    }
    drop(view.borrow_mut().take());
    // SAFETY: our window, destroyed once.
    unsafe { DestroyWindow(hwnd) };
    drop(parent);
    // A code wins over a close that came right after it.
    if let Some(code) = code {
        println!("{code}");
        let _ = std::io::stdout().flush();
        std::process::exit(0);
    }
    std::process::exit(status);
}

/// Opens the popup a page asked for in a window of ours, over the login
/// window, with a view of the same WebView2 environment and InPrivate
/// profile (WebView2 needs both). A code it navigates to counts too.
fn open_popup(
    store: Store,
    ext: Option<ExtConfig>,
    ext_prefix_hit: Rc<Cell<bool>>,
    features: NewWindowFeatures,
    done: impl Fn(String) + Clone + 'static,
) -> NewWindowResponse {
    let size = features.size.map(|s| (s.width as i32, s.height as i32)).filter(|&(w, h)| w >= 200 && h >= 200).unwrap_or(POPUP_SIZE);
    let hwnd = match create_window("", size, Some(MAIN.get())) {
        Ok(hwnd) => hwnd,
        Err(e) => {
            eprintln!("could not open a popup window: {e}");
            return NewWindowResponse::Deny;
        }
    };
    let hwnd_value = hwnd as isize;
    let mut builder = WebViewBuilder::new()
        .with_environment(features.opener.environment)
        .with_incognito(true)
        .with_navigation_handler(move |url| {
            if let Some(ref ext) = ext {
                set_window_title(hwnd_value as HWND, &ext_window_title(ext.title.as_deref(), &url));
                if ext.matches_done_prefix(&url) {
                    ext_prefix_hit.set(true);
                }
                return true;
            }
            match store.code_from_url(&url) {
                Some(code) => {
                    done(code);
                    false
                }
                None => true,
            }
        })
        .with_document_title_changed_handler(move |title| {
            if store == Store::Ext {
                return;
            }
            set_window_title(hwnd_value as HWND, &title);
        })
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
    if let Some(agent) = user_agent(store) {
        builder = builder.with_user_agent(agent);
    }
    match builder.build(&Window(hwnd)) {
        Ok(view) => {
            let webview = view.webview();
            POPUPS.with_borrow_mut(|popups| popups.push((hwnd, view)));
            // SAFETY: our popup window.
            unsafe { ShowWindow(hwnd, SW_SHOWNORMAL) };
            NewWindowResponse::Create { webview }
        }
        Err(e) => {
            eprintln!("could not open a popup: {e}");
            // SAFETY: our popup window, destroyed once.
            unsafe { DestroyWindow(hwnd) };
            NewWindowResponse::Deny
        }
    }
}

/// Closes popup `hwnd` and its view.
fn close_popup(hwnd: HWND) {
    let view = POPUPS.with_borrow_mut(|popups| popups.iter().position(|(h, _)| *h == hwnd).map(|i| popups.remove(i).1));
    if let Some(view) = view {
        drop(view);
        // SAFETY: a popup window of ours, destroyed once (it left the list).
        unsafe { DestroyWindow(hwnd) };
    }
}

/// The JSON object in `text` (Edge's JSON viewer may add text around it),
/// for [`code_from_page_text`].
fn json_in(text: &str) -> Option<String> {
    let text = serde_json::from_str::<String>(text).unwrap_or_else(|_| text.to_string());
    let (start, end) = (text.find('{')?, text.rfind('}')?);
    (start < end).then(|| text[start..=end].to_string())
}

/// Runs the window's messages until the loop is told to quit (its status:
/// 0 with a code, [`CLOSED`] when the user closed the window) or the
/// program that started the helper exits ([`CLOSED`] too).
fn run_loop(parent: Option<HANDLE>, mut on_ext_poll: impl FnMut()) -> i32 {
    let handles: Vec<HANDLE> = parent.into_iter().collect();
    loop {
        // SAFETY: the handles stay open while we wait.
        let woke =
            unsafe { MsgWaitForMultipleObjectsEx(handles.len() as u32, handles.as_ptr(), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        if !handles.is_empty() && woke == WAIT_OBJECT_0 {
            eprintln!("the program that opened the login window exited");
            return CLOSED;
        }
        // SAFETY: zeroed is a valid MSG.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: `msg` is ours to fill.
        while unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            if msg.message == WM_QUIT {
                return msg.wParam as i32;
            }
            if msg.message == WM_TIMER && msg.wParam == EXT_POLL_TIMER {
                on_ext_poll();
                continue;
            }
            // SAFETY: a message we just took from the queue.
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // The login window is destroyed after the loop, once its view is gone.
        WM_CLOSE if hwnd == MAIN.get() => {
            PostQuitMessage(CLOSED);
            0
        }
        WM_CLOSE => {
            close_popup(hwnd);
            0
        }
        // The page of a popup closed itself (`window.close()`): wry destroyed
        // the view's own child window.
        WM_PARENTNOTIFY if hwnd != MAIN.get() && (wparam & 0xffff) as u32 == WM_DESTROY && GetParent(lparam as HWND) == hwnd => {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
            0
        }
        WM_LOGIN_DONE => {
            PostQuitMessage(0);
            0
        }
        WM_TIMER if wparam == SMOKE_TIMER => {
            PostQuitMessage(0);
            0
        }
        // Moved to a monitor of another scale: take the size Windows suggests.
        WM_DPICHANGED => {
            let r = &*(lparam as *const RECT);
            SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            0
        }
        WM_GETMINMAXINFO => {
            let dpi = GetDpiForWindow(hwnd);
            if dpi != 0 {
                let (w, h) = outer_size(MIN_SIZE, dpi);
                let info = &mut *(lparam as *mut MINMAXINFO);
                info.ptMinTrackSize.x = w;
                info.ptMinTrackSize.y = h;
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// The window size for a client area of `size` (at 100 %) at `dpi`.
fn outer_size(size: (i32, i32), dpi: u32) -> (i32, i32) {
    let scale = |v: i32| (v as i64 * dpi as i64 / 96) as i32;
    let mut rect = RECT { left: 0, top: 0, right: scale(size.0), bottom: scale(size.1) };
    // SAFETY: `rect` is ours.
    unsafe { AdjustWindowRectExForDpi(&mut rect, WS_OVERLAPPEDWINDOW, 0, 0, dpi) };
    (rect.right - rect.left, rect.bottom - rect.top)
}

/// A top-level window, hidden, for a client area of `size` (at 100 %) at the
/// scale of its monitor: the login window centred on the monitor of the
/// window in the foreground (the app's), a popup centred over its `owner`.
fn create_window(title: &str, size: (i32, i32), owner: Option<HWND>) -> Result<HWND, std::io::Error> {
    // SAFETY: plain Win32 calls on values we own; failures are checked.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let monitor = MonitorFromWindow(owner.unwrap_or_else(|| GetForegroundWindow()), MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut dpi_y) = (96, 96);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) != 0 {
            dpi = 96;
        }
        let work = info.rcWork;
        let (work_w, work_h) = (work.right - work.left, work.bottom - work.top);
        let (w, h) = outer_size(size, dpi);
        let (w, h) = if work_w > 0 && work_h > 0 { (w.min(work_w), h.min(work_h)) } else { (w, h) };
        let mut around = work;
        if let Some(owner) = owner {
            GetWindowRect(owner, &mut around);
        }
        let x = (around.left + (around.right - around.left - w) / 2).clamp(work.left, (work.right - w).max(work.left));
        let y = (around.top + (around.bottom - around.top - h) / 2).clamp(work.top, (work.bottom - h).max(work.top));

        // Heronite's icon (resource 1, see build.rs), at the sizes of this scale.
        let icon = |cx, cy| {
            LoadImageW(instance, 1 as PCWSTR, IMAGE_ICON, GetSystemMetricsForDpi(cx, dpi), GetSystemMetricsForDpi(cy, dpi), LR_DEFAULTCOLOR)
        };
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: icon(SM_CXICON, SM_CYICON),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_WINDOW + 1) as usize as HBRUSH,
            lpszMenuName: std::ptr::null(),
            lpszClassName: w!("HeroniteLoginWindow"),
            hIconSm: icon(SM_CXSMICON, SM_CYSMICON),
        };
        if RegisterClassExW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(std::io::Error::last_os_error());
        }
        let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let hwnd = CreateWindowExW(
            0,
            class.lpszClassName,
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            x,
            y,
            w,
            h,
            // A popup is owned by the login window: always over it.
            owner.unwrap_or(std::ptr::null_mut()),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        if apps_use_dark_theme() {
            let on: i32 = 1;
            DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, (&on as *const i32).cast(), 4);
        }
        Ok(hwnd)
    }
}

/// Whether Windows is set to dark mode for apps (the title bar follows it).
fn apps_use_dark_theme() -> bool {
    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: a DWORD read into `value`, whose size `size` gives.
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    err == 0 && value == 0
}

/// WebView2's user data folder: `login-webview` in Heronite's cache folder
/// (`%LOCALAPPDATA%\heronite\cache`, or `cache` of a portable copy), else in
/// the user's temp folder.
fn data_folder() -> PathBuf {
    let cache = heronite_platform::dirs::cache("heronite").map(|d| d.join("login-webview"));
    let temp = heronite_platform::dirs::user_temp("heronite-login-webview");
    cache.into_iter().find(|d| std::fs::create_dir_all(d).is_ok()).unwrap_or(temp)
}

/// The top-level window, for wry.
struct Window(HWND);

impl HasWindowHandle for Window {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let hwnd = NonZeroIsize::new(self.0 as isize).ok_or(HandleError::Unavailable)?;
        let raw = RawWindowHandle::Win32(Win32WindowHandle::new(hwnd));
        // SAFETY: the window outlives the view (destroyed after it).
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

/// The program that started the helper (the app), to close with it.
struct Parent(HANDLE);

impl Parent {
    /// The parent process, unless it is already gone (its id may then
    /// belong to a newer process: one started after us is not our parent).
    fn watch() -> Option<Self> {
        let pid = parent_pid()?;
        // SAFETY: a handle we close in `drop`; null is a failure.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let parent = Self(handle);
        // SAFETY: the pseudo handle of this process and an open one.
        let (ours, theirs) = unsafe { (started(GetCurrentProcess()), started(parent.0)) };
        match (ours, theirs) {
            (Some(ours), Some(theirs)) if theirs <= ours => Some(parent),
            _ => None,
        }
    }
}

impl Drop for Parent {
    fn drop(&mut self) {
        // SAFETY: our handle, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// When `process` started (100 ns since 1601).
unsafe fn started(process: HANDLE) -> Option<u64> {
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    if GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) == 0 {
        return None;
    }
    Some((created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64)
}

/// The id of the process that started this one.
fn parent_pid() -> Option<u32> {
    // SAFETY: a snapshot handle we close; the entry is sized for the API.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return None;
        }
        let me = GetCurrentProcessId();
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        let mut ok = Process32FirstW(snap, &mut entry) != 0;
        while ok {
            if entry.th32ProcessID == me {
                found = Some(entry.th32ParentProcessID);
                break;
            }
            ok = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        found.filter(|&pid| pid != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_found_in_viewer_text() {
        let page = r#"Pretty-print {"redirectUrl":"https://localhost/launcher/authorized?code=x","authorizationCode":"thecode"}"#;
        assert_eq!(json_in(page).as_deref().and_then(code_from_page_text).as_deref(), Some("thecode"));
        let encoded = serde_json::to_string(page).unwrap();
        assert_eq!(json_in(&encoded).as_deref().and_then(code_from_page_text).as_deref(), Some("thecode"));
        assert_eq!(json_in("no json here"), None);
    }

    #[test]
    fn the_window_grows_with_the_scale() {
        let (w100, h100) = outer_size(SIZE, 96);
        let (w150, h150) = outer_size(SIZE, 144);
        assert!(w100 >= SIZE.0 && h100 >= SIZE.1);
        assert!(w150 >= SIZE.0 * 3 / 2 && h150 >= SIZE.1 * 3 / 2);
    }
}
