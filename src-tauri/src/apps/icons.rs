//! Application icons as `data:` URIs. A missing or unreadable icon yields
//! `None`, and the webview then draws a letter badge.

use base64::Engine;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// Larger images are skipped to keep memory use bounded.
const MAX_ICON_BYTES: usize = 96 * 1024;
const MAX_ICNS_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CACHED: usize = 128;
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Where an application's icon comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IconSource {
    /// The `Icon` value of a desktop entry: a theme icon name or a path.
    Theme(String),
    /// A macOS `.app` directory.
    Bundle(PathBuf),
    /// A Windows shortcut.
    Shortcut(PathBuf),
}

/// Loads icons when first shown and remembers them.
#[derive(Default)]
pub struct IconCache(Mutex<HashMap<String, Option<String>>>);

impl IconCache {
    pub fn get(&self, id: &str, source: &IconSource) -> Option<String> {
        let mut cache = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(icon) = cache.get(id) {
            return icon.clone();
        }
        if cache.len() >= MAX_CACHED {
            cache.clear();
        }
        let icon = load(source);
        cache.insert(id.to_owned(), icon.clone());
        icon
    }

    pub fn clear(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

fn load(source: &IconSource) -> Option<String> {
    match source {
        IconSource::Theme(name) => theme_icon(name, &icon_roots()),
        IconSource::Bundle(app) => bundle_icon(app),
        IconSource::Shortcut(path) => shortcut_icon(path),
    }
}

fn data_uri(mime: &str, bytes: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:{mime};base64,{encoded}")
}

fn read_limited(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

// --- Linux ------------------------------------------------------------------

/// `XDG` data directories, which hold `icons/` and `pixmaps/`.
fn icon_roots() -> Vec<PathBuf> {
    super::linux::application_dirs()
        .iter()
        .filter_map(|dir| dir.parent().map(Path::to_path_buf))
        .collect()
}

/// Looks `name` up in the common icon themes, preferring list-sized images.
/// This is a subset of the icon theme specification: the user's chosen theme is
/// not read.
fn theme_icon(name: &str, roots: &[PathBuf]) -> Option<String> {
    if Path::new(name).is_absolute() {
        return image_file(Path::new(name));
    }
    if name.contains(['/', '\\']) {
        return None;
    }
    const SIZES: [&str; 7] = ["64x64", "48x48", "96x96", "128x128", "256x256", "scalable", "32x32"];
    let file_names: Vec<String> = match name.rsplit_once('.') {
        Some((_, "png" | "svg")) => vec![name.to_owned()],
        _ => vec![format!("{name}.png"), format!("{name}.svg")],
    };
    let mut dirs = Vec::new();
    for theme in ["hicolor", "Adwaita", "Papirus", "breeze"] {
        for root in roots {
            for size in SIZES {
                dirs.push(root.join("icons").join(theme).join(size).join("apps"));
            }
            // Breeze orders its directories the other way round.
            dirs.push(root.join("icons").join(theme).join("apps/48"));
        }
    }
    dirs.extend(roots.iter().map(|root| root.join("pixmaps")));
    dirs.iter()
        .flat_map(|dir| file_names.iter().map(move |file| dir.join(file)))
        .find_map(|path| image_file(&path))
}

fn image_file(path: &Path) -> Option<String> {
    let mime = match path.extension()?.to_str()? {
        "png" => "image/png",
        "svg" => "image/svg+xml",
        _ => return None,
    };
    let bytes = read_limited(path, MAX_ICON_BYTES as u64)?;
    Some(data_uri(mime, &bytes))
}

// --- macOS ------------------------------------------------------------------

fn bundle_icon(app: &Path) -> Option<String> {
    let resources = app.join("Contents/Resources");
    let info = plist::Value::from_file(app.join("Contents/Info.plist")).ok()?;
    let name = info.as_dictionary()?.get("CFBundleIconFile")?.as_string()?;
    let mut file = PathBuf::from(Path::new(name).file_name()?);
    if file.extension().is_none() {
        file.set_extension("icns");
    }
    let icns = read_limited(&resources.join(file), MAX_ICNS_BYTES)?;
    Some(data_uri("image/png", png_in_icns(&icns)?))
}

/// The PNG inside an `.icns` file best suited to a 32 px (64 px on HiDPI) row:
/// the smallest at least 64 px wide, else the largest.
fn png_in_icns(icns: &[u8]) -> Option<&[u8]> {
    let mut rest = icns.strip_prefix(b"icns")?.get(4..)?;
    let mut images: Vec<(u32, &[u8])> = Vec::new();
    while let Some(header) = rest.get(..8) {
        let length = u32::from_be_bytes(header[4..8].try_into().ok()?) as usize;
        let data = rest.get(8..length)?;
        // The width is the first field of the PNG header chunk.
        if data.starts_with(PNG_MAGIC) && data.len() <= MAX_ICON_BYTES {
            let width = u32::from_be_bytes(data.get(16..20)?.try_into().ok()?);
            images.push((width, data));
        }
        rest = &rest[length..];
    }
    images.sort_by_key(|(width, _)| *width);
    images
        .iter()
        .find(|(width, _)| *width >= 64)
        .or(images.last())
        .map(|(_, data)| *data)
}

// --- Windows ----------------------------------------------------------------

#[cfg(windows)]
fn shortcut_icon(path: &Path) -> Option<String> {
    let (width, height, rgba) = super::windows_icon::rgba(path)?;
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&rgba).ok()?;
    writer.finish().ok()?;
    Some(data_uri("image/png", &bytes))
}

#[cfg(not(windows))]
fn shortcut_icon(_path: &Path) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::test_dir::TestDir;

    fn png(width: u32) -> Vec<u8> {
        let mut bytes = PNG_MAGIC.to_vec();
        bytes.extend([0, 0, 0, 13]);
        bytes.extend(b"IHDR");
        bytes.extend(width.to_be_bytes());
        bytes
    }

    fn icns(images: &[Vec<u8>]) -> Vec<u8> {
        let mut body = Vec::new();
        for image in images {
            body.extend(b"ic07");
            body.extend((image.len() as u32 + 8).to_be_bytes());
            body.extend(image);
        }
        let mut file = b"icns".to_vec();
        file.extend((body.len() as u32 + 8).to_be_bytes());
        file.extend(body);
        file
    }

    #[test]
    fn theme_icons_are_found_by_name_or_path() {
        let root = TestDir::new();
        root.write("icons/hicolor/48x48/apps/editor.png", "png");
        root.write("pixmaps/old.svg", "<svg/>");
        root.write("pixmaps/legacy.xpm", "x");
        let roots = [root.path()];
        assert!(theme_icon("editor", &roots).unwrap().starts_with("data:image/png;base64,"));
        assert!(theme_icon("old", &roots).unwrap().starts_with("data:image/svg+xml;"));
        let absolute = root.path().join("pixmaps/old.svg");
        assert!(theme_icon(absolute.to_str().unwrap(), &roots).is_some());
        for missing in ["legacy", "nothing", "../pixmaps/old"] {
            assert_eq!(theme_icon(missing, &roots), None, "{missing}");
        }
    }

    #[test]
    fn oversized_icons_fall_back_to_the_badge() {
        let root = TestDir::new();
        root.write("pixmaps/huge.png", &"x".repeat(MAX_ICON_BYTES + 1));
        assert_eq!(theme_icon("huge", &[root.path()]), None);
    }

    #[test]
    fn bundle_icons_come_from_the_icns_named_in_info_plist() {
        let root = TestDir::new();
        root.write(
            "A.app/Contents/Info.plist",
            r#"<?xml version="1.0"?><plist version="1.0"><dict>
               <key>CFBundleIconFile</key><string>AppIcon</string></dict></plist>"#,
        );
        let file = root.path().join("A.app/Contents/Resources/AppIcon.icns");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, icns(&[png(16), png(128), png(64)])).unwrap();
        let expected = data_uri("image/png", &png(64));
        assert_eq!(bundle_icon(&root.path().join("A.app")), Some(expected));
        assert_eq!(bundle_icon(&root.path().join("B.app")), None);
    }

    #[test]
    fn damaged_icns_files_are_ignored() {
        for bad in [&b""[..], b"icns", b"icns\0\0\0\x10ic07\xff\xff\xff\xff", b"icns\0\0\0\x10ic07\0\0\0\0"] {
            assert_eq!(png_in_icns(bad), None, "{bad:?}");
        }
    }
}
