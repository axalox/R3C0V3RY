//! Version sans GStreamer : ni son ni vidéo.

use super::{Media, Source};

pub fn probe(
    _source: Box<dyn Source>,
    _size: u64,
    _content_type: &str,
    _want_frame: bool,
) -> Result<Media, String> {
    Err("Cette version ne lit ni le son ni la vidéo : restaurez le fichier pour l'ouvrir.".into())
}
