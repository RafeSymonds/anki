// Copyright: Ankitects Pty Ltd and contributors
// License: GNU AGPL, version 3 or later; http://www.gnu.org/licenses/agpl.html

// Anki desktop shell: one Tauri window over rslib and the Svelte pages in ts/.
//
// The web view loads everything through the custom `anki://` scheme (see
// scheme.rs). Backend calls go straight to rslib in-process (see rpc.rs).
// The collection is opened before the window appears (see profile.rs).
// Native actions the shell needs live in desktop_api.rs. With `--serve`,
// the same routes are exposed over loopback HTTP instead of a window, for
// browsers and end-to-end tests (see http.rs).

pub mod backup;
pub mod demo;
pub mod desktop_api;
pub mod downloads;
pub mod http;
pub mod js_dialogs;
pub mod menu;
pub mod profile;
pub mod recording;
pub mod rpc;
pub mod scheme;
pub mod settings;
pub mod smoke;
pub mod sync;
pub mod updater;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicI32;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::RwLock;
use std::thread::ThreadId;

use anki::backend::Backend;
use anki_i18n::I18n;
use anki_proto::decks::DeckTreeNode;
use anki_proto::decks::DeckTreeRequest;
pub use scheme::WebRoot;
pub use settings::Settings;
use tauri::webview::PageLoadEvent;
use tauri::AppHandle;
use tauri::RunEvent;
use tauri::TitleBarStyle;
use tauri::WebviewUrl;
use tauri::WebviewWindowBuilder;
use tauri::WindowEvent;

/// Shared state available to every request handler.
pub struct AppState {
    /// The rslib backend. One per process, the same way pylib holds one.
    pub backend: Backend,
    pub web: WebRoot,
    /// Shell settings for the open profile; swapped when switching profiles.
    settings: RwLock<Settings>,
    /// The data folder holding the profiles.
    base_dir: PathBuf,
    /// Media folder of the open collection, if any.
    media_dir: Mutex<Option<PathBuf>>,
    /// Folder of the open profile; needed to reopen its collection (sync.rs).
    profile_dir: Mutex<Option<PathBuf>>,
    /// Set once the Tauri app exists; absent in `--serve` mode.
    app: Mutex<Option<AppHandle>>,
    /// Native dialogs must run here.
    main_thread: ThreadId,
    /// Set once the shell has finished its before-quit work; the next close
    /// request is then allowed through.
    quitting: AtomicBool,
    /// The process exit status once the app has finished closing.
    exit_code: AtomicI32,
    /// True under `--serve`: test-only commands such as seeding are allowed.
    serve_mode: AtomicBool,
    /// True under `--smoke`: the smoke script's commands are allowed.
    smoke_mode: AtomicBool,
    /// The release an update check found; see updater.rs.
    pending_update: Mutex<Option<updater::PendingUpdate>>,
}

impl AppState {
    pub fn new(backend: Backend, web: WebRoot, settings: Settings, base_dir: PathBuf) -> Self {
        Self {
            backend,
            web,
            settings: RwLock::new(settings),
            base_dir,
            media_dir: Mutex::new(None),
            profile_dir: Mutex::new(None),
            app: Mutex::new(None),
            main_thread: std::thread::current().id(),
            quitting: AtomicBool::new(false),
            exit_code: AtomicI32::new(0),
            serve_mode: AtomicBool::new(false),
            smoke_mode: AtomicBool::new(false),
            pending_update: Mutex::new(None),
        }
    }

    pub fn in_serve_mode(&self) -> bool {
        self.serve_mode.load(Ordering::SeqCst)
    }

    pub fn set_serve_mode(&self) {
        self.serve_mode.store(true, Ordering::SeqCst);
    }

    pub fn in_smoke_mode(&self) -> bool {
        self.smoke_mode.load(Ordering::SeqCst)
    }

    pub fn set_smoke_mode(&self) {
        self.smoke_mode.store(true, Ordering::SeqCst);
    }

    pub fn is_quitting(&self) -> bool {
        self.quitting.load(Ordering::SeqCst)
    }

    /// Called by the shell when it is done (sync on quit finished): exits the
    /// app, which runs the backup and closes the collection.
    pub fn quit(&self) {
        self.exit_with(0);
    }

    /// `quit` with a process exit status (a smoke run's verdict).
    pub fn exit_with(&self, code: i32) {
        self.quitting.store(true, Ordering::SeqCst);
        self.exit_code.store(code, Ordering::SeqCst);
        if let Some(app) = self.app_handle() {
            app.exit(code);
        }
    }

    /// `quit`, relaunching once the backup has run and the collection closed.
    fn restart(&self) {
        self.quitting.store(true, Ordering::SeqCst);
        if let Some(app) = self.app_handle() {
            app.request_restart();
        }
    }

    pub fn base_dir(&self) -> &std::path::Path {
        &self.base_dir
    }

    pub fn settings_get(&self, scope: settings::Scope, key: &str) -> serde_json::Value {
        self.settings.read().expect("settings lock").get(scope, key)
    }

    pub fn settings_set(
        &self,
        scope: settings::Scope,
        key: &str,
        value: serde_json::Value,
    ) -> anyhow::Result<()> {
        self.settings
            .read()
            .expect("settings lock")
            .set(scope, key, value)
    }

    /// Point the settings at another profile folder (after switching).
    pub fn replace_settings(&self, settings: Settings) {
        *self.settings.write().expect("settings lock") = settings;
    }

    pub fn app_handle(&self) -> Option<AppHandle> {
        self.app.lock().expect("app lock").clone()
    }

    pub fn set_app_handle(&self, app: AppHandle) {
        *self.app.lock().expect("app lock") = Some(app);
    }

    pub fn on_main_thread(&self) -> bool {
        std::thread::current().id() == self.main_thread
    }

    pub fn media_dir(&self) -> Option<PathBuf> {
        self.media_dir.lock().expect("media dir lock").clone()
    }

    pub fn set_media_dir(&self, dir: Option<PathBuf>) {
        *self.media_dir.lock().expect("media dir lock") = dir;
    }

    pub fn profile_dir(&self) -> Option<PathBuf> {
        self.profile_dir.lock().expect("profile dir lock").clone()
    }

    pub fn set_profile_dir(&self, dir: Option<PathBuf>) {
        *self.profile_dir.lock().expect("profile dir lock") = dir;
    }
}

/// Command line options.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Options {
    /// Serve over HTTP on this loopback port instead of opening a window.
    pub serve: Option<u16>,
    /// Data folder holding the profiles; overrides `ANKI_BASE`.
    pub base: Option<PathBuf>,
    /// Add this many demo notes if the collection is empty.
    pub seed: Option<usize>,
    /// Run this script in the window and exit with its verdict (smoke.rs).
    pub smoke: Option<PathBuf>,
}

impl Options {
    pub fn from_args(args: impl Iterator<Item = String>) -> Self {
        let mut options = Options::default();
        let mut args = args.peekable();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--serve" => options.serve = args.next().and_then(|p| p.parse().ok()),
                "--base" => options.base = args.next().map(PathBuf::from),
                "--seed" => options.seed = args.next().and_then(|n| n.parse().ok()),
                "--smoke" => options.smoke = args.next().map(PathBuf::from),
                _ => eprintln!("ignoring argument {arg}"),
            }
        }
        options
    }
}

/// The window's own background, matching `--app-ground` in
/// ts/lib/desktop/theme.ts and the first-paint CSS in scheme.rs. The window
/// is painted with it before the web view has anything to show.
pub fn ground_color(dark: bool) -> tauri::utils::config::Color {
    if dark {
        tauri::utils::config::Color(0x15, 0x17, 0x1c, 0xff)
    } else {
        tauri::utils::config::Color(0xf1, 0xf3, 0xf8, 0xff)
    }
}

/// Route the main window opens at. `ANKI_START_ROUTE` overrides it during
/// development so an individual page can be checked in isolation.
fn start_route() -> String {
    std::env::var("ANKI_START_ROUTE").unwrap_or_else(|_| "/".into())
}

pub fn new_backend() -> Backend {
    Backend::new(I18n::new(&["en"]), false)
}

fn collection_is_empty(backend: &Backend) -> bool {
    rpc::call_typed::<_, DeckTreeNode>(backend, "deckTree", &DeckTreeRequest { now: 0 })
        .map(|tree| tree.total_including_children == 0)
        .unwrap_or(false)
}

/// Per-profile flag (see ts/lib/desktop/first-card.ts) set once the guide
/// over the answer buttons has been shown.
pub const FIRST_CARD_GUIDE_KEY: &str = "firstCardGuideShown";

/// Open the default profile's collection and build the shared state.
pub fn open_state(options: &Options, web: WebRoot) -> AppState {
    let backend = new_backend();
    let base = options.base.clone().unwrap_or_else(profile::base_dir);
    let profile_dir = profile::default_profile_dir(&base);
    profile::open_collection(&backend, &profile_dir).unwrap_or_else(|err| {
        panic!(
            "could not open collection in {}: {err:#}",
            profile_dir.display()
        )
    });
    eprintln!("opened collection in {}", profile_dir.display());

    if let Some(count) = options.seed {
        if collection_is_empty(&backend) {
            demo::seed(&backend, count).expect("seed demo notes");
            eprintln!("added {count} demo notes");
        }
    }

    let settings = Settings::load(&profile_dir);
    if options.seed.is_some() {
        // Seeded (dev/test) profiles skip the one-time first-card guide so
        // the e2e specs see the plain reviewer; the guide has its own spec.
        settings
            .set(
                settings::Scope::Profile,
                FIRST_CARD_GUIDE_KEY,
                serde_json::Value::Bool(true),
            )
            .expect("write profile settings");
    }
    let state = AppState::new(backend, web, settings, base.clone());
    state.set_media_dir(Some(
        profile::CollectionPaths::in_profile(&profile_dir).media_folder,
    ));
    state.set_profile_dir(Some(profile_dir));
    state
}

pub fn run(options: Options) {
    match options.serve {
        Some(port) => {
            let state = open_state(&options, WebRoot::locate(None));
            state.set_serve_mode();
            eprintln!("serving web assets from {}", state.web.web.display());
            http::serve(Arc::new(state), port).expect("http server");
        }
        None => run_window(options),
    }
}

fn run_window(options: Options) {
    use tauri::Manager;

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_asynchronous_uri_scheme_protocol("anki", scheme::handle_async)
        .setup(move |app| {
            // The bundle's resource folder is only resolvable once the app
            // exists, so the collection is opened here, before the window.
            let resource_dir = app.path().resource_dir().ok();
            let state = open_state(&options, WebRoot::locate(resource_dir));
            eprintln!("serving web assets from {}", state.web.web.display());
            state.set_app_handle(app.handle().clone());
            let smoke_script = Mutex::new(match &options.smoke {
                Some(path) => Some(smoke::prepare(&state, path)?),
                None => None,
            });
            // A smoke run stays out of the way of whoever is at the desk: no
            // Dock icon, never active, and its window is never shown.
            let in_background = options.smoke.is_some();
            #[cfg(target_os = "macos")]
            if in_background {
                app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
            }
            app.manage(state);

            // Unattended backups, as main.py's periodic backup timer.
            let handle = app.handle().clone();
            std::thread::spawn(move || backup::periodic_loop(&handle));

            // ANKI_NO_MENU=1 skips the menu bar, a debugging aid.
            if std::env::var_os("ANKI_NO_MENU").is_none() {
                match menu::build(app.handle()) {
                    Ok(menu) => {
                        app.set_menu(menu)?;
                        app.on_menu_event(menu::on_event);
                    }
                    Err(err) => eprintln!("menu: {err}"),
                }
            }

            let url = format!("anki://localhost{}", start_route());
            // The window is created hidden so its ground can be set to the
            // app's own before it is shown; otherwise macOS paints a white
            // window for a frame or two, which is glaring in dark mode.
            let window = WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::CustomProtocol(url.parse()?),
            )
            .title("Anki")
            .inner_size(1180.0, 780.0)
            .min_inner_size(760.0, 500.0)
            .title_bar_style(TitleBarStyle::Overlay)
            .hidden_title(true)
            .visible(false)
            .on_page_load(move |webview, payload| {
                // The smoke script runs once, in the first page to load.
                if payload.event() == PageLoadEvent::Finished {
                    if let Some(script) = smoke_script.lock().expect("smoke lock").take() {
                        eprintln!("smoke: running the script");
                        let _ = webview.eval(&script);
                    }
                }
            })
            .build()?;
            #[cfg(target_os = "macos")]
            window.with_webview(move |webview| unsafe {
                js_dialogs::install(webview.inner());
                if in_background {
                    smoke::keep_hidden_page_running(webview.inner());
                }
            })?;
            let dark = matches!(window.theme(), Ok(tauri::Theme::Dark));
            let _ = window.set_background_color(Some(ground_color(dark)));
            if !in_background {
                window.show()?;
            }
            eprintln!("main window created");

            // Closing the window first lets the shell finish (sync on quit),
            // which then posts /_desktop/quit; that exits for real.
            let handle = app.handle().clone();
            window.on_window_event(move |event| {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    let state = handle.state::<AppState>();
                    if !state.is_quitting() {
                        api.prevent_close();
                        if let Some(main) = handle.get_webview_window("main") {
                            let _ = main.eval(
                                "window.__ankiBeforeQuit ? window.__ankiBeforeQuit() : fetch('/_desktop/quit', { method: 'POST' })",
                            );
                        }
                    }
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build Anki");

    app.run(|app, event| {
        if let RunEvent::Exit = event {
            let state = tauri::Manager::state::<AppState>(app);
            match backup::create_backup(&state, false) {
                Ok(true) => eprintln!("backup created"),
                Ok(false) => {}
                Err(err) => eprintln!("backup: {err:#}"),
            }
            if let Err(err) = profile::close_collection(&state.backend) {
                eprintln!("close collection: {err:#}");
            }
            // The event loop ends the process with 0 whatever code `exit`
            // was given, so a failing status is applied here.
            let code = state.exit_code.load(Ordering::SeqCst);
            if code != 0 {
                std::process::exit(code);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window ground has to match what the pages paint themselves with,
    /// or the window edge shows a seam while a page loads.
    #[test]
    fn window_ground_matches_the_stylesheets() {
        let dark = ground_color(true);
        let light = ground_color(false);
        assert_eq!((dark.0, dark.1, dark.2, dark.3), (0x15, 0x17, 0x1c, 0xff));
        assert_eq!(
            (light.0, light.1, light.2, light.3),
            (0xf1, 0xf3, 0xf8, 0xff)
        );
        assert!(crate::scheme::FIRST_PAINT_CSS.contains("#15171c"));
        assert!(crate::scheme::FIRST_PAINT_CSS.contains("#f1f3f8"));
    }

    #[test]
    fn parses_options() {
        let args = [
            "--serve", "4010", "--base", "/tmp/x", "--seed", "12", "--smoke", "s.js",
        ]
        .map(String::from);
        assert_eq!(
            Options::from_args(args.into_iter()),
            Options {
                serve: Some(4010),
                base: Some(PathBuf::from("/tmp/x")),
                seed: Some(12),
                smoke: Some(PathBuf::from("s.js")),
            }
        );
        assert_eq!(Options::from_args(std::iter::empty()), Options::default());
    }
}
