//! Built-in plugin installer: `install <owner/repo>`, `plugins` and
//! `uninstall <id>`.
//!
//! Installing takes two steps. The repository is first downloaded into a
//! staging directory and validated, then shown to the user. Only an explicit
//! confirmation moves those same files into the plugins directory, so what was
//! reviewed is exactly what gets installed. Nothing from the repository is run
//! before that.

use crate::plugin::manifest::{self, LoadedPlugin, SandboxLevel};
use crate::plugin::protocol::{Action, Item};
use crate::plugin::PluginHost;
use crate::search::{Candidate, Source};
use flate2::read::GzDecoder;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use uuid::Uuid;

/// Written into an installed plugin to remember where it came from.
const SOURCE_FILE: &str = ".zelt-source";
const MAX_DOWNLOAD_BYTES: u64 = 10 * 1024 * 1024;
const MAX_UNPACKED_BYTES: u64 = 20 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 1000;
/// A command or permission list longer than this cannot be reviewed properly.
const MAX_REVIEW_CHARS: usize = 600;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRef {
    pub owner: String,
    pub name: String,
}

impl RepoRef {
    /// Accepts exactly `owner/repo` using GitHub's characters, so the value can
    /// be put in a URL as is.
    pub fn parse(text: &str) -> Option<Self> {
        let (owner, name) = text.split_once('/')?;
        let owner_ok = (1..=39).contains(&owner.len())
            && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        let name_ok = (1..=100).contains(&name.len())
            && !matches!(name, "." | "..")
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        (owner_ok && name_ok).then(|| Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// `install` with no complete repository yet.
    InstallHint,
    Install(RepoRef),
    List,
    /// `uninstall`, with the text typed after it.
    Uninstall(String),
}

/// Recognizes the installer's commands. `install something` without a `/` is
/// left to the normal search, so applications stay findable.
pub fn parse_query(query: &str) -> Option<Request> {
    let query = query.trim();
    let (word, rest) = query.split_once(char::is_whitespace).unwrap_or((query, ""));
    let rest = rest.trim();
    match word.to_ascii_lowercase().as_str() {
        "install" if rest.is_empty() => Some(Request::InstallHint),
        "install" if rest.contains('/') => {
            Some(RepoRef::parse(rest).map_or(Request::InstallHint, Request::Install))
        }
        "plugins" if rest.is_empty() => Some(Request::List),
        "uninstall" => Some(Request::Uninstall(rest.to_owned())),
        _ => None,
    }
}

/// What activating an installer row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostCommand {
    Download(RepoRef),
    /// The token ties the confirmation to the download that was reviewed.
    Confirm(String),
    Cancel,
    AskUninstall(String),
    Uninstall(String),
}

/// Rows to show after a command, and which one starts selected.
#[derive(Debug)]
pub struct View {
    pub rows: Vec<Candidate>,
    pub selected: usize,
}

/// Downloads a repository as a gzipped tar archive.
type Fetch = Box<dyn Fn(&RepoRef) -> Result<Vec<u8>, String> + Send + Sync>;

struct Pending {
    token: String,
    repo: RepoRef,
    dir: PathBuf,
    id: String,
}

pub struct Installer {
    plugins_dir: PathBuf,
    staging_dir: PathBuf,
    host: Arc<PluginHost>,
    fetch: Fetch,
    /// Also serializes installs and uninstalls.
    pending: Mutex<Option<Pending>>,
}

impl Installer {
    /// `data_dir` receives the `plugins` and `staging` directories.
    pub fn new(data_dir: &Path, host: Arc<PluginHost>) -> Self {
        Self::with_fetch(data_dir, host, Box::new(download))
    }

    fn with_fetch(data_dir: &Path, host: Arc<PluginHost>, fetch: Fetch) -> Self {
        let staging_dir = data_dir.join("staging");
        // Left over from a review that was never answered.
        let _ = fs::remove_dir_all(&staging_dir);
        Self {
            plugins_dir: data_dir.join("plugins"),
            staging_dir,
            host,
            fetch,
            pending: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Pending>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Rows for a typed command. Never touches the network.
    pub fn search(&self, request: &Request) -> Vec<Candidate> {
        match request {
            Request::InstallHint => vec![info(
                "Install a plugin from GitHub",
                "Type install owner/repo",
            )],
            Request::Install(repo) => vec![action(
                format!("Install {} from GitHub", repo.slug()),
                "Press Enter to download it and review its permissions".into(),
                HostCommand::Download(repo.clone()),
            )],
            Request::List => self.list_rows(),
            Request::Uninstall(filter) => self.uninstall_rows(filter),
        }
    }

    pub fn run(&self, command: &HostCommand) -> Result<View, String> {
        match command {
            HostCommand::Download(repo) => self.stage(repo),
            HostCommand::Confirm(token) => self.confirm(token),
            HostCommand::Cancel => {
                self.discard(&mut self.lock());
                Ok(message("Cancelled", "Nothing was changed"))
            }
            HostCommand::AskUninstall(id) => self.ask_uninstall(id),
            HostCommand::Uninstall(id) => self.uninstall(id),
        }
    }

    fn discard(&self, pending: &mut Option<Pending>) {
        if let Some(old) = pending.take() {
            let _ = fs::remove_dir_all(old.dir);
        }
    }

    fn stage(&self, repo: &RepoRef) -> Result<View, String> {
        let mut pending = self.lock();
        self.discard(&mut pending);

        let archive = (self.fetch)(repo)?;
        let token = Uuid::new_v4().to_string();
        let dir = self.staging_dir.join(&token);
        let review = unpack(&archive, &dir).and_then(|()| self.review(repo, &dir, &token));
        match review {
            Ok((id, view)) => {
                *pending = Some(Pending {
                    token,
                    repo: repo.clone(),
                    dir,
                    id,
                });
                Ok(view)
            }
            Err(error) => {
                let _ = fs::remove_dir_all(&dir);
                Err(format!("cannot install {}: {error}", repo.slug()))
            }
        }
    }

    /// Validates the staged plugin and describes what it asks for.
    fn review(&self, repo: &RepoRef, dir: &Path, token: &str) -> Result<(String, View), String> {
        if !dir.join(manifest::MANIFEST_FILE).is_file() {
            return Err("the repository has no manifest.json at its root".into());
        }
        let plugin = manifest::load(dir, self.host.registry(), self.host.launcher_version())
            .map_err(|e| e.to_string())?;
        let m = &plugin.manifest;
        self.ensure_new(&m.id)?;

        let command = m
            .entrypoint
            .iter()
            .map(|arg| format!("{:?}", clean(arg)))
            .collect::<Vec<_>>()
            .join(" ");
        let receives = if !m.capabilities.iter().any(|c| c == "stdio:query") {
            "No queries".to_owned()
        } else if m.triggers.is_empty() {
            "EVERY query you type".to_owned()
        } else {
            format!("Queries starting with {}", clean(&m.triggers.join(", ")))
        };
        let permissions = permissions(&plugin);
        if [&command, &receives, &permissions]
            .iter()
            .any(|text| text.chars().count() > MAX_REVIEW_CHARS)
        {
            return Err("its command or permissions are too long to review".into());
        }

        let mut warning = "Zelt does not yet confine plugins: it can read your files and use \
                           the network with your account, whatever it declares."
            .to_owned();
        if m.sandbox == SandboxLevel::Unrestricted && !self.host.is_confirmed_unsandboxed(&m.id) {
            warning.push_str(
                " It asks for sandbox \"none\" and will not start until you add its id to \
                 confirmed_unsandboxed_plugins in user.json.",
            );
        }
        let description = m.description.as_deref().map(clean).unwrap_or_default();

        let rows = vec![
            info(
                &format!("Review {} {}", short(&m.name), short(&m.version)),
                &format!(
                    "github.com/{} · id {} · {}",
                    repo.slug(),
                    short(&m.id),
                    short(&description)
                ),
            ),
            info("Runs this command", &command),
            info("Receives", &receives),
            info("Requested permissions", &permissions),
            info("Only install code you trust", &warning),
            action(
                "Cancel".into(),
                "Delete the download".into(),
                HostCommand::Cancel,
            ),
            action(
                "Install and enable".into(),
                format!("Allow {} to run", short(&m.name)),
                HostCommand::Confirm(token.to_owned()),
            ),
        ];
        // A second Enter pressed by habit must not install.
        let selected = rows.len() - 2;
        Ok((m.id.clone(), View { rows, selected }))
    }

    fn ensure_new(&self, id: &str) -> Result<(), String> {
        if self.host.get(id).is_some() || self.plugins_dir.join(id).exists() {
            return Err(format!(
                "a plugin with id {id} is already installed; uninstall it first"
            ));
        }
        Ok(())
    }

    fn confirm(&self, token: &str) -> Result<View, String> {
        let mut pending = self.lock();
        if !pending.as_ref().is_some_and(|p| p.token == token) {
            return Err("that review has expired; run install again".into());
        }
        let Some(staged) = pending.take() else {
            return Err("nothing to install".into());
        };
        let installed = self.activate(&staged);
        if installed.is_err() {
            let _ = fs::remove_dir_all(&staged.dir);
        }
        let plugin = installed?;
        let usage = match plugin.manifest.triggers.first() {
            Some(trigger) => format!("Type {} to use it", clean(trigger)),
            None => "It answers every query".to_owned(),
        };
        Ok(message(
            &format!("Installed {}", short(&plugin.manifest.name)),
            &usage,
        ))
    }

    fn activate(&self, staged: &Pending) -> Result<LoadedPlugin, String> {
        self.ensure_new(&staged.id)?;
        let target = self.plugins_dir.join(&staged.id);
        fs::write(staged.dir.join(SOURCE_FILE), staged.repo.slug())
            .and_then(|()| fs::create_dir_all(&self.plugins_dir))
            .and_then(|()| fs::rename(&staged.dir, &target))
            .map_err(|e| format!("cannot install the plugin: {e}"))?;
        self.host.add(&target).inspect_err(|_| {
            let _ = fs::remove_dir_all(&target);
        })
    }

    /// The directory of a plugin this installer may delete.
    fn removable(&self, plugin: &LoadedPlugin) -> bool {
        self.plugins_dir
            .canonicalize()
            .is_ok_and(|root| plugin.dir.parent() == Some(root.as_path()))
    }

    fn source(plugin: &LoadedPlugin) -> Option<String> {
        let text = fs::read_to_string(plugin.dir.join(SOURCE_FILE)).ok()?;
        RepoRef::parse(text.trim()).map(|repo| repo.slug())
    }

    fn list_rows(&self) -> Vec<Candidate> {
        let mut rows = Vec::new();
        for meta in self.host.list() {
            let Some(plugin) = self.host.get(&meta.id) else {
                continue;
            };
            let removable = self.removable(&plugin);
            let origin = match Self::source(&plugin) {
                Some(source) if removable => format!("from {source} · Enter to uninstall"),
                _ if removable => "added by you · Enter to uninstall".to_owned(),
                _ => "bundled".to_owned(),
            };
            let triggers = match meta.triggers.is_empty() {
                true => "every query".to_owned(),
                false => clean(&meta.triggers.join(", ")),
            };
            let title = format!("{} {}", short(&meta.name), short(&meta.version));
            let mut subtitle = format!("{} · {triggers} · {origin}", meta.id);
            if let Some(problem) = &meta.status_detail {
                subtitle = format!("Unavailable: {} · {subtitle}", short(problem));
            }
            rows.push(if removable {
                action(title, subtitle, HostCommand::AskUninstall(meta.id))
            } else {
                info(&title, &subtitle)
            });
        }
        for rejected in self.host.rejected() {
            rows.push(info(
                "Plugin skipped",
                &format!("{}: {}", rejected.dir, short(&rejected.error)),
            ));
        }
        rows.push(info(
            "Add a plugin",
            "Type install owner/repo to install one from GitHub",
        ));
        number(rows)
    }

    fn uninstall_rows(&self, filter: &str) -> Vec<Candidate> {
        let needle = filter.to_lowercase();
        let rows: Vec<Candidate> = self
            .host
            .plugins()
            .iter()
            .filter(|p| self.removable(p))
            .filter(|p| {
                p.manifest.id.contains(&needle) || p.manifest.name.to_lowercase().contains(&needle)
            })
            .map(|p| {
                action(
                    format!("Uninstall {}", short(&p.manifest.name)),
                    p.manifest.id.clone(),
                    HostCommand::AskUninstall(p.manifest.id.clone()),
                )
            })
            .collect();
        if rows.is_empty() {
            return vec![info(
                "Nothing to uninstall",
                "No plugin you installed matches",
            )];
        }
        number(rows)
    }

    fn find_removable(&self, id: &str) -> Result<LoadedPlugin, String> {
        self.host
            .get(id)
            .filter(|plugin| self.removable(plugin))
            .ok_or_else(|| format!("{id} is not a plugin you can uninstall"))
    }

    fn ask_uninstall(&self, id: &str) -> Result<View, String> {
        let plugin = self.find_removable(id)?;
        let rows = number(vec![
            info(
                &format!("Uninstall {}?", short(&plugin.manifest.name)),
                &format!("This deletes {}", plugin.dir.display()),
            ),
            action(
                "Cancel".into(),
                "Keep the plugin".into(),
                HostCommand::Cancel,
            ),
            action(
                "Uninstall".into(),
                "Delete its files".into(),
                HostCommand::Uninstall(id.to_owned()),
            ),
        ]);
        Ok(View { rows, selected: 1 })
    }

    fn uninstall(&self, id: &str) -> Result<View, String> {
        let _guard = self.lock();
        let plugin = self.find_removable(id)?;
        self.host.remove(id);
        fs::remove_dir_all(&plugin.dir)
            .map_err(|e| format!("cannot delete {}: {e}", plugin.dir.display()))?;
        Ok(message(
            &format!("Uninstalled {}", short(&plugin.manifest.name)),
            "Its files were deleted",
        ))
    }
}

/// Everything the manifest asks for, in words.
fn permissions(plugin: &LoadedPlugin) -> String {
    let m = &plugin.manifest;
    let p = &m.permissions;
    let list = |items: &[String]| match items.is_empty() {
        true => "none".to_owned(),
        false => clean(&items.join(", ")),
    };
    format!(
        "Capabilities: {} · Network: {} · Read: {} · Write: {} · Environment: {} · Sandbox: {}",
        list(&m.capabilities),
        if p.network { "localhost" } else { "none" },
        list(&p.fs_read),
        list(&p.fs_write),
        list(&p.env),
        match m.sandbox {
            SandboxLevel::Strict => "strict",
            SandboxLevel::Unrestricted => "none",
        }
    )
}

/// Replaces control and direction-changing characters, which could make a
/// reviewed command read as something else.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            c if c.is_control() => ' ',
            '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2069}' => '\u{FFFD}',
            c => c,
        })
        .collect()
}

fn short(text: &str) -> String {
    let text = clean(text);
    match text.char_indices().nth(160) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

fn row(title: String, subtitle: String, command: Option<HostCommand>) -> Candidate {
    Candidate {
        id: "installer:0".into(),
        source: Source::Builtin,
        score: 1.0,
        item: Item {
            id: "installer".into(),
            title,
            subtitle: Some(subtitle),
            icon: None,
            preview: None,
            score: None,
            keywords: Vec::new(),
            action: Action::None,
            valid: None,
        },
        command,
        wrap: true,
    }
}

fn info(title: &str, subtitle: &str) -> Candidate {
    row(title.to_owned(), subtitle.to_owned(), None)
}

fn action(title: String, subtitle: String, command: HostCommand) -> Candidate {
    row(title, subtitle, Some(command))
}

/// Gives each row its own id.
fn number(mut rows: Vec<Candidate>) -> Vec<Candidate> {
    for (index, row) in rows.iter_mut().enumerate() {
        row.id = format!("installer:{index}");
    }
    rows
}

fn message(title: &str, subtitle: &str) -> View {
    View {
        rows: vec![info(title, subtitle)],
        selected: 0,
    }
}

fn download(repo: &RepoRef) -> Result<Vec<u8>, String> {
    use ureq::tls::{RootCerts, TlsConfig};

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(DOWNLOAD_TIMEOUT))
        .user_agent("zelt")
        // Honors certificates installed on this computer.
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();
    // `HEAD` is the default branch.
    let url = format!(
        "https://codeload.github.com/{}/tar.gz/HEAD",
        repo.slug()
    );
    let slug = repo.slug();
    let mut response = agent.get(&url).call().map_err(|e| match e {
        ureq::Error::StatusCode(404) => {
            format!("{slug} was not found (private repositories are not supported)")
        }
        other => format!("cannot download {slug}: {other}"),
    })?;
    response
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD_BYTES)
        .read_to_vec()
        .map_err(|e| format!("cannot download {slug}: {e}"))
}

/// Unpacks a repository archive into `target`, dropping its top directory.
/// Only plain files and directories that stay inside `target` are accepted.
fn unpack(archive: &[u8], target: &Path) -> Result<(), String> {
    let bad = |e: io::Error| format!("cannot unpack the download: {e}");
    // Headers count against the limit too, so allow a little more than the files.
    let reader = GzDecoder::new(archive).take(MAX_UNPACKED_BYTES + 2 * 1024 * 1024);
    let mut tar = tar::Archive::new(reader);
    fs::create_dir_all(target).map_err(bad)?;

    let mut total = 0;
    for (count, entry) in tar.entries().map_err(bad)?.enumerate() {
        let mut entry = entry.map_err(bad)?;
        let kind = entry.header().entry_type();
        if kind.is_pax_global_extensions() {
            continue;
        }
        total += entry.size();
        if count >= MAX_ARCHIVE_ENTRIES || total > MAX_UNPACKED_BYTES {
            return Err("the repository is too large".into());
        }

        let path = entry.path().map_err(bad)?.into_owned();
        let mut relative = PathBuf::new();
        for component in path.components().skip(1) {
            match component {
                Component::Normal(part) if !part.to_string_lossy().contains(['\\', ':']) => {
                    relative.push(part);
                }
                _ => return Err("the download contains an unsafe path".into()),
            }
        }
        if relative.as_os_str().is_empty() {
            continue;
        }
        let destination = target.join(relative);
        if kind.is_dir() {
            fs::create_dir_all(&destination).map_err(bad)?;
        } else if kind.is_file() {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(bad)?;
            }
            let mut file = fs::File::create_new(&destination).map_err(bad)?;
            io::copy(&mut entry, &mut file).map_err(bad)?;
            // Keep only whether the file is executable.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let executable = entry.header().mode().map_err(bad)? & 0o111 != 0;
                let mode = if executable { 0o755 } else { 0o644 };
                file.set_permissions(fs::Permissions::from_mode(mode))
                    .map_err(bad)?;
            }
        } else {
            return Err("the repository contains links or special files".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
