//! Durée et image d'une vidéo, par Media Foundation, lues à la demande dans le
//! fichier supprimé.

use std::io::{Read, Seek};

use crate::preview::Picture;

#[cfg_attr(windows, path = "windows/media.rs")]
#[cfg_attr(all(target_os = "linux", feature = "media"), path = "linux/media.rs")]
#[cfg_attr(
    all(target_os = "linux", not(feature = "media")),
    path = "linux/nomedia.rs"
)]
mod os;
pub use os::*;

#[cfg(any(windows, feature = "media"))]
/// Côté le plus long accepté pour une image de vidéo.
const MAX_SIDE: u32 = 8192;

pub trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}

pub struct Media {
    /// Durée en secondes.
    pub seconds: u64,
    /// Une image de la vidéo ; absente pour un son.
    pub frame: Option<Picture>,
}
