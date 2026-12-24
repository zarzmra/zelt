//! Plugin manifest parsing and validation (SPEC 4.1).

use crate::security::{contains_shell_metachar, CapabilityRegistry};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const MANIFEST_FILE: &str = "manifest.json";
pub const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const SCHEMA_VERSION: &str = "1";
/// Generous because it also covers `launcher.initialize`: a cold-starting
/// interpreter on low-end hardware can take well over five seconds.
const DEFAULT_TIMEOUT_MS: u64 = 15_000;
const DEFAULT_MAX_RESULTS: u64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SandboxLevel {
    #[default]
    #[serde(rename = "strict")]
    Strict,
    #[serde(rename = "none")]
    Unrestricted,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Permissions {
    pub network: bool,
    pub fs_read: Vec<String>,
    pub fs_write: Vec<String>,
    pub env: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub schema_version: String,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    pub entrypoint: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_max_results")]
    pub max_results: u64,
    #[serde(default)]
    pub sandbox: SandboxLevel,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub min_launcher_version: Option<String>,
}

fn default_timeout_ms() -> u64 {
    DEFAULT_TIMEOUT_MS
}

fn default_max_results() -> u64 {
    DEFAULT_MAX_RESULTS
}

/// A manifest that passed validation, together with the paths resolved
/// against the plugin directory.
#[derive(Debug, Clone)]
pub struct LoadedPlugin {
    pub manifest: Manifest,
    /// Canonical plugin directory.
    pub dir: PathBuf,
    /// Canonical working directory, guaranteed to be inside `dir`.
    pub cwd: PathBuf,
    /// Resolved executable for `entrypoint[0]`.
    pub executable: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError(pub String);

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ManifestError {}

fn err<T>(message: impl Into<String>) -> Result<T, ManifestError> {
    Err(ManifestError(message.into()))
}

/// Loads and validates `<dir>/manifest.json`.
pub fn load(
    dir: &Path,
    registry: &CapabilityRegistry,
    launcher_version: &str,
) -> Result<LoadedPlugin, ManifestError> {
    let dir = dir
        .canonicalize()
        .map_err(|e| ManifestError(format!("cannot resolve plugin directory: {e}")))?;
    let text = read_manifest_text(&dir.join(MANIFEST_FILE))?;
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|e| ManifestError(format!("invalid manifest: {e}")))?;

    validate_fields(&manifest, registry, launcher_version)?;
    let cwd = resolve_cwd(&dir, manifest.cwd.as_deref())?;
    let executable = resolve_executable(&dir, &cwd, &manifest.entrypoint[0])?;

    Ok(LoadedPlugin {
        manifest,
        dir,
        cwd,
        executable,
    })
}

fn read_manifest_text(path: &Path) -> Result<String, ManifestError> {
    let file = File::open(path).map_err(|e| ManifestError(format!("cannot open manifest: {e}")))?;
    let mut bytes = Vec::new();
    // Read one byte past the limit so an oversized file is detected without
    // trusting the file size reported by the OS.
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| ManifestError(format!("cannot read manifest: {e}")))?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return err(format!("manifest exceeds {} bytes", MAX_MANIFEST_BYTES));
    }
    String::from_utf8(bytes).map_err(|_| ManifestError("manifest is not valid UTF-8".into()))
}

fn validate_fields(
    m: &Manifest,
    registry: &CapabilityRegistry,
    launcher_version: &str,
) -> Result<(), ManifestError> {
    if m.schema_version != SCHEMA_VERSION {
        return err(format!(
            "unsupported schema_version {:?} (expected {SCHEMA_VERSION:?})",
            m.schema_version
        ));
    }
    if !is_valid_id(&m.id) {
        return err(format!("id {:?} does not match ^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$", m.id));
    }
    if m.name.trim().is_empty() {
        return err("name must not be empty");
    }
    if parse_version(&m.version).is_none() {
        return err(format!("version {:?} is not a SemVer string", m.version));
    }
    if m.entrypoint.is_empty() || m.entrypoint[0].is_empty() {
        return err("entrypoint must be a non-empty argv array");
    }
    if let Some(bad) = m.entrypoint.iter().find(|a| contains_shell_metachar(a)) {
        return err(format!("entrypoint element {bad:?} contains shell metacharacters"));
    }
    if m.triggers.iter().any(|t| t.is_empty() || t.chars().any(char::is_whitespace)) {
        return err("triggers must be non-empty strings without whitespace");
    }
    if let Some(unknown) = m.capabilities.iter().find(|c| !registry.is_known(c)) {
        return err(format!("unknown capability {unknown:?}"));
    }
    require_capability(m, "net:localhost", m.permissions.network, "network")?;
    require_capability(m, "fs:read", !m.permissions.fs_read.is_empty(), "fs_read")?;
    require_capability(m, "fs:write", !m.permissions.fs_write.is_empty(), "fs_write")?;
    if m.timeout_ms == 0 {
        return err("timeout_ms must be greater than zero");
    }
    if m.max_results == 0 {
        return err("max_results must be greater than zero");
    }
    if let Some(min) = &m.min_launcher_version {
        let required = parse_version(min)
            .ok_or_else(|| ManifestError(format!("min_launcher_version {min:?} is not SemVer")))?;
        let current = parse_version(launcher_version).unwrap_or((0, 0, 0));
        if current < required {
            return err(format!(
                "requires launcher {min} or newer (running {launcher_version})"
            ));
        }
    }
    Ok(())
}

fn require_capability(
    m: &Manifest,
    capability: &str,
    requested: bool,
    permission: &str,
) -> Result<(), ManifestError> {
    if requested && !m.capabilities.iter().any(|c| c == capability) {
        return err(format!(
            "permission `{permission}` requires the {capability:?} capability to be declared"
        ));
    }
    Ok(())
}

/// `^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$`
fn is_valid_id(id: &str) -> bool {
    let is_alnum = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    let (Some(first), Some(last)) = (id.chars().next(), id.chars().last()) else {
        return false;
    };
    is_alnum(first) && is_alnum(last) && id.chars().all(|c| is_alnum(c) || c == '.' || c == '-')
}

/// Parses `MAJOR.MINOR.PATCH`, ignoring any pre-release or build suffix.
pub fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Resolves the plugin working directory. It must be relative, free of `..`,
/// and still inside the plugin directory after symlinks are resolved.
fn resolve_cwd(plugin_dir: &Path, cwd: Option<&str>) -> Result<PathBuf, ManifestError> {
    let relative = Path::new(cwd.unwrap_or("."));
    if relative.is_absolute()
        || relative
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_) | Component::RootDir))
    {
        return err("cwd must be a relative path inside the plugin directory");
    }
    let resolved = plugin_dir
        .join(relative)
        .canonicalize()
        .map_err(|e| ManifestError(format!("cwd does not exist: {e}")))?;
    if !resolved.starts_with(plugin_dir) {
        return err("cwd resolves outside the plugin directory");
    }
    Ok(resolved)
}

/// Resolves `entrypoint[0]` to an executable file.
///
/// * a bare name (`python3`) is looked up on `PATH`;
/// * a relative path (`./run.sh`) is resolved against the plugin cwd and must
///   stay inside the plugin directory;
/// * an absolute path is used as is.
fn resolve_executable(plugin_dir: &Path, cwd: &Path, program: &str) -> Result<PathBuf, ManifestError> {
    let path = Path::new(program);
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else if path.components().count() > 1 || program.starts_with('.') {
        let resolved = cwd
            .join(path)
            .canonicalize()
            .map_err(|e| ManifestError(format!("entrypoint {program:?} not found: {e}")))?;
        if !resolved.starts_with(plugin_dir) {
            return err(format!("entrypoint {program:?} resolves outside the plugin directory"));
        }
        resolved
    } else {
        find_on_path(program)
            .ok_or_else(|| ManifestError(format!("entrypoint {program:?} not found on PATH")))?
    };
    if is_executable_file(&candidate) {
        Ok(candidate)
    } else {
        err(format!("entrypoint {} is not an executable file", candidate.display()))
    }
}

fn find_on_path(program: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).find_map(|dir| {
        let plain = dir.join(program);
        if is_executable_file(&plain) {
            return Some(plain);
        }
        // Only `.exe` is tried on Windows: launching `.cmd`/`.bat` files
        // implicitly goes through cmd.exe, which would defeat the no-shell rule.
        if cfg!(windows) {
            let exe = dir.join(format!("{program}.exe"));
            if is_executable_file(&exe) {
                return Some(exe);
            }
        }
        None
    })
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn registry() -> CapabilityRegistry {
        CapabilityRegistry::builtin()
    }

    /// Creates a unique temporary plugin directory containing `manifest`.
    fn plugin_dir(manifest: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "launcher-manifest-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
        dir
    }

    /// A manifest using a binary that exists on every unix and windows CI box.
    fn manifest_with(extra: &str) -> String {
        let program = if cfg!(windows) { "cmd" } else { "sh" };
        format!(
            r#"{{"schema_version":"1","id":"com.example.test","name":"Test","version":"1.0.0",
               "entrypoint":["{program}"]{extra}}}"#
        )
    }

    fn load_str(manifest: &str) -> Result<LoadedPlugin, ManifestError> {
        let dir = plugin_dir(manifest);
        let result = load(&dir, &registry(), "1.0.0");
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    fn rejected(extra: &str, needle: &str) {
        let error = load_str(&manifest_with(extra)).expect_err("manifest should be rejected");
        assert!(error.0.contains(needle), "expected {needle:?} in {error}");
    }

    #[test]
    fn minimal_manifest_gets_defaults() {
        let plugin = load_str(&manifest_with("")).expect("valid manifest");
        assert_eq!(plugin.manifest.timeout_ms, 15_000);
        assert_eq!(plugin.manifest.max_results, 10);
        assert_eq!(plugin.manifest.sandbox, SandboxLevel::Strict);
        assert!(plugin.cwd.starts_with(&plugin.dir));
    }

    #[test]
    fn id_rule() {
        for ok in ["a", "com.example.calc", "a-b.c1", "0x"] {
            assert!(is_valid_id(ok), "{ok:?}");
        }
        for bad in ["", "-a", "a-", ".a", "a.", "A", "a_b", "a b", "a/b"] {
            assert!(!is_valid_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn rejects_shell_metacharacters_in_entrypoint() {
        let program = if cfg!(windows) { "cmd" } else { "sh" };
        let manifest = manifest_with("").replace(
            &format!(r#""entrypoint":["{program}"]"#),
            &format!(r#""entrypoint":["{program}","a; rm -rf /"]"#),
        );
        let error = load_str(&manifest).expect_err("manifest should be rejected");
        assert!(error.0.contains("metacharacters"), "{error}");
    }

    #[test]
    fn rejects_string_entrypoint() {
        let manifest = r#"{"schema_version":"1","id":"a","name":"A","version":"1.0.0","entrypoint":"sh -c x"}"#;
        assert!(load_str(manifest).is_err());
    }

    #[test]
    fn rejects_unknown_capability_and_missing_grants() {
        rejected(r#","capabilities":["root:everything"]"#, "unknown capability");
        rejected(r#","permissions":{"network":true}"#, "net:localhost");
        rejected(r#","permissions":{"fs_read":["/etc"]}"#, "fs:read");
        assert!(load_str(&manifest_with(
            r#","capabilities":["net:localhost"],"permissions":{"network":true}"#
        ))
        .is_ok());
    }

    #[test]
    fn rejects_bad_schema_version_and_launcher_requirement() {
        let manifest = manifest_with("").replace(r#""schema_version":"1""#, r#""schema_version":"2""#);
        assert!(load_str(&manifest).is_err());
        rejected(r#","min_launcher_version":"9.0.0""#, "requires launcher");
    }

    #[test]
    fn rejects_cwd_escape() {
        rejected(r#","cwd":"..""#, "cwd");
        rejected(r#","cwd":"/tmp""#, "cwd");
    }

    #[test]
    fn rejects_missing_executable() {
        let manifest = manifest_with("").replace(
            if cfg!(windows) { r#""cmd""# } else { r#""sh""# },
            r#""definitely-not-a-real-binary-xyz""#,
        );
        let error = load_str(&manifest).unwrap_err();
        assert!(error.0.contains("not found"), "{error}");
    }

    #[test]
    fn rejects_oversized_manifest() {
        let padding = " ".repeat(MAX_MANIFEST_BYTES as usize);
        let error = load_str(&format!("{}{padding}", manifest_with(""))).unwrap_err();
        assert!(error.0.contains("exceeds"), "{error}");
    }

    #[test]
    fn version_parsing() {
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2.3-beta.1+build"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(parse_version("a.b.c"), None);
    }
}
