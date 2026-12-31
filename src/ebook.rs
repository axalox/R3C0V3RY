//! Livres numériques EPUB et FictionBook.

use std::io::{BufReader, Cursor, Read, Seek};

use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;

use crate::html;
use crate::markup::{self, Dialect, Out, TEXT_LIMIT};
use crate::office::finish;
use crate::preview::{self, Text};

const PART_LIMIT: u64 = 8 * 1024 * 1024;
const MAX_CHAPTERS: usize = 200;

fn damaged<E>(_: E) -> String {
    "Livre illisible : contenu abîmé ou écrasé.".into()
}

/// Début d'une partie de l'archive, borné.
fn bytes<R: Read + Seek>(zip: &mut ZipArchive<R>, path: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let file = zip.by_name(path).ok()?;
    file.take(PART_LIMIT).read_to_end(&mut out).ok()?;
    Some(out)
}

fn attribute(element: &BytesStart, name: &str) -> Option<String> {
    let found = element
        .attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == name.as_bytes())?;
    Some(String::from_utf8_lossy(&found.value).replace("&amp;", "&"))
}

/// Appelle `visit` pour chaque élément, avec le texte qui le suit.
fn elements(xml: &[u8], mut visit: impl FnMut(&BytesStart)) {
    let mut reader = quick_xml::Reader::from_reader(xml);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(e) | Event::Empty(e)) => visit(&e),
            Ok(Event::Eof) | Err(_) => return,
            _ => {}
        }
    }
}

/// Chemin d'une référence relative à `base`, dans l'archive.
pub fn resolve(base: &str, href: &str) -> String {
    let href = href.split('#').next().unwrap_or("");
    let mut decoded = Vec::new();
    let mut rest = href.as_bytes();
    while let [first, tail @ ..] = rest {
        let hex = tail
            .get(..2)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(byte) if *first == b'%' => {
                decoded.push(byte);
                rest = &tail[2..];
            }
            _ => {
                decoded.push(*first);
                rest = tail;
            }
        }
    }
    let decoded = String::from_utf8_lossy(&decoded);
    let mut parts: Vec<&str> = base.split('/').collect();
    parts.pop();
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name),
        }
    }
    parts.join("/")
}

pub fn epub<R: Read + Seek>(reader: R) -> Result<Text, String> {
    let mut zip = ZipArchive::new(reader).map_err(damaged)?;
    let container = bytes(&mut zip, "META-INF/container.xml").ok_or_else(|| damaged(()))?;
    let mut package = None;
    elements(&container, |e| {
        if e.local_name().as_ref() == b"rootfile" {
            package = package.take().or_else(|| attribute(e, "full-path"));
        }
    });
    let package = package.ok_or_else(|| damaged(()))?;
    let opf = bytes(&mut zip, &package).ok_or_else(|| damaged(()))?;
    let mut manifest = Vec::new();
    let mut spine = Vec::new();
    elements(&opf, |e| match e.local_name().as_ref() {
        b"item" => {
            if let (Some(id), Some(href)) = (attribute(e, "id"), attribute(e, "href")) {
                manifest.push((id, resolve(&package, &href)));
            }
        }
        b"itemref" => spine.extend(attribute(e, "idref")),
        _ => {}
    });
    let chapters: Vec<&String> = spine
        .iter()
        .filter_map(|id| manifest.iter().find(|(i, _)| i == id).map(|(_, path)| path))
        .collect();
    // `encryption.xml` couvre aussi de simples polices : voir les chapitres.
    if let Some(encryption) = bytes(&mut zip, "META-INF/encryption.xml") {
        let mut locked = false;
        elements(&encryption, |e| {
            if let Some(uri) = attribute(e, "URI") {
                let uri = resolve("", &uri);
                locked |= chapters.iter().any(|c| **c == uri);
            }
        });
        if locked {
            return Err("Livre protégé par DRM : pas d'aperçu.".into());
        }
    }
    let mut out = Out::default();
    title(&opf, &mut out);
    out.cut = chapters.len() > MAX_CHAPTERS;
    for chapter in chapters.into_iter().take(MAX_CHAPTERS) {
        if out.text.len() >= TEXT_LIMIT {
            out.cut = true;
            break;
        }
        match bytes(&mut zip, chapter) {
            Some(xhtml) => html::append(&String::from_utf8_lossy(&xhtml), &mut out),
            None => out.cut = true,
        }
        if !out.text.ends_with('\n') {
            out.text.push('\n');
        }
    }
    finish(out)
}

/// Titre et auteur tirés des métadonnées.
fn title(opf: &[u8], out: &mut Out) {
    let opf = String::from_utf8_lossy(opf);
    for tag in ["dc:title", "dc:creator"] {
        let value = opf
            .split_once(&format!("<{tag}"))
            .and_then(|(_, rest)| rest.split_once('>'))
            .and_then(|(_, rest)| rest.split_once("</"));
        if let Some((value, _)) = value {
            html::append(value, out);
            out.text.push('\n');
        }
    }
}

/// FictionBook, seul ou dans une archive (`.fbz`, `.fb2.zip`).
pub fn fiction<R: Read + Seek>(mut reader: R) -> Result<Text, String> {
    let mut magic = [0; 2];
    reader.read_exact(&mut magic).map_err(damaged)?;
    reader.rewind().map_err(damaged)?;
    let mut xml = Vec::new();
    if &magic == b"PK" {
        let mut zip = ZipArchive::new(reader).map_err(damaged)?;
        let name = zip
            .file_names()
            .flatten()
            .find(|n| n.to_ascii_lowercase().ends_with(".fb2"))
            .map(|n| n.into_owned())
            .ok_or_else(|| damaged(()))?;
        xml = bytes(&mut zip, &name).ok_or_else(|| damaged(()))?;
    } else {
        reader
            .take(PART_LIMIT)
            .read_to_end(&mut xml)
            .map_err(damaged)?;
    }
    let mut out = Out::default();
    let source = BufReader::new(Cursor::new(&xml));
    markup::extract(source, Dialect::FictionBook, PART_LIMIT, &mut out, &[]).map_err(damaged)?;
    if out.text.is_empty() {
        return Err(damaged(()));
    }
    preview::text(out.text.as_bytes(), false).map(|mut text| {
        text.cut |= out.cut;
        text
    })
}
