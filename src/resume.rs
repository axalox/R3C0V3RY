//! Choix transmis au programme relancé en administrateur, pour ne pas les perdre.

use crate::columns::Widths;
use crate::list::{Sort, SortKey};
use crate::win::Source;

/// Option de ligne de commande qui précède les choix.
pub const FLAG: &str = "--resume";

const KEYS: [SortKey; 6] = [
    SortKey::Name,
    SortKey::Path,
    SortKey::Type,
    SortKey::Size,
    SortKey::Modified,
    SortKey::Health,
];

#[derive(Debug, Clone, PartialEq)]
pub struct Resume {
    /// Désigne la source choisie ; voir [`key`].
    pub source: String,
    pub deep: bool,
    pub restorable_only: bool,
    pub sort: Option<Sort>,
    pub widths: Widths,
    pub filter: String,
}

/// Ce qui identifie une source d'un lancement à l'autre. Le programme relancé la
/// recherche parmi les siennes : il n'ouvre jamais une plage reçue en argument.
pub fn key(source: &Source) -> String {
    match (source.letter, source.span) {
        (Some(letter), _) => letter.to_string(),
        (None, Some(s)) => format!("{}:{}:{}", s.disk, s.offset, s.length),
        (None, None) => String::new(),
    }
}

impl Resume {
    /// En hexadécimal : aucun guillemet ni espace à protéger.
    pub fn encode(&self) -> String {
        let sort = self.sort.and_then(|s| {
            let index = KEYS.iter().position(|&k| k == s.key)?;
            Some(format!("{index},{}", u8::from(s.descending)))
        });
        let widths = self.widths.to_array().map(|w| w.to_string()).join(",");
        let text = format!(
            "{}\n{}\n{}\n{}\n{widths}\n{}",
            self.source,
            u8::from(self.deep),
            u8::from(self.restorable_only),
            sort.unwrap_or_default(),
            self.filter,
        );
        text.bytes().map(|b| format!("{b:02x}")).collect()
    }

    pub fn decode(code: &str) -> Option<Resume> {
        let bytes = code
            .as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
            .collect::<Option<Vec<u8>>>()?;
        let text = String::from_utf8(bytes).ok()?;
        let mut fields = text.splitn(6, '\n');
        let source = fields.next()?.to_string();
        let deep = fields.next()? == "1";
        let restorable_only = fields.next()? == "1";
        let sort = fields.next()?.split_once(',').and_then(|(index, down)| {
            Some(Sort {
                key: *KEYS.get(index.parse::<usize>().ok()?)?,
                descending: down == "1",
            })
        });
        let widths: Vec<f32> = fields
            .next()?
            .split(',')
            .map(|w| w.parse().ok())
            .collect::<Option<_>>()?;
        Some(Resume {
            source,
            deep,
            restorable_only,
            sort,
            widths: Widths::from_array(widths.try_into().ok()?),
            filter: fields.next()?.to_string(),
        })
    }
}
