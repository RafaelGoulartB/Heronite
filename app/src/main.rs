// A windowed app on Windows: no console window opens with it. Debug builds
// keep theirs for the log; release builds log to the file only.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod assets;
mod collection;
mod console;
mod diagnosis;
mod dialogs;
mod env;
mod icons;
mod images;
mod language;
mod overlay;
mod pages;
mod quick_launch;
mod runtime;
mod services;
mod system;
mod theme;
mod ui;

use std::time::Instant;

use gpui_kit::*;

fn main() {
    // First: on Windows this program may be started again only to send a
    // helper (legendary, gogdl, nile) the Ctrl+C that asks it to stop.
    heronite_platform::process::init_stop_helper();
    // `--display-probe`: print the displays and exit, touching nothing else.
    if system::cli::wants_display_probe(std::env::args_os().skip(1)) {
        heronite_platform::process::attach_parent_console();
        println!("{}", heronite_display::probe_json());
        return;
    }
    // `theme new|check|pack ...`: a theme author's tools, headless.
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if system::cli::wants_theme_command(&args) {
            heronite_platform::process::attach_parent_console();
            std::process::exit(system::cli::run_theme_command(&args[1..]));
        }
    }
    // `ext new|check|pack|list ...`: an extension author's tools, headless.
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if system::cli::wants_ext_command(&args) {
            heronite_platform::process::attach_parent_console();
            std::process::exit(system::cli::run_ext_command(&args[1..]));
        }
    }
    let started = Instant::now();
    tune_allocator();
    // A restore asked for before a restart: copied before anything reads the
    // data or the app state (the language included).
    let restored = {
        let data_paths = heronite_data::DataPaths::detect();
        heronite_backup::restore::apply_pending(&data_paths, &heronite_data::AppPaths::for_data(&data_paths))
    };
    // First, so even the migration's error is in the user's language (only
    // reads a file).
    language::init(&heronite_data::AppPaths::for_data(&heronite_data::DataPaths::detect()));
    // Before anything (the logger included) creates the data folder.
    let migration = migrate_from_heroic();
    env_logger_init();
    log::info!("interface language: {}", heronite_i18n::current().code());
    // Sets an environment variable: before the app starts its threads.
    system::interface_gpu::apply(&heronite_data::AppPaths::for_data(&heronite_data::DataPaths::detect()));
    if let Some(result) = &restored {
        match result {
            Ok(r) => log::info!("restored {:?} from {}: {} files written, {} removed", r.parts, r.snapshot.display(), r.written, r.removed),
            Err(e) => log::error!("restoring a backup failed: {e:#}"),
        }
        services::upkeep::set_restore_result(result);
    }
    match migration {
        heronite_data::migrate::Outcome::Migrated(r) => log::info!(
            "copied the Heroic setup into the data folder: {} files, {} MB, {} files with rewritten paths, legendary from {:?}",
            r.files,
            r.bytes / 1_000_000,
            r.rewritten,
            r.legendary
        ),
        heronite_data::migrate::Outcome::Fresh => log::info!("new data folder"),
        heronite_data::migrate::Outcome::NotNeeded => {}
    }

    let cli = system::cli::parse(std::env::args().skip(1));
    if cli.help {
        print!("{}", system::cli::HELP);
        return;
    }
    for err in &cli.errors {
        eprintln!("heronite-rs: {err}");
    }
    if !cli.errors.is_empty() && cli.launch.is_none() && cli.open_client.is_none() {
        std::process::exit(2);
    }

    // One instance per data folder: a second start hands its request to the
    // first and exits (Heroic's `requestSingleInstanceLock`).
    let (server, messages) = match single_instance(&cli) {
        SingleInstance::Forwarded => return,
        SingleInstance::Unresponsive(reason) => {
            // Starting a second, unlocked instance on the same data would
            // double-run the Epic queue, the tray and every game record.
            let text = heronite_i18n::tr!("Heronite is already running but is not responding ({reason})", reason);
            eprintln!("heronite-rs: {text}");
            system::notify::send_and_wait("Heronite", text, std::time::Duration::from_secs(3));
            std::process::exit(1);
        }
        // `heronite://stop` with no instance running: no game to close.
        SingleInstance::Primary { .. } if cli.stop.is_some() && cli.launch.is_none() => {
            log::info!("stop request: Heronite is not running, nothing to close");
            return;
        }
        // `heronite://screenshot` with no instance running: no game to capture.
        SingleInstance::Primary { .. } if cli.screenshot && cli.launch.is_none() => {
            log::info!("screenshot request: Heronite is not running, nothing to capture");
            return;
        }
        // `--handoff` (Sunshine's entries) with no instance running: the
        // instance starts on its own and this process exits at once, so
        // Sunshine sees a detached launch and its stream does not own
        // Heronite. Inside a Flatpak a detached child dies with the sandbox
        // of this process: there it runs here as before.
        SingleInstance::Primary { server, .. } if cli.handoff && !heronite_platform::flatpak::active() => {
            // The socket goes first, so the new process becomes the instance.
            drop(server);
            hand_off();
        }
        SingleInstance::Primary { server, messages } => (server, messages),
    };
    services::extensions::set_off_for_this_run(extensions_off(&cli, server.is_some()));
    // SIGTERM / SIGINT / SIGHUP are a quit (see `system::signals`).
    let signals = system::signals::spawn();
    // Temp files of writes cut short by a crash or kill (only ours, by name).
    std::thread::spawn(|| {
        let data_paths = heronite_data::DataPaths::detect();
        let app = heronite_data::AppPaths::for_data(&data_paths);
        heronite_shortcuts::sweep_stale_temps_at_startup(&data_paths, &app);
    });

    gpui_kit::application()
        .with_assets(assets::Assets)
        // The windows come and go (closed to the tray); `system` decides when to quit.
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            assets::load_fonts(cx);
            // The desktop theme's fonts and tokens, before the first window.
            {
                let data_paths = heronite_data::DataPaths::detect();
                let app_paths = heronite_data::AppPaths::for_data(&data_paths);
                services::themes::init_startup(data_paths, app_paths, cli.safe_mode, cli.theme_dev.clone(), cx);
            }
            theme::apply_component_theme(cx);
            system::init(cx, cli, started, messages, signals);
        });

    // The loop ended: whatever ended it, this start did not fail (unless an
    // extension's boot intro covered the window all along).
    system::start_guard::quit("the event loop ended");
    // Removes the socket of the single-instance server.
    drop(server);
    // "Restart now" after an update: the new version takes over the socket.
    system::relaunch_if_requested();
    let code = system::exit_code();
    if code != 0 {
        std::process::exit(code);
    }
}

/// First start: copies an existing Heroic setup into the data folder (see
/// `heronite_data::migrate`). A failure leaves no data folder behind, so
/// the app stops instead of starting empty and retries on the next start.
fn migrate_from_heroic() -> heronite_data::migrate::Outcome {
    let data_paths = heronite_data::DataPaths::detect();
    let app = heronite_data::AppPaths::for_data(&data_paths);
    match heronite_data::migrate::run_if_needed(&data_paths, &app) {
        Ok(outcome) => outcome,
        Err(err) => {
            let text = heronite_i18n::tr!(
                "Could not copy the Heroic data into {path}: {err}",
                path = data_paths.root.display(),
                err = format!("{err:#}")
            );
            eprintln!("heronite-rs: {text}");
            system::notify::send_and_wait("Heronite", text, std::time::Duration::from_secs(5));
            std::process::exit(1);
        }
    }
}

/// Why the general extensions are off for this run, if they are:
/// `HERONITE_DISABLE_EXTENSIONS`, `--safe-mode`, or the start guard (the
/// previous start did not stay up). Only the instance (`holds_lock`: it
/// holds the single-instance lock) reads and arms the guard's file, see
/// `system::start_guard`.
fn extensions_off(cli: &system::cli::Cli, holds_lock: bool) -> Option<services::extensions::OffReason> {
    use services::extensions::OffReason;
    let env = env::flag(services::extensions::DISABLE_ENV);
    if !holds_lock {
        return OffReason::choose(env, cli.safe_mode, false);
    }
    let data_paths = heronite_data::DataPaths::detect();
    let file = heronite_data::AppPaths::for_data(&data_paths).start_guard();
    let can_run = !cli.ext_dev.is_empty() || services::extensions::any_enabled(&data_paths.root);
    let failed = system::start_guard::previous_start_failed(&file, can_run);
    let off = OffReason::choose(env, cli.safe_mode, failed);
    system::start_guard::arm(file, off.is_none(), can_run);
    off
}

enum SingleInstance {
    /// Another instance took the request: nothing left to do.
    Forwarded,
    /// A running instance holds the socket but did not take the request.
    Unresponsive(String),
    Primary {
        server: Option<system::single_instance::Server>,
        messages: Option<futures::channel::mpsc::UnboundedReceiver<system::single_instance::Message>>,
    },
}

/// Starts this program again, detached, with the same arguments minus
/// `--handoff`, and exits.
fn hand_off() -> ! {
    let exe = system::shortcuts::own_exe();
    let args = system::cli::without_handoff(std::env::args_os().skip(1));
    match heronite_update::relaunch::launch(&exe, &args) {
        Ok(pid) => {
            log::info!("handed the request to a new, detached instance (pid {pid})");
            std::process::exit(0)
        }
        Err(e) => {
            log::error!("could not start {} detached: {e}", exe.display());
            std::process::exit(1)
        }
    }
}

/// `HERONITE_NO_SINGLE_INSTANCE=1` skips all of this (screenshot runs and
/// tests never talk to the user's running instance).
fn single_instance(cli: &system::cli::Cli) -> SingleInstance {
    use system::single_instance::{forward, socket_path, Forward, Message, Server};
    let primary = |server, messages| SingleInstance::Primary { server, messages };
    if env::flag("HERONITE_NO_SINGLE_INSTANCE") {
        return primary(None, None);
    }
    let socket = socket_path(&heronite_data::DataPaths::detect().root);
    let msg = Message {
        launch: cli.launch.clone(),
        mod_link: cli.mod_link.clone(),
        open_client: cli.open_client,
        stop: cli.stop.clone(),
        screenshot: cli.screenshot,
        quick_launch: cli.quick_launch,
        ext_uri: cli.ext_uri.clone(),
        // Read before GPUI starts, which takes it out of the environment.
        activation_token: cli.quick_launch.then(|| env::value("XDG_ACTIVATION_TOKEN")).flatten(),
        no_gui: cli.no_gui,
        console: cli.console,
        fullscreen: cli.fullscreen,
    };
    for _ in 0..2 {
        match forward(&socket, &msg) {
            Ok(Forward::Delivered) => {
                log::info!("handed the request to the running instance");
                return SingleInstance::Forwarded;
            }
            Ok(Forward::NoInstance) => {}
            Ok(Forward::Unresponsive(reason)) => {
                log::error!("the running instance did not take the request: {reason}");
                return SingleInstance::Unresponsive(reason);
            }
            Err(err) => {
                log::warn!("could not reach the running instance: {err}");
                return primary(None, None);
            }
        }
        let (tx, rx) = futures::channel::mpsc::unbounded();
        // `ok` goes back to the other process only if the request was queued
        // for the instance (the receiver is gone while it shuts down).
        match Server::bind(&socket, move |m| tx.unbounded_send(m).is_ok()) {
            Ok(server) => return primary(Some(server), Some(rx)),
            // Another instance won the race: forward to it on the next round.
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(err) => {
                log::warn!("single instance disabled ({}): {err}", socket.display());
                return primary(None, None);
            }
        }
    }
    primary(None, None)
}

/// The app stays open for days and decodes large images on worker threads.
/// glibc's defaults suit short programs: big buffers move into the heap once
/// a few were freed (dynamic mmap threshold) and every thread gets its own
/// arena, so freed pixels stay in the process. Fixed thresholds send every
/// buffer above 128 KiB to `mmap` (back to the OS on free), and two arenas
/// bound the fragmentation.
fn tune_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt only changes allocator tuning; called before any thread starts.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 512 * 1024);
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

/// Gives freed heap pages back to the OS a moment after a burst of frees
/// (startup parsing, the window closing to the tray); glibc keeps them
/// otherwise.
pub fn trim_heap_later() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        // SAFETY: malloc_trim only releases free memory.
        unsafe { libc::malloc_trim(0) };
    });
}

fn env_logger_init() {
    // Records go to stderr and, unless `disableLogs` is on, to
    // `heronite-rs-<date>.log` (see `heronite_launch::log_writer`).
    struct L {
        level: log::LevelFilter,
        file: Option<heronite_launch::log_writer::LauncherLogger>,
    }
    impl log::Log for L {
        fn enabled(&self, m: &log::Metadata) -> bool {
            log_enabled(m.target(), m.level(), self.level)
        }
        fn log(&self, r: &log::Record) {
            if !self.enabled(r.metadata()) {
                return;
            }
            eprintln!("[{} {}] {}", r.level(), r.target(), r.args());
            if let Some(file) = &self.file {
                use heronite_launch::log_writer::Level;
                let level = match r.level() {
                    log::Level::Error => Level::Error,
                    log::Level::Warn => Level::Warning,
                    log::Level::Info => Level::Info,
                    log::Level::Debug | log::Level::Trace => Level::Debug,
                };
                file.record(level, r.target(), &r.args().to_string());
            }
        }
        fn flush(&self) {}
    }
    let level = match std::env::var("RUST_LOG").as_deref() {
        Ok("debug") => log::LevelFilter::Debug,
        Ok("trace") => log::LevelFilter::Trace,
        _ => log::LevelFilter::Info,
    };
    let data_paths = heronite_data::DataPaths::detect();
    let disabled = heronite_launch::settings::GlobalSettings::load(&data_paths)
        .defaults
        .get("disableLogs")
        .is_some_and(|v| v.as_bool().unwrap_or(false));
    let file = heronite_launch::log_writer::LauncherLogger::open(heronite_launch::log_writer::LogPaths::for_data(&data_paths), disabled);
    if !disabled {
        file.note(&format!("============= Heronite {} started (pid {}) =============", env!("CARGO_PKG_VERSION"), std::process::id()));
    }
    let _ = log::set_boxed_logger(Box::new(L { level, file: Some(file) })).map(|_| log::set_max_level(level));
    if !disabled {
        // The system information of Heroic's log, gathered off the startup path.
        let _ = std::thread::Builder::new().name("log-sysinfo".into()).spawn(|| {
            log::info!(target: "heronite_app", "System Information:\n{}", pages::settings::logs::system_info_text());
        });
    }
    // Panics end up in the log file too.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // With the stack, whatever RUST_BACKTRACE says: a panic report is
        // only useful with it.
        log::error!(target: "heronite_app", "panic: {info}\n{}", std::backtrace::Backtrace::force_capture());
        default_hook(info);
    }));
}

/// Whether a record is logged: our crates at the chosen `level`, third-party
/// crates at warn (zbus/wgpu/naga are very chatty at info/debug). GPUI's GPU
/// choice is the exception: at info it names the compositor's GPU, the GPUs
/// it found and the one it picked, once per GPU context, which is what a
/// report of a slow interface needs; so are the window's frame times, logged
/// only when frames run over the refresh.
fn log_enabled(target: &str, record: log::Level, level: log::LevelFilter) -> bool {
    let ours = target.starts_with("heronite")
        || target == "gpui_wgpu::wgpu_context"
        || target == "gpui_linux::gpu"
        || target == "gpui_linux::frames";
    record <= if ours { level } else { level.min(log::LevelFilter::Warn) }
}

#[cfg(test)]
mod log_filter_tests {
    use super::log_enabled;
    use log::{Level, LevelFilter};

    #[test]
    fn gpu_choice_is_logged_but_other_crates_stay_at_warn() {
        assert!(log_enabled("gpui_wgpu::wgpu_context", Level::Info, LevelFilter::Info));
        assert!(log_enabled("gpui_linux::gpu", Level::Info, LevelFilter::Info));
        assert!(log_enabled("gpui_linux::frames", Level::Info, LevelFilter::Info));
        assert!(!log_enabled("gpui_linux::linux::platform", Level::Info, LevelFilter::Info));
        assert!(!log_enabled("gpui_wgpu::wgpu_context", Level::Debug, LevelFilter::Info));
        assert!(!log_enabled("gpui_wgpu::wgpu_renderer", Level::Info, LevelFilter::Info));
        assert!(!log_enabled("wgpu_core::device", Level::Info, LevelFilter::Info));
        assert!(log_enabled("wgpu_core::device", Level::Warn, LevelFilter::Info));
        assert!(log_enabled("heronite_app", Level::Info, LevelFilter::Info));
    }
}
