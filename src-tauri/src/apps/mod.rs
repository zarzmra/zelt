//! Built-in application launching: an in-memory catalog of installed
//! applications with fuzzy search.
//!
//! Applications are launched only by id from this catalog, so neither the
//! webview nor a plugin can name a program to run.

mod bundles;
mod icons;
mod launch;
pub use launch::restore_host_environment;
mod linux;
#[cfg(windows)]
mod windows_icon;

pub use icons::IconSource;
use icons::IconCache;

use crate::plugin::protocol::{Action, Item};
use crate::search::scorer::Scorer;
use crate::search::{Candidate, Source};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, Instant};

const MAX_APPS: usize = 2000;
const MAX_RESULTS: usize = 8;
/// How old the catalog may get before showing Zelt rescans it.
const STALE_AFTER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// Run an argv vector directly, with no shell.
    Command {
        argv: Vec<OsString>,
        cwd: Option<PathBuf>,
    },
    /// Open a Windows `.lnk` file.
    Shortcut(PathBuf),
}

#[derive(Debug, Clone)]
pub struct App {
    pub id: String,
    pub name: String,
    pub detail: Option<String>,
    pub keywords: Vec<String>,
    pub launch: Launch,
    pub icon: Option<IconSource>,
}

#[derive(Default)]
pub struct AppCatalog {
    apps: RwLock<Arc<Vec<App>>>,
    scanned_at: RwLock<Option<Instant>>,
    scanning: AtomicBool,
    icons: IconCache,
}

impl AppCatalog {
    #[cfg(test)]
    pub fn with_apps(apps: Vec<App>) -> Self {
        let catalog = Self::default();
        catalog.replace(apps);
        catalog
    }

    fn snapshot(&self) -> Arc<Vec<App>> {
        Arc::clone(&self.apps.read().unwrap_or_else(PoisonError::into_inner))
    }

    fn replace(&self, apps: Vec<App>) {
        *self.apps.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(apps);
        *self.scanned_at.write().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    }

    /// Rescans on a background thread if the catalog is empty or old.
    pub fn refresh_if_stale(self: &Arc<Self>) {
        let fresh = self
            .scanned_at
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some_and(|at| at.elapsed() < STALE_AFTER);
        if fresh || self.scanning.swap(true, Ordering::SeqCst) {
            return;
        }
        let catalog = Arc::clone(self);
        thread::spawn(move || {
            let mut apps = scan_installed();
            apps.truncate(MAX_APPS);
            catalog.replace(apps);
            // Icons may have changed with an update.
            catalog.icons.clear();
            catalog.scanning.store(false, Ordering::SeqCst);
        });
    }

    /// The best matches for `query`, highest score first.
    pub fn search(&self, query: &str, scorer: &Scorer) -> Vec<Candidate> {
        let needle = query.to_lowercase();
        let apps = self.snapshot();
        let mut matches: Vec<(f64, &App)> = apps
            .iter()
            .filter_map(|app| Some((rank(&needle, query, app, scorer)?, app)))
            .collect();
        matches.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        matches.truncate(MAX_RESULTS);
        matches
            .into_iter()
            .map(|(score, app)| {
                let icon = app
                    .icon
                    .as_ref()
                    .and_then(|source| self.icons.get(&app.id, source));
                candidate(app, score, icon)
            })
            .collect()
    }

    /// Starts the application with this id.
    pub fn launch(&self, id: &str) -> Result<(), String> {
        let apps = self.snapshot();
        let app = apps
            .iter()
            .find(|app| app.id == id)
            .ok_or("that application is no longer installed")?;
        launch::run(&app.launch).map_err(|e| format!("cannot start {}: {e}", app.name))
    }
}

/// Exact and prefix matches rank above scattered fuzzy ones. A single
/// character only matches the start of a word.
fn rank(needle: &str, query: &str, app: &App, scorer: &Scorer) -> Option<f64> {
    let name = app.name.to_lowercase();
    if name == needle {
        return Some(0.96);
    }
    // Shorter names first among equally good matches.
    let length_penalty = name.chars().count().min(100) as f64 * 0.0001;
    if name.starts_with(needle) {
        return Some(0.93 - length_penalty);
    }
    if name.split(|c: char| !c.is_alphanumeric()).any(|word| word.starts_with(needle)) {
        return Some(0.86 - length_penalty);
    }
    if needle.chars().count() < 2 {
        return None;
    }
    let by_name = scorer.score(query, &app.name).map(|s| s * 0.8);
    let by_keyword = scorer
        .best(query, app.keywords.iter().map(String::as_str))
        .map(|s| s * 0.6);
    by_name.into_iter().chain(by_keyword).max_by(f64::total_cmp)
}

fn candidate(app: &App, score: f64, icon: Option<String>) -> Candidate {
    let id = format!("app:{}", app.id);
    Candidate {
        id: id.clone(),
        source: Source::Builtin,
        score,
        item: Item {
            id,
            title: app.name.clone(),
            subtitle: Some(app.detail.clone().unwrap_or_else(|| "Application".into())),
            icon,
            preview: None,
            score: Some(score),
            keywords: Vec::new(),
            action: Action::LaunchApp {
                bundle_id: app.id.clone(),
            },
            valid: None,
        },
        command: None,
        wrap: false,
    }
}

fn scan_installed() -> Vec<App> {
    if cfg!(target_os = "windows") {
        bundles::scan_windows(&bundles::windows_dirs())
    } else if cfg!(target_os = "macos") {
        bundles::scan_macos(&bundles::macos_dirs())
    } else {
        linux::scan(&linux::application_dirs(), &linux::Session::from_env())
    }
}

/// Entries under `root` with the extension `extension`, at most `depth`
/// directories deep. Matches are not descended into (`.app` is a directory),
/// symlinked directories are not followed and unreadable ones are skipped.
fn walk(root: &Path, extension: &str, depth: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return found;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension)) {
            found.push(path);
        } else if depth > 1 && entry.file_type().is_ok_and(|t| t.is_dir()) {
            found.extend(walk(&path, extension, depth - 1));
        }
        if found.len() >= MAX_APPS {
            break;
        }
    }
    found
}

#[cfg(test)]
mod test_dir {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A scratch directory removed on drop.
    pub struct TestDir(PathBuf);

    impl TestDir {
        pub fn new() -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "zelt-apps-test-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub fn path(&self) -> PathBuf {
            self.0.clone()
        }

        pub fn write(&self, relative: &str, text: &str) {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, keywords: &[&str]) -> App {
        App {
            id: name.into(),
            name: name.into(),
            detail: None,
            keywords: keywords.iter().map(|k| k.to_string()).collect(),
            launch: Launch::Command {
                argv: vec!["definitely-not-installed-xyz".into()],
                cwd: None,
            },
            icon: None,
        }
    }

    fn titles(catalog: &AppCatalog, query: &str) -> Vec<String> {
        let found = catalog.search(query, &Scorer::default());
        found.into_iter().map(|c| c.item.title).collect()
    }

    #[test]
    fn search_ranks_prefixes_then_words_then_fuzzy_matches() {
        let catalog = AppCatalog::with_apps(vec![
            app("LibreOffice Writer", &["document"]),
            app("Firefox", &["web browser"]),
            app("Files", &[]),
            app("Profiler", &[]),
        ]);
        // Scattered matches may follow, but never ahead of the prefix matches.
        assert_eq!(titles(&catalog, "fi")[..2], ["Files", "Firefox"]);
        assert_eq!(titles(&catalog, "writer"), ["LibreOffice Writer"]);
        assert_eq!(titles(&catalog, "ffx"), ["Firefox"]);
        assert_eq!(titles(&catalog, "browser"), ["Firefox"]);
        assert!(titles(&catalog, "zzz").is_empty());
    }

    #[test]
    fn results_are_capped() {
        let catalog = AppCatalog::with_apps((0..20).map(|i| app(&format!("App {i}"), &[])).collect());
        assert_eq!(titles(&catalog, "app").len(), MAX_RESULTS);
    }

    #[test]
    fn launch_failures_are_reported() {
        let catalog = AppCatalog::with_apps(vec![app("Broken", &[])]);
        assert!(catalog.launch("Broken").unwrap_err().starts_with("cannot start Broken"));
        assert!(catalog.launch("missing").unwrap_err().contains("no longer installed"));
    }
}
