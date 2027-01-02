//! Moteur commun à la fenêtre et au terminal : disques, analyse, restauration,
//! aperçus, destruction et mise à jour.

#[cfg(target_os = "linux")]
#[path = "linux/access.rs"]
pub mod access;
pub mod blend;
pub mod blender;
pub mod carve;
pub mod columns;
pub mod craft;
pub mod craft_text;
#[cfg_attr(windows, path = "windows/crypto.rs")]
#[cfg_attr(target_os = "linux", path = "linux/crypto.rs")]
pub mod crypto;
pub mod detect;
pub mod ebook;
pub mod entry_reader;
pub mod exfat;
pub mod ext;
pub mod ext_scan;
pub mod fat;
pub mod filters;
pub mod format;
pub mod formats;
pub mod html;
#[cfg_attr(windows, path = "windows/http.rs")]
#[cfg_attr(target_os = "linux", path = "linux/http.rs")]
pub mod http;
pub mod identity;
pub mod journal;
pub mod le;
pub mod list;
pub mod loading;
pub mod lost;
pub mod markup;
pub mod media;
pub mod mesh;
pub mod mobi;
pub mod model_scene;
pub mod models;
pub mod ntfs;
pub mod ntfs_scan;
pub mod office;
pub mod packed;
pub mod panel;
pub mod partitions;
pub mod pdf;
pub mod plan;
#[cfg_attr(windows, path = "windows/player.rs")]
#[cfg_attr(all(target_os = "linux", feature = "media"), path = "linux/player.rs")]
#[cfg_attr(
    all(target_os = "linux", not(feature = "media")),
    path = "linux/noplayer.rs"
)]
pub mod player;
pub mod preview;
pub mod progress;
pub mod remnants;
pub mod report;
pub mod resume;
pub mod rtf;
pub mod saved;
pub mod scan;
pub mod scribus;
pub mod scrollbar;
pub mod session;
pub mod signatures;
pub mod svg;
pub mod system;
#[cfg(target_os = "linux")]
#[path = "linux/topology.rs"]
pub mod topology;
pub mod update;
pub mod volume;
#[cfg(windows)]
#[path = "windows/winrt.rs"]
pub mod winrt;
pub mod wipe;
pub mod xcf;

#[cfg(test)]
mod tests;
