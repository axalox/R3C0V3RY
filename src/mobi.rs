//! Livres MOBI, AZW, AZW3 et PalmDOC : conteneur PalmDB, texte HTML compressé
//! (description : wiki MobileRead, « MOBI » et « PalmDOC »).

use std::io::{Read, Seek, SeekFrom};

use crate::html;
use crate::markup::{Out, TEXT_LIMIT};
use crate::office::finish;
use crate::preview::{self, Text};

/// Un enregistrement de texte fait 4 Kio ; marge pour les fichiers atypiques.
const RECORD_LIMIT: u64 = 64 * 1024;
const HEADER_LIMIT: u64 = 1024 * 1024;
/// HTML décompressé lu au plus : les balises pèsent plus que le texte.
const HTML_LIMIT: usize = 4 * TEXT_LIMIT;
const UTF8: u32 = 65001;

fn damaged<E>(_: E) -> String {
    "Livre illisible : contenu abîmé ou écrasé.".into()
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Décompresse un enregistrement PalmDOC à la suite de `out`.
pub fn palmdoc(data: &[u8], out: &mut Vec<u8>) -> Option<()> {
    let start = out.len();
    let mut at = 0;
    while let Some(&byte) = data.get(at) {
        at += 1;
        match byte {
            0x01..=0x08 => {
                out.extend_from_slice(data.get(at..at + usize::from(byte))?);
                at += usize::from(byte);
            }
            0x00 | 0x09..=0x7F => out.push(byte),
            // Reprise d'un passage déjà écrit : distance et longueur.
            0x80..=0xBF => {
                let pair = u16::from_be_bytes([byte, *data.get(at)?]);
                at += 1;
                let distance = usize::from((pair >> 3) & 0x7FF);
                if distance == 0 || distance > out.len() - start {
                    return None;
                }
                for _ in 0..(pair & 7) + 3 {
                    out.push(out[out.len() - distance]);
                }
            }
            0xC0..=0xFF => out.extend_from_slice(&[b' ', byte ^ 0x80]),
        }
        if out.len() - start > RECORD_LIMIT as usize {
            return None;
        }
    }
    Some(())
}

/// Retire les données ajoutées à la fin d'un enregistrement de texte.
fn trim(mut data: &[u8], flags: u16) -> Option<&[u8]> {
    for _ in 0..(flags >> 1).count_ones() {
        // Taille en base 128, lue depuis la fin ; le bit 7 marque son début.
        let mut size = 0usize;
        for (i, &byte) in data.iter().rev().take(4).enumerate() {
            size |= usize::from(byte & 0x7F) << (7 * i);
            if byte & 0x80 != 0 {
                break;
            }
        }
        data = data.get(..data.len().checked_sub(size)?)?;
    }
    if flags & 1 != 0 {
        let size = usize::from(data.last()? & 3) + 1;
        data = data.get(..data.len().checked_sub(size)?)?;
    }
    Some(data)
}

struct Book<R> {
    reader: R,
    offsets: Vec<u64>,
    size: u64,
}

impl<R: Read + Seek> Book<R> {
    fn open(mut reader: R) -> Option<Self> {
        let size = reader.seek(SeekFrom::End(0)).ok()?;
        reader.rewind().ok()?;
        let mut header = [0; 78];
        reader.read_exact(&mut header).ok()?;
        if !matches!(&header[60..68], b"BOOKMOBI" | b"TEXtREAd") {
            return None;
        }
        let count = usize::from(u16_at(&header, 76)?);
        let mut table = vec![0; count * 8];
        reader.read_exact(&mut table).ok()?;
        let offsets = table
            .chunks(8)
            .filter_map(|r| u32_at(r, 0).map(u64::from))
            .collect();
        Some(Self {
            reader,
            offsets,
            size,
        })
    }

    fn record(&mut self, index: usize, limit: u64) -> Option<Vec<u8>> {
        let start = *self.offsets.get(index)?;
        let end = self.offsets.get(index + 1).copied().unwrap_or(self.size);
        let length = end.checked_sub(start)?;
        if end > self.size || length > limit {
            return None;
        }
        let mut data = vec![0; usize::try_from(length).ok()?];
        self.reader.seek(SeekFrom::Start(start)).ok()?;
        self.reader.read_exact(&mut data).ok()?;
        Some(data)
    }
}

/// Fin du premier flux d'après la table `FDST`.
fn first_flow_end(table: &[u8]) -> Option<usize> {
    if !table.starts_with(b"FDST") {
        return None;
    }
    usize::try_from(u32_at(table, 16)?).ok()
}

pub fn text<R: Read + Seek>(reader: R) -> Result<Text, String> {
    let mut book = Book::open(reader).ok_or_else(|| damaged(()))?;
    let header = book.record(0, HEADER_LIMIT).ok_or_else(|| damaged(()))?;
    let field = |at| u16_at(&header, at).ok_or_else(|| damaged(()));
    let (compression, records, encryption) = (field(0)?, field(8)?, field(12)?);
    if encryption != 0 {
        return Err("Livre protégé par DRM : pas d'aperçu.".into());
    }
    if !matches!(compression, 1 | 2) {
        return Err("Compression MOBI non prise en charge (HUFF/CDIC).".into());
    }
    let mobi = header.get(16..20) == Some(b"MOBI");
    let length = if mobi {
        u32_at(&header, 20).unwrap_or(0)
    } else {
        0
    };
    let utf8 = mobi && u32_at(&header, 28) == Some(UTF8);
    let flags = if length >= 0xE4 {
        u16_at(&header, 0xF2).unwrap_or(0)
    } else {
        0
    };
    let mut html = Vec::new();
    let mut read = 0;
    for index in 1..=usize::from(records) {
        if html.len() >= HTML_LIMIT {
            break;
        }
        let Some(record) = book.record(index, RECORD_LIMIT) else {
            break;
        };
        let Some(data) = trim(&record, flags) else {
            break;
        };
        if compression == 1 {
            html.extend_from_slice(data);
        } else if palmdoc(data, &mut html).is_none() {
            break;
        }
        read = index;
    }
    if read == 0 {
        return Err(damaged(()));
    }
    // KF8 (AZW3) : les feuilles de style suivent le texte dans le même flux.
    if mobi && u32_at(&header, 36) == Some(8) {
        let table = u32_at(&header, 0xC0)
            .and_then(|index| book.record(usize::try_from(index).ok()?, HEADER_LIMIT));
        if let Some(end) = table.and_then(|t| first_flow_end(&t)) {
            html.truncate(end);
        }
    }
    let source = if utf8 {
        String::from_utf8_lossy(&html).into_owned()
    } else {
        preview::windows_1252_text(&html)
    };
    // Un PalmDOC contient du texte brut : ses retours à la ligne comptent.
    if !mobi {
        let mut text = preview::text(source.as_bytes(), false)?;
        text.cut |= read < usize::from(records);
        return Ok(text);
    }
    let mut out = Out {
        cut: read < usize::from(records),
        ..Out::default()
    };
    html::append(&source, &mut out);
    finish(out)
}
