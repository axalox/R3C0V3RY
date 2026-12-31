//! Texte d'un document RTF. Pile explicite et bornée : un fichier abîmé ne peut
//! pas épuiser la pile d'appels.

use encoding_rs::*;

use crate::markup::{Out, TEXT_LIMIT};
use crate::office::finish;
use crate::preview::Text;

const MAX_DEPTH: usize = 256;
/// Groupes qui ne contiennent pas de texte du document.
const SKIPPED: &[&str] = &[
    "fonttbl",
    "colortbl",
    "stylesheet",
    "info",
    "pict",
    "header",
    "footer",
    "object",
    "themedata",
    "listtable",
    "datastore",
];

/// Pages de codes à un octet ; les autres gardent le défaut occidental.
fn code_page(number: i64) -> &'static Encoding {
    match number {
        874 => WINDOWS_874,
        1250 => WINDOWS_1250,
        1251 => WINDOWS_1251,
        1253 => WINDOWS_1253,
        1254 => WINDOWS_1254,
        1255 => WINDOWS_1255,
        1256 => WINDOWS_1256,
        1257 => WINDOWS_1257,
        1258 => WINDOWS_1258,
        _ => WINDOWS_1252,
    }
}

#[derive(Clone, Copy)]
struct Group {
    skipped: bool,
    /// Octets de remplacement qui suivent chaque `\u`.
    fallback: u32,
}

struct Parser<'a> {
    rest: &'a [u8],
    /// Page de codes des octets `\'hh`.
    page: &'static Encoding,
    groups: Vec<Group>,
    group: Group,
    /// Octets de remplacement restant à ignorer.
    ignore: u32,
    /// Première moitié d'une paire UTF-16.
    high: Option<u16>,
    out: Out,
}

impl Parser<'_> {
    fn next(&mut self) -> Option<u8> {
        let (&first, rest) = self.rest.split_first()?;
        self.rest = rest;
        Some(first)
    }

    fn emit(&mut self, c: char) {
        if self.ignore > 0 {
            self.ignore -= 1;
        } else if !self.group.skipped {
            self.out.text.push(c);
        }
    }

    fn byte(&mut self, byte: u8) {
        let bytes = [byte];
        let (decoded, _) = self.page.decode_without_bom_handling(&bytes);
        self.emit(decoded.chars().next().unwrap_or('\u{FFFD}'));
    }

    fn unicode(&mut self, unit: u16) {
        match unit {
            0xD800..=0xDBFF => self.high = Some(unit),
            _ => {
                let units = self.high.take().into_iter().chain([unit]);
                for c in char::decode_utf16(units) {
                    if !self.group.skipped {
                        self.out.text.push(c.unwrap_or('\u{FFFD}'));
                    }
                }
            }
        }
        self.ignore = self.group.fallback;
    }

    /// Suite d'une barre oblique inverse.
    fn control(&mut self) -> Option<()> {
        let first = self.next()?;
        if !first.is_ascii_alphabetic() {
            match first {
                b'\'' => {
                    let hex = std::str::from_utf8(self.rest.get(..2)?).ok()?;
                    let byte = u8::from_str_radix(hex, 16).ok()?;
                    self.rest = &self.rest[2..];
                    self.byte(byte);
                }
                b'*' => self.group.skipped = true,
                b'~' => self.emit(' '),
                b'\n' | b'\r' => self.emit('\n'),
                b'\\' | b'{' | b'}' => self.emit(char::from(first)),
                _ => {}
            }
            return Some(());
        }
        let mut word = String::from(char::from(first));
        while let Some(&c) = self.rest.first().filter(|c| c.is_ascii_alphabetic()) {
            word.push(char::from(c));
            self.next();
        }
        let mut number = String::new();
        while let Some(&c) = self
            .rest
            .first()
            .filter(|&&c| c.is_ascii_digit() || (c == b'-' && number.is_empty()))
        {
            number.push(char::from(c));
            self.next();
        }
        // L'espace qui termine un mot de commande n'est pas du texte.
        if self.rest.first() == Some(&b' ') {
            self.next();
        }
        let number: Option<i64> = number.parse().ok();
        match word.as_str() {
            "par" | "line" | "sect" | "page" | "row" => self.emit('\n'),
            "tab" | "cell" => self.emit('\t'),
            "emdash" => self.emit('—'),
            "endash" => self.emit('–'),
            "lquote" => self.emit('‘'),
            "rquote" => self.emit('’'),
            "ldblquote" => self.emit('“'),
            "rdblquote" => self.emit('”'),
            "bullet" => self.emit('•'),
            // Valeur signée sur 16 bits.
            "u" => self.unicode(number? as u16),
            "ansicpg" => self.page = code_page(number?),
            "uc" => self.group.fallback = u32::try_from(number?).ok()?.min(16),
            "bin" => {
                let length = usize::try_from(number?).ok()?;
                self.rest = self.rest.get(length..)?;
            }
            other if SKIPPED.contains(&other) => self.group.skipped = true,
            _ => {}
        }
        Some(())
    }
}

pub fn text(bytes: &[u8]) -> Result<Text, String> {
    let damaged = || "Document RTF illisible : contenu abîmé ou écrasé.".to_string();
    if !bytes.starts_with(b"{\\rtf") {
        return Err(damaged());
    }
    let mut parser = Parser {
        rest: bytes,
        page: WINDOWS_1252,
        groups: Vec::new(),
        group: Group {
            skipped: false,
            fallback: 1,
        },
        ignore: 0,
        high: None,
        out: Out::default(),
    };
    while let Some(byte) = parser.next() {
        if parser.out.text.len() >= TEXT_LIMIT {
            parser.out.cut = true;
            break;
        }
        match byte {
            b'{' => {
                if parser.groups.len() == MAX_DEPTH {
                    return Err(damaged());
                }
                parser.groups.push(parser.group);
                parser.ignore = 0;
            }
            b'}' => {
                parser.group = parser.groups.pop().ok_or_else(damaged)?;
                parser.ignore = 0;
            }
            b'\\' => {
                if parser.control().is_none() {
                    parser.out.cut = true;
                    break;
                }
            }
            b'\r' | b'\n' => {}
            _ => parser.byte(byte),
        }
    }
    finish(parser.out)
}
