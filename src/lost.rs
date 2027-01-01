//! Recherche des partitions effacées d'après leurs secteurs de démarrage.
//! Lecture seule : la table des partitions n'est jamais reconstruite.

use std::io::{self, Read, Seek};

use crate::le::{u16_at, u32_at, u64_at};
use crate::partitions::Redirect;
use crate::volume::{CHUNK, Disk, Tick};
use crate::{ext, fat};

const SECTOR: u64 = 512;
/// En dessous, trop petit pour être une partition.
const SMALLEST: u64 = 64 << 10;

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub start: u64,
    pub length: u64,
    pub system: &'static str,
    /// Le premier secteur est perdu : où lire sa copie de secours.
    pub copy: Option<Redirect>,
    /// Une partition actuelle occupe une partie de la place.
    pub covered: bool,
}

pub struct Search {
    pub found: Vec<Found>,
    pub warnings: Vec<String>,
}

fn present<R: Read + Seek>(disk: &mut Disk<R>, at: u64, expected: &[u8]) -> bool {
    let mut read = vec![0; expected.len()];
    disk.read_at(at, &mut read).is_ok() && read == expected
}

/// Essaie le secteur trouvé en `at` comme principal, puis comme copie placée
/// `back` octets après le début ; `valid` contrôle les structures annoncées.
fn place<R: Read + Seek>(
    disk: &mut Disk<R>,
    at: u64,
    back: Option<u64>,
    sector_size: u64,
    valid: impl Fn(&mut Disk<R>, u64) -> bool,
) -> Option<(u64, Option<Redirect>)> {
    if valid(disk, at) {
        return Some((at, None));
    }
    let back = back.filter(|&b| b > 0)?;
    let start = at.checked_sub(back)?;
    let copy = Redirect {
        from: back,
        len: sector_size,
    };
    valid(disk, start).then_some((start, Some(copy)))
}

fn sector_size_of(sector: &[u8]) -> Option<u64> {
    let size = u64::from(u16_at(sector, 11)?);
    (size.is_power_of_two() && (512..=4096).contains(&size)).then_some(size)
}

type Candidate = (u64, u64, &'static str, Option<Redirect>);

fn ntfs<R: Read + Seek>(disk: &mut Disk<R>, at: u64, sector: &[u8]) -> Option<Candidate> {
    let boot = crate::ntfs::parse_boot(sector)?;
    let total = u64_at(sector, 0x28)?.checked_mul(boot.sector_size)?;
    let mft = boot.mft_lcn.checked_mul(boot.cluster_size)?;
    // La copie de secours suit le dernier secteur du volume.
    let (start, copy) = place(disk, at, Some(total), boot.sector_size, |disk, start| {
        start
            .checked_add(mft)
            .is_some_and(|at| present(disk, at, b"FILE"))
    })?;
    Some((start, total.checked_add(boot.sector_size)?, "NTFS", copy))
}

fn exfat<R: Read + Seek>(disk: &mut Disk<R>, at: u64, sector: &[u8]) -> Option<Candidate> {
    let boot = crate::exfat::parse_boot(sector)?;
    let size = boot.sector_size;
    let length = u64_at(sector, 72)?.checked_mul(size)?;
    let table = u64::from(u32_at(sector, 80)?).checked_mul(size)?;
    let (start, copy) = place(disk, at, Some(12 * size), size, |disk, start| {
        start
            .checked_add(table)
            .is_some_and(|at| present(disk, at, &[0xF8, 0xFF, 0xFF, 0xFF]))
    })?;
    Some((start, length, "exFAT", copy))
}

fn fat_volume<R: Read + Seek>(disk: &mut Disk<R>, at: u64, sector: &[u8]) -> Option<Candidate> {
    fat::parse_boot(sector)?;
    let size = sector_size_of(sector)?;
    let reserved = u64::from(u16_at(sector, 14)?);
    let total = match u16_at(sector, 19)? {
        0 => u64::from(u32_at(sector, 32)?),
        small => u64::from(small),
    };
    let media = *sector.get(21)?;
    // Seul FAT32 (table sans taille sur 16 bits) garde une copie de secours.
    let backup = u64::from(u16_at(sector, 50)?);
    let back = (u16_at(sector, 22)? == 0 && backup < reserved).then_some(backup * size);
    let (start, copy) = place(disk, at, back, size, |disk, start| {
        start
            .checked_add(reserved * size)
            .is_some_and(|at| present(disk, at, &[media, 0xFF]))
    })?;
    Some((start, total.checked_mul(size)?, "FAT", copy))
}

/// Superbloc principal d'ext, lu en `at` ; le volume commence 1024 octets avant.
fn ext_volume<R: Read + Seek>(disk: &mut Disk<R>, at: u64, sector: &[u8]) -> Option<Candidate> {
    let start = at.checked_sub(1024)?;
    let boot = ext::parse_boot(sector)?;
    let descriptors = (boot.first_block + 1).checked_mul(boot.block)?;
    let mut group = [0; 12];
    disk.read_at(start.checked_add(descriptors)?, &mut group)
        .ok()?;
    let table = u64::from(u32_at(&group, 8)?);
    (table > boot.first_block && table < boot.blocks).then_some((start, boot.end(), "ext", None))
}

fn identify<R: Read + Seek>(disk: &mut Disk<R>, at: u64, sector: &[u8]) -> Option<Candidate> {
    if sector.get(3..11)? == b"NTFS    " {
        return ntfs(disk, at, sector);
    }
    if sector.get(3..11)? == b"EXFAT   " {
        return exfat(disk, at, sector);
    }
    if matches!(sector.first(), Some(0xEB | 0xE9)) && u16_at(sector, 510)? == 0xAA55 {
        return fat_volume(disk, at, sector);
    }
    // Numéro de groupe 0 : les autres superblocs sont des copies.
    if u16_at(sector, 56)? == 0xEF53 && u16_at(sector, 90)? == 0 {
        return ext_volume(disk, at, sector);
    }
    None
}

/// Plages à fouiller : tout le disque, ou seulement hors des partitions.
fn regions(size: u64, current: &[(u64, u64)], everywhere: bool) -> Vec<(u64, u64)> {
    if everywhere {
        return vec![(0, size)];
    }
    let mut taken = current.to_vec();
    taken.sort_unstable();
    let mut free = Vec::new();
    let mut at = 0;
    for (start, length) in taken {
        if start > at {
            free.push((at, start.min(size)));
        }
        at = at.max(start.saturating_add(length));
    }
    if at < size {
        free.push((at, size));
    }
    free
}

/// Lit un morceau ; les secteurs illisibles restent à zéro et sont comptés.
fn read_chunk<R: Read + Seek>(disk: &mut Disk<R>, at: u64, out: &mut [u8]) -> u64 {
    if disk.read_at(at, out).is_ok() {
        return 0;
    }
    let mut bad = 0;
    for (index, piece) in out.chunks_mut(4096).enumerate() {
        if disk.read_at(at + index as u64 * 4096, piece).is_err() {
            piece.fill(0);
            bad += 1;
        }
    }
    bad
}

/// Partitions qui ne figurent plus dans la table. `current` : (début, taille)
/// des partitions actuelles. L'annulation garde les résultats.
pub fn find<R: Read + Seek>(
    inner: R,
    size: u64,
    current: &[(u64, u64)],
    everywhere: bool,
    progress: &mut Tick,
) -> io::Result<Search> {
    let mut disk = Disk::new(inner);
    let regions = regions(size, current, everywhere);
    let total: u64 = regions.iter().map(|(from, to)| to - from).sum();
    let mut found: Vec<Found> = Vec::new();
    let mut warnings = Vec::new();
    let mut buffer = vec![0; CHUNK];
    let (mut done, mut bad) = (0, 0);
    'search: for (from, to) in regions {
        let mut at = from.next_multiple_of(SECTOR);
        while at + SECTOR <= to {
            let length = (to - at).min(CHUNK as u64) / SECTOR * SECTOR;
            let chunk = &mut buffer[..length as usize];
            bad += read_chunk(&mut disk, at, chunk);
            let mut next = at + length;
            for (index, sector) in chunk.as_chunks::<512>().0.iter().enumerate() {
                let position = at + index as u64 * SECTOR;
                if sector.get(3..11) == Some(b"-FVE-FS-") && warnings.len() < 4 {
                    warnings.push(format!(
                        "Volume BitLocker (chiffré, illisible) à {:.1} Go.",
                        position as f64 / f64::from(1 << 30)
                    ));
                }
                let Some((start, length, system, copy)) = identify(&mut disk, position, sector)
                else {
                    continue;
                };
                let length = length.min(size.saturating_sub(start));
                let known = current.iter().any(|&(s, _)| s == start)
                    || found.iter().any(|f| f.start == start);
                if known || length < SMALLEST {
                    continue;
                }
                let end = start + length;
                let covered = current
                    .iter()
                    .any(|&(s, l)| s < end && start < s.saturating_add(l));
                found.push(Found {
                    start,
                    length,
                    system,
                    copy,
                    covered,
                });
                // Son contenu (images de disques comprises) n'est pas à fouiller,
                // sauf en analyse complète : un ancien volume en masquerait un autre.
                if !everywhere && end > position {
                    next = end.next_multiple_of(SECTOR);
                    break;
                }
            }
            done += next.min(to).saturating_sub(at);
            at = next;
            if !progress(done, total) {
                break 'search;
            }
        }
    }
    if bad > 0 {
        warnings.push(format!("{bad} zone(s) illisible(s) sur le disque."));
    }
    Ok(Search { found, warnings })
}
