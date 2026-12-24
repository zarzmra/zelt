//! macOS application bundles and Windows shortcuts: both are found by file
//! extension and named after the file.

use super::{walk, App, IconSource, Launch};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;

/// Directories holding `.app` bundles.
pub fn macos_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = vec!["/Applications".into(), "/System/Applications".into()];
    dirs.extend(std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Applications")));
    dirs
}

/// Start Menu and Program Files directories, with how deep to search each.
pub fn windows_dirs() -> Vec<(PathBuf, usize)> {
    let under = |var: &str, tail: &str, depth| {
        std::env::var_os(var).map(|root| (PathBuf::from(root).join(tail), depth))
    };
    const START_MENU: &str = "Microsoft/Windows/Start Menu/Programs";
    [
        under("APPDATA", START_MENU, 5),
        under("ProgramData", START_MENU, 5),
        under("ProgramFiles", "", 3),
        under("ProgramFiles(x86)", "", 3),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn scan_macos(dirs: &[PathBuf]) -> Vec<App> {
    collect(dirs.iter().flat_map(|dir| walk(dir, "app", 3)), |path| {
        let launch = Launch::Command {
            argv: vec![OsString::from("/usr/bin/open"), path.clone().into()],
            cwd: None,
        };
        (launch, IconSource::Bundle(path))
    })
}

pub fn scan_windows(dirs: &[(PathBuf, usize)]) -> Vec<App> {
    collect(
        dirs.iter().flat_map(|(dir, depth)| walk(dir, "lnk", *depth)),
        |path| (Launch::Shortcut(path.clone()), IconSource::Shortcut(path)),
    )
}

/// One app per file name; earlier paths win. Uninstallers are left out.
fn collect(
    paths: impl Iterator<Item = PathBuf>,
    target: impl Fn(PathBuf) -> (Launch, IconSource),
) -> Vec<App> {
    let mut seen = HashSet::new();
    paths
        .filter_map(|path| {
            let name = path.file_stem()?.to_string_lossy().into_owned();
            let lower = name.to_lowercase();
            if lower.starts_with("uninstall") || !seen.insert(lower) {
                return None;
            }
            let id = path.to_string_lossy().into_owned();
            let (launch, icon) = target(path);
            Some(App {
                id,
                name,
                detail: None,
                keywords: Vec::new(),
                launch,
                icon: Some(icon),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::test_dir::TestDir;

    #[test]
    fn bundles_are_named_after_the_directory_and_not_entered() {
        let root = TestDir::new();
        root.write("Editor.app/Contents/Helper.app/x", "");
        root.write("Utilities/Terminal.app/x", "");
        let mut names: Vec<_> = scan_macos(&[root.path()]).into_iter().map(|a| a.name).collect();
        names.sort();
        assert_eq!(names, ["Editor", "Terminal"]);
    }

    #[test]
    fn shortcuts_are_deduplicated_and_uninstallers_skipped() {
        let user = TestDir::new();
        let all = TestDir::new();
        user.write("Editor.lnk", "");
        all.write("Vendor/editor.LNK", "");
        all.write("Vendor/Uninstall Editor.lnk", "");
        all.write("Vendor/readme.txt", "");
        let apps = scan_windows(&[(user.path(), 5), (all.path(), 5)]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].launch, Launch::Shortcut(user.path().join("Editor.lnk")));
    }
}
