//! Tests sur des images de volumes fabriquées en mémoire.

mod carve;
mod columns;
mod craft;
mod documents;
mod exfat;
mod fat;
mod features;
mod formats_preview;
mod gimp;
mod images;
mod linux;
#[cfg(target_os = "linux")]
mod linux_devices;
#[cfg(all(target_os = "linux", feature = "media"))]
mod linux_media;
mod list;
mod lost;
mod models;
mod ntfs;
mod plan;
mod preview;
mod resume;
mod scrollbar;
mod sources;
mod wipe;

use std::io::Cursor;
use std::path::{Path, PathBuf};

use crate::scan::{Report, Volume};
use crate::volume::{Entry, Health};

type Image = Volume<Cursor<Vec<u8>>>;

fn open_and_scan(image: Vec<u8>, deep: bool) -> (Image, Report) {
    let mut volume = Volume::open(Cursor::new(image)).unwrap();
    let report = volume.scan(deep, &mut |_, _, _| true).unwrap();
    (volume, report)
}

fn summary(entries: &[Entry]) -> Vec<(&str, &str, Health)> {
    entries
        .iter()
        .map(|e| (e.name.as_str(), e.path.as_str(), e.health))
        .collect()
}

pub(crate) fn temp_folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("r3c0v3ry-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// Restaure une entrée et rend les octets écrits.
fn restored(volume: &mut Image, entry: &Entry, tag: &str) -> Vec<u8> {
    let folder = temp_folder(tag);
    let path = volume.restore(entry, &folder, &|_: &Path| Ok(())).unwrap();
    let bytes = std::fs::read(path).unwrap();
    std::fs::remove_dir_all(folder).unwrap();
    bytes
}

fn pattern(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i % 251) as u8).collect()
}
