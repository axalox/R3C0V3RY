//! Analyse enregistrée : JSON, une ligne par fichier, compressé. Relue comme
//! une donnée non fiable.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};

use crate::identity::Identity;
use crate::partitions::{Redirect, Span};
use crate::system::{Kind, Source};
use crate::volume::{Content, Entry, Extent, Health, invalid};

const VERSION: u32 = 1;
/// Une allocation refusée tuerait l'application.
const MAX_ENTRIES: u64 = if cfg!(target_pointer_width = "32") {
    1_000_000
} else {
    5_000_000
};
const MAX_LINE: u64 = 8 << 20;
const MAX_SOURCES: usize = 1000;
const HEALTHS: [Health; 5] = [
    Health::Good,
    Health::Partial,
    Health::Uncertain,
    Health::Overwritten,
    Health::Unsupported,
];

pub struct Saved {
    /// FILETIME de l'enregistrement.
    pub date: u64,
    /// Volume analysé, si une analyse de fichiers a eu lieu.
    pub scanned: Option<Source>,
    /// Partitions retrouvées.
    pub lost: Vec<Source>,
    pub entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Disk {
    letter: Option<char>,
    span: Option<(u32, u64, u64)>,
    label: String,
    /// (copie du premier secteur, recouverte) pour une partition retrouvée.
    lost: Option<(Option<(u64, u64)>, bool)>,
    identity: Option<(u64, String)>,
}

#[derive(Serialize, Deserialize)]
struct Header {
    version: u32,
    date: u64,
    scanned: Option<Disk>,
    lost: Vec<Disk>,
    count: u64,
}

#[derive(Serialize, Deserialize)]
struct Line {
    n: String,
    p: String,
    m: u64,
    h: usize,
    /// Contenu résident, en base64.
    r: Option<String>,
    /// Plages : position (absente pour un trou) et longueur.
    e: Option<Vec<(Option<u64>, u64)>>,
    s: u64,
    i: u64,
}

fn pack(source: &Source) -> Disk {
    Disk {
        letter: source.letter,
        span: source.span.map(|s| (s.disk, s.offset, s.length)),
        label: source.label.clone(),
        lost: match source.kind {
            Kind::Lost { copy, covered } => Some((copy.map(|c| (c.from, c.len)), covered)),
            _ => None,
        },
        identity: source.expect.as_ref().map(|i| (i.length, i.serial.clone())),
    }
}

fn unpack(disk: Disk) -> io::Result<Source> {
    let letter = disk.letter.filter(char::is_ascii_uppercase);
    let span = match disk.span {
        Some((number, offset, length)) => {
            offset
                .checked_add(length)
                .ok_or_else(|| invalid("partition hors limites"))?;
            Some(Span {
                disk: number,
                offset,
                length,
            })
        }
        None => None,
    };
    if letter.is_none() && span.is_none() {
        return Err(invalid("source inconnue"));
    }
    let kind = match disk.lost {
        Some((copy, covered)) => Kind::Lost {
            copy: copy.map(|(from, len)| Redirect { from, len }),
            covered,
        },
        None => Kind::Volume,
    };
    Ok(Source {
        letter,
        span,
        label: disk.label,
        kind,
        expect: disk
            .identity
            .map(|(length, serial)| Identity { length, serial }),
    })
}

fn line(entry: &Entry) -> Line {
    let (r, e, s, i) = match &entry.content {
        Content::Resident(bytes) => (Some(STANDARD.encode(bytes)), None, bytes.len() as u64, 0),
        Content::Extents {
            list,
            size,
            initialized,
        } => {
            let list = list.iter().map(|x| (x.offset, x.len)).collect();
            (None, Some(list), *size, *initialized)
        }
        Content::Unavailable { size } => (None, None, *size, 0),
    };
    Line {
        n: entry.name.clone(),
        p: entry.path.clone(),
        m: entry.modified,
        h: HEALTHS
            .iter()
            .position(|&h| h == entry.health)
            .unwrap_or(HEALTHS.len() - 1),
        r,
        e,
        s,
        i,
    }
}

fn entry(line: Line) -> io::Result<Entry> {
    let content = match (line.r, line.e) {
        (Some(text), _) => Content::Resident(
            STANDARD
                .decode(text)
                .map_err(|_| invalid("contenu abîmé"))?,
        ),
        (None, Some(list)) => Content::Extents {
            list: list
                .into_iter()
                .map(|(offset, len)| Extent { offset, len })
                .collect(),
            size: line.s,
            initialized: line.i,
        },
        (None, None) => Content::Unavailable { size: line.s },
    };
    Ok(Entry {
        name: line.n,
        path: line.p,
        modified: line.m,
        health: *HEALTHS.get(line.h).ok_or_else(|| invalid("état inconnu"))?,
        content,
    })
}

/// Les limites de la lecture valent à l'écriture : pas de fichier illisible.
fn json(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let mut text = serde_json::to_vec(value)?;
    text.push(b'\n');
    if text.len() as u64 > MAX_LINE {
        return Err(invalid("un fichier est trop morcelé pour être enregistré"));
    }
    out.write_all(&text)
}

/// Remplace `path` seulement une fois le nouveau fichier entièrement écrit.
pub fn write(
    path: &Path,
    date: u64,
    scanned: Option<&Source>,
    lost: &[Source],
    entries: &[Entry],
) -> io::Result<()> {
    if !entries.is_empty() && scanned.is_none_or(|s| s.expect.is_none()) {
        return Err(invalid(
            "le disque n'a pas pu être identifié : relancez l'analyse avant d'enregistrer",
        ));
    }
    if entries.len() as u64 > MAX_ENTRIES || lost.len() > MAX_SOURCES {
        return Err(invalid("analyse trop grande pour être enregistrée"));
    }
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let result = (|| {
        let file = File::create(&part)?;
        let mut out = GzEncoder::new(io::BufWriter::new(file), Compression::fast());
        let header = Header {
            version: VERSION,
            date,
            scanned: scanned.map(pack),
            lost: lost.iter().map(pack).collect(),
            count: entries.len() as u64,
        };
        json(&mut out, &header)?;
        for item in entries {
            json(&mut out, &line(item))?;
        }
        out.finish()?.into_inner()?.sync_all()?;
        std::fs::rename(&part, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

fn next<T: for<'a> Deserialize<'a>>(input: &mut impl BufRead) -> io::Result<T> {
    let mut text = Vec::new();
    input.take(MAX_LINE).read_until(b'\n', &mut text)?;
    if text.last() != Some(&b'\n') {
        return Err(invalid("analyse enregistrée incomplète"));
    }
    serde_json::from_slice(&text).map_err(|_| invalid("ce n'est pas une analyse enregistrée"))
}

pub fn read(path: &Path) -> io::Result<Saved> {
    let mut input = BufReader::new(GzDecoder::new(File::open(path)?));
    let header: Header = next(&mut input)?;
    if header.version != VERSION {
        return Err(invalid("version d'analyse non prise en charge"));
    }
    if header.count > MAX_ENTRIES || header.lost.len() > MAX_SOURCES {
        return Err(invalid("analyse enregistrée trop grande"));
    }
    let mut entries = Vec::new();
    for _ in 0..header.count {
        entries.push(entry(next(&mut input)?)?);
    }
    let scanned = header.scanned.map(unpack).transpose()?;
    // Sans identité, rien ne dirait que c'est le bon disque.
    if !entries.is_empty() && scanned.as_ref().is_none_or(|s| s.expect.is_none()) {
        return Err(invalid("analyse enregistrée sans disque identifié"));
    }
    Ok(Saved {
        date: header.date,
        scanned,
        lost: header
            .lost
            .into_iter()
            .map(unpack)
            .collect::<io::Result<_>>()?,
        entries,
    })
}
