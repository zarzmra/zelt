//! Global `Alt+Space` toggle (SPEC 5.2).
//!
//! Registration goes through the OS global-shortcut facility. It can fail,
//! most notably on Wayland sessions without a shortcuts portal, or when another
//! application already owns the combination. The caller decides how to degrade.

use crate::window;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

pub fn register(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let shortcut = Shortcut::new(Some(Modifiers::ALT), Code::Space);

    app.plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(|app, _shortcut, event| {
                // The handler fires for both key-down and key-up.
                if event.state() == ShortcutState::Pressed {
                    window::toggle(app);
                }
            })
            .build(),
    )?;
    app.global_shortcut().register(shortcut)?;
    Ok(())
}
