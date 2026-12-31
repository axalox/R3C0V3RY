//! Texte d'un document XML, lu en flux. Chaque format a son dialecte : les mêmes
//! noms d'éléments n'y veulent pas dire la même chose.

use std::io::BufRead;

use quick_xml::events::{BytesRef, BytesStart, Event};

pub const TEXT_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dialect {
    /// docx, pptx et feuilles xlsx.
    Ooxml,
    /// Table des chaînes d'un xlsx.
    SharedStrings,
    /// OpenDocument (en archive ou à plat) et anciens formats OpenOffice.
    Open,
    AbiWord,
    FictionBook,
}

#[derive(Default)]
pub struct Out {
    pub text: String,
    /// Chaînes de la table commune d'un classeur.
    pub items: Vec<String>,
    pub cut: bool,
}

#[derive(Default)]
struct State {
    /// Profondeur dans les éléments dont le contenu est du texte affiché.
    inside: usize,
    /// Dans le corps du document (hors métadonnées et styles).
    body: bool,
    /// La cellule renvoie à la table des chaînes.
    reference: bool,
    /// Les définitions de taquets ne sont pas des tabulations du texte.
    tab_stops: bool,
    item: String,
}

fn is_text(dialect: Dialect, name: &[u8]) -> bool {
    match dialect {
        Dialect::Ooxml => matches!(name, b"t" | b"v"),
        Dialect::SharedStrings => name == b"t",
        Dialect::Open => matches!(name, b"p" | b"h"),
        Dialect::AbiWord => name == b"p",
        Dialect::FictionBook => {
            matches!(
                name,
                b"p" | b"v" | b"subtitle" | b"text-author" | b"book-title"
            )
        }
    }
}

fn start(dialect: Dialect, e: &BytesStart, state: &mut State) {
    let name = e.local_name();
    let name = name.as_ref();
    match name {
        b"body" => state.body = true,
        b"tabs" | b"tabLst" => state.tab_stops = true,
        b"c" if dialect == Dialect::Ooxml => {
            state.reference = e
                .attributes()
                .flatten()
                .any(|a| a.key.as_ref() == b"t" && a.value.as_ref() == b"s");
        }
        _ => {}
    }
    if is_text(dialect, name) {
        state.inside += 1;
    }
}

fn end(dialect: Dialect, name: &[u8], state: &mut State, out: &mut Out) {
    if is_text(dialect, name) {
        state.inside = state.inside.saturating_sub(1);
    }
    let open = dialect == Dialect::Open;
    // Hors du corps (métadonnées, styles), rien ne doit apparaître.
    if open && !state.body {
        return;
    }
    match name {
        b"body" => state.body = false,
        b"tabs" | b"tabLst" => state.tab_stops = false,
        b"p" | b"h" | b"subtitle" | b"text-author" | b"book-title" => out.text.push('\n'),
        b"v" if dialect == Dialect::FictionBook => out.text.push('\n'),
        b"row" | b"table-row" => out.text.push('\n'),
        b"c" | b"table-cell" if open || dialect == Dialect::Ooxml => {
            // Dans un ods, la cellule contient des paragraphes.
            if open && out.text.ends_with('\n') {
                out.text.pop();
            }
            out.text.push('\t');
        }
        b"si" => out.items.push(std::mem::take(&mut state.item)),
        _ => {}
    }
}

fn empty(dialect: Dialect, name: &[u8], state: &State, out: &mut Out) {
    match name {
        b"tab" if !state.tab_stops => out.text.push('\t'),
        b"br" | b"line-break" | b"empty-line" => out.text.push('\n'),
        b"s" if dialect == Dialect::Open => out.text.push(' '),
        _ => {}
    }
}

fn shows(dialect: Dialect, state: &State) -> bool {
    // Le titre d'un FictionBook est dans la description, avant le corps.
    let in_body = dialect != Dialect::Open || state.body;
    state.inside > 0 && in_body
}

fn append(dialect: Dialect, value: &str, state: &mut State, out: &mut Out, shared: &[String]) {
    if dialect == Dialect::SharedStrings {
        state.item.push_str(value);
    } else if state.reference {
        let cell = value.parse::<usize>().ok().and_then(|i| shared.get(i));
        out.text.push_str(cell.map_or("?", String::as_str));
    } else {
        out.text.push_str(value);
    }
}

fn reference(e: &BytesRef) -> Option<String> {
    if let Ok(Some(c)) = e.resolve_char_ref() {
        return Some(c.into());
    }
    let name = e.decode().ok()?;
    quick_xml::escape::resolve_html5_entity(&name).map(String::from)
}

/// Ajoute à `out` le texte de `source`. `limit` : octets que `source` rendra au
/// plus, une coupure à cet endroit n'est pas un document abîmé.
pub fn extract(
    source: impl BufRead,
    dialect: Dialect,
    limit: u64,
    out: &mut Out,
    shared: &[String],
) -> Result<(), quick_xml::Error> {
    let mut xml = quick_xml::Reader::from_reader(source);
    let mut buffer = Vec::new();
    let mut state = State::default();
    loop {
        if out.text.len() >= TEXT_LIMIT {
            out.cut = true;
            return Ok(());
        }
        buffer.clear();
        let event = match xml.read_event_into(&mut buffer) {
            Ok(event) => event,
            Err(_) if xml.buffer_position() >= limit => {
                out.cut = true;
                return Ok(());
            }
            // Document abîmé en cours de route : garder ce qui a été lu.
            Err(_) if !out.text.trim().is_empty() => {
                out.cut = true;
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        match event {
            Event::Start(e) => start(dialect, &e, &mut state),
            Event::End(e) => end(dialect, e.local_name().as_ref(), &mut state, out),
            Event::Empty(e) => empty(dialect, e.local_name().as_ref(), &state, out),
            Event::Text(e) if shows(dialect, &state) => {
                append(dialect, &e.decode()?, &mut state, out, shared);
            }
            Event::GeneralRef(e) if shows(dialect, &state) => {
                if let Some(value) = reference(&e) {
                    append(dialect, &value, &mut state, out, shared);
                }
            }
            Event::Eof => {
                out.cut |= xml.buffer_position() >= limit;
                return Ok(());
            }
            _ => {}
        }
    }
}
