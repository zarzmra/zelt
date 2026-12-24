//! Window behavior: show/hide/toggle, center-top positioning and resizing.
//!
//! The window is declared in `tauri.conf.json` (frameless, transparent,
//! always on top, hidden at start). Everything dynamic lives here.

use crate::state::{lock, AppState};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewWindow};

pub const MAIN_LABEL: &str = "main";
/// Emitted to the webview right after the window is shown / hidden.
pub const EVENT_SHOW: &str = "launcher:show";
pub const EVENT_HIDE: &str = "launcher:hide";

/// Distance of the window top from the screen top, as a share of its height.
const TOP_OFFSET_RATIO: f64 = 0.18;
const MIN_HEIGHT: f64 = 80.0;
const MAX_HEIGHT: f64 = 600.0;
/// Focus-loss events arriving this soon after a show are window-manager noise.
const BLUR_GRACE: Duration = Duration::from_millis(300);

fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(MAIN_LABEL)
}

pub fn is_visible(app: &AppHandle) -> bool {
    main_window(app).is_some_and(|window| window.is_visible().unwrap_or(false))
}

pub fn toggle(app: &AppHandle) {
    if is_visible(app) {
        hide(app);
    } else {
        show(app);
    }
}

pub fn show(app: &AppHandle) {
    let Some(window) = main_window(app) else {
        return;
    };
    if let Err(err) = position_center_top(&window) {
        eprintln!("[window] cannot position window: {err}");
    }
    if let Some(state) = app.try_state::<AppState>() {
        // Picks up newly installed applications, in the background.
        state.engine.apps().refresh_if_stale();
        *lock(&state.shown_at) = Some(Instant::now());
    }
    if let Err(err) = window.show() {
        eprintln!("[window] cannot show window: {err}");
        return;
    }
    let _ = window.set_focus();
    let _ = app.emit_to(MAIN_LABEL, EVENT_SHOW, ());
}

/// Hides the window and tells running plugins to shut down (SPEC 4.7). The
/// shutdown runs on its own thread so hiding is instant.
pub fn hide(app: &AppHandle) {
    if let Some(window) = main_window(app) {
        let _ = window.hide();
    }
    let _ = app.emit_to(MAIN_LABEL, EVENT_HIDE, ());
    if let Some(state) = app.try_state::<AppState>() {
        let host = Arc::clone(&state.host);
        thread::spawn(move || host.shutdown_all("window_closed"));
    }
}

/// Called when the main window loses focus.
pub fn on_blur(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if !state.config.hide_on_blur {
        return;
    }
    let just_shown = lock(&state.shown_at).is_some_and(|at| at.elapsed() < BLUR_GRACE);
    if !just_shown && is_visible(app) {
        hide(app);
    }
}

/// Sets the window height (logical pixels), keeping its width. Called by the
/// frontend when the amount of content changes.
pub fn set_height(app: &AppHandle, height: f64) -> Result<(), String> {
    let window = main_window(app).ok_or("main window not found")?;
    if !height.is_finite() {
        return Err("height must be a finite number".into());
    }
    let height = height.clamp(MIN_HEIGHT, MAX_HEIGHT);
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let current = window.inner_size().map_err(|e| e.to_string())?.to_logical::<f64>(scale);
    if (current.height - height).abs() < 0.5 {
        return Ok(());
    }
    window
        .set_size(LogicalSize::new(current.width, height))
        .map_err(|e| e.to_string())
}

/// Centers the window horizontally on the monitor under the cursor (falling
/// back to the window's own or the primary monitor) and places it near the
/// top, keeping it fully on screen.
fn position_center_top(window: &WebviewWindow) -> tauri::Result<()> {
    let monitor = window
        .cursor_position()
        .ok()
        .and_then(|cursor| window.monitor_from_point(cursor.x, cursor.y).ok().flatten())
        .or_else(|| window.current_monitor().ok().flatten())
        .or_else(|| window.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return window.center();
    };

    let size = window.outer_size()?;
    let origin = monitor.position();
    let bounds = monitor.size();

    let free_width = i64::from(bounds.width) - i64::from(size.width);
    let x = i64::from(origin.x) + (free_width / 2).max(0);
    let preferred_y = i64::from(origin.y) + (f64::from(bounds.height) * TOP_OFFSET_RATIO) as i64;
    let lowest_y = i64::from(origin.y) + i64::from(bounds.height) - i64::from(size.height);
    let y = preferred_y.min(lowest_y).max(i64::from(origin.y));

    window.set_position(PhysicalPosition::new(x as i32, y as i32))
}
