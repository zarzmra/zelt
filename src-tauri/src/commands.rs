//! Tauri commands exposed to the webview (SPEC 6).
//!
//! Tauri command names cannot contain dots, so the spec's `search.query`
//! becomes `search_query`, and so on.
//!
//! The webview is not trusted with actions: a query returns display data and
//! an opaque item id, and `search_activate` resolves the action from the
//! host-side session. Anything a plugin asks for is validated again here.

use crate::config::UserConfig;
use crate::plugin::manager::{PluginMeta, RejectedPlugin};
use crate::plugin::protocol::Action;
use crate::search::{Candidate, ItemView, Source};
use crate::security::{self, CapabilityRegistry};
use crate::state::{lock, AppState};
use crate::window;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use tauri::{AppHandle, State};
use tauri_plugin_clipboard_manager::ClipboardExt;
use uuid::Uuid;

const MAX_QUERY_BYTES: usize = 1024;

#[derive(Debug, Serialize)]
pub struct QueryResponse {
    pub items: Vec<ItemView>,
    pub session_id: String,
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Debug, Serialize)]
pub struct ActivateResponse {
    pub ok: bool,
    /// Whether the launcher window was hidden as a result.
    pub hidden: bool,
}

#[derive(Debug, Serialize)]
pub struct PluginListResponse {
    pub plugins: Vec<PluginMeta>,
    pub rejected: Vec<RejectedPlugin>,
}

#[tauri::command]
pub async fn launcher_hide(app: AppHandle) -> Result<(), String> {
    window::hide(&app);
    Ok(())
}

#[tauri::command]
pub async fn launcher_resize(app: AppHandle, height: f64) -> Result<(), String> {
    window::set_height(&app, height)
}

#[tauri::command]
pub async fn search_query(state: State<'_, AppState>, query: String) -> Result<QueryResponse, String> {
    if query.len() > MAX_QUERY_BYTES {
        return Err("query is too long".into());
    }
    let ticket = state.next_ticket.fetch_add(1, Ordering::Relaxed);
    let session_id = Uuid::new_v4().to_string();

    let host = Arc::clone(&state.host);
    let engine = Arc::clone(&state.engine);
    let query_session_id = session_id.clone();
    // Plugin calls block for up to their timeout; keep them off the async pool.
    let candidates = tauri::async_runtime::spawn_blocking(move || {
        // Clipboard queries never reach plugins.
        let plugin_results = if engine.is_exclusive(&query) {
            Vec::new()
        } else {
            host.query(&query, &query_session_id)
        };
        engine.search(&query, plugin_results)
    })
    .await
    .map_err(|e| e.to_string())?;

    let items: Vec<ItemView> = candidates.iter().map(Candidate::view).collect();

    let mut session = lock(&state.session);
    if ticket > session.ticket {
        session.ticket = ticket;
        session.id = session_id.clone();
        session.items = candidates.into_iter().map(|c| (c.id.clone(), c)).collect();
    }
    Ok(QueryResponse { items, session_id })
}

#[tauri::command]
pub async fn search_activate(
    app: AppHandle,
    state: State<'_, AppState>,
    item_id: String,
    session_id: String,
    modifiers: Option<Modifiers>,
) -> Result<ActivateResponse, String> {
    let candidate = {
        let session = lock(&state.session);
        if session.id != session_id {
            return Err("results are out of date".into());
        }
        session.items.get(&item_id).cloned().ok_or("unknown result")?
    };
    if !candidate.item.is_valid() {
        return Err("this result is not available".into());
    }

    let hide = match &candidate.item.action {
        Action::CopyText { value } => {
            app.clipboard().write_text(value.clone()).map_err(|e| e.to_string())?;
            // The frontend shows a "Copied" badge, then hides the window.
            false
        }
        Action::OpenUrl { url } => {
            open_url(&state.registry, url)?;
            true
        }
        // Only the built-in catalog may start programs, never a plugin.
        Action::LaunchApp { bundle_id } if candidate.source == Source::Builtin => {
            state.engine.apps().launch(bundle_id)?;
            true
        }
        Action::PluginHandle => {
            let Source::Plugin { id: plugin_id, .. } = &candidate.source else {
                return Err("only plugin results can use plugin_handle".into());
            };
            let modifiers = modifiers.unwrap_or_default();
            let modifiers = json!({
                "shift": modifiers.shift,
                "ctrl": modifiers.ctrl,
                "alt": modifiers.alt,
            });
            let host = Arc::clone(&state.host);
            let plugin_id = plugin_id.clone();
            let item = candidate.item.clone();
            tauri::async_runtime::spawn_blocking(move || {
                host.execute(&plugin_id, &item, &session_id, &modifiers)
            })
            .await
            .map_err(|e| e.to_string())??;
            true
        }
        Action::None => false,
        unsupported => {
            return Err(format!("action {:?} is not supported yet", unsupported.kind()));
        }
    };

    if hide {
        window::hide(&app);
    }
    Ok(ActivateResponse { ok: true, hidden: hide })
}

#[tauri::command]
pub async fn plugin_list(state: State<'_, AppState>) -> Result<PluginListResponse, String> {
    Ok(PluginListResponse {
        plugins: state.host.list(),
        rejected: state.host.rejected().to_vec(),
    })
}

#[tauri::command]
pub async fn config_read(state: State<'_, AppState>) -> Result<UserConfig, String> {
    Ok(state.config.clone())
}

/// Opens `url` through the allow-listed `open_browser` command. The URL is
/// substituted into an argv slot; no shell is involved.
fn open_url(registry: &CapabilityRegistry, url: &str) -> Result<(), String> {
    security::validate_http_url(url)?;
    let argv = registry
        .resolve_command("open_browser", &[("url", url)])
        .ok_or("no browser command is allow-listed for this platform")?;
    let (program, args) = argv.split_first().ok_or("allow-listed command is empty")?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot open browser: {e}"))?;
    // Reap the helper so it does not linger as a zombie.
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
