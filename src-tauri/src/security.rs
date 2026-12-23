//! Capability registry and input checks shared by the plugin loader and the
//! action dispatcher. Plugin data never reaches a shell: commands are argv
//! templates owned by the host, with placeholders substituted as whole values.

use serde::Deserialize;

const REGISTRY_JSON: &str = include_str!("../capabilities.json");

const MAX_URL_LEN: usize = 2048;

#[derive(Debug, Clone, Deserialize)]
pub struct CapabilityDef {
    pub id: String,
    #[allow(dead_code)]
    pub description: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AllowedCommand {
    pub id: String,
    pub cmd: Vec<String>,
    pub platform: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CapabilityRegistry {
    pub version: String,
    pub capabilities: Vec<CapabilityDef>,
    pub command_allowlist: Vec<AllowedCommand>,
}

impl CapabilityRegistry {
    /// The registry embedded at compile time from `src-tauri/capabilities.json`.
    pub fn builtin() -> Self {
        serde_json::from_str(REGISTRY_JSON).expect("embedded capabilities.json must be valid")
    }

    pub fn is_known(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c.id == capability)
    }

    /// Resolves an allow-listed command for the current platform into an argv
    /// vector. Each `{{name}}` placeholder is replaced by the matching value.
    pub fn resolve_command(&self, id: &str, vars: &[(&str, &str)]) -> Option<Vec<String>> {
        let platform = current_platform();
        self.command_allowlist
            .iter()
            .find(|c| c.id == id && c.platform == platform)
            .map(|c| c.cmd.iter().map(|arg| substitute(arg, vars)).collect())
    }
}

fn current_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

fn substitute(arg: &str, vars: &[(&str, &str)]) -> String {
    let mut out = arg.to_owned();
    for (name, value) in vars {
        out = out.replace(&format!("{{{{{name}}}}}"), value);
    }
    out
}

/// True if `value` contains a character sequence that could be interpreted by
/// a shell. Used to reject manifest entrypoints (SPEC 4.1).
pub fn contains_shell_metachar(value: &str) -> bool {
    value.contains([';', '|', '&', '>', '<', '`', '\0', '\n', '\r']) || value.contains("$(")
}

/// Accepts only absolute http/https URLs without whitespace or control
/// characters (SPEC 4.4).
pub fn validate_http_url(url: &str) -> Result<(), String> {
    if url.len() > MAX_URL_LEN {
        return Err("URL is too long".into());
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL contains whitespace or control characters".into());
    }
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or_else(|| "only http and https URLs are allowed".to_string())?;
    if rest.is_empty() || rest.starts_with('/') {
        return Err("URL has no host".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_registry_parses() {
        let registry = CapabilityRegistry::builtin();
        assert_eq!(registry.version, "1");
        assert!(registry.is_known("stdio:query"));
        assert!(!registry.is_known("fs:everything"));
    }

    #[test]
    fn open_browser_resolves_for_this_platform() {
        let registry = CapabilityRegistry::builtin();
        let argv = registry
            .resolve_command("open_browser", &[("url", "https://example.com")])
            .expect("open_browser must exist for every supported platform");
        assert_eq!(argv.last().map(String::as_str), Some("https://example.com"));
        assert!(registry.resolve_command("rm_rf", &[]).is_none());
    }

    #[test]
    fn shell_metacharacters_are_detected() {
        for bad in ["a;b", "a|b", "a&b", "a>b", "a<b", "a`b`", "$(id)", "a\nb"] {
            assert!(contains_shell_metachar(bad), "{bad:?} should be rejected");
        }
        for ok in ["python3", "main.py", "--flag=value", "$HOME"] {
            assert!(!contains_shell_metachar(ok), "{ok:?} should be accepted");
        }
    }

    #[test]
    fn url_validation() {
        assert!(validate_http_url("https://example.com/a?b=c").is_ok());
        assert!(validate_http_url("HTTP://example.com").is_ok());
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://",
            "https:///path",
            "https://exa mple.com",
            "-https://example.com",
            "ftp://example.com",
        ] {
            assert!(validate_http_url(bad).is_err(), "{bad:?} should be rejected");
        }
    }
}
