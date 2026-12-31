//! Texte d'un HTML de livre numérique, tolérant : les balises mal fermées des
//! MOBI n'arrêtent pas la lecture.

use quick_xml::escape::resolve_html5_entity;

use crate::markup::{Out, TEXT_LIMIT};

const BLOCKS: &[&str] = &[
    "p",
    "div",
    "br",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "tr",
    "blockquote",
    "mbp:pagebreak",
    "hr",
    "section",
    "table",
    "ul",
    "ol",
];
const HIDDEN: &[&str] = &["head", "style", "script"];
/// Longueur maximale d'une référence « &nom; ».
const ENTITY: usize = 32;

pub fn append(html: &str, out: &mut Out) {
    let mut rest = html;
    let mut hidden = 0usize;
    while let Some(first) = rest.chars().next() {
        if out.text.len() >= TEXT_LIMIT {
            out.cut = true;
            return;
        }
        if first == '<' {
            let comment = rest.starts_with("<!--");
            let close = if comment { "-->" } else { ">" };
            let Some(end) = rest.find(close) else { return };
            if !comment {
                tag(&rest[1..end], &mut hidden, out);
            }
            rest = &rest[end + close.len()..];
            continue;
        }
        let (value, length) = match first {
            '&' => entity(rest).unwrap_or(("&".into(), 1)),
            c => (c.to_string(), c.len_utf8()),
        };
        rest = &rest[length..];
        if hidden > 0 {
            continue;
        }
        // Les blancs du source se réduisent à une espace.
        if value.chars().all(|c| c.is_ascii_whitespace()) {
            if !out.text.is_empty() && !out.text.ends_with([' ', '\n']) {
                out.text.push(' ');
            }
        } else {
            out.text.push_str(&value);
        }
    }
}

fn tag(tag: &str, hidden: &mut usize, out: &mut Out) {
    let closing = tag.starts_with('/');
    let name = tag
        .trim_start_matches('/')
        .split(|c: char| c.is_whitespace() || c == '/')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if HIDDEN.contains(&name.as_str()) && !tag.ends_with('/') {
        *hidden = if closing {
            hidden.saturating_sub(1)
        } else {
            *hidden + 1
        };
    } else if BLOCKS.contains(&name.as_str()) && !out.text.is_empty() && !out.text.ends_with('\n') {
        out.text.push('\n');
    }
}

/// Décode la référence au début de `text` ; rend sa valeur et sa longueur.
fn entity(text: &str) -> Option<(String, usize)> {
    let end = text.bytes().take(ENTITY).position(|b| b == b';')?;
    let name = &text[1..end];
    let value = match name.strip_prefix('#') {
        Some(number) => {
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)?.to_string()
        }
        None => resolve_html5_entity(name)?.to_string(),
    };
    Some((value, end + 1))
}
