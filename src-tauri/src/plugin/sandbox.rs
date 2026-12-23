//! Process launch policy for plugins (SPEC 4.6).
//!
//! What this module enforces today:
//!
//! * the entrypoint is executed directly from an argv array, never via a shell;
//! * the working directory is the plugin directory (validated by the manifest
//!   loader);
//! * the environment is cleared and only `PATH`, `HOME` and
//!   `LAUNCHER_PLUGIN_ID` are passed (plus the variables a `sandbox: "none"`
//!   plugin lists in `permissions.env`, once the user has confirmed it);
//! * stdin/stdout/stderr are pipes, with no inherited handles;
//! * `sandbox: "none"` plugins refuse to start unless the user confirmed them.
//!
//! What it does NOT enforce yet: OS-level confinement of filesystem and
//! network access (Landlock/seccomp on Linux, Seatbelt on macOS, job objects or
//! AppContainer on Windows). A `strict` plugin is therefore limited by the
//! rules above and by the host-side limits in `manager.rs`, but a malicious
//! plugin binary can still open files or sockets on its own. Only install
//! plugins you trust until that layer exists.

use super::manifest::{LoadedPlugin, SandboxLevel};
use std::fmt;
use std::process::{Child, Command, Stdio};

#[derive(Debug)]
pub enum SpawnError {
    /// `sandbox: "none"` requires the plugin id in `confirmed_unsandboxed_plugins`.
    ConfirmationRequired(String),
    Io(std::io::Error),
}

impl fmt::Display for SpawnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpawnError::ConfirmationRequired(id) => write!(
                f,
                "plugin {id} requests sandbox \"none\"; add its id to \
                 confirmed_unsandboxed_plugins in user.json to allow it"
            ),
            SpawnError::Io(e) => write!(f, "failed to start plugin process: {e}"),
        }
    }
}

impl std::error::Error for SpawnError {}

/// Environment variables every plugin receives (when set on the host).
const BASE_ENV: &[&str] = if cfg!(windows) {
    &["PATH", "HOME", "SystemRoot"]
} else {
    &["PATH", "HOME"]
};

/// Spawns the plugin process according to its sandbox level.
pub fn spawn(plugin: &LoadedPlugin, user_confirmed_unsandboxed: bool) -> Result<Child, SpawnError> {
    let manifest = &plugin.manifest;
    if manifest.sandbox == SandboxLevel::Unrestricted && !user_confirmed_unsandboxed {
        return Err(SpawnError::ConfirmationRequired(manifest.id.clone()));
    }

    let mut command = Command::new(&plugin.executable);
    command
        .args(&manifest.entrypoint[1..])
        .current_dir(&plugin.cwd)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    for key in BASE_ENV {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command.env("LAUNCHER_PLUGIN_ID", &manifest.id);

    if manifest.sandbox == SandboxLevel::Unrestricted {
        for key in manifest.permissions.env.iter().filter(|k| is_env_name(k)) {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    command.spawn().map_err(SpawnError::Io)
}

fn is_env_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_names_are_restricted() {
        assert!(is_env_name("MY_TOKEN_1"));
        for bad in ["", "A=B", "A B", "A-B", "A\0"] {
            assert!(!is_env_name(bad), "{bad:?}");
        }
    }
}
