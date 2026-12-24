//! Plugin discovery and lifecycle (SPEC 4.7).
//!
//! * Manifests under the plugins directory are validated at startup; invalid
//!   ones are recorded in `rejected` and skipped.
//! * A plugin process is started lazily on the first query routed to it and is
//!   sent `launcher.shutdown` whenever the Zelt window closes.
//! * A plugin that times out is killed and started again by a later query, so a
//!   slow cold start never disables it.
//! * A plugin that crashes, overflows its output budget or breaks the protocol
//!   is killed and marked unavailable for the rest of the session.
//! * Zelt itself is never affected by either.

use super::manifest::{self, LoadedPlugin, SandboxLevel, MANIFEST_FILE};
use super::protocol::{
    self, Incoming, Item, Request, RpcError, METHOD_EXECUTE, METHOD_INITIALIZE, METHOD_QUERY,
    METHOD_SHUTDOWN, PROTOCOL_VERSION,
};
use super::sandbox;
use crate::security::CapabilityRegistry;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError,
};
use std::thread;
use std::time::{Duration, Instant};

/// Lifetime cap for each of a plugin's stdout and stderr streams (SPEC 4.6).
const MAX_STREAM_BYTES: usize = 1024 * 1024;
/// Longest stderr chunk forwarded as one log line.
const MAX_LOG_LINE_BYTES: u64 = 8 * 1024;
/// Time a plugin gets to exit after `launcher.shutdown` before it is killed.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(1);

const CAP_QUERY: &str = "stdio:query";
const CAP_EXECUTE: &str = "stdio:execute";

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct RejectedPlugin {
    pub dir: String,
    pub error: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginStatus {
    Idle,
    Running,
    Unavailable,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginMeta {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub triggers: Vec<String>,
    pub sandbox: SandboxLevel,
    pub status: PluginStatus,
    /// Why the plugin is unavailable, when it is.
    pub status_detail: Option<String>,
}

/// Items returned by one plugin for one query.
#[derive(Debug, Clone)]
pub struct QueryOutcome {
    pub plugin_id: String,
    pub plugin_name: String,
    pub items: Vec<Item>,
}

pub struct PluginHost {
    /// Shared so queries can run while plugins are added or removed.
    entries: RwLock<Vec<Arc<Entry>>>,
    rejected: Vec<RejectedPlugin>,
    launcher_version: String,
    registry: CapabilityRegistry,
    confirmed_unsandboxed: Vec<String>,
}

impl PluginHost {
    /// Scans `dir/*/manifest.json`, validating every manifest.
    pub fn discover(
        dir: &Path,
        registry: &CapabilityRegistry,
        launcher_version: &str,
        confirmed_unsandboxed: &[String],
    ) -> Self {
        let mut host = Self {
            entries: RwLock::default(),
            rejected: Vec::new(),
            launcher_version: launcher_version.to_owned(),
            registry: registry.clone(),
            confirmed_unsandboxed: confirmed_unsandboxed.to_vec(),
        };
        host.load_dir(dir);
        host
    }

    /// Loads every `dir/*/manifest.json`. Plugins already loaded win over
    /// later ones with the same id.
    pub fn load_dir(&mut self, dir: &Path) {
        let mut candidates: Vec<PathBuf> = match fs::read_dir(dir) {
            Ok(read_dir) => read_dir
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect(),
            Err(err) => {
                eprintln!("[plugins] cannot read {}: {err}", dir.display());
                Vec::new()
            }
        };
        candidates.sort();

        for path in candidates {
            if !path.join(MANIFEST_FILE).exists() {
                continue;
            }
            if let Err(error) = self.add(&path) {
                self.rejected.push(RejectedPlugin {
                    dir: path.display().to_string(),
                    error,
                });
            }
        }
    }

    /// Validates the plugin in `dir` and makes it available at once.
    pub fn add(&self, dir: &Path) -> Result<LoadedPlugin, String> {
        let plugin = manifest::load(dir, &self.registry, &self.launcher_version)
            .map_err(|e| e.to_string())?;
        let id = plugin.manifest.id.clone();
        let mut entries = self.write();
        if entries.iter().any(|entry| entry.id() == id) {
            return Err(format!("duplicate plugin id {id:?}"));
        }
        let confirmed = self.confirmed_unsandboxed.contains(&id);
        entries.push(Arc::new(Entry::new(
            plugin.clone(),
            confirmed,
            &self.launcher_version,
        )));
        Ok(plugin)
    }

    /// Stops the plugin and forgets it. Its files are left alone.
    pub fn remove(&self, id: &str) -> bool {
        let removed = {
            let mut entries = self.write();
            let index = entries.iter().position(|entry| entry.id() == id);
            index.map(|index| entries.remove(index))
        };
        let Some(entry) = removed else {
            return false;
        };
        entry.shutdown("uninstalled");
        // A query already holding this entry must not start it again.
        *entry.lock() = State::Unavailable("plugin was uninstalled".into());
        true
    }

    pub fn get(&self, id: &str) -> Option<LoadedPlugin> {
        self.entry(id).map(|entry| entry.plugin.clone())
    }

    pub fn is_confirmed_unsandboxed(&self, id: &str) -> bool {
        self.confirmed_unsandboxed.iter().any(|c| c == id)
    }

    pub fn registry(&self) -> &CapabilityRegistry {
        &self.registry
    }

    fn read(&self) -> RwLockReadGuard<'_, Vec<Arc<Entry>>> {
        self.entries.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, Vec<Arc<Entry>>> {
        self.entries.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// The current entries, without holding the lock while they are used.
    fn snapshot(&self) -> Vec<Arc<Entry>> {
        self.read().clone()
    }

    fn entry(&self, id: &str) -> Option<Arc<Entry>> {
        self.read().iter().find(|entry| entry.id() == id).cloned()
    }

    pub fn launcher_version(&self) -> &str {
        &self.launcher_version
    }

    pub fn plugins(&self) -> Vec<LoadedPlugin> {
        self.read().iter().map(|entry| entry.plugin.clone()).collect()
    }

    pub fn rejected(&self) -> &[RejectedPlugin] {
        &self.rejected
    }

    pub fn list(&self) -> Vec<PluginMeta> {
        self.snapshot().iter().map(|entry| entry.meta()).collect()
    }

    /// Routes `raw` to every plugin whose trigger matches (or which has no
    /// triggers and acts as a global fallback) and collects their items.
    /// Plugins are queried in parallel; failures are logged by the entry and
    /// simply yield no items.
    pub fn query(&self, raw: &str, session_id: &str) -> Vec<QueryOutcome> {
        let raw = raw.trim_start();
        if raw.trim().is_empty() {
            return Vec::new();
        }

        let entries = self.snapshot();
        let targets: Vec<(&Entry, Option<&str>)> = entries
            .iter()
            .map(Arc::as_ref)
            .filter(|entry| entry.declares(CAP_QUERY))
            .filter_map(|entry| {
                let triggers = &entry.plugin.manifest.triggers;
                if triggers.is_empty() {
                    Some((entry, None))
                } else {
                    match_trigger(triggers, raw).map(|trigger| (entry, Some(trigger)))
                }
            })
            .collect();

        thread::scope(|scope| {
            let handles: Vec<_> = targets
                .into_iter()
                .map(|(entry, trigger)| {
                    scope.spawn(move || (entry, entry.query(raw, trigger, session_id)))
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|handle| handle.join().ok())
                .filter_map(|(entry, result)| {
                    result.ok().map(|items| QueryOutcome {
                        plugin_id: entry.plugin.manifest.id.clone(),
                        plugin_name: entry.plugin.manifest.name.clone(),
                        items,
                    })
                })
                .collect()
        })
    }

    /// Asks the plugin that produced `item` to handle its activation
    /// (`action.type == "plugin_handle"`).
    pub fn execute(
        &self,
        plugin_id: &str,
        item: &Item,
        session_id: &str,
        modifiers: &Value,
    ) -> Result<(), String> {
        let entry = self
            .entry(plugin_id)
            .ok_or_else(|| format!("unknown plugin {plugin_id:?}"))?;
        if !entry.declares(CAP_EXECUTE) {
            return Err(format!(
                "capability denied ({}): plugin does not declare {CAP_EXECUTE}",
                protocol::ERR_CAPABILITY_DENIED
            ));
        }
        entry
            .invoke(
                METHOD_EXECUTE,
                json!({
                    "item_id": item.id,
                    "item": item,
                    "modifiers": modifiers,
                    "session_id": session_id,
                }),
            )
            .map(|_| ())
    }

    /// Sends `launcher.shutdown` to every running plugin and waits up to one
    /// second for each to exit before killing it. Plugins restart lazily on
    /// their next query. Blocking: call from a background thread on hot paths.
    pub fn shutdown_all(&self, reason: &str) {
        thread::scope(|scope| {
            for entry in self.snapshot() {
                scope.spawn(move || entry.shutdown(reason));
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Trigger routing
// ---------------------------------------------------------------------------

/// Returns the longest trigger that prefixes `raw`.
fn match_trigger<'a>(triggers: &'a [String], raw: &str) -> Option<&'a str> {
    triggers
        .iter()
        .filter(|trigger| trigger_matches(trigger, raw))
        .max_by_key(|trigger| trigger.len())
        .map(String::as_str)
}

/// A symbol trigger such as `=` matches as a plain prefix (`=2+2`). A word
/// trigger such as `calc` must be followed by whitespace or end the query, so
/// `calculus` does not route to it.
fn trigger_matches(trigger: &str, raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix(trigger) else {
        return false;
    };
    let word_trigger = trigger.chars().last().is_some_and(char::is_alphanumeric);
    !word_trigger || rest.is_empty() || rest.starts_with(char::is_whitespace)
}

// ---------------------------------------------------------------------------
// Per-plugin state
// ---------------------------------------------------------------------------

struct Entry {
    plugin: LoadedPlugin,
    confirmed_unsandboxed: bool,
    launcher_version: String,
    state: Mutex<State>,
    /// Number of timeouts so far. Lets callers that were queued behind a
    /// timed-out call give up instead of waiting out another full timeout.
    timeouts: AtomicU64,
}

enum State {
    /// Not started, stopped after a shutdown, or killed after a timeout.
    /// Starts on the next query.
    Idle,
    Running(Running),
    /// Failed in a way that disables it until Zelt restarts.
    Unavailable(String),
}

impl Entry {
    fn new(plugin: LoadedPlugin, confirmed_unsandboxed: bool, launcher_version: &str) -> Self {
        Self {
            plugin,
            confirmed_unsandboxed,
            launcher_version: launcher_version.to_owned(),
            state: Mutex::new(State::Idle),
            timeouts: AtomicU64::new(0),
        }
    }

    fn id(&self) -> &str {
        &self.plugin.manifest.id
    }

    fn declares(&self, capability: &str) -> bool {
        self.plugin.manifest.capabilities.iter().any(|c| c == capability)
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(self.plugin.manifest.timeout_ms)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn meta(&self) -> PluginMeta {
        let classify = |state: &State| match state {
            State::Idle => (PluginStatus::Idle, None),
            State::Running(_) => (PluginStatus::Running, None),
            State::Unavailable(reason) => (PluginStatus::Unavailable, Some(reason.clone())),
        };
        // A plugin busy answering a query holds its lock; report it as running
        // instead of blocking the caller for up to `timeout_ms`.
        let (status, status_detail) = match self.state.try_lock() {
            Ok(state) => classify(&state),
            Err(TryLockError::Poisoned(poisoned)) => classify(&poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => (PluginStatus::Running, None),
        };
        let manifest = &self.plugin.manifest;
        PluginMeta {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            description: manifest.description.clone(),
            triggers: manifest.triggers.clone(),
            sandbox: manifest.sandbox,
            status,
            status_detail,
        }
    }

    fn query(&self, raw: &str, trigger: Option<&str>, session_id: &str) -> Result<Vec<Item>, String> {
        let max_results = self.plugin.manifest.max_results;
        let params = json!({
            "query": raw,
            "raw": raw,
            "trigger": trigger,
            "cursor": { "line": 1, "column": raw.chars().count() },
            "limit": max_results,
            "session_id": session_id,
        });
        let result = self.invoke(METHOD_QUERY, params)?;
        Ok(self.parse_items(&result, max_results as usize))
    }

    fn parse_items(&self, result: &Value, max_results: usize) -> Vec<Item> {
        let Some(raw_items) = result.get("items").and_then(Value::as_array) else {
            eprintln!("[plugin:{}] query result has no `items` array", self.id());
            return Vec::new();
        };
        let mut items = Vec::new();
        for raw_item in raw_items {
            if items.len() >= max_results {
                break;
            }
            match Item::deserialize(raw_item) {
                Ok(item) => match item.validate() {
                    Ok(()) => items.push(item),
                    Err(reason) => eprintln!("[plugin:{}] dropped item: {reason}", self.id()),
                },
                Err(reason) => eprintln!("[plugin:{}] dropped malformed item: {reason}", self.id()),
            }
        }
        items
    }

    /// Calls `method`, starting the process first if needed. A timeout kills the
    /// process but leaves the plugin retryable; a crash, protocol violation or
    /// output overflow disables it; an error response from the plugin does
    /// neither.
    fn invoke(&self, method: &str, params: Value) -> Result<Value, String> {
        let timeouts_before = self.timeouts.load(Ordering::Relaxed);
        let mut state = self.lock();

        if let State::Unavailable(reason) = &*state {
            return Err(reason.clone());
        }
        if self.timeouts.load(Ordering::Relaxed) != timeouts_before {
            return Err(CallError::Timeout.to_string());
        }
        if matches!(*state, State::Idle) {
            match self.start() {
                Ok(running) => *state = State::Running(running),
                Err(error) => return Err(self.fail(&mut state, METHOD_INITIALIZE, error)),
            }
        }
        let State::Running(running) = &mut *state else {
            return Err("plugin is not running".into());
        };
        if !running.supports(method) {
            return Err(format!("plugin does not implement {method}"));
        }

        match running.call(method, params, self.timeout()) {
            Ok(value) => Ok(value),
            Err(CallError::Rpc(error)) => {
                eprintln!("[plugin:{}] {method} failed: {}", self.id(), CallError::Rpc(error.clone()));
                Err(CallError::Rpc(error).to_string())
            }
            Err(fatal) => Err(self.fail(&mut state, method, fatal)),
        }
    }

    /// Handles a failure that leaves the process unusable.
    fn fail(&self, state: &mut State, method: &str, error: CallError) -> String {
        let reason = format!("{method} failed: {error}");
        if !matches!(error, CallError::Timeout) {
            return self.disable(state, reason);
        }
        eprintln!("[plugin:{}] stopped, will retry on the next query: {reason}", self.id());
        self.timeouts.fetch_add(1, Ordering::Relaxed);
        // Dropping the running process kills it.
        *state = State::Idle;
        reason
    }

    /// Drops (and thereby kills) the process and records why.
    fn disable(&self, state: &mut State, reason: String) -> String {
        eprintln!("[plugin:{}] disabled for this session: {reason}", self.id());
        *state = State::Unavailable(reason.clone());
        reason
    }

    /// Spawns the process and completes the `launcher.initialize` handshake.
    fn start(&self) -> Result<Running, CallError> {
        let mut child = sandbox::spawn(&self.plugin, self.confirmed_unsandboxed)
            .map_err(|e| CallError::Start(e.to_string()))?;

        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CallError::Start("plugin process has no stdio pipes".into()));
        };

        let (tx, rx) = mpsc::channel();
        spawn_stdout_reader(stdout, tx);
        let stderr_overflow = Arc::new(AtomicBool::new(false));
        spawn_stderr_reader(stderr, self.id().to_owned(), Arc::clone(&stderr_overflow));

        // From here on, dropping `running` kills the process.
        let mut running = Running {
            child,
            stdin,
            rx,
            next_seq: 0,
            stderr_overflow,
            methods: Vec::new(),
        };

        let manifest = &self.plugin.manifest;
        let result = running
            .call(
                METHOD_INITIALIZE,
                json!({
                    "protocol_version": PROTOCOL_VERSION,
                    "launcher_version": self.launcher_version,
                    "plugin_id": manifest.id,
                    "plugin_dir": self.plugin.dir.to_string_lossy(),
                    "capabilities": manifest.capabilities,
                    "ui": { "theme": "dark", "scale_factor": 1.0 },
                }),
                self.timeout(),
            )?;

        running.methods = result
            .get("methods")
            .and_then(Value::as_array)
            .map(|methods| methods.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        Ok(running)
    }

    fn shutdown(&self, reason: &str) {
        let mut state = self.lock();
        if let State::Running(running) = &mut *state {
            running.notify(METHOD_SHUTDOWN, json!({ "reason": reason }));
            running.wait_or_kill(SHUTDOWN_GRACE);
            *state = State::Idle;
        }
    }
}

// ---------------------------------------------------------------------------
// Running process
// ---------------------------------------------------------------------------

enum StreamMessage {
    Line(String),
    /// stdout reached EOF (or became unreadable).
    Closed,
    /// stdout exceeded its lifetime byte budget.
    Overflow,
}

#[derive(Debug)]
enum CallError {
    /// The plugin answered with `ok: false`. The process stays usable.
    Rpc(RpcError),
    Timeout,
    Exited,
    Overflow,
    Io(String),
    Protocol(String),
    /// The process could not be launched.
    Start(String),
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallError::Rpc(e) => write!(f, "plugin error {}: {}", e.code, e.message),
            CallError::Timeout => write!(f, "timed out ({})", protocol::ERR_TIMEOUT),
            CallError::Exited => write!(f, "process exited"),
            CallError::Overflow => write!(f, "output exceeded {MAX_STREAM_BYTES} bytes"),
            CallError::Io(e) => write!(f, "I/O error: {e}"),
            CallError::Protocol(e) => write!(f, "protocol violation: {e}"),
            CallError::Start(e) => f.write_str(e),
        }
    }
}

struct Running {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<StreamMessage>,
    next_seq: u64,
    stderr_overflow: Arc<AtomicBool>,
    /// Methods announced in the `launcher.initialize` result. Empty means the
    /// plugin did not say, and every method is attempted.
    methods: Vec<String>,
}

impl Drop for Running {
    fn drop(&mut self) {
        // Reap the process so an abandoned plugin never outlives the host.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Running {
    fn supports(&self, method: &str) -> bool {
        self.methods.is_empty() || self.methods.iter().any(|m| m == method)
    }

    fn send(&mut self, method: &str, params: Value) -> Result<u64, CallError> {
        self.next_seq += 1;
        let seq = self.next_seq;
        let line = Request { seq, method, params }.to_line();
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|()| self.stdin.flush())
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::BrokenPipe => CallError::Exited,
                _ => CallError::Io(e.to_string()),
            })?;
        Ok(seq)
    }

    /// Sends a message that expects no response (`launcher.shutdown`).
    fn notify(&mut self, method: &str, params: Value) {
        let _ = self.send(method, params);
    }

    /// Sends a request and waits for the response carrying the same `seq`.
    fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value, CallError> {
        let seq = self.send(method, params)?;
        let deadline = Instant::now() + timeout;
        loop {
            if self.stderr_overflow.load(Ordering::Relaxed) {
                return Err(CallError::Overflow);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(remaining) {
                Ok(StreamMessage::Line(line)) => match Incoming::parse(&line) {
                    Ok(Incoming::Response { seq: got, outcome }) if got == seq => {
                        return outcome.map_err(CallError::Rpc);
                    }
                    // A late answer to an earlier request: ignore it.
                    Ok(Incoming::Response { .. }) => {}
                    // Live item updates are not surfaced in v1.
                    Ok(Incoming::Event { .. }) => {}
                    Err(reason) => return Err(CallError::Protocol(reason)),
                },
                Ok(StreamMessage::Closed) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(CallError::Exited)
                }
                Ok(StreamMessage::Overflow) => return Err(CallError::Overflow),
                Err(RecvTimeoutError::Timeout) => return Err(CallError::Timeout),
            }
        }
    }

    /// Waits up to `grace` for the process to exit on its own, then kills it.
    fn wait_or_kill(&mut self, grace: Duration) {
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------------------------
// Stream readers
// ---------------------------------------------------------------------------

/// Reads stdout line by line. The whole stream is capped at
/// [`MAX_STREAM_BYTES`]; a single oversized line trips the same cap, so memory
/// use stays bounded no matter what the plugin prints.
fn spawn_stdout_reader(stdout: ChildStdout, tx: Sender<StreamMessage>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let mut total = 0usize;
        loop {
            line.clear();
            let budget = (MAX_STREAM_BYTES - total) as u64 + 1;
            let read = (&mut reader).take(budget).read_line(&mut line);
            let Ok(count) = read else { break };
            if count == 0 {
                break;
            }
            total += count;
            if total > MAX_STREAM_BYTES {
                let _ = tx.send(StreamMessage::Overflow);
                return;
            }
            let text = line.trim_end_matches(['\n', '\r']);
            if !text.is_empty() && tx.send(StreamMessage::Line(text.to_owned())).is_err() {
                return;
            }
        }
        let _ = tx.send(StreamMessage::Closed);
    });
}

/// Forwards stderr to the host log for diagnostics. Past the byte budget the
/// stream is still drained (so the plugin never blocks on a full pipe) and the
/// overflow flag tells the manager to terminate the plugin.
fn spawn_stderr_reader(stderr: ChildStderr, plugin_id: String, overflow: Arc<AtomicBool>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut chunk = Vec::new();
        let mut total = 0usize;
        loop {
            chunk.clear();
            match (&mut reader).take(MAX_LOG_LINE_BYTES).read_until(b'\n', &mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    total += count;
                    if total <= MAX_STREAM_BYTES {
                        eprintln!("[plugin:{plugin_id}] {}", String::from_utf8_lossy(&chunk).trim_end());
                    } else {
                        overflow.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_triggers_match_as_prefix() {
        assert!(trigger_matches("=", "= 2 + 2"));
        assert!(trigger_matches("=", "=2+2"));
        assert!(!trigger_matches("=", "2 = 2"));
    }

    #[test]
    fn word_triggers_need_a_boundary() {
        assert!(trigger_matches("calc", "calc"));
        assert!(trigger_matches("calc", "calc 2+2"));
        assert!(!trigger_matches("calc", "calculus"));
        assert!(!trigger_matches("calc", "cal"));
    }

    #[test]
    fn longest_trigger_wins() {
        let triggers = vec!["c".to_string(), "calc".to_string()];
        assert_eq!(match_trigger(&triggers, "calc 1"), Some("calc"));
        assert_eq!(match_trigger(&triggers, "x"), None);
    }
}
