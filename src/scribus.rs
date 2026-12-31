//! Texte d'un document Scribus, cadre par cadre et dans l'ordre de lecture. Le
//! texte y est enregistré dans des attributs.

use std::io::{BufReader, Read};

use quick_xml::events::{BytesStart, Event};

use crate::markup::{Out, TEXT_LIMIT};
use crate::office::finish;
use crate::preview::Text;

/// Les images incorporées alourdissent beaucoup le fichier.
const FILE_LIMIT: u64 = 128 * 1024 * 1024;
/// Texte retenu avant le tri des cadres.
const KEPT_LIMIT: usize = 16 * TEXT_LIMIT;

struct Frame {
    page: i64,
    y: f64,
    x: f64,
    text: String,
}

#[derive(Default)]
struct Story {
    frames: Vec<Frame>,
    /// Cadres ouverts (les groupes les imbriquent).
    open: Vec<usize>,
    /// Profondeur dans les gabarits et motifs, qui ne sont pas montrés.
    hidden: usize,
    kept: usize,
    cut: bool,
}

fn attribute(element: &BytesStart, name: &str) -> Option<String> {
    let found = element
        .attributes()
        .flatten()
        .find(|a| a.key.as_ref() == name.as_bytes())?;
    let raw = String::from_utf8_lossy(&found.value);
    Some(quick_xml::escape::unescape(&raw).map_or_else(|_| raw.to_string(), |v| v.into_owned()))
}

fn number(element: &BytesStart, name: &str) -> f64 {
    attribute(element, name)
        .and_then(|v| v.parse().ok())
        .filter(|v: &f64| v.is_finite())
        .unwrap_or(0.)
}

fn is_hidden(name: &[u8]) -> bool {
    matches!(name, b"MASTEROBJECT" | b"Pattern")
}

impl Story {
    fn push(&mut self, value: &str) {
        if self.hidden > 0 || self.kept >= KEPT_LIMIT {
            self.cut |= self.kept >= KEPT_LIMIT;
            return;
        }
        if let Some(&frame) = self.open.last() {
            // Les anciennes versions gardent les caractères de contrôle.
            let value = value.replace(['\r', '\u{5}', '\u{2028}'], "\n");
            self.kept += value.len();
            self.frames[frame].text.push_str(&value);
        }
    }

    fn element(&mut self, e: &BytesStart) {
        match e.name().as_ref() {
            b"PAGEOBJECT" => {
                self.open.push(self.frames.len());
                self.frames.push(Frame {
                    page: number(e, "OwnPage") as i64,
                    y: number(e, "YPOS"),
                    x: number(e, "XPOS"),
                    text: String::new(),
                });
            }
            b"ITEXT" => self.push(&attribute(e, "CH").unwrap_or_default()),
            b"para" | b"breakline" => self.push("\n"),
            b"tab" => self.push("\t"),
            b"nbspace" => self.push("\u{a0}"),
            _ => {}
        }
    }

    fn close(&mut self, name: &[u8]) {
        match name {
            // Fin d'un cadre, ou d'une cellule ; les anciennes versions n'ont
            // pas de `StoryText`.
            b"PAGEOBJECT" => {
                self.end_line();
                self.open.pop();
            }
            b"StoryText" => self.end_line(),
            _ => {}
        }
    }

    fn end_line(&mut self) {
        let unfinished = self.open.last().is_some_and(|&f| {
            let text = &self.frames[f].text;
            !text.is_empty() && !text.ends_with('\n')
        });
        if unfinished {
            self.push("\n");
        }
    }

    fn finish(mut self) -> Out {
        self.frames.retain(|f| !f.text.trim().is_empty());
        self.frames.sort_by(|a, b| {
            (a.page, a.y, a.x)
                .partial_cmp(&(b.page, b.y, b.x))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut out = Out {
            cut: self.cut,
            ..Out::default()
        };
        let mut page = None;
        for frame in self.frames {
            if page != Some(frame.page) {
                page = Some(frame.page);
                // Une page négative désigne le plan de travail.
                out.text.push_str(&match frame.page {
                    0.. => format!("— Page {} —\n", frame.page + 1),
                    _ => "— Hors page —\n".into(),
                });
            }
            out.text.push_str(&frame.text);
            if out.text.len() >= TEXT_LIMIT {
                out.cut = true;
                break;
            }
        }
        out
    }
}

fn parse(reader: impl Read) -> Result<Text, String> {
    let damaged = || "Document Scribus illisible : contenu abîmé ou écrasé.".to_string();
    let mut xml = quick_xml::Reader::from_reader(BufReader::new(reader.take(FILE_LIMIT)));
    let mut buffer = Vec::new();
    let mut story = Story::default();
    let mut scribus = false;
    loop {
        buffer.clear();
        match xml.read_event_into(&mut buffer) {
            Ok(Event::Start(e)) => {
                scribus |= e.name().as_ref().starts_with(b"SCRIBUS");
                story.hidden += usize::from(is_hidden(e.name().as_ref()));
                story.element(&e);
            }
            Ok(Event::Empty(e)) => {
                story.element(&e);
                story.close(e.name().as_ref());
            }
            Ok(Event::End(e)) => {
                story.close(e.name().as_ref());
                if is_hidden(e.name().as_ref()) {
                    story.hidden = story.hidden.saturating_sub(1);
                }
            }
            Ok(Event::Eof) => {
                story.cut |= xml.buffer_position() >= FILE_LIMIT;
                break;
            }
            // Fichier abîmé en cours de route : garder ce qui a été lu.
            Err(_) if story.kept > 0 => {
                story.cut = true;
                break;
            }
            Err(_) => return Err(damaged()),
            _ => {}
        }
    }
    if !scribus {
        return Err(damaged());
    }
    let out = story.finish();
    if out.text.is_empty() {
        return Err("Document Scribus sans texte.".into());
    }
    finish(out)
}

/// `.sla`, ou sa version compressée `.sla.gz`.
pub fn text(mut reader: impl Read + std::io::Seek) -> Result<Text, String> {
    let damaged = |_| "Document Scribus illisible : contenu abîmé ou écrasé.".to_string();
    let mut magic = [0; 2];
    reader.read_exact(&mut magic).map_err(damaged)?;
    reader.rewind().map_err(damaged)?;
    if magic == [0x1F, 0x8B] {
        parse(flate2::read::GzDecoder::new(reader))
    } else {
        parse(reader)
    }
}
