//! Mesure des formats ajoutés : archives, son, vidéo, bases, documents anciens
//! et fichiers de création.

use std::io::{Read, Seek};

use crate::formats::Probe;

const MIB: u64 = 1 << 20;
/// Images consécutives exigées d'un MP3 sans étiquette.
const MP3_FRAMES: u32 = 8;

fn u16be(b: &[u8]) -> u64 {
    b.iter().fold(0, |n, &x| n << 8 | u64::from(x))
}

fn le(b: &[u8]) -> u64 {
    b.iter().rev().fold(0, |n, &x| n << 8 | u64::from(x))
}

fn be_at<R: Read + Seek, const N: usize>(p: &mut Probe<R>, pos: u64) -> Option<u64> {
    p.array::<N>(pos).map(|b| u16be(&b))
}

fn le_at<R: Read + Seek, const N: usize>(p: &mut Probe<R>, pos: u64) -> Option<u64> {
    p.array::<N>(pos).map(|b| le(&b))
}

/// 7z : l'en-tête, protégé par une somme, situe le répertoire final.
pub fn seven_zip<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let head: [u8; 32] = p.array(0)?;
    let mut crc = flate2::Crc::new();
    crc.update(&head[12..]);
    if u64::from(crc.sum()) != le(&head[8..12]) {
        return None;
    }
    32u64
        .checked_add(le(&head[12..20]))?
        .checked_add(le(&head[20..28]))
}

/// Entier de longueur variable de RAR5 : valeur et nombre d'octets.
fn vint<R: Read + Seek>(p: &mut Probe<R>, pos: u64) -> Option<(u64, u64)> {
    let mut value = 0;
    for i in 0..10 {
        let byte = p.byte(pos + i)?;
        value |= u64::from(byte & 0x7F).checked_shl(7 * i as u32)?;
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

fn rar5<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let mut pos = 8;
    loop {
        let (header, width) = vint(p, pos + 4)?;
        let body = pos + 4 + width;
        if header == 0 || header > MIB {
            return None;
        }
        let (kind, a) = vint(p, body)?;
        let (flags, b) = vint(p, body + a)?;
        let mut at = body + a + b;
        if flags & 1 != 0 {
            at += vint(p, at)?.1;
        }
        let data = if flags & 2 != 0 { vint(p, at)?.0 } else { 0 };
        pos = (body + header).checked_add(data)?;
        match kind {
            5 => return Some(pos),
            // Archive chiffrée : la suite n'est pas lisible.
            4 => return None,
            1..=3 => {}
            _ => return None,
        }
    }
}

fn rar4<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let mut pos = 7;
    loop {
        let head: [u8; 7] = p.array(pos)?;
        let (kind, flags, size) = (head[2], le(&head[3..5]), le(&head[5..7]));
        if !(0x73..=0x7B).contains(&kind) || size < 7 {
            return None;
        }
        let mut data = 0;
        if kind == 0x74 || kind == 0x7A || flags & 0x8000 != 0 {
            data = le_at::<R, 4>(p, pos + 7)?;
            if (kind == 0x74 || kind == 0x7A) && flags & 0x100 != 0 {
                data |= le_at::<R, 4>(p, pos + 32)? << 32;
            }
        }
        // En-têtes chiffrés : rien à suivre.
        if kind == 0x73 && flags & 0x80 != 0 {
            return None;
        }
        pos = pos.checked_add(size)?.checked_add(data)?;
        if kind == 0x7B {
            return Some(pos);
        }
    }
}

pub fn rar<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    if p.byte(6)? == 1 { rar5(p) } else { rar4(p) }
}

/// Longueur d'une image MP3 (couche III) d'après son en-tête.
fn mp3_frame(h: [u8; 4]) -> Option<u64> {
    const V1: [u64; 16] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
    ];
    const V2: [u64; 16] = [
        0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
    ];
    let version = h[1] >> 3 & 3;
    if h[0] != 0xFF || h[1] & 0xE0 != 0xE0 || version == 1 || h[1] >> 1 & 3 != 1 {
        return None;
    }
    let bitrate = if version == 3 { V1 } else { V2 }[usize::from(h[2] >> 4)] * 1000;
    let rate = *[44_100u64, 48_000, 32_000].get(usize::from(h[2] >> 2 & 3))?;
    let rate = match version {
        3 => rate,
        2 => rate / 2,
        _ => rate / 4,
    };
    let factor = if version == 3 { 144 } else { 72 };
    (bitrate > 0).then(|| factor * bitrate / rate + u64::from(h[2] >> 1 & 1))
}

/// Début plausible d'un MP3 : étiquette ID3v2 ou image.
pub fn is_mp3(head: &[u8]) -> bool {
    let tag = head.starts_with(b"ID3") && head.get(3).is_some_and(|&v| (2..=4).contains(&v));
    tag || head
        .first_chunk::<4>()
        .is_some_and(|&h| mp3_frame(h).is_some())
}

pub fn mp3<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let head: [u8; 10] = p.array(0)?;
    let (mut pos, needed) = if head.starts_with(b"ID3") {
        let size = head[6..10]
            .iter()
            .fold(0u64, |n, &b| n << 7 | u64::from(b & 0x7F));
        let footer = if head[5] & 0x10 != 0 { 10 } else { 0 };
        (10 + size + footer, 3)
    } else {
        (0, MP3_FRAMES)
    };
    let mut frames = 0;
    let mut first: Option<[u8; 2]> = None;
    while let Some(header) = p.array::<4>(pos) {
        let Some(length) = mp3_frame(header) else {
            break;
        };
        // Même version, même couche et même fréquence d'un bout à l'autre.
        let shape = [header[1], header[2] & 0x0C];
        if first.is_some_and(|f| f != shape) || pos + length > p.limit {
            break;
        }
        first = Some(shape);
        pos += length;
        frames += 1;
    }
    if frames < needed {
        return None;
    }
    if p.array::<3>(pos).is_some_and(|t| &t == b"TAG") && pos + 128 <= p.limit {
        pos += 128;
    }
    Some(pos)
}

fn crc8(data: &[u8]) -> u8 {
    data.iter().fold(0, |crc, &b| {
        (0..8).fold(
            crc ^ b,
            |c, _| {
                if c & 0x80 != 0 { c << 1 ^ 0x07 } else { c << 1 }
            },
        )
    })
}

fn crc16(crc: u16, byte: u8) -> u16 {
    (0..8).fold(crc ^ u16::from(byte) << 8, |c, _| {
        if c & 0x8000 != 0 {
            c << 1 ^ 0x8005
        } else {
            c << 1
        }
    })
}

/// En-tête d'image FLAC : (numéro, échantillons, longueur de l'en-tête).
fn flac_header<R: Read + Seek>(p: &mut Probe<R>, pos: u64) -> Option<(u64, u64, u64)> {
    let head: [u8; 5] = p.array(pos)?;
    if head[0] != 0xFF || head[1] & 0xFE != 0xF8 || head[3] & 1 != 0 {
        return None;
    }
    let (block, rate) = (head[2] >> 4, head[2] & 0x0F);
    if block == 0 || rate == 15 {
        return None;
    }
    // Numéro codé comme en UTF-8.
    let ones = head[4].leading_ones() as u64;
    if ones == 1 || ones > 7 {
        return None;
    }
    let mut number = u64::from(head[4]) & (0x7F >> ones);
    let mut at = pos + 5;
    for _ in 1..ones {
        let byte = p.byte(at)?;
        if byte & 0xC0 != 0x80 {
            return None;
        }
        number = number << 6 | u64::from(byte & 0x3F);
        at += 1;
    }
    let samples = match block {
        1 => 192,
        2..=5 => 576 << (block - 2),
        6 => {
            at += 1;
            be_at::<R, 1>(p, at - 1)? + 1
        }
        7 => {
            at += 2;
            be_at::<R, 2>(p, at - 2)? + 1
        }
        _ => 256 << (block - 8),
    };
    at += match rate {
        12 => 1,
        13 | 14 => 2,
        _ => 0,
    };
    let length = (at - pos) as usize;
    let header = p.view(pos, length + 1)?.get(..length + 1)?;
    (crc8(&header[..length]) == header[length]).then_some((number, samples, at + 1 - pos))
}

/// Fin de la dernière image : là où sa somme de contrôle s'annule.
fn flac_end<R: Read + Seek>(p: &mut Probe<R>, start: u64, header: u64, most: u64) -> Option<u64> {
    let (mut crc, mut first) = (0, None);
    for i in 0..most {
        let Some(byte) = p.byte(start + i) else {
            break;
        };
        crc = crc16(crc, byte);
        if crc == 0 && i > header + 1 {
            let end = start + i + 1;
            if p.byte(end).is_none_or(|next| next == 0) {
                return Some(end);
            }
            first = first.or(Some(end));
        }
    }
    first
}

pub fn flac<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let info: [u8; 34] = p.array(8)?;
    let most = match u16be(&info[7..10]) {
        0 => MIB,
        size => size + 16,
    };
    let total = u16be(&info[13..18]) & 0x0F_FFFF_FFFF;
    if total == 0 {
        return None;
    }
    let mut pos = 4;
    loop {
        let head: [u8; 4] = p.array(pos)?;
        pos += 4 + u16be(&head[1..]);
        if head[0] & 0x80 != 0 {
            break;
        }
    }
    let (mut number, mut samples, mut header) = flac_header(p, pos)?;
    let variable = p.byte(pos + 1)? & 1 != 0;
    let mut done = 0;
    while done + samples < total {
        done += samples;
        let expected = number + if variable { samples } else { 1 };
        let mut at = pos + header;
        pos = loop {
            at = p.find(&[0xFF], at, pos + most + 2)?;
            if let Some(next) = flac_header(p, at)
                && next.0 == expected
            {
                (number, samples, header) = next;
                break at;
            }
            at += 1;
        };
    }
    flac_end(p, pos, header, most)
}

/// Nombre EBML : valeur (marqueur retiré) et largeur ; `None` si inconnu.
fn ebml<R: Read + Seek>(p: &mut Probe<R>, pos: u64) -> Option<(u64, u64)> {
    let first = p.byte(pos)?;
    let width = u64::from(first.leading_zeros()) + 1;
    if width > 8 {
        return None;
    }
    let mut value = u64::from(first) & (0xFF >> width);
    for i in 1..width {
        value = value << 8 | u64::from(p.byte(pos + i)?);
    }
    (value != (1 << (7 * width)) - 1).then_some((value, width))
}

pub fn matroska<R: Read + Seek>(p: &mut Probe<R>) -> Option<(u64, &'static str)> {
    let (header, width) = ebml(p, 4)?;
    if header > 4096 {
        return None;
    }
    let segment = 4 + width + header;
    let webm = p.find(b"webm", 4, segment).is_some();
    if p.array::<4>(segment)? != [0x18, 0x53, 0x80, 0x67] {
        return None;
    }
    let (size, width) = ebml(p, segment + 4)?;
    let length = (segment + 4 + width).checked_add(size)?;
    Some((length, if webm { "webm" } else { "mkv" }))
}

pub fn sqlite<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let head: [u8; 100] = p.array(0)?;
    let page = match u16be(&head[16..18]) {
        1 => 65_536,
        size if size >= 512 && size.is_power_of_two() => size,
        _ => return None,
    };
    let pages = u16be(&head[28..32]);
    // La taille annoncée n'est sûre que si ces deux compteurs concordent.
    (pages > 0 && head[24..28] == head[92..96]).then_some(page * pages)
}

/// Document composé (anciens Word, Excel, PowerPoint, messages Outlook) : la
/// table d'allocation dit jusqu'où vont les secteurs utilisés.
pub fn compound<R: Read + Seek>(p: &mut Probe<R>) -> Option<(u64, &'static str)> {
    const FREE: u32 = 0xFFFF_FFFF;
    let head: [u8; 512] = p.array(0)?;
    let shift = le(&head[30..32]);
    if shift != 9 && shift != 12 {
        return None;
    }
    let sector = 1u64 << shift;
    let offset = |id: u32| (u64::from(id) + 1) << shift;
    let fats = le(&head[44..48]);
    let per_sector = sector / 4;
    if fats == 0 || fats > 16_384 {
        return None;
    }
    // Les 109 premières positions sont dans l'en-tête, la suite en chaîne.
    let mut table: Vec<u32> = head[76..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    let mut next = le(&head[68..72]) as u32;
    while (table.len() as u64) < fats && next < 0xFFFF_FFFA {
        let base = offset(next);
        for i in 0..per_sector - 1 {
            table.push(le_at::<R, 4>(p, base + i * 4)? as u32);
        }
        next = le_at::<R, 4>(p, base + sector - 4)? as u32;
    }
    table.truncate(usize::try_from(fats).ok()?);
    if (table.len() as u64) < fats {
        return None;
    }
    let mut last = 0;
    for (index, &id) in table.iter().enumerate().rev() {
        let base = offset(id);
        let used = (0..per_sector)
            .rev()
            .find(|i| le_at::<R, 4>(p, base + i * 4).is_some_and(|v| v as u32 != FREE));
        if let Some(i) = used {
            last = index as u64 * per_sector + i;
            break;
        }
    }
    // Les noms des flux du répertoire donnent l'application.
    let directory = offset(le(&head[48..52]) as u32);
    let names = [
        ("WordDocument", "doc"),
        ("Workbook", "xls"),
        ("PowerPoint Document", "ppt"),
        ("__properties_version1.0", "msg"),
    ];
    let extension = names
        .into_iter()
        .find(|(name, _)| {
            let wide: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            p.find(&wide, directory, directory + 8 * sector).is_some()
        })
        .map_or("ole", |(_, extension)| extension);
    Some(((last + 2) << shift, extension))
}

pub fn photoshop<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let head: [u8; 26] = p.array(0)?;
    let version = u16be(&head[4..6]);
    let channels = u16be(&head[12..14]);
    let (height, width) = (u16be(&head[14..18]), u16be(&head[18..22]));
    let depth = u16be(&head[22..24]);
    let valid = (1..=2).contains(&version)
        && (1..=56).contains(&channels)
        && (1..=300_000).contains(&height)
        && (1..=300_000).contains(&width)
        && [1, 8, 16, 32].contains(&depth);
    if !valid {
        return None;
    }
    let mut pos = 26;
    // Palette et ressources, puis calques (longueur sur 8 octets en PSB).
    for _ in 0..2 {
        pos += 4 + be_at::<R, 4>(p, pos)?;
    }
    pos = if version == 2 {
        (pos + 8).checked_add(be_at::<R, 8>(p, pos)?)?
    } else {
        pos + 4 + be_at::<R, 4>(p, pos)?
    };
    let compression = be_at::<R, 2>(p, pos)?;
    pos += 2;
    let rows = height * channels;
    match compression {
        0 => pos.checked_add(rows.checked_mul((width * depth).div_ceil(8))?),
        1 => {
            let size = if version == 2 { 4 } else { 2 };
            let mut data = 0u64;
            for row in 0..rows {
                let at = pos + row * size;
                data += if version == 2 {
                    be_at::<R, 4>(p, at)?
                } else {
                    be_at::<R, 2>(p, at)?
                };
            }
            (pos + rows * size).checked_add(data)
        }
        // Compression ZIP : la longueur n'est écrite nulle part.
        _ => None,
    }
}

/// Fichier Blender non compressé : les blocs se suivent jusqu'à « ENDB ».
pub fn blender<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let head: [u8; 12] = p.array(0)?;
    let large = head[7].is_ascii_digit();
    let (mut pos, block) = if large {
        (17, 32)
    } else {
        match (head[7], head[8]) {
            (b'_', b'v' | b'V') => (12, 20),
            (b'-', b'v' | b'V') => (12, 24),
            _ => return None,
        }
    };
    let big_endian = !large && head[8] == b'V';
    loop {
        let code: [u8; 4] = p.array(pos)?;
        let length = if large {
            le_at::<R, 8>(p, pos + 16)?
        } else if big_endian {
            be_at::<R, 4>(p, pos + 4)?
        } else {
            le_at::<R, 4>(p, pos + 4)?
        };
        pos = (pos + block).checked_add(length)?;
        if &code == b"ENDB" {
            return Some(pos);
        }
    }
}

/// Image GIMP : aucune longueur écrite. On suit les pointeurs jusqu'à la
/// dernière tuile, qu'on décompresse pour savoir où elle s'arrête.
pub fn gimp<R: Read + Seek>(p: &mut Probe<R>) -> Option<u64> {
    let tag: [u8; 5] = p.array(9)?;
    let version: u64 = match &tag {
        t if t.starts_with(b"file") => 0,
        [b'v', digits @ ..] => std::str::from_utf8(&digits[..3]).ok()?.parse().ok()?,
        _ => return None,
    };
    let mut walk = Xcf {
        p,
        wide: version >= 11,
        end: 0,
        last: None,
        compression: 0,
    };
    let mut pos = 14 + 12;
    if version >= 4 {
        pos += 4;
    }
    pos = walk.properties(pos, true)?;
    // Calques puis canaux : deux listes de pointeurs.
    for list in 0..2 {
        let items = walk.pointers(&mut pos)?;
        for item in items {
            walk.item(item, list == 0)?;
        }
    }
    walk.end = walk.end.max(pos);
    walk.finish()
}

struct Xcf<'a, 'b, R> {
    p: &'a mut Probe<'b, R>,
    wide: bool,
    end: u64,
    /// Tuile la plus lointaine : position et taille une fois décompressée.
    last: Option<(u64, u64, u64)>,
    compression: u8,
}

impl<R: Read + Seek> Xcf<'_, '_, R> {
    fn number(&mut self, pos: u64) -> Option<u64> {
        be_at::<R, 4>(self.p, pos)
    }

    /// Liste de pointeurs terminée par zéro.
    fn pointers(&mut self, pos: &mut u64) -> Option<Vec<u64>> {
        let mut list = Vec::new();
        loop {
            let value = if self.wide {
                *pos += 8;
                be_at::<R, 8>(self.p, *pos - 8)?
            } else {
                *pos += 4;
                self.number(*pos - 4)?
            };
            if value == 0 {
                self.end = self.end.max(*pos);
                return Some(list);
            }
            if value >= self.p.limit || list.len() >= 100_000 {
                return None;
            }
            list.push(value);
        }
    }

    fn properties(&mut self, mut pos: u64, image: bool) -> Option<u64> {
        for _ in 0..1000 {
            let (kind, length) = (self.number(pos)?, self.number(pos + 4)?);
            pos += 8;
            if image && kind == 17 {
                self.compression = self.p.byte(pos)?;
            }
            pos += length;
            if kind == 0 {
                self.end = self.end.max(pos);
                return Some(pos);
            }
        }
        None
    }

    /// Calque (avec masque) ou canal.
    fn item(&mut self, at: u64, layer: bool) -> Option<()> {
        let mut pos = at + if layer { 12 } else { 8 };
        pos += 4 + self.number(pos)?;
        pos = self.properties(pos, false)?;
        let width = if self.wide { 8 } else { 4 };
        let pointer = |walk: &mut Self, at: u64| {
            if walk.wide {
                be_at::<R, 8>(walk.p, at)
            } else {
                walk.number(at)
            }
        };
        let hierarchy = pointer(self, pos)?;
        pos += width;
        if layer {
            let mask = pointer(self, pos)?;
            pos += width;
            if mask != 0 {
                self.item(mask, false)?;
            }
        }
        self.end = self.end.max(pos);
        self.hierarchy(hierarchy)
    }

    fn hierarchy(&mut self, at: u64) -> Option<()> {
        let bpp = self.number(at + 8)?;
        let mut pos = at + 12;
        let mut levels = self.pointers(&mut pos)?.into_iter();
        let level = levels.next()?;
        // Les niveaux suivants sont factices : deux dimensions et un zéro.
        for dummy in levels {
            self.end = self.end.max(dummy + 12);
        }
        let (width, height) = (self.number(level)?, self.number(level + 4)?);
        let mut pos = level + 8;
        let tiles = self.pointers(&mut pos)?;
        let columns = width.div_ceil(64).max(1);
        for (index, &tile) in tiles.iter().enumerate() {
            if self.last.is_none_or(|l| tile > l.0) {
                let (x, y) = (index as u64 % columns, index as u64 / columns);
                let w = width.saturating_sub(x * 64).min(64);
                let h = height.saturating_sub(y * 64).min(64);
                self.last = Some((tile, w * h, bpp.min(32)));
            }
        }
        Some(())
    }

    fn finish(self) -> Option<u64> {
        let Some((at, pixels, bpp)) = self.last else {
            return Some(self.end);
        };
        let end = match self.compression {
            0 => at + pixels * bpp,
            1 => {
                // Chaque octet des pixels forme un flux compressé à part.
                let mut pos = at;
                for _ in 0..bpp {
                    let mut left = pixels;
                    while left > 0 {
                        let op = u64::from(self.p.byte(pos)?);
                        pos += 1;
                        let (count, data) = match op {
                            0..=126 => (op + 1, 1),
                            127 => {
                                let n = be_at::<R, 2>(self.p, pos)?;
                                pos += 2;
                                (n, 1)
                            }
                            128 => {
                                let n = be_at::<R, 2>(self.p, pos)?;
                                pos += 2;
                                (n, n)
                            }
                            _ => (256 - op, 256 - op),
                        };
                        left = left.checked_sub(count).filter(|_| count > 0)?;
                        pos += data;
                    }
                }
                pos
            }
            2 => {
                let length = (pixels * bpp * 2 + 64).min(self.p.limit.checked_sub(at)?);
                let mut data = Vec::new();
                for i in 0..length {
                    data.push(self.p.byte(at + i)?);
                }
                let mut out = Vec::with_capacity((pixels * bpp) as usize + 1);
                let mut inflate = flate2::Decompress::new(true);
                inflate
                    .decompress_vec(&data, &mut out, flate2::FlushDecompress::Finish)
                    .ok()?;
                at + inflate.total_in()
            }
            _ => return None,
        };
        Some(self.end.max(end))
    }
}
