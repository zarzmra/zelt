//! Freedesktop `.desktop` entries: discovery and `Exec` parsing.
//!
//! `Exec` lines are split into an argv vector here and never handed to a shell.

use super::{walk, App, IconSource, Launch};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_ENTRY_BYTES: u64 = 256 * 1024;

/// What the desktop entry rules depend on in the user's session.
#[derive(Debug, Default)]
pub struct Session {
    /// `XDG_CURRENT_DESKTOP`, split on `:`.
    pub desktops: Vec<String>,
    /// Locale without encoding, such as `de_DE`.
    pub locale: String,
}

impl Session {
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let locale = var("LC_ALL").or_else(|| var("LC_MESSAGES")).or_else(|| var("LANG"));
        Self {
            desktops: var("XDG_CURRENT_DESKTOP")
                .map(|v| v.split(':').map(str::to_owned).collect())
                .unwrap_or_default(),
            locale: locale
                .and_then(|l| l.split(['.', '@']).next().map(str::to_owned))
                .unwrap_or_default(),
        }
    }
}

/// `applications` directories in order of precedence.
pub fn application_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".local/share")));
    let data_dirs = std::env::var_os("XDG_DATA_DIRS")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());

    let mut roots: Vec<PathBuf> = data_home.iter().cloned().collect();
    roots.extend(data_home.map(|d| d.join("flatpak/exports/share")));
    roots.extend(std::env::split_paths(&data_dirs));
    roots.push("/var/lib/flatpak/exports/share".into());
    roots.push("/var/lib/snapd/desktop".into());

    let mut seen = HashSet::new();
    roots
        .into_iter()
        .map(|root| root.join("applications"))
        .filter(|dir| seen.insert(dir.clone()))
        .collect()
}

/// Reads every entry under `dirs`. The first file with a given desktop id wins,
/// even when it hides the application, so users can override system entries.
pub fn scan(dirs: &[PathBuf], session: &Session) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in dirs {
        for path in walk(dir, "desktop", 4) {
            let Ok(relative) = path.strip_prefix(dir) else {
                continue;
            };
            let id = relative.to_string_lossy().replace('/', "-");
            if !seen.insert(id.clone()) {
                continue;
            }
            let mut text = String::new();
            let read = fs::File::open(&path)
                .and_then(|file| file.take(MAX_ENTRY_BYTES).read_to_string(&mut text));
            if read.is_ok() {
                apps.extend(parse(&id, &path, &text, session));
            }
        }
    }
    apps
}

/// Builds an [`App`] from one file, or `None` if it should not be listed.
fn parse(id: &str, path: &Path, text: &str, session: &Session) -> Option<App> {
    let mut group = false;
    let mut entries: Vec<(&str, String)> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            group = line == "[Desktop Entry]";
        } else if group && !line.starts_with('#') {
            if let Some((key, value)) = line.split_once('=') {
                entries.push((key.trim_end(), unescape(value.trim_start())));
            }
        }
    }
    let get = |key: &str| entries.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str());
    let localized = |key: &str| {
        let language = session.locale.split('_').next().unwrap_or_default();
        get(&format!("{key}[{}]", session.locale))
            .or_else(|| get(&format!("{key}[{language}]")))
            .or_else(|| get(key))
    };
    let listed = |key: &str| {
        get(key).is_some_and(|v| v.split(';').any(|d| session.desktops.iter().any(|s| s == d)))
    };

    if get("Type") != Some("Application")
        || get("NoDisplay") == Some("true")
        || get("Hidden") == Some("true")
        || listed("NotShowIn")
        || (get("OnlyShowIn").is_some() && !listed("OnlyShowIn"))
        || get("TryExec").is_some_and(|program| !program_exists(program))
    {
        return None;
    }

    let name = localized("Name").filter(|n| !n.is_empty())?.to_owned();
    let argv = parse_exec(get("Exec")?, &name, path)?;
    // Terminal applications need a terminal emulator, which `gio` picks.
    let launch = if get("Terminal") == Some("true") {
        Launch::Command {
            argv: vec!["gio".into(), "launch".into(), path.into()],
            cwd: None,
        }
    } else {
        Launch::Command {
            argv,
            cwd: get("Path").filter(|p| !p.is_empty()).map(PathBuf::from),
        }
    };

    let mut keywords: Vec<String> = [get("Name"), localized("GenericName")]
        .into_iter()
        .flatten()
        .map(str::to_owned)
        .collect();
    if let Some(list) = localized("Keywords") {
        keywords.extend(list.split(';').filter(|k| !k.is_empty()).map(str::to_owned));
    }

    Some(App {
        id: id.to_owned(),
        detail: localized("Comment").or_else(|| localized("GenericName")).map(str::to_owned),
        name,
        keywords,
        launch,
        icon: get("Icon")
            .filter(|i| !i.is_empty())
            .map(|i| IconSource::Theme(i.to_owned())),
    })
}

/// The string escapes of the desktop entry format.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            // Left for the `Exec` quoting rules.
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

/// Splits an `Exec` value into argv. Returns `None` if it is empty or has an
/// unterminated quote. File and URL field codes are dropped: Zelt never
/// passes documents.
fn parse_exec(exec: &str, name: &str, path: &Path) -> Option<Vec<OsString>> {
    let mut argv = Vec::new();
    let mut chars = exec.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if chars.peek().is_none() {
            break;
        }
        let mut arg = String::new();
        let mut quoted = false;
        let mut had_quotes = false;
        while let Some(c) = chars.next_if(|c| quoted || !c.is_whitespace()) {
            match c {
                '"' => {
                    quoted = !quoted;
                    had_quotes = true;
                }
                '\\' if quoted => arg.push(chars.next()?),
                '%' => match chars.next() {
                    Some('%') => arg.push('%'),
                    Some('c') => arg.push_str(name),
                    Some('k') => arg.push_str(&path.to_string_lossy()),
                    _ => {}
                },
                _ => arg.push(c),
            }
        }
        if quoted {
            return None;
        }
        if had_quotes || !arg.is_empty() {
            argv.push(OsString::from(arg));
        }
    }
    (!argv.is_empty()).then_some(argv)
}

fn program_exists(program: &str) -> bool {
    let path = Path::new(program);
    if path.is_absolute() {
        return path.is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::test_dir::TestDir;

    fn argv(exec: &str) -> Option<Vec<String>> {
        parse_exec(exec, "Name", Path::new("/a.desktop"))
            .map(|a| a.into_iter().map(|s| s.to_string_lossy().into_owned()).collect())
    }

    #[test]
    fn exec_is_split_without_a_shell() {
        assert_eq!(argv("firefox %u").unwrap(), ["firefox"]);
        assert_eq!(argv(r#""/opt/My App/run" --x="a b" 100%%"#).unwrap(), ["/opt/My App/run", "--x=a b", "100%"]);
        assert_eq!(argv("app ; rm -rf $HOME").unwrap(), ["app", ";", "rm", "-rf", "$HOME"]);
        assert_eq!(argv(r#"sh -c "echo \"hi\"""#).unwrap(), ["sh", "-c", r#"echo "hi""#]);
        assert!(argv("").is_none());
        assert!(argv(r#""open"#).is_none());
    }

    #[test]
    fn entries_are_filtered_localized_and_overridable() {
        let user = TestDir::new();
        let system = TestDir::new();
        let entry = |name: &str, extra: &str| {
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec=run\n{extra}")
        };
        system.write("editor.desktop", &entry("Editor", "Name[de]=Bearbeiter\n[Desktop Action x]\nName=Wrong\n"));
        system.write("sub/tool.desktop", &entry("Tool", ""));
        system.write("hidden.desktop", &entry("Shown", ""));
        system.write("silent.desktop", &entry("Silent", "NoDisplay=true\n"));
        system.write("kde.desktop", &entry("Kde", "OnlyShowIn=KDE;\n"));
        system.write("gone.desktop", &entry("Gone", "TryExec=definitely-not-installed-xyz\n"));
        system.write("link.desktop", "[Desktop Entry]\nType=Link\nName=Link\n");
        user.write("hidden.desktop", &entry("Shown", "Hidden=true\n"));

        let session = Session { desktops: vec!["GNOME".into()], locale: "de_DE".into() };
        let apps = scan(&[user.path(), system.path()], &session);
        let mut found: Vec<_> = apps.iter().map(|a| (a.id.as_str(), a.name.as_str())).collect();
        found.sort();
        assert_eq!(found, [("editor.desktop", "Bearbeiter"), ("sub-tool.desktop", "Tool")]);
        let editor = apps.iter().find(|a| a.id == "editor.desktop").unwrap();
        assert!(editor.keywords.contains(&"Editor".to_string()));
    }
}
