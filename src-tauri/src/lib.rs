//! Zelt, a Spotlight-style floating launcher: Rust core.
//!
//! The core owns the window, the global hotkey, the search engine and the
//! plugin sandbox. The webview only renders results and forwards input.

pub mod apps;
pub mod clipboard;
pub mod commands;
pub mod config;
pub mod hotkey;
pub mod installer;
pub mod plugin;
pub mod search;
pub mod security;
pub mod state;
pub mod window;

use apps::AppCatalog;
use clipboard::ClipboardHistory;
use installer::Installer;
use plugin::PluginHost;
use search::index::Index;
use search::SearchEngine;
use security::CapabilityRegistry;
use state::AppState;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tauri::{AppHandle, Manager, RunEvent, WindowEvent};
use tauri_plugin_clipboard_manager::ClipboardExt;

/// How often the clipboard is checked for new text.
const CLIPBOARD_POLL: Duration = Duration::from_millis(500);

/// Records copied text for as long as the app runs. Reading must happen off
/// the main thread, which can deadlock on Linux.
fn watch_clipboard(app: AppHandle, history: Arc<ClipboardHistory>) {
    thread::spawn(move || loop {
        // Fails whenever the clipboard is empty or holds no text.
        if let Ok(text) = app.clipboard().read_text() {
            history.record(text);
        }
        thread::sleep(CLIPBOARD_POLL);
    });
}

/// Directory of the plugins that ship with Zelt. Plugins the user installs live
/// in the app data directory.
///
/// `ZELT_PLUGINS_DIR` overrides it. Debug builds read
/// `src-tauri/plugins` from the source tree; release builds read the bundled
/// resource directory.
fn plugins_dir(app: &AppHandle) -> PathBuf {
    if let Some(dir) = std::env::var_os("ZELT_PLUGINS_DIR") {
        return PathBuf::from(dir);
    }
    if cfg!(debug_assertions) {
        return PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("plugins");
    }
    app.path()
        .resource_dir()
        .map(|dir| dir.join("plugins"))
        .unwrap_or_else(|_| PathBuf::from("plugins"))
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            // Menu-bar style app: no Dock icon, no app switcher entry.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle().clone();
            let config = config::load(handle.path().app_config_dir().ok().as_deref());
            let registry = Arc::new(CapabilityRegistry::builtin());

            let plugins_dir = plugins_dir(&handle);
            let mut host = PluginHost::discover(
                &plugins_dir,
                &registry,
                env!("CARGO_PKG_VERSION"),
                &config.confirmed_unsandboxed_plugins,
            );
            // Without a data directory the installer is unavailable.
            let data_dir = handle.path().app_data_dir().ok();
            if let Some(data_dir) = &data_dir {
                let installed = data_dir.join("plugins");
                if installed.is_dir() {
                    host.load_dir(&installed);
                }
            }
            let host = Arc::new(host);
            for rejected in host.rejected() {
                eprintln!("[plugins] skipped {}: {}", rejected.dir, rejected.error);
            }
            let catalog = Arc::new(AppCatalog::default());
            catalog.refresh_if_stale();
            let history = config
                .clipboard_history
                .then(|| Arc::new(ClipboardHistory::default()));
            if let Some(history) = &history {
                watch_clipboard(handle.clone(), Arc::clone(history));
            }
            let mut engine = SearchEngine::with_builtins(
                Index::from_plugins(&host.plugins()),
                catalog,
                history,
            );
            if let Some(data_dir) = &data_dir {
                engine = engine
                    .with_installer(Arc::new(Installer::new(data_dir, Arc::clone(&host))));
            }
            let engine = Arc::new(engine);
            app.manage(AppState::new(host, engine, registry, config));

            // An app that starts hidden and cannot be summoned is useless:
            // if the hotkey cannot be registered, show the window instead.
            if let Err(err) = hotkey::register(&handle) {
                eprintln!("[hotkey] cannot register Alt+Space: {err}");
                window::show(&handle);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == window::MAIN_LABEL {
                if let WindowEvent::Focused(false) = event {
                    window::on_blur(window.app_handle());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::window_hide,
            commands::window_resize,
            commands::search_query,
            commands::search_activate,
            commands::plugin_list,
            commands::config_read,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build the Zelt application");

    app.run(|app, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app.try_state::<AppState>() {
                state.host.shutdown_all("app_exit");
            }
        }
    });
}
