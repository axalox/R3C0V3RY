//! Journal d'ext3/4 (jbd2) : anciennes copies des blocs de métadonnées. C'est là
//! que survivent les inodes dont la suppression a effacé la carte des blocs.

use std::collections::HashMap;
use std::io::{self, Read, Seek};

use crate::ext::Boot;
use crate::volume::{Disk, Extent, Tick, cancelled};

const MAGIC: u32 = 0xC03B_3998;
const DESCRIPTOR: u32 = 1;

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

struct Copy {
    sequence: u32,
    /// Position de la copie sur le disque.
    offset: u64,
    /// Les quatre premiers octets ont été remplacés dans le journal.
    escaped: bool,
}

#[derive(Default)]
pub struct Journal {
    copies: HashMap<u64, Vec<Copy>>,
    block: u64,
}

struct Format {
    checksum_v3: bool,
    checksums: bool,
    wide: bool,
}

/// Étiquettes d'un bloc descripteur : bloc d'origine et « échappé ».
fn tags(data: &[u8], format: &Format) -> Vec<(u64, bool)> {
    let tail = if format.checksums { 4 } else { 0 };
    let size = match (format.checksum_v3, format.wide) {
        (true, _) => 16,
        (false, true) => 12,
        (false, false) => 8,
    };
    let mut found = Vec::new();
    let mut at = 12;
    while at + size <= data.len().saturating_sub(tail) {
        let flags = if format.checksum_v3 {
            be32(data, at + 4).unwrap_or(0)
        } else {
            be32(data, at + 4).unwrap_or(0) & 0xFFFF
        };
        let high = if format.wide {
            be32(data, at + 8).unwrap_or(0)
        } else {
            0
        };
        let block = u64::from(high) << 32 | u64::from(be32(data, at).unwrap_or(0));
        found.push((block, flags & 1 != 0));
        at += size;
        // Sans « même UUID », 16 octets d'identifiant suivent.
        if flags & 2 == 0 {
            at += 16;
        }
        if flags & 8 != 0 {
            break;
        }
    }
    found
}

/// Positions disque des blocs du journal, dans l'ordre.
fn positions(extents: &[Extent], block: u64) -> Vec<u64> {
    extents
        .iter()
        .filter_map(|e| Some((e.offset?, e.len)))
        .flat_map(|(offset, length)| (0..length / block).map(move |i| offset + i * block))
        .take(1 << 20)
        .collect()
}

impl Journal {
    /// Parcourt tout le journal, transactions déjà appliquées comprises.
    pub fn load<R: Read + Seek>(
        disk: &mut Disk<R>,
        boot: &Boot,
        extents: &[Extent],
        progress: &mut Tick,
    ) -> io::Result<Journal> {
        let blocks = positions(extents, boot.block);
        let mut data = vec![0; boot.block as usize];
        let mut journal = Journal {
            copies: HashMap::new(),
            block: boot.block,
        };
        let Some(&first) = blocks.first() else {
            return Ok(journal);
        };
        disk.read_at(first, &mut data)?;
        if be32(&data, 0) != Some(MAGIC) {
            return Ok(journal);
        }
        let features = be32(&data, 40).unwrap_or(0);
        let format = Format {
            checksum_v3: features & 0x10 != 0,
            checksums: features & 0x18 != 0,
            wide: features & 0x2 != 0,
        };
        for (index, &position) in blocks.iter().enumerate().skip(1) {
            if index % 256 == 0 && !progress(index as u64, blocks.len() as u64) {
                return Err(cancelled());
            }
            disk.read_at(position, &mut data)?;
            if be32(&data, 0) != Some(MAGIC) || be32(&data, 4) != Some(DESCRIPTOR) {
                continue;
            }
            let sequence = be32(&data, 8).unwrap_or(0);
            for (i, (target, escaped)) in tags(&data, &format).into_iter().enumerate() {
                // Le journal est circulaire ; son bloc 0 est le superbloc.
                let mut at = index + 1 + i;
                if at >= blocks.len() {
                    at = at - blocks.len() + 1;
                }
                if let Some(&offset) = blocks.get(at) {
                    journal.copies.entry(target).or_default().push(Copy {
                        sequence,
                        offset,
                        escaped,
                    });
                }
            }
        }
        for copies in journal.copies.values_mut() {
            copies.sort_by_key(|c| std::cmp::Reverse(c.sequence));
        }
        Ok(journal)
    }

    /// Anciennes versions du bloc `target`, de la plus récente à la plus ancienne.
    pub fn versions<R: Read + Seek>(&self, disk: &mut Disk<R>, target: u64) -> Vec<Vec<u8>> {
        let copies = self.copies.get(&target).map_or(&[][..], Vec::as_slice);
        copies
            .iter()
            .take(64)
            .filter_map(|copy| {
                let mut data = vec![0; self.block as usize];
                disk.read_at(copy.offset, &mut data).ok()?;
                if copy.escaped {
                    data[..4].copy_from_slice(&MAGIC.to_be_bytes());
                }
                Some(data)
            })
            .collect()
    }
}
