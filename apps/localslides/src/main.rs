//! Local Slides desktop app.
//!
//! Usage: `localslides [--control <port>] [--control-token <token>] [--sample] [--show] [--] [files…]`;
//! `--help` prints `USAGE`.
//! A PowerPoint Show (`.ppsx`) given last starts its slide show, as a double-click does in PowerPoint.
//!
//! `--control <port>` (or `LOCALSLIDES_CONTROL_PORT`) starts a localhost JSON-lines control server:
//! `{"id":1,"method":"ui.inspect","params":{}}` → `{"id":1,"ok":true,"result":…}`. Each connection
//! authenticates first with the run's token: one the user chose (`--control-token` or
//! `LOCALSLIDES_CONTROL_TOKEN`), else a random one written to a file in the user's own folder (see
//! `control_server`). See `localslides_ui_egui::control` for the methods.
//!
//! `log` records go to standard error and `<settings dir>/logs/localslides.log` (`RUST_LOG` sets the
//! levels); see [`logging`].
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

#[cfg(target_os = "macos")]
mod apple_events;
mod args;
mod audio;
mod control_server;
#[cfg(all(unix, not(target_os = "macos")))]
mod display;
mod logging;
mod pasteboard;
mod recovery;
#[cfg(test)]
mod test_temp;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use craft_platform::graphics::{FailureText, Launch, OpenGlProbe};
use localslides_engine::Session;
use localslides_ui_egui::i18n;
use localslides_ui_egui::settings::{self, Store};
use localslides_ui_egui::{Services, SlideApp};

use recovery::Recovery;

struct App {
    app: SlideApp,
    /// `None` with `LOCALSLIDES_NO_PREFS`.
    settings: Option<Store>,
    /// `None` with `LOCALSLIDES_NO_RECOVERY`.
    recovery: Option<Recovery>,
    /// Files opened from Finder and quit requests (see `apple_events`).
    #[cfg(target_os = "macos")]
    inbox: fmv_macos_events::Inbox,
}

impl App {
    fn save_settings(&mut self, wait: std::time::Duration) {
        if let Some(settings) = &mut self.settings {
            settings.save(&self.app.ui, &self.app.session.prefs, wait);
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "macos")]
        apple_events::poll(&self.inbox, &mut self.app, ctx);
        self.app.logic(ctx);
        if let Some(settings) = &mut self.settings {
            settings.tick(&self.app.ui, &self.app.session.prefs, ctx, Instant::now());
        }
    }
    /// Forward native raw input to the wrapped application once per pass.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.app.raw_input_hook(ctx, raw);
    }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.recovery.as_mut().is_some_and(|recovery| recovery.tick(&mut self.app)) {
            ui.ctx().request_repaint();
        }
        self.app.ui(ui);
    }
    /// The user signs out or the system shuts down (Windows alone says so). Nothing is asked and no file of
    /// the person's is written: the copies come back at the next start, and `on_exit` does not run.
    fn on_session_end(&mut self, ending: &eframe::SessionEnding) {
        // When it is called off the app goes on: the copies are AutoRecover's from then on, and go when the
        // presentations are saved or closed.
        if ending.phase == eframe::SessionEndPhase::Cancelled {
            return;
        }
        let deadline = Instant::now() + recovery::WAIT;
        let copies = self.recovery.as_mut().map(|recovery| recovery.session_ending(&self.app));
        self.save_settings(settings::LOCK_WAIT_AT_SESSION_END);
        if let Some(copies) = copies {
            Recovery::wait(copies, deadline);
        }
    }
    fn on_exit(&mut self) {
        self.save_settings(settings::LOCK_WAIT);
        if let Some(recovery) = &mut self.recovery {
            recovery.close(&self.app);
        }
        // macOS (#279): end the process here, before eframe tears the window down. AccessKit's
        // macOS adapter subclasses the window's content view and restores its class on teardown;
        // AppKit's Touch Bar support observes that view (KVO), so in the next display cycle
        // `-[_NSTouchBarFinderObservation invalidate]` throws "not registered" and the quit ends
        // in a crash report. eframe calls `on_exit` on every way of quitting (⌘Q, the close
        // button, `app.quit`), once the unsaved-changes prompt has let the window close, and
        // nothing after it is needed: the preferences are saved and the log file is unbuffered.
        // `on_exit` only runs once the app exists, never on a failed start. Same as GridCraft #117.
        #[cfg(target_os = "macos")]
        self.app.cleanup_print_previews();
        #[cfg(target_os = "macos")]
        std::process::exit(0);
    }
}

/// The per-user settings directory: `ui.json`, `prefs.json` (see `settings::Store`) and `logs/` live here.
fn config_dir() -> Option<std::path::PathBuf> {
    if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Library/Application Support/LocalSlides"))
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("LocalSlides"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
            .map(|c| c.join("localslides"))
    }
}

/// Brings back the settings in the folder `settings`, and the presentations that a previous run left unsaved in
/// `copies`, which AutoRecover keeps current from here on.
fn bring_back(app: &mut SlideApp, settings: Option<&Path>, copies: Option<PathBuf>) -> (Option<Store>, Option<Recovery>) {
    let store = settings.map(|dir| Store::load(dir, &mut app.ui, &mut app.session.prefs));
    // There is no frame yet to do it, and what is said of the copies is in the person's language.
    i18n::apply(&app.ui.language);
    let recovery = copies.map(|dir| {
        let mut recovery = Recovery::new(dir, app);
        recovery.reopen(app);
        recovery
    });
    (store, recovery)
}

fn services() -> Services {
    Services {
        pick_open: Some(Box::new(|purpose: &str| {
            let d = rfd::FileDialog::new();
            let d = match purpose {
                "picture" => d.add_filter("Pictures", &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff"]),
                "audio" => d.add_filter(
                    "Audio",
                    &["wav", "mp3", "m4a", "m4b", "aac", "flac", "ogg", "oga", "opus", "aif", "aiff", "aifc", "caf", "wma", "weba", "mka"],
                ),
                "video" => d.add_filter("Video", &["mp4", "m4v", "mov", "webm", "mkv", "wmv"]),
                "theme" => d.add_filter("Themes and presentations", &["thmx", "pptx", "potx", "ppsx"]).add_filter("Office Theme", &["thmx"]),
                _ => d
                    .add_filter("Presentations", &["deckcraft", "pptx", "potx", "ppsx"])
                    .add_filter("Local Slides", &["deckcraft"])
                    .add_filter("PowerPoint", &["pptx", "potx", "ppsx"])
                    .add_filter("Outline", &["txt", "md"]),
            };
            d.pick_file().map(|p| p.to_string_lossy().to_string())
        })),
        pick_save: Some(Box::new(|name: &str| rfd::FileDialog::new().set_file_name(name).save_file().map(|p| p.to_string_lossy().to_string()))),
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        clipboard_image: Some(Box::new(pasteboard::image_png)),
        clipboard_html: Some(Box::new(pasteboard::html)),
        clipboard_set_html: Some(Box::new(pasteboard::set_html)),
        // Media is mixed and clocked by the output device; `LOCALSLIDES_NO_AUDIO` plays silently.
        audio_out: std::env::var_os("LOCALSLIDES_NO_AUDIO")
            .is_none()
            .then(|| Box::new(audio::CpalOut::default()) as Box<dyn localslides_media::AudioOut>),
        ..Default::default()
    }
}

const APP_ID: &str = "com.local.localslides";

const USAGE: &str = "\
Usage: localslides [--control PORT] [--control-token TOKEN] [--sample] [--show] [--] [FILE...]

  --control PORT         JSON control server on 127.0.0.1:PORT, from 1 to 65535 (also
                         LOCALSLIDES_CONTROL_PORT)
  --control-token TOKEN  the token its clients must send first, at least 16 characters (also
                         LOCALSLIDES_CONTROL_TOKEN, which, unlike arguments, isn't shown in
                         process lists); without one the app makes one and writes it to a
                         file in your user folder
  --sample               open the sample presentation
  --show                 start the slide show
  --help, -h             print this help and exit
  --version, -V          print the version and exit
  --                     everything after it is a file, a name that begins with - too

A PowerPoint Show (.ppsx) given last starts its slide show.
";

/// Prints `text` and ends well. Unlike `print!`, a closed standard output can't panic.
fn print_and_exit(text: &str) -> ExitCode {
    match std::io::Write::write_all(&mut std::io::stdout(), text.as_bytes()) {
        Ok(()) => ExitCode::SUCCESS,
        // Whoever read it has gone: `localslides --help | head -1`.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Says on standard error why the app ends here. The exit code tells it when nobody reads that.
fn fail(why: &str, code: u8) -> ExitCode {
    let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("localslides: {why}\n"));
    ExitCode::from(code)
}

fn app_icon() -> Option<egui::IconData> {
    let png: &[u8] = include_bytes!("../../../assets/app-icon/hicolor/256x256/apps/com.local.localslides.png");
    eframe::icon_data::from_png_bytes(png).map_err(|e| log::warn!("app icon: {e}")).ok()
}

/// How the window opens (`craft_platform::graphics`): on Windows DirectX 12 with shaders compiled by FXC,
/// which needs no DLL of ours; never Vulkan; OpenGL only where DirectX 12 has no usable GPU and its driver
/// loads in a copy of the app (creating it can crash inside a video driver); and a second start when the
/// first finds no graphics. `WGPU_BACKEND` and `WGPU_DX12_COMPILER` win over all of it.
///
/// When nothing opens, a message says so in `language` (the preference), unless a program drives the app
/// (`automated`). The record of the start goes to `graphics.log` in `logs`.
fn graphics(opengl: OpenGlProbe, automated: bool, logs: Option<&Path>, language: &str) -> Launch {
    i18n::apply(language);
    let text = FailureText::default().translated(|source| i18n::tr(source).to_owned());
    Launch::new("Local Slides").probe_opengl(opengl).automated(automated).record_in(logs.map(|dir| dir.join("graphics.log"))).failure_text(text)
}

/// Opens a file whose name isn't valid Unicode. The engine keeps paths as text, so the presentation has
/// the file's name but no file: Save asks where to put it.
fn open_non_unicode(app: &mut SlideApp, path: &Path) -> Result<(), String> {
    let found = std::fs::metadata(path).map_err(|e| e.to_string())?;
    // Not a pipe or a device, whose read may never end.
    if !found.is_file() {
        return Err("only regular files can be opened".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    let data = localslides_engine::cmd::base64_encode(&bytes);
    app.run("file.openBytes", serde_json::json!({"name": name, "data": data})).map(drop)
}

/// The app with its preferences, what a previous run left unsaved and what it was asked to open. Made before
/// there is a window: a start that finds no graphics leaves it for the next one.
fn create(request: &args::Request) -> (SlideApp, Option<Store>, Option<Recovery>) {
    let mut app = SlideApp::new(Session::new(), services());
    app.use_system();
    let wanted = |name: &str| std::env::var_os(name).is_none();
    let preferences = config_dir().filter(|_| wanted("LOCALSLIDES_NO_PREFS"));
    let copies = localslides_engine::recovery::default_dir().filter(|_| wanted("LOCALSLIDES_NO_RECOVERY"));
    let (settings, recovery) = bring_back(&mut app, preferences.as_deref(), copies);
    app.enable_update_checks();
    app.integrated_titlebar = cfg!(target_os = "macos");
    if request.sample
        && let Err(e) = localslides_engine::sample::open_sample(&mut app.session)
    {
        log::error!("sample: {e}");
    }
    for file in &request.other_files {
        if let Err(e) = open_non_unicode(&mut app, file) {
            log::error!("{}: {e}", file.display());
        }
    }
    // A .ppsx opened last starts its slide show (#862).
    for (f, e) in app.open_from_system(&request.files) {
        log::error!("{f}: {e}");
    }
    if request.show {
        app.start_show(0, false);
    }
    (app, settings, recovery)
}

fn main() -> ExitCode {
    // First of all. Windows: `Launch` may start a copy of this program just to see whether the OpenGL
    // driver loads; in that copy this ends the process. Whatever came before would run in the copy
    // too: the update helper's arguments, the log.
    let opengl = craft_platform::graphics::answer_opengl_probe();

    // The restart helper a self-update spawns: it finishes the swap and relaunches, then exits.
    if let Some(done) = craft_update::self_update::finish(&localslides_ui_egui::UPDATE_APP, &std::env::args_os().skip(1).collect::<Vec<_>>()) {
        return done.map_or_else(|e| fail(&format!("the update helper failed: {e}"), 1), |_| ExitCode::SUCCESS);
    }
    // Before anything with an effect: what only prints, and a command line with something wrong in it,
    // leave no folder, file or window behind.
    let mut request = match args::read(std::env::args_os().skip(1)) {
        args::Asked::Open(request) => request,
        args::Asked::Version => return print_and_exit(&format!("localslides {}\n", env!("CARGO_PKG_VERSION"))),
        args::Asked::Help => return print_and_exit(USAGE),
        args::Asked::Refused(why) => return fail(&why, 2),
    };
    if request.control_port.is_none() {
        match args::port_of_environment(std::env::var_os("LOCALSLIDES_CONTROL_PORT")) {
            Ok(port) => request.control_port = port,
            Err(why) => return fail(&why, 2),
        }
    }
    // So every start-up record (and the engine's panic hook, installed with the first Session) is
    // captured (`logging`): kept until the file opens.
    let logger = logging::install();
    let control_port = request.control_port;
    let control_token = request.control_token.take().or_else(|| std::env::var("LOCALSLIDES_CONTROL_TOKEN").ok());
    log::info!("Local Slides {} ({} {})", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    // The log file lives under the settings directory. Records logged until now are written to it first.
    let logs = config_dir().map(|d| d.join(logging::LOG_DIR));
    if let Some(logger) = logger {
        match logs.as_deref().map(|dir| logger.attach_dir(dir)) {
            Some(Ok(path)) => log::info!("log file {}", path.display()),
            Some(Err(e)) => log::warn!("no log file: {e}"),
            None => {
                logger.stderr_only();
                log::warn!("no log file: no settings directory (HOME, XDG_CONFIG_HOME or APPDATA is not set)");
            }
        }
    }
    let (mut app, settings, recovery) = create(&request);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Local Slides")
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([900.0, 560.0])
        .with_app_id(APP_ID)
        .with_drag_and_drop(true)
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);
    if let Some(icon) = app_icon() {
        viewport = viewport.with_icon(icon);
    }
    // New windows start from the root's builder (icon, app id, frame preference); their title and
    // place are the app's.
    app.set_window_builder(viewport.clone());
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut options = options;
    #[cfg(all(unix, not(target_os = "macos")))]
    match display::choose_from_env() {
        display::Choice::X11 => {
            options.event_loop_builder = Some(Box::new(|b| {
                use winit::platform::x11::EventLoopBuilderExtX11;
                b.with_x11();
            }));
        }
        display::Choice::Default => {}
        display::Choice::None => {
            // winit's own error says little to someone who started Local Slides from a console.
            log::error!("no display: DISPLAY and WAYLAND_DISPLAY are not set");
            let _ = std::io::Write::write_all(
                &mut std::io::stderr(),
                b"Local Slides needs a graphical session: neither DISPLAY nor WAYLAND_DISPLAY is set.\n",
            );
        }
    }
    // Registered before the event loop starts, so it catches the Finder event that launched us as
    // well as later ones. Lives until the event loop returns; the app creator only borrows it.
    #[cfg(target_os = "macos")]
    let apple_events = apple_events::AppleEvents::install();
    #[cfg(target_os = "macos")]
    let apple_events = &apple_events;
    let launch = graphics(opengl, control_port.is_some(), logs.as_deref(), &app.ui.language);
    launch.run_to_exit_code(
        options,
        Box::new(move |cc| {
            localslides_ui_egui::install_ime_pass_hooks(&cc.egui_ctx);
            // Linux: the desktop's light/dark choice, which winit does not report.
            craft_desktop_theme::follow(&cc.egui_ctx);
            if let Some(port) = control_port {
                match control_server::start(port, control_token, cc.egui_ctx.clone()) {
                    Ok(rx) => app = app.with_control(rx),
                    Err(e) => log::error!("control channel on port {port}: {e}"),
                }
            }
            Ok(Box::new(App {
                app,
                settings,
                recovery,
                #[cfg(target_os = "macos")]
                inbox: apple_events.connect(&cc.egui_ctx),
            }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The app without settings or copies.
    fn desktop(app: SlideApp) -> App {
        App {
            app,
            settings: None,
            recovery: None,
            #[cfg(target_os = "macos")]
            inbox: fmv_macos_events::Inbox::default(),
        }
    }

    /// Both phases leave the settings and a copy of what is unsaved, and ask nothing.
    #[test]
    fn the_end_of_the_session_leaves_settings_and_copies() {
        let dir = test_temp::Folder::new("session-end");
        let mut desktop = desktop(SlideApp::new(Session::with_new(), Services::default()));
        desktop.settings = Some(Store::load(dir.path(), &mut desktop.app.ui, &mut desktop.app.session.prefs));
        desktop.recovery = Some(Recovery::new(dir.path().join("Recovery"), &mut desktop.app));
        desktop.app.run("slide.new", serde_json::json!({"layout": "blank"})).unwrap();
        desktop.app.ui.ruler = true;
        let copies = || localslides_engine::recovery::list(&dir.path().join("Recovery")).len();
        for phase in [eframe::SessionEndPhase::Query, eframe::SessionEndPhase::Ending, eframe::SessionEndPhase::Cancelled] {
            eframe::App::on_session_end(&mut desktop, &eframe::SessionEnding::new(phase));
            assert_eq!(copies(), 1, "{phase:?}");
        }
        let ui = std::fs::read_to_string(dir.path().join("ui.json")).unwrap();
        assert!(ui.contains("\"ruler\": true"), "{ui}");
        assert!(desktop.app.dialog.is_none() && !desktop.app.quit_confirmed);
        assert!(desktop.app.session.active().is_some_and(|doc| doc.is_dirty() && doc.path.is_none()));
        // The person closes it after all, without saving.
        desktop.app.run("file.close", serde_json::json!({"discard": true})).unwrap();
        eframe::App::on_exit(&mut desktop);
        assert_eq!(copies(), 0);
    }

    /// The start says how many presentations came back before any frame is drawn.
    #[test]
    fn what_the_start_says_is_in_the_language_of_the_settings() {
        let dir = test_temp::Folder::new("start-language");
        let copies = dir.path().join("Recovery");
        let mut before = Session::with_new();
        before.execute("slide.new", &serde_json::json!({"layout": "blank"})).unwrap();
        localslides_engine::recovery::save(&before, &copies).unwrap();
        std::fs::write(dir.path().join("ui.json"), r#"{"language": "pt-br"}"#).unwrap();
        let mut app = SlideApp::new(Session::new(), Services::default());
        i18n::apply("en");
        let (store, recovery) = bring_back(&mut app, Some(dir.path()), Some(copies));
        assert!(store.is_some() && recovery.is_some() && app.ui.language == "pt-br");
        let said = app.status.take().unwrap().0;
        assert_eq!(said, i18n::tr("Recovered 1 unsaved presentation from the last session"));
        i18n::apply("en");
        assert_ne!(said, i18n::tr("Recovered 1 unsaved presentation from the last session"));
    }

    /// #279: on macOS the process ends inside `on_exit`, before eframe would tear the window down.
    /// The check runs in a child (this test binary again), since on macOS it ends the process.
    #[test]
    fn on_exit_ends_the_process_on_macos() {
        if std::env::var_os("LOCALSLIDES_TEST_ON_EXIT").is_some() {
            let mut app = desktop(SlideApp::new(Session::new(), Services::default()));
            println!("calling on_exit");
            eframe::App::on_exit(&mut app);
            println!("on_exit returned");
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::on_exit_ends_the_process_on_macos", "--nocapture"])
            .env("LOCALSLIDES_TEST_ON_EXIT", "1")
            .env("LOCALSLIDES_NO_PREFS", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}");
        assert!(stdout.contains("calling on_exit"), "the child didn't run the test: {stdout}");
        assert_eq!(stdout.contains("on_exit returned"), !cfg!(target_os = "macos"), "{stdout}");
    }

    /// The copy of the app that tries the OpenGL driver runs `main` down to the probe, and no further.
    #[test]
    fn main_answers_the_opengl_probe_before_anything_else() {
        if let Err(why) = craft_platform::graphics::main_answers_first(include_str!("main.rs")) {
            panic!("{why}");
        }
    }

    /// The message that nothing opens is the only one the person gets.
    #[test]
    fn every_line_of_the_message_that_nothing_opens_is_translated() {
        for language in i18n::LANGUAGES.into_iter().filter(|language| *language != "en") {
            i18n::set_language(language);
            let lines = std::cell::Cell::new(0);
            let _text = FailureText::default().translated(|source| {
                lines.set(lines.get() + 1);
                let line = i18n::tr(source);
                assert_ne!(line, source, "{language}");
                for name in ["{app}", "{backends}", "WGPU_BACKEND"] {
                    assert_eq!(line.contains(name), source.contains(name), "{language}: {name} in {line}");
                }
                line.to_owned()
            });
            assert_eq!(lines.get(), 9, "{language}");
        }
        i18n::set_language("en");
    }

    /// A file whose name isn't Unicode opens with its content and no path to save over; what isn't a file
    /// is an error.
    #[test]
    fn a_file_with_an_odd_name_opens_without_a_path() {
        let dir = std::env::temp_dir().join(format!("localslides-odd-name-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(windows)]
        let name = <std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&[0x61, 0xD800, 0x2E, 0x6D, 0x64]);
        #[cfg(target_os = "linux")]
        let name = <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(b"a\xe9.md".to_vec());
        // macOS has no such names.
        #[cfg(not(any(windows, target_os = "linux")))]
        let name = std::ffi::OsString::from("a.md");
        let file = dir.join(name);
        std::fs::write(&file, "# One\n- two\n").unwrap();
        let mut app = SlideApp::new(Session::new(), Services::default());
        open_non_unicode(&mut app, &file).unwrap();
        assert_eq!(app.session.documents().len(), 1);
        assert!(app.session.documents()[0].path.is_none());
        assert!(open_non_unicode(&mut app, &dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The `<string>` values of every `<array>` that follows a `<key>{key}</key>` line.
    fn plist_strings(plist: &str, key: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut in_array = false;
        for line in plist.lines() {
            let line = line.trim();
            if line == format!("<key>{key}</key>") {
                in_array = true;
                continue;
            }
            if in_array {
                for part in line.split("<string>").skip(1) {
                    if let Some((s, _)) = part.split_once("</string>") {
                        out.push(s.to_string());
                    }
                }
                if line.ends_with("</array>") {
                    in_array = false;
                }
            }
        }
        out
    }

    /// Every desktop offers the same file types: macOS (`CFBundleTypeExtensions` and the native
    /// type's extension in `Info.plist.in`), Windows (`SupportedTypes` in `localslides.wxs`) and
    /// Linux (`MimeType` in the desktop file). A format added to one installer must reach the
    /// others, and each must be one Finder, Explorer or the file manager can hand to Local Slides.
    #[test]
    fn every_desktop_offers_the_same_file_types() {
        let plist = include_str!("../../../packaging/macos/Info.plist.in");
        let wxs = include_str!("../../../packaging/windows/localslides.wxs");
        let desktop = include_str!("../../../packaging/linux/com.local.localslides.desktop");

        let mut mac = plist_strings(plist, "CFBundleTypeExtensions");
        // The native type is declared by its UTI; its extension is in the exported type.
        mac.extend(plist_strings(plist, "public.filename-extension").into_iter().filter(|e| e == "deckcraft"));
        mac.sort();
        mac.dedup();
        assert!(mac.iter().any(|e| e == "pptx") && mac.iter().any(|e| e == "deckcraft"), "Info.plist.in: {mac:?}");
        // Every document type names a content type too, so "Change All" in Finder's Get Info works.
        let names = plist.matches("<key>CFBundleTypeName</key>").count();
        let content_types = plist.matches("<key>LSItemContentTypes</key>").count();
        assert!(names > 0 && names == content_types, "{names} document types, {content_types} with LSItemContentTypes");

        let mut win: Vec<String> = wxs
            .lines()
            .filter(|l| l.contains("SupportedTypes\" Name=\"."))
            .filter_map(|l| l.split("Name=\".").nth(1)?.split('"').next().map(str::to_string))
            .collect();
        win.sort();

        let mime_ext = |m: &str| match m {
            "application/x-deckcraft" => Some("deckcraft"),
            "application/vnd.openxmlformats-officedocument.presentationml.presentation" => Some("pptx"),
            "application/vnd.openxmlformats-officedocument.presentationml.template" => Some("potx"),
            "application/vnd.openxmlformats-officedocument.presentationml.slideshow" => Some("ppsx"),
            _ => None,
        };
        let mut linux: Vec<String> = desktop
            .lines()
            .find_map(|l| l.strip_prefix("MimeType="))
            .unwrap_or_default()
            .split(';')
            .filter(|m| !m.is_empty())
            .map(|m| mime_ext(m).unwrap_or(m).to_string()) // an unknown MIME type shows up in the diff
            .collect();
        linux.sort();

        assert_eq!(mac, win, "macOS and Windows offer different file types");
        assert_eq!(mac, linux, "macOS and Linux offer different file types");
    }

    /// Ctrl+V into a text field reads the OS clipboard only when eframe's `clipboard` feature is
    /// on. Without it egui-winit keeps a clipboard of its own inside the app, so text copied in
    /// another program never pastes into any field (the AI connection's API key, Find, a slide
    /// name). The egui 0.37 migration dropped the feature from this list.
    #[test]
    fn eframe_reads_the_os_clipboard() {
        let manifest = include_str!("../Cargo.toml");
        let eframe = manifest.lines().find(|l| l.trim_start().starts_with("eframe")).expect("eframe dependency");
        assert!(eframe.contains("\"clipboard\""), "eframe without the clipboard feature: {eframe}");
    }

    /// #1114: a shortcut that names an MSI `<Icon>` shows a blank icon once an update deletes the
    /// cached copy of it, and a taskbar pin (a copy of the shortcut) is never repaired. Shortcuts
    /// take the icon embedded in `localslides.exe`; only `ARPPRODUCTICON` uses the MSI `<Icon>`.
    #[test]
    fn windows_shortcuts_use_the_icon_embedded_in_the_exe() {
        let wxs = include_str!("../../../packaging/windows/localslides.wxs");
        let shortcuts: Vec<&str> = wxs.split("<Shortcut").skip(1).filter_map(|s| s.split("/>").next()).collect();
        assert!(!shortcuts.is_empty(), "localslides.wxs has no shortcut");
        for shortcut in shortcuts {
            assert!(!shortcut.contains("Icon="), "a shortcut names an MSI <Icon>:{shortcut}");
        }
        assert!(wxs.contains("<Property Id=\"ARPPRODUCTICON\""), "Apps and features keeps its icon");
    }

    /// The shortcuts take the exe's own icon, and `package.ps1 -SkipBuild` packages an existing
    /// exe without `LOCALSLIDES_REQUIRE_WINRES`, so the script has to refuse one with no icon.
    #[test]
    fn the_windows_package_script_rejects_an_exe_without_an_icon() {
        let script = include_str!("../../../packaging/windows/package.ps1");
        assert!(script.contains("ExtractIconEx"), "package.ps1 does not count the exe's icons");
        assert!(script.contains("has no embedded icon"), "package.ps1 does not reject an iconless exe");
    }
}
