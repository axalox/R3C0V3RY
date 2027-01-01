//! Reconnaissance des formats et mesure de leur longueur réelle.

use std::io::{Read, Seek};

use crate::le::u32_at;
use crate::signatures;
use crate::volume::Disk;

const WINDOW: usize = 64 << 10;
const MIB: u64 = 1 << 20;

/// Fenêtre de lecture sur un fichier supposé commencer à `start`.
pub struct Probe<'a, R> {
    disk: &'a mut Disk<R>,
    start: u64,
    pub limit: u64,
    pub cluster: u64,
    buffer: Vec<u8>,
    at: u64,
    pub failed: bool,
    /// Appelé à chaque lecture ; `false` interrompt la mesure.
    alive: &'a mut dyn FnMut() -> bool,
    pub cancelled: bool,
}

impl<'a, R: Read + Seek> Probe<'a, R> {
    pub fn new(
        disk: &'a mut Disk<R>,
        (start, limit, cluster): (u64, u64, u64),
        alive: &'a mut dyn FnMut() -> bool,
    ) -> Self {
        Self {
            disk,
            start,
            limit,
            cluster,
            buffer: Vec::new(),
            at: 0,
            failed: false,
            alive,
            cancelled: false,
        }
    }

    /// Octets à partir de `pos` (au moins `need`), ou `None` au-delà de la limite.
    pub fn view(&mut self, pos: u64, need: usize) -> Option<&[u8]> {
        let end = pos.checked_add(need as u64)?;
        if self.cancelled || end > self.limit || need > WINDOW / 2 {
            return None;
        }
        if pos < self.at || end > self.at + self.buffer.len() as u64 {
            if !(self.alive)() {
                self.cancelled = true;
                return None;
            }
            let at = pos - pos % 4096;
            let length = (self.limit - at).min(WINDOW as u64) as usize;
            self.buffer.resize(length, 0);
            self.at = at;
            if self
                .disk
                .read_at(self.start + at, &mut self.buffer)
                .is_err()
            {
                self.failed = true;
                self.buffer.clear();
                return None;
            }
        }
        self.buffer.get((pos - self.at) as usize..)
    }

    pub(crate) fn array<const N: usize>(&mut self, pos: u64) -> Option<[u8; N]> {
        self.view(pos, N)?.get(..N)?.try_into().ok()
    }

    pub(crate) fn byte(&mut self, pos: u64) -> Option<u8> {
        self.array::<1>(pos).map(|b| b[0])
    }

    /// Première occurrence de `needle` à partir de `from`, avant `until`.
    pub(crate) fn find(&mut self, needle: &[u8], mut from: u64, until: u64) -> Option<u64> {
        let until = until.min(self.limit);
        while from + needle.len() as u64 <= until {
            let view = self.view(from, needle.len())?;
            let view = &view[..view.len().min((until - from) as usize)];
            if let Some(i) = view.windows(needle.len()).position(|w| w == needle) {
                return Some(from + i as u64);
            }
            from += (view.len() - needle.len() + 1) as u64;
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Jpeg,
    Png,
    Gif,
    Riff,
    Mp4,
    Zip,
    Pdf,
    SevenZip,
    Rar,
    Mp3,
    Flac,
    Matroska,
    Sqlite,
    Compound,
    Photoshop,
    Blender,
    Gimp,
}

/// Reconnaît un format à ses 16 premiers octets.
pub fn detect(head: &[u8]) -> Option<Kind> {
    let riff =
        head.starts_with(b"RIFF") && [&b"WAVE"[..], b"AVI ", b"WEBP"].contains(&head.get(8..12)?);
    Some(match head {
        [0xFF, 0xD8, 0xFF, ..] => Kind::Jpeg,
        h if h.starts_with(b"\x89PNG\r\n\x1a\n") => Kind::Png,
        h if h.starts_with(b"GIF87a") || h.starts_with(b"GIF89a") => Kind::Gif,
        _ if riff => Kind::Riff,
        h if h.get(4..8) == Some(b"ftyp") => Kind::Mp4,
        h if h.starts_with(b"PK\x03\x04") => Kind::Zip,
        h if h.starts_with(b"%PDF-") => Kind::Pdf,
        h if h.starts_with(b"7z\xBC\xAF\x27\x1C") => Kind::SevenZip,
        h if h.starts_with(b"Rar!\x1a\x07") => Kind::Rar,
        h if h.starts_with(b"fLaC\0\0\0\x22") || h.starts_with(b"fLaC\x80\0\0\x22") => Kind::Flac,
        [0x1A, 0x45, 0xDF, 0xA3, ..] => Kind::Matroska,
        h if h.starts_with(b"SQLite format 3\0") => Kind::Sqlite,
        h if h.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") => Kind::Compound,
        h if h.starts_with(b"8BPS\0") => Kind::Photoshop,
        h if h.starts_with(b"BLENDER") => Kind::Blender,
        h if h.starts_with(b"gimp xcf ") => Kind::Gimp,
        h if signatures::is_mp3(h) => Kind::Mp3,
        _ => return None,
    })
}

impl Kind {
    pub fn accepts(self, extension: &str) -> bool {
        let list: &[&str] = match self {
            Kind::Jpeg => &["jpg", "jpeg"],
            Kind::Png => &["png"],
            Kind::Gif => &["gif"],
            Kind::Riff => &["wav", "avi", "webp"],
            Kind::Mp4 => &["mp4", "m4a", "m4v", "mov", "heic", "3gp"],
            Kind::Zip => &[
                "zip", "docx", "xlsx", "pptx", "odt", "ods", "odp", "jar", "apk",
            ],
            Kind::Pdf => &["pdf"],
            Kind::SevenZip => &["7z"],
            Kind::Rar => &["rar"],
            Kind::Mp3 => &["mp3"],
            Kind::Flac => &["flac"],
            Kind::Matroska => &["mkv", "mka", "webm"],
            Kind::Sqlite => &["sqlite", "sqlite3"],
            Kind::Compound => &["doc", "xls", "ppt", "msg", "msi"],
            Kind::Photoshop => &["psd", "psb"],
            Kind::Blender => &["blend", "blend1", "blend2"],
            Kind::Gimp => &["xcf"],
        };
        list.contains(&extension)
    }

    pub fn max_size(self) -> u64 {
        match self {
            Kind::Jpeg | Kind::Png | Kind::Gif => 100 * MIB,
            Kind::Pdf | Kind::Compound => 512 * MIB,
            Kind::Mp3 => 256 * MIB,
            Kind::Flac | Kind::Gimp => 1024 * MIB,
            Kind::Photoshop | Kind::Blender => 2048 * MIB,
            Kind::SevenZip | Kind::Rar | Kind::Matroska | Kind::Sqlite => 16 * 1024 * MIB,
            Kind::Zip => 1024 * MIB,
            Kind::Riff | Kind::Mp4 => 16 * 1024 * MIB,
        }
    }

    /// Longueur exacte et extension, ou `None` si la structure est incomplète.
    pub fn length<R: Read + Seek>(self, p: &mut Probe<R>) -> Option<(u64, &'static str)> {
        let found = match self {
            Kind::Jpeg => (jpeg(p)?, "jpg"),
            Kind::Png => (png(p)?, "png"),
            Kind::Gif => (gif(p)?, "gif"),
            Kind::Riff => riff(p)?,
            Kind::Mp4 => mp4(p)?,
            Kind::Zip => zip(p)?,
            Kind::Pdf => (pdf(p)?, "pdf"),
            Kind::SevenZip => (signatures::seven_zip(p)?, "7z"),
            Kind::Rar => (signatures::rar(p)?, "rar"),
            Kind::Mp3 => (signatures::mp3(p)?, "mp3"),
            Kind::Flac => (signatures::flac(p)?, "flac"),
            Kind::Matroska => signatures::matroska(p)?,
            Kind::Sqlite => (signatures::sqlite(p)?, "sqlite"),
            Kind::Compound => signatures::compound(p)?,
            Kind::Photoshop => (signatures::photoshop(p)?, "psd"),
            Kind::Blender => (signatures::blender(p)?, "blend"),
            Kind::Gimp => (signatures::gimp(p)?, "xcf"),
        };
        (found.0 <= p.limit).then_some(found)
    }
}

/// Fin des données compressées : le prochain marqueur qui n'en fait pas partie.
fn jpeg_entropy_end<R: Read + Seek>(p: &mut Probe<R>, mut pos: u64) -> Option<u64> {
    loop {
        pos = p.find(&[0xFF], pos, p.limit)?;
        match p.byte(pos + 1)? {
            0x00 | 0xD0..=0xD7 => pos += 2,
            0xFF => pos += 1,
            _ => return Some(pos),
        }
    }
}

/// Parcourt les segments : les miniatures EXIF sont ainsi sautées.
fn jpeg<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let mut pos = 2;
    let mut scanned = false;
    loop {
        if p.byte(pos)? != 0xFF {
            return None;
        }
        match p.byte(pos + 1)? {
            0xFF => pos += 1,
            0xD9 => return scanned.then_some(pos + 2),
            0x01 | 0xD0..=0xD7 => pos += 2,
            0x00 | 0xD8 => return None,
            marker => {
                let length = u64::from(u16::from_be_bytes(p.array(pos + 2)?));
                if length < 2 {
                    return None;
                }
                pos += 2 + length;
                if marker == 0xDA {
                    scanned = true;
                    pos = jpeg_entropy_end(p, pos)?;
                }
            }
        }
    }
}

fn png<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let mut pos = 8;
    loop {
        let head: [u8; 8] = p.array(pos)?;
        let length = u64::from(u32::from_be_bytes(head[..4].try_into().ok()?));
        if !head[4..].iter().all(u8::is_ascii_alphabetic) {
            return None;
        }
        pos = pos.checked_add(12 + length)?;
        if &head[4..] == b"IEND" {
            return Some(pos);
        }
    }
}

/// Saute une suite de sous-blocs GIF terminée par un octet nul.
fn gif_blocks<R: Read + Seek>(p: &mut Probe<R>, mut pos: u64) -> Option<u64> {
    loop {
        let length = u64::from(p.byte(pos)?);
        pos += 1 + length;
        if length == 0 {
            return Some(pos);
        }
    }
}

fn gif_palette(flags: u8) -> u64 {
    if flags & 0x80 != 0 {
        3 << ((flags & 7) + 1)
    } else {
        0
    }
}

fn gif<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let mut pos = 13 + gif_palette(p.byte(10)?);
    let mut images = 0;
    loop {
        match p.byte(pos)? {
            0x3B => return (images > 0).then_some(pos + 1),
            0x21 => pos = gif_blocks(p, pos + 2)?,
            0x2C => {
                images += 1;
                // Descripteur, palette locale, taille de code LZW, puis données.
                pos += 10 + gif_palette(p.byte(pos + 9)?) + 1;
                pos = gif_blocks(p, pos)?;
            }
            _ => return None,
        }
    }
}

fn riff<R: Read + Seek>(p: &mut Probe<R>) -> Option<(u64, &'static str)> {
    let head: [u8; 12] = p.array(0)?;
    let extension = match &head[8..] {
        b"WAVE" => "wav",
        b"AVI " => "avi",
        _ => "webp",
    };
    let size = |b: &[u8]| u64::from(u32::from_le_bytes([b[4], b[5], b[6], b[7]]));
    let mut length = 8 + size(&head);
    // Les gros AVI enchaînent plusieurs blocs RIFF « AVIX ».
    while extension == "avi"
        && let Some(next) = p.array::<12>(length)
        && next.starts_with(b"RIFF")
        && &next[8..] == b"AVIX"
    {
        length += 8 + size(&next);
    }
    (length > 12).then_some((length, extension))
}

fn mp4<R: Read + Seek>(p: &mut Probe<R>) -> Option<(u64, &'static str)> {
    const BOXES: [&[u8; 4]; 12] = [
        b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide", b"uuid", b"moof", b"mfra", b"meta",
        b"styp", b"sidx",
    ];
    let brand: [u8; 4] = p.array(8)?;
    let (mut pos, mut index, mut data) = (0u64, false, false);
    while let Some(head) = p.array::<8>(pos) {
        let kind: [u8; 4] = head[4..].try_into().ok()?;
        if !BOXES.contains(&&kind) || (pos > 0 && &kind == b"ftyp") {
            break;
        }
        let size = match u32::from_be_bytes(head[..4].try_into().ok()?) {
            1 => u64::from_be_bytes(p.array(pos + 8)?),
            n => u64::from(n),
        };
        if size < 8 {
            break;
        }
        index |= &kind == b"moov" || &kind == b"meta";
        data |= &kind == b"mdat";
        pos = pos.checked_add(size)?;
    }
    let extension = match &brand {
        b"heic" | b"heix" | b"mif1" => "heic",
        b"qt  " => "mov",
        b"M4A " => "m4a",
        _ => "mp4",
    };
    (index && data).then_some((pos, extension))
}

fn zip_extension<R: Read + Seek>(p: &mut Probe<R>, from: u64, to: u64) -> &'static str {
    [(&b"word/"[..], "docx"), (b"xl/", "xlsx"), (b"ppt/", "pptx")]
        .into_iter()
        .find(|(name, _)| p.find(name, from, to).is_some())
        .map_or("zip", |(_, extension)| extension)
}

/// Cherche la fin d'archive dont le répertoire central tombe au bon endroit.
fn zip<R: Read + Seek>(p: &mut Probe<R>) -> Option<(u64, &'static str)> {
    let mut from = 0;
    loop {
        let end = p.find(b"PK\x05\x06", from, p.limit)?;
        let record: [u8; 22] = p.array(end)?;
        let (size, start) = (
            u64::from(u32_at(&record, 12)?),
            u64::from(u32_at(&record, 16)?),
        );
        if start + size == end {
            let comment = u64::from(u16::from_le_bytes([record[20], record[21]]));
            let extension = zip_extension(p, start, end);
            return Some((end + 22 + comment, extension));
        }
        from = end + 4;
    }
}

/// Dernier `%%EOF` avant un autre PDF ou après un long silence.
fn pdf<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    const QUIET: u64 = 16 * MIB;
    // Un autre PDF au début d'un cluster marque une borne.
    let mut bound = p.limit;
    let mut at = p.cluster;
    let mut last = None;
    let mut from = 5;
    loop {
        let until = last.map_or(bound, |l: u64| bound.min(l + QUIET));
        let Some(found) = p.find(b"%%EOF", from, until) else {
            break;
        };
        while at < found {
            if p.array::<5>(at).is_some_and(|h| &h == b"%PDF-") {
                bound = at;
                break;
            }
            at += p.cluster;
        }
        if found >= bound {
            break;
        }
        let mut end = found + 5;
        while matches!(p.byte(end), Some(b'\r' | b'\n')) && end < found + 7 {
            end += 1;
        }
        last = Some(end);
        from = found + 5;
    }
    last
}
