//! Texte des documents bureautiques, sans la mise en page.

use std::io::{BufReader, Read, Seek};

use zip::ZipArchive;

use crate::list::extension;
use crate::markup::{self, Dialect, Out};
use crate::preview::{self, Text};

/// Octets décompressés lus par partie : les tailles annoncées ne prouvent rien.
const PART_LIMIT: u64 = 8 * 1024 * 1024;
const MAX_SLIDES: usize = 50;

fn damaged<E>(_: E) -> String {
    "Document illisible : contenu abîmé, écrasé ou protégé par mot de passe.".into()
}

pub fn text<R: Read + Seek>(reader: R, name: &str) -> Result<Text, String> {
    let mut out = Out::default();
    match extension(name).as_str() {
        // Un seul fichier XML, éventuellement compressé.
        "fodt" | "fods" | "fodp" | "fodg" => flat(reader, Dialect::Open, &mut out)?,
        "abw" => flat(reader, Dialect::AbiWord, &mut out)?,
        "zabw" => flat(
            flate2::read::GzDecoder::new(reader),
            Dialect::AbiWord,
            &mut out,
        )?,
        other => archive(reader, other, &mut out)?,
    }
    finish(out)
}

/// Borne et découpe le texte extrait.
pub fn finish(out: Out) -> Result<Text, String> {
    let mut shown = preview::text(out.text.as_bytes(), false)?;
    shown.cut |= out.cut;
    Ok(shown)
}

fn flat(reader: impl Read, dialect: Dialect, out: &mut Out) -> Result<(), String> {
    let source = BufReader::new(reader.take(PART_LIMIT));
    markup::extract(source, dialect, PART_LIMIT, out, &[]).map_err(damaged)
}

fn archive<R: Read + Seek>(reader: R, kind: &str, out: &mut Out) -> Result<(), String> {
    let mut zip = ZipArchive::new(reader).map_err(damaged)?;
    match kind {
        "docx" | "docm" | "dotx" | "dotm" => {
            part(&mut zip, "word/document.xml", Dialect::Ooxml, out, &[])?
        }
        "odt" | "ods" | "odp" | "odg" | "ott" | "ots" | "otp" | "sxw" | "sxc" | "sxi" => {
            part(&mut zip, "content.xml", Dialect::Open, out, &[])?;
        }
        "xlsx" | "xlsm" => {
            // Les cellules renvoient à une table de chaînes commune.
            let mut shared = Out::default();
            if zip.index_for_name("xl/sharedStrings.xml").is_some() {
                let path = "xl/sharedStrings.xml";
                part(&mut zip, path, Dialect::SharedStrings, &mut shared, &[])?;
            }
            // La feuille de plus petit numéro : `sheet1` peut avoir été supprimée.
            let sheet = numbered(&zip, "xl/worksheets/sheet").into_iter().next();
            let (_, sheet) = sheet.ok_or_else(|| damaged(()))?;
            part(&mut zip, &sheet, Dialect::Ooxml, out, &shared.items)?;
        }
        "pptx" | "pptm" | "ppsx" | "potx" => {
            let slides = numbered(&zip, "ppt/slides/slide");
            out.cut |= slides.len() > MAX_SLIDES;
            for (number, slide) in slides.into_iter().take(MAX_SLIDES) {
                out.text.push_str(&format!("— Diapositive {number} —\n"));
                part(&mut zip, &slide, Dialect::Ooxml, out, &[])?;
            }
        }
        _ => return Err("Aperçu non disponible pour ce type de fichier.".into()),
    }
    Ok(())
}

/// Ajoute à `out` le texte d'une partie XML de l'archive.
fn part<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    path: &str,
    dialect: Dialect,
    out: &mut Out,
    shared: &[String],
) -> Result<(), String> {
    let file = zip.by_name(path).map_err(damaged)?;
    let source = BufReader::new(file.take(PART_LIMIT));
    markup::extract(source, dialect, PART_LIMIT, out, shared).map_err(damaged)
}

/// Parties « `prefix`N.xml » de l'archive, par numéro.
fn numbered<R: Read + Seek>(zip: &ZipArchive<R>, prefix: &str) -> Vec<(u32, String)> {
    let mut parts: Vec<(u32, String)> = zip
        .file_names()
        .flatten()
        .filter_map(|name| {
            let number = name.strip_prefix(prefix)?.strip_suffix(".xml")?;
            Some((number.parse().ok()?, name.into_owned()))
        })
        .collect();
    parts.sort();
    parts
}
