//! Application state shared by commands, the hotkey handler and window events.

use crate::config::UserConfig;
use crate::plugin::PluginHost;
use crate::search::{Candidate, SearchEngine};
use crate::security::CapabilityRegistry;
use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// Locks a mutex, recovering the data if another thread panicked while
/// holding it. The guarded values here are plain caches that stay consistent.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The results of the most recent query, kept host-side so activation can be
/// resolved from an id without trusting the webview.
#[derive(Default)]
pub struct Session {
    /// Ticket of the query that produced this session. Used to keep a slow,
    /// older query from overwriting the results of a newer one.
    pub ticket: u64,
    pub id: String,
    pub items: HashMap<String, Candidate>,
}

pub struct AppState {
    pub host: Arc<PluginHost>,
    pub engine: Arc<SearchEngine>,
    pub registry: Arc<CapabilityRegistry>,
    pub config: UserConfig,
    pub session: Mutex<Session>,
    pub next_ticket: AtomicU64,
    /// When the window was last shown; used to ignore the focus churn that
    /// window managers produce right after a show.
    pub shown_at: Mutex<Option<Instant>>,
}

impl AppState {
    pub fn new(
        host: Arc<PluginHost>,
        engine: Arc<SearchEngine>,
        registry: Arc<CapabilityRegistry>,
        config: UserConfig,
    ) -> Self {
        Self {
            host,
            engine,
            registry,
            config,
            session: Mutex::new(Session::default()),
            next_ticket: AtomicU64::new(1),
            shown_at: Mutex::new(None),
        }
    }
}
