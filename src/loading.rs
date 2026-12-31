//! Lecture et décodage d'un aperçu, hors du fil d'interface.

use std::fs::File;
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui::RenderImage;
use image::Frame;

use crate::craft::{self, Content};
use crate::entry_reader::EntryReader;
use crate::models;
use crate::partitions::Window;
use crate::preview::{self, IMAGE_LIMIT, Kind, PDF_LIMIT, Picture, SOUND_LIMIT, TEXT_LIMIT};
use crate::preview_view::Shown;
use crate::scan::Volume;
use crate::volume::Entry;
use crate::win::{self, Source};
use crate::{ebook, list, media, mobi, office, packed, pdf, player, rtf, scribus, svg, xcf};

const TOO_LARGE: &str = "Fichier trop volumineux pour un aperçu.";

/// Un RTF avec images incorporées est volumineux.
const RTF_LIMIT: u64 = 16 * 1024 * 1024;
type Reader = EntryReader<Window<File>>;

fn unreadable(error: io::Error) -> String {
    format!("Lecture impossible : {error}")
}

fn open(source: &Source, entry: &Entry) -> Result<Reader, String> {
    win::open_source(source)
        .and_then(Volume::open)
        .and_then(|volume| volume.into_reader(entry))
        .map_err(unreadable)
}

/// Le fichier entier, pour les décodeurs qui l'exigent.
fn whole(mut reader: Reader, limit: u64) -> Result<Vec<u8>, String> {
    if reader.size() > limit {
        return Err(TOO_LARGE.into());
    }
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).map_err(unreadable)?;
    Ok(bytes)
}

/// Les `limit` premiers octets.
fn start(reader: Reader, limit: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    Ok(bytes)
}

fn image(picture: Picture, note: String) -> Shown {
    Shown::Image {
        picture: Arc::new(RenderImage::new(vec![Frame::new(picture.pixels)])),
        note,
    }
}

pub fn load(
    source: &Source,
    entry: &Entry,
    kind: Kind,
    cancel: &AtomicBool,
) -> Result<Shown, String> {
    if let Kind::Unsupported(message) = kind {
        return Err(message.into());
    }
    let reader = open(source, entry)?;
    let size = reader.size();
    match kind {
        Kind::Text => {
            preview::text(&start(reader, TEXT_LIMIT)?, size > TEXT_LIMIT).map(Shown::Text)
        }
        Kind::Image => {
            let picture = preview::picture(&whole(reader, IMAGE_LIMIT)?)?;
            let note = format!("{} × {} pixels", picture.width, picture.height);
            Ok(image(picture, note))
        }
        Kind::Pdf => {
            let page = pdf::first_page(&whole(reader, PDF_LIMIT)?)?;
            Ok(image(page.picture, format!("Page 1 sur {}", page.pages)))
        }
        Kind::Office => office::text(reader, &entry.name).map(Shown::Text),
        Kind::Video(content_type) => {
            let media = media::probe(Box::new(reader), size, content_type, true)?;
            let frame = media.frame.ok_or("Aucune image dans cette vidéo.")?;
            let note = format!(
                "{} × {} · {}",
                frame.width,
                frame.height,
                preview::duration(media.seconds)
            );
            Ok(image(frame, note))
        }
        Kind::Sound(content_type) => {
            if size > SOUND_LIMIT {
                return Err(TOO_LARGE.into());
            }
            // Deux lectures plutôt qu'une copie en mémoire.
            let seconds = media::probe(Box::new(reader), size, content_type, false)?.seconds;
            let bytes = whole(open(source, entry)?, SOUND_LIMIT)?;
            let player = player::Player::new(&bytes, content_type)
                .map_err(|_| "Lecture du son impossible.".to_string())?;
            Ok(Shown::Sound {
                player,
                note: preview::duration(seconds),
            })
        }
        Kind::Epub => ebook::epub(reader).map(Shown::Text),
        Kind::FictionBook => ebook::fiction(reader).map(Shown::Text),
        Kind::Mobi => mobi::text(reader).map(Shown::Text),
        Kind::Rtf => rtf::text(&start(reader, RTF_LIMIT)?).map(|mut text| {
            text.cut |= size > RTF_LIMIT;
            Shown::Text(text)
        }),
        Kind::Svg => {
            let bytes = start(reader, svg::LIMIT)?;
            // Un dessin que le moteur refuse reste lisible comme texte.
            match svg::picture(&bytes).filter(|_| size <= svg::LIMIT) {
                Some(picture) => Ok(image(picture, "Dessin SVG".into())),
                None => preview::text(&bytes, size > svg::LIMIT).map(Shown::Text),
            }
        }
        Kind::Packed => match packed::picture(reader, &entry.name) {
            Ok((picture, note)) => Ok(image(picture, note)),
            // Un dessin sans vignette garde son texte.
            Err(_) if list::extension(&entry.name) == "odg" => {
                office::text(open(source, entry)?, &entry.name).map(Shown::Text)
            }
            Err(e) => Err(e),
        },
        Kind::Gimp => {
            let (picture, note) = xcf::picture(reader, cancel)?;
            Ok(image(picture, note))
        }
        Kind::Scribus => scribus::text(reader).map(Shown::Text),
        Kind::Craft(craft) => Ok(match craft::show(reader, craft)? {
            Content::Image(picture, note) => image(picture, note),
            Content::Text(text) => Shown::Text(text),
        }),
        Kind::Model(model) => Ok(match models::show(reader, size, model, cancel)? {
            Content::Image(picture, note) => image(picture, note),
            Content::Text(text) => Shown::Text(text),
        }),
        Kind::Unsupported(message) => Err(message.into()),
    }
}
