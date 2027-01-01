//! Durée et image d'une vidéo, par Media Foundation, lues à la demande dans le
//! fichier supprimé.

use std::io::{Read, Seek};

use crate::preview::Picture;

#[cfg_attr(windows, path = "windows/media.rs")]
#[cfg_attr(target_os = "linux", path = "linux/media.rs")]
mod os;
pub use os::*;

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
