//! Image contenue dans une archive : bande dessinée ou vignette enregistrée par
//! un logiciel libre.

use std::io::{Read, Seek};

use zip::ZipArchive;

use crate::list::extension;
use crate::preview::{self, IMAGE_LIMIT, Picture};

const PAGES: &[&str] = &["jpg", "jpeg", "png", "gif", "bmp", "webp"];

fn damaged<E>(_: E) -> String {
    "Archive illisible : contenu abîmé ou écrasé.".into()
}

/// Clé de tri où « page2 » précède « page10 ».
pub fn natural(name: &str) -> Vec<(String, u64)> {
    let mut key = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let digits = rest
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(rest.len());
        let (text, tail) = rest.split_at(digits);
        let end = tail
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(tail.len());
        let (number, tail) = tail.split_at(end);
        key.push((text.to_lowercase(), number.parse().unwrap_or(0)));
        rest = tail;
    }
    key
}

fn read<R: Read + Seek>(zip: &mut ZipArchive<R>, name: &str) -> Result<Picture, String> {
    let file = zip.by_name(name).map_err(damaged)?;
    let mut bytes = Vec::new();
    file.take(IMAGE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(damaged)?;
    if bytes.len() as u64 > IMAGE_LIMIT {
        return Err("Image trop volumineuse pour un aperçu.".into());
    }
    preview::picture(&bytes)
}

/// L'image à montrer pour l'archive `name`, et une indication.
pub fn picture<R: Read + Seek>(reader: R, name: &str) -> Result<(Picture, String), String> {
    let mut zip = ZipArchive::new(reader).map_err(damaged)?;
    let (wanted, note): (&[&str], &str) = match extension(name).as_str() {
        "cbz" => {
            let mut pages: Vec<String> = zip
                .file_names()
                .flatten()
                .filter(|n| !n.starts_with("__MACOSX") && PAGES.contains(&extension(n).as_str()))
                .map(|n| n.into_owned())
                .collect();
            pages.sort_by_cached_key(|n| natural(n));
            let first = pages.first().ok_or("Aucune image dans cette archive.")?;
            let note = format!("Première page sur {}", pages.len());
            return Ok((read(&mut zip, first)?, note));
        }
        "kra" => (&["mergedimage.png", "preview.png"], "Image Krita"),
        "ora" => (
            &["mergedimage.png", "Thumbnails/thumbnail.png"],
            "Image OpenRaster",
        ),
        "fcstd" => (&["thumbnails/Thumbnail.png"], "Vignette FreeCAD"),
        _ => (&["Thumbnails/thumbnail.png"], "Vignette du dessin"),
    };
    // La suivante sert de repli quand une grande image dépasse les limites.
    let mut failure = "Ce fichier ne contient pas d'image d'aperçu.".to_string();
    for name in wanted {
        if zip.index_for_name(name).is_some() {
            match read(&mut zip, name) {
                Ok(picture) => return Ok((picture, note.into())),
                Err(e) => failure = e,
            }
        }
    }
    Err(failure)
}
