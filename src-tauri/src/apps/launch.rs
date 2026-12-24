//! Starting an application, without a shell.

use super::Launch;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

pub fn run(launch: &Launch) -> io::Result<()> {
    match launch {
        Launch::Command { argv, cwd } => {
            let (program, args) = argv
                .split_first()
                .ok_or_else(|| io::Error::other("empty command"))?;
            let mut command = Command::new(program);
            command
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if let Some(dir) = cwd
                .clone()
                .or_else(|| std::env::var_os("HOME").map(Into::into))
                .filter(|dir| dir.is_dir())
            {
                command.current_dir(dir);
            }
            restore_host_environment(&mut command);
            // Signals sent to Zelt's group must not close the app.
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut command, 0);
            let mut child = command.spawn()?;
            // Reap the child so it does not linger as a zombie.
            thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        Launch::Shortcut(path) => open_shortcut(path),
    }
}

/// An AppImage points library, Python and GTK variables into its own files.
/// Programs started from Zelt must not inherit them, or they can fail to run.
pub fn restore_host_environment(command: &mut Command) {
    let Some(appdir) = std::env::var_os("APPDIR").filter(|dir| !dir.is_empty()) else {
        return;
    };
    for (name, value) in host_changes(std::env::vars_os(), Path::new(&appdir)) {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
}

/// The variables to change (`Some`) or remove (`None`).
fn host_changes(
    vars: impl Iterator<Item = (OsString, OsString)>,
    appdir: &Path,
) -> Vec<(OsString, Option<OsString>)> {
    // Set by the AppImage itself, or forced by its GTK startup hook.
    const ADDED: [&str; 7] = [
        "APPDIR",
        "APPIMAGE",
        "APPIMAGE_EXTRACT_AND_RUN",
        "ARGV0",
        "OWD",
        "GTK_THEME",
        "GDK_BACKEND",
    ];
    vars.filter_map(|(name, value)| {
        if ADDED.iter().any(|added| OsStr::new(added) == name) {
            return Some((name, None));
        }
        let entries: Vec<_> = std::env::split_paths(&value).collect();
        if !entries.iter().any(|entry| entry.starts_with(appdir)) {
            return None;
        }
        let kept = entries
            .into_iter()
            .filter(|e| !e.as_os_str().is_empty() && !e.starts_with(appdir));
        let joined = std::env::join_paths(kept).ok()?;
        Some((name, (!joined.is_empty()).then_some(joined)))
    })
    .collect()
}

#[cfg(windows)]
fn open_shortcut(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    // SAFETY: both strings are NUL-terminated and outlive the call; the other
    // pointer arguments are allowed to be null.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Values of 32 or less are error codes.
    if result as usize > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!("Windows error {}", result as usize)))
    }
}

#[cfg(not(windows))]
fn open_shortcut(_path: &Path) -> io::Result<()> {
    Err(io::Error::other("shortcuts can only be opened on Windows"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn appimage_paths_are_removed_from_the_environment() {
        let vars = [
            ("PYTHONHOME", "/tmp/app/usr/"),
            ("PATH", "/tmp/app/usr/bin:/usr/bin:/bin"),
            ("LD_LIBRARY_PATH", "/tmp/app/usr/lib:"),
            ("GTK_THEME", "Adwaita:light"),
            ("HOME", "/home/me"),
            ("URL", "https://example.com"),
        ];
        let vars = vars.map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let mut changes = host_changes(vars.into_iter(), Path::new("/tmp/app"));
        changes.sort();
        let expected = [
            ("GTK_THEME", None),
            ("LD_LIBRARY_PATH", None),
            ("PATH", Some("/usr/bin:/bin")),
            ("PYTHONHOME", None),
        ];
        let expected = expected.map(|(k, v)| (OsString::from(k), v.map(OsString::from)));
        assert_eq!(changes, expected);
    }
}
