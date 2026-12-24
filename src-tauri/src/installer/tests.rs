use super::*;
use crate::security::CapabilityRegistry;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::sync::atomic::{AtomicU32, Ordering};
use tar::{EntryType, Header};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "zelt-installer-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A gzipped tar like GitHub's: everything under one top directory. Names are
/// written into the header directly so that hostile ones can be tested.
fn archive(files: &[(&str, &str, EntryType)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (name, content, kind) in files {
        let mut header = Header::new_gnu();
        let name = format!("repo-abc/{name}");
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(*kind);
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append(&header, content.as_bytes()).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

fn manifest(id: &str, extra: &str) -> String {
    let program = if cfg!(windows) { "cmd" } else { "sh" };
    format!(
        r#"{{"schema_version":"1","id":"{id}","name":"Demo","version":"1.0.0",
           "entrypoint":["{program}","run.sh"],"triggers":["demo"],
           "capabilities":["stdio:query"]{extra}}}"#
    )
}

fn plugin(id: &str) -> Vec<u8> {
    let text = manifest(id, "");
    archive(&[
        ("manifest.json", &text, EntryType::Regular),
        ("run.sh", "exit 0\n", EntryType::Regular),
    ])
}

fn installer(data: &Scratch, download: Vec<u8>) -> (Installer, Arc<PluginHost>) {
    let host = Arc::new(PluginHost::discover(
        &data.0.join("bundled"),
        &CapabilityRegistry::builtin(),
        "0.1.0",
        &[],
    ));
    let fetch: Fetch = Box::new(move |_| Ok(download.clone()));
    let installer = Installer::with_fetch(&data.0, Arc::clone(&host), fetch);
    (installer, host)
}

fn repo() -> RepoRef {
    RepoRef::parse("someone/demo").unwrap()
}

fn command_titled<'a>(view: &'a View, title: &str) -> &'a HostCommand {
    let row = view.rows.iter().find(|r| r.item.title == title).unwrap();
    row.command.as_ref().unwrap()
}

#[test]
fn only_well_formed_commands_are_recognized() {
    assert_eq!(parse_query(" Install someone/demo "), Some(Request::Install(repo())));
    assert_eq!(parse_query("install"), Some(Request::InstallHint));
    assert_eq!(parse_query("plugins"), Some(Request::List));
    assert_eq!(parse_query("uninstall a.b"), Some(Request::Uninstall("a.b".into())));
    assert_eq!(parse_query("install ubuntu"), None);
    assert_eq!(parse_query("plugins x"), None);
    for bad in ["a/", "/b", "a/..", "a/b/c", "a b/c", "a/b?x=1", "../b", "a/b#c"] {
        assert_eq!(RepoRef::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn nothing_is_installed_until_the_review_is_confirmed() {
    let data = Scratch::new();
    let (installer, host) = installer(&data, plugin("demo"));

    let view = installer.run(&HostCommand::Download(repo())).unwrap();
    assert_eq!(view.rows[view.selected].item.title, "Cancel", "Cancel is the default");
    let text: String = view.rows.iter().filter_map(|r| r.item.subtitle.clone()).collect();
    assert!(text.contains(r#""run.sh""#) && text.contains("stdio:query"), "{text}");
    assert!(host.plugins().is_empty());
    assert!(!data.0.join("plugins/demo").exists());

    let confirm = command_titled(&view, "Install and enable").clone();
    installer.run(&confirm).unwrap();
    assert_eq!(host.plugins()[0].manifest.id, "demo");
    assert!(data.0.join("plugins/demo/run.sh").is_file());
    assert!(installer.run(&confirm).is_err(), "a review is used once");

    let listed = installer.search(&Request::List);
    assert!(listed[0].item.subtitle.as_ref().unwrap().contains("from someone/demo"));
    let again = installer.run(&HostCommand::Download(repo())).unwrap_err();
    assert!(again.contains("already installed"), "{again}");

    let ask = installer.run(&HostCommand::AskUninstall("demo".into())).unwrap();
    assert_eq!(ask.rows[ask.selected].item.title, "Cancel");
    installer.run(&HostCommand::Uninstall("demo".into())).unwrap();
    assert!(host.plugins().is_empty());
    assert!(!data.0.join("plugins/demo").exists());
}

#[test]
fn cancelling_discards_the_download() {
    let data = Scratch::new();
    let (installer, host) = installer(&data, plugin("demo"));
    let view = installer.run(&HostCommand::Download(repo())).unwrap();
    let confirm = command_titled(&view, "Install and enable").clone();
    installer.run(&HostCommand::Cancel).unwrap();
    assert!(installer.run(&confirm).is_err());
    assert!(host.plugins().is_empty());
    assert_eq!(fs::read_dir(data.0.join("staging")).unwrap().count(), 0);
}

#[test]
fn bundled_plugins_cannot_be_uninstalled_or_replaced() {
    let data = Scratch::new();
    let bundled = data.0.join("bundled/demo");
    fs::create_dir_all(&bundled).unwrap();
    fs::write(bundled.join("manifest.json"), manifest("demo", "")).unwrap();
    let (installer, _host) = installer(&data, plugin("demo"));

    assert!(installer.run(&HostCommand::Uninstall("demo".into())).is_err());
    assert!(installer.run(&HostCommand::Download(repo())).is_err());
    assert!(bundled.exists());
}

#[test]
fn bad_downloads_are_refused_and_leave_nothing_behind() {
    let good = manifest("demo", "");
    let hidden = manifest("demo", r#","description":"a\u202eb""#);
    let cases = [
        (vec![("readme", "", EntryType::Regular)], "no manifest.json"),
        (vec![("manifest.json", "{}", EntryType::Regular)], "invalid manifest"),
        (vec![("../../escape", "x", EntryType::Regular)], "unsafe path"),
        (
            vec![("manifest.json", good.as_str(), EntryType::Regular), ("link", "", EntryType::Symlink)],
            "links",
        ),
    ];
    for (files, needle) in cases {
        let data = Scratch::new();
        let (installer, host) = installer(&data, archive(&files));
        let error = installer.run(&HostCommand::Download(repo())).unwrap_err();
        assert!(error.contains(needle), "{needle}: {error}");
        assert!(host.plugins().is_empty());
        assert!(!data.0.join("escape").exists());
        let left = fs::read_dir(data.0.join("staging")).map_or(0, Iterator::count);
        assert_eq!(left, 0, "{needle}");
    }

    let data = Scratch::new();
    let (installer, _host) =
        installer(&data, archive(&[("manifest.json", &hidden, EntryType::Regular)]));
    let view = installer.run(&HostCommand::Download(repo())).unwrap();
    let text: String = view.rows.iter().filter_map(|r| r.item.subtitle.clone()).collect();
    assert!(!text.contains('\u{202e}'), "direction overrides are neutralized");
}
