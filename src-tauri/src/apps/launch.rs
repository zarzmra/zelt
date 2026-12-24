//! Starting an application, without a shell.

use super::Launch;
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
            // Signals sent to the launcher's group must not close the app.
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
