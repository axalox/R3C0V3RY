//! Fichiers supprimés d'un volume FAT12, FAT16 ou FAT32, d'après les répertoires.

use std::collections::{HashSet, VecDeque};
use std::io::{self, Read, Seek};

use crate::carve::matches_extension;
use crate::format::dos_to_filetime;
use crate::le::{u8_at, u16_at, u32_at};
use crate::volume::{
    CHUNK, Content, Disk, Entry, Extent, FreeMap, Listing, Tick, cancelled, invalid, push_extent,
};

const SLOT: usize = 32;
const DELETED: u8 = 0xE5;
const ATTR_LONG_NAME: u8 = 0x0F;
const ATTR_LABEL: u8 = 0x08;
const ATTR_DIRECTORY: u8 = 0x10;
const FAT_MASK: u32 = 0x0FFF_FFFF;
const END_OF_CHAIN: u32 = 0x0FFF_FFF8;
/// Un répertoire FAT ne dépasse pas 65 536 entrées.
const MAX_DIR_BYTES: u64 = 2 << 20;
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, Copy)]
pub struct Boot {
    pub sector_size: u64,
    cluster_size: u64,
    fat_offset: u64,
    data_offset: u64,
    clusters: u64,
    /// Premier cluster de la racine (FAT32) ; 0 pour la racine fixe.
    root: u32,
    /// Largeur d'une entrée de table : 12, 16 ou 32 bits.
    bits: u32,
    /// Racine fixe de FAT12/16 : position et taille en octets.
    fixed_root: (u64, u64),
}

impl Boot {
    pub fn end(&self) -> u64 {
        self.data_offset + self.clusters * self.cluster_size
    }
}

/// FAT12 ou FAT16 : racine de taille fixe, type déduit du nombre de clusters.
fn parse_small_boot(b: &[u8]) -> Option<Boot> {
    let sector_size = u64::from(u16_at(b, 11)?);
    let per_cluster = u64::from(u8_at(b, 13)?);
    let reserved = u64::from(u16_at(b, 14)?);
    let fats = u64::from(u8_at(b, 16)?);
    let root_entries = u64::from(u16_at(b, 17)?);
    let fat_sectors = u64::from(u16_at(b, 22)?);
    let total = match u16_at(b, 19)? {
        0 => u64::from(u32_at(b, 32)?),
        small => u64::from(small),
    };
    let valid = u16_at(b, 510)? == 0xAA55
        && u8_at(b, 21)? >= 0xF0
        && sector_size.is_power_of_two()
        && (512..=4096).contains(&sector_size)
        && per_cluster.is_power_of_two()
        && reserved != 0
        && (1..=2).contains(&fats)
        && root_entries != 0
        && fat_sectors != 0;
    if !valid {
        return None;
    }
    let root_offset = (reserved + fats * fat_sectors) * sector_size;
    let root_bytes = (root_entries * SLOT as u64).next_multiple_of(sector_size);
    let data_sectors = (root_offset + root_bytes) / sector_size;
    let clusters = total.checked_sub(data_sectors)? / per_cluster;
    let bits = if clusters < 4085 { 12 } else { 16 };
    let fits = (clusters + 2) * u64::from(bits) <= fat_sectors * sector_size * 8;
    if clusters == 0 || clusters >= 65525 || !fits {
        return None;
    }
    Some(Boot {
        sector_size,
        cluster_size: sector_size * per_cluster,
        fat_offset: reserved * sector_size,
        data_offset: data_sectors * sector_size,
        clusters,
        root: 0,
        bits,
        fixed_root: (root_offset, root_bytes),
    })
}

pub fn parse_boot(b: &[u8]) -> Option<Boot> {
    if u16_at(b, 17)? != 0 {
        return parse_small_boot(b);
    }
    let fat32 = u16_at(b, 510)? == 0xAA55 && u16_at(b, 17)? == 0 && u16_at(b, 22)? == 0;
    let sector_size = u64::from(u16_at(b, 11)?);
    let per_cluster = u64::from(u8_at(b, 13)?);
    let valid = sector_size.is_power_of_two()
        && (512..=4096).contains(&sector_size)
        && per_cluster.is_power_of_two();
    if !fat32 || !valid {
        return None;
    }
    let reserved = u64::from(u16_at(b, 14)?);
    let fats = u64::from(u8_at(b, 16)?);
    let fat_sectors = u64::from(u32_at(b, 36)?);
    let data_sectors = reserved + fats * fat_sectors;
    let clusters = u64::from(u32_at(b, 32)?).checked_sub(data_sectors)? / per_cluster;
    // La table doit pouvoir décrire tous les clusters.
    let fits = (clusters + 2) * 4 <= fat_sectors * sector_size;
    if reserved == 0 || fats == 0 || clusters == 0 || clusters > 0x0FFF_FFF5 || !fits {
        return None;
    }
    // Sans mise en miroir, seule la copie désignée est à jour.
    let flags = u16_at(b, 40)?;
    let active = if flags & 0x80 != 0 {
        u64::from(flags & 0x0F)
    } else {
        0
    };
    Some(Boot {
        sector_size,
        cluster_size: sector_size * per_cluster,
        fat_offset: (reserved + active * fat_sectors) * sector_size,
        data_offset: data_sectors * sector_size,
        clusters,
        root: u32_at(b, 44)?,
        bits: 32,
        fixed_root: (0, 0),
    })
}

/// Lit `count` entrées de table FAT à partir de `offset` (commun avec exFAT).
pub fn read_table<R: Read + Seek>(
    disk: &mut Disk<R>,
    offset: u64,
    count: u64,
) -> io::Result<Vec<u32>> {
    let mut table = Vec::new();
    let mut chunk = vec![0; CHUNK];
    let mut left = count * 4;
    let mut at = offset;
    while left > 0 {
        let n = left.min(CHUNK as u64) as usize;
        disk.read_at(at, &mut chunk[..n])?;
        table.extend(
            chunk[..n]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c)),
        );
        at += n as u64;
        left -= n as u64;
    }
    Ok(table)
}

/// Table FAT12/16 convertie au format 32 bits, marques de fin comprises.
fn widen(raw: &[u8], bits: u32, count: u64) -> Vec<u32> {
    let mask: u32 = (1 << bits) - 1;
    (0..count as usize)
        .map(|i| {
            let value = if bits == 16 {
                u32::from(u16_at(raw, i * 2).unwrap_or(0))
            } else {
                let pair = u32::from(u16_at(raw, i * 3 / 2).unwrap_or(0));
                (pair >> (4 * (i & 1))) & mask
            };
            // Cluster défectueux et fin de chaîne.
            if value >= mask - 8 {
                value | (FAT_MASK & !mask)
            } else {
                value
            }
        })
        .collect()
}

fn load_table<R: Read + Seek>(disk: &mut Disk<R>, boot: &Boot) -> io::Result<Vec<u32>> {
    let count = boot.clusters + 2;
    if boot.bits == 32 {
        return read_table(disk, boot.fat_offset, count);
    }
    let mut raw = vec![0; (count * u64::from(boot.bits)).div_ceil(8) as usize];
    disk.read_at(boot.fat_offset, &mut raw)?;
    Ok(widen(&raw, boot.bits, count))
}

struct Fat {
    boot: Boot,
    table: Vec<u32>,
    map: FreeMap,
}

impl Fat {
    fn load<R: Read + Seek>(disk: &mut Disk<R>, boot: Boot) -> io::Result<Self> {
        let table = load_table(disk, &boot)?;
        let mut used = vec![0u8; boot.clusters.div_ceil(8) as usize];
        for (index, &next) in table.iter().skip(2).enumerate() {
            if next & FAT_MASK != 0 {
                used[index / 8] |= 1 << (index % 8);
            }
        }
        let map = FreeMap {
            base: boot.data_offset,
            cluster: boot.cluster_size,
            count: boot.clusters,
            used,
        };
        Ok(Self { boot, table, map })
    }

    fn is_cluster(&self, cluster: u32) -> bool {
        cluster >= 2 && u64::from(cluster) < self.boot.clusters + 2
    }

    fn offset(&self, cluster: u32) -> u64 {
        self.map.offset(u64::from(cluster) - 2)
    }

    fn read_cluster<R: Read + Seek>(
        &self,
        disk: &mut Disk<R>,
        cluster: u32,
    ) -> io::Result<Vec<u8>> {
        let mut data = vec![0; self.boot.cluster_size as usize];
        disk.read_at(self.offset(cluster), &mut data)?;
        Ok(data)
    }

    /// Répertoire existant : suit la chaîne, protégée contre les boucles.
    fn read_live_dir<R: Read + Seek>(&self, disk: &mut Disk<R>, first: u32) -> io::Result<Vec<u8>> {
        let (offset, length) = self.boot.fixed_root;
        if first == 0 && length > 0 {
            let mut root = vec![0; length as usize];
            disk.read_at(offset, &mut root)?;
            return Ok(root);
        }
        let mut data = Vec::new();
        let mut cluster = first;
        while self.is_cluster(cluster) && (data.len() as u64) < MAX_DIR_BYTES {
            data.extend(self.read_cluster(disk, cluster)?);
            cluster = self.table[cluster as usize] & FAT_MASK;
            if cluster >= END_OF_CHAIN {
                break;
            }
        }
        Ok(data)
    }

    /// Répertoire supprimé : sa chaîne est effacée, on suppose les clusters
    /// libres suivants tant que le répertoire n'est pas terminé.
    fn read_deleted_dir<R: Read + Seek>(
        &self,
        disk: &mut Disk<R>,
        first: u32,
    ) -> io::Result<Vec<u8>> {
        let mut data = Vec::new();
        let mut cluster = first;
        while self.is_cluster(cluster)
            && !self.map.is_used(u64::from(cluster) - 2)
            && (data.len() as u64) < MAX_DIR_BYTES
        {
            let part = self.read_cluster(disk, cluster)?;
            if !looks_like_directory(&part) {
                break;
            }
            let ended = part.as_chunks::<SLOT>().0.iter().any(|slot| slot[0] == 0);
            data.extend(part);
            if ended {
                break;
            }
            cluster += 1;
        }
        Ok(data)
    }

    /// Windows efface les 16 bits de poids fort à la suppression : propose les
    /// clusters libres compatibles avec les 16 bits restants.
    fn candidates(&self, stored: u32) -> impl Iterator<Item = u32> + '_ {
        let highs = if stored >> 16 == 0 {
            (self.boot.clusters + 1) >> 16
        } else {
            0
        };
        (0..=highs as u32)
            .map(move |high| stored | (high << 16))
            .filter(|&c| self.is_cluster(c) && !self.map.is_used(u64::from(c) - 2))
    }

    /// Comme `candidates`, en essayant d'abord la zone du dossier parent.
    fn candidates_near(&self, stored: u32, parent: u32) -> impl Iterator<Item = u32> + '_ {
        let near = stored | (parent & 0xFFFF_0000);
        self.candidates(stored)
            .filter(move |&c| c == near)
            .chain(self.candidates(stored).filter(move |&c| c != near))
    }

    fn is_ambiguous(&self, stored: u32) -> bool {
        stored >> 16 == 0 && self.boot.clusters + 1 > 0xFFFF
    }
}

fn looks_like_directory(data: &[u8]) -> bool {
    data.as_chunks::<SLOT>()
        .0
        .iter()
        .take_while(|slot| slot[0] != 0)
        .all(|slot| slot[11] & 0xC0 == 0 && (slot[11] == ATTR_LONG_NAME || slot[0] >= 0x05))
}

/// Entrée courte d'un répertoire, avec son nom long éventuel.
struct Slot {
    name: String,
    attributes: u8,
    cluster: u32,
    size: u64,
    modified: u64,
    deleted: bool,
}

fn long_name_part(slot: &[u8]) -> impl Iterator<Item = u16> + '_ {
    [1..11, 14..26, 28..32]
        .into_iter()
        .flat_map(|range| slot[range].as_chunks::<2>().0.iter())
        .map(|c| u16::from_le_bytes(*c))
}

/// La somme de contrôle du nom court permet de retrouver son premier octet,
/// remplacé par 0xE5 : une seule valeur convient.
fn first_byte(short: &[u8], checksum: u8) -> Option<u8> {
    (0..=u8::MAX).find(|&candidate| {
        let sum = short[1..11]
            .iter()
            .fold(candidate, |sum, &b| sum.rotate_right(1).wrapping_add(b));
        sum == checksum
    })
}

fn plausible_first(byte: u8) -> bool {
    byte > 0x20 && !b"\"*+,./:;<=>?[\\]|".contains(&byte) && !byte.is_ascii_lowercase()
}

/// Nom long rassemblé depuis les entrées qui précèdent l'entrée courte.
#[derive(Default)]
struct LongName {
    parts: Vec<Vec<u16>>,
    checksum: u8,
}

impl LongName {
    fn push(&mut self, slot: &[u8]) {
        if self.checksum != slot[13] || self.parts.len() >= 20 {
            self.parts.clear();
        }
        self.checksum = slot[13];
        self.parts.push(long_name_part(slot).collect());
    }

    /// Le nom long, s'il correspond bien à l'entrée courte `short`.
    fn take(&mut self, short: &[u8]) -> Option<String> {
        let parts = std::mem::take(&mut self.parts);
        if parts.is_empty() {
            return None;
        }
        let first = if short[0] == DELETED {
            first_byte(short, self.checksum).filter(|&b| plausible_first(b))?
        } else {
            short[0]
        };
        (first_byte(short, self.checksum) == Some(first)).then_some(())?;
        let units: Vec<u16> = parts
            .into_iter()
            .rev()
            .flatten()
            .take_while(|&u| u != 0 && u != 0xFFFF)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }
}

fn short_name(slot: &[u8]) -> String {
    let text = |bytes: &[u8], lower: bool| {
        let text: String = bytes.iter().map(|&b| char::from(b)).collect();
        let text = text.trim_end().to_string();
        if lower {
            text.to_ascii_lowercase()
        } else {
            text
        }
    };
    let mut base: [u8; 8] = [0; 8];
    base.copy_from_slice(&slot[..8]);
    if base[0] == DELETED {
        base[0] = b'_';
    }
    let stem = text(&base, slot[12] & 0x08 != 0);
    let extension = text(&slot[8..11], slot[12] & 0x10 != 0);
    if extension.is_empty() {
        stem
    } else {
        format!("{stem}.{extension}")
    }
}

fn parse_directory(data: &[u8]) -> Vec<Slot> {
    let mut slots = Vec::new();
    let mut long = LongName::default();
    for raw in data.as_chunks::<SLOT>().0 {
        if raw[0] == 0 {
            break;
        }
        let attributes = raw[11];
        if attributes == ATTR_LONG_NAME {
            long.push(raw);
            continue;
        }
        let name = long.take(raw).unwrap_or_else(|| short_name(raw));
        if attributes & ATTR_LABEL != 0 || name == "." || name == ".." {
            continue;
        }
        let word = |at| u32::from(u16_at(raw, at).unwrap_or(0));
        slots.push(Slot {
            name,
            attributes,
            cluster: word(20) << 16 | word(26),
            size: u64::from(u32_at(raw, 28).unwrap_or(0)),
            modified: dos_to_filetime(word(24) as u16, word(22) as u16),
            deleted: raw[0] == DELETED,
        });
    }
    slots
}

/// Répertoire à explorer.
struct Folder {
    cluster: u32,
    path: String,
    deleted: bool,
    depth: usize,
}

/// Retrouve le cluster d'un répertoire supprimé grâce à son entrée « . ».
fn locate_dir<R: Read + Seek>(disk: &mut Disk<R>, fat: &Fat, stored: u32) -> Option<u32> {
    fat.candidates(stored).find(|&candidate| {
        fat.read_cluster(disk, candidate).is_ok_and(|data| {
            let own = u32::from(u16_at(&data, 20).unwrap_or(0)) << 16
                | u32::from(u16_at(&data, 26).unwrap_or(0));
            data.starts_with(b".          ") && own == candidate
        })
    })
}

/// Cluster de départ d'un fichier supprimé, et s'il s'agit d'une supposition.
fn locate_file<R: Read + Seek>(
    disk: &mut Disk<R>,
    fat: &Fat,
    slot: &Slot,
    parent: u32,
) -> (u32, bool) {
    let contiguous_guess = slot.size > fat.boot.cluster_size;
    if !fat.is_ambiguous(slot.cluster) {
        return (slot.cluster, contiguous_guess);
    }
    let matching = fat
        .candidates_near(slot.cluster, parent)
        .find(|&candidate| {
            let mut head = [0; 16];
            disk.read_at(fat.offset(candidate), &mut head).is_ok()
                && matches_extension(&slot.name, &head)
        });
    let fallback = || fat.candidates_near(slot.cluster, parent).next();
    (matching.or_else(fallback).unwrap_or(slot.cluster), true)
}

fn entry_of<R: Read + Seek>(disk: &mut Disk<R>, fat: &Fat, slot: Slot, folder: &Folder) -> Entry {
    let (cluster, guessed) = locate_file(disk, fat, &slot, folder.cluster);
    let (health, content) = if fat.is_cluster(cluster) {
        let length = slot.size.next_multiple_of(fat.boot.cluster_size);
        let list = vec![Extent {
            offset: Some(fat.offset(cluster)),
            len: length,
        }];
        let health = fat.map.assess(&list, guessed);
        let content = Content::Extents {
            list,
            size: slot.size,
            initialized: slot.size,
        };
        (health, content)
    } else {
        let content = Content::Unavailable { size: slot.size };
        (crate::volume::Health::Unsupported, content)
    };
    Entry {
        name: slot.name,
        path: folder.path.clone(),
        modified: slot.modified,
        health,
        content,
    }
}

/// Fichier présent : sa chaîne est intacte, on la suit.
fn present_entry(fat: &Fat, slot: Slot, folder: &Folder) -> Entry {
    let needed = slot.size.div_ceil(fat.boot.cluster_size);
    let mut list = Vec::new();
    let mut cluster = slot.cluster;
    let mut count = 0;
    while count < needed && fat.is_cluster(cluster) {
        push_extent(&mut list, fat.offset(cluster), fat.boot.cluster_size);
        cluster = fat.table[cluster as usize] & FAT_MASK;
        count += 1;
    }
    let size = slot.size;
    let (health, content) = if count == needed {
        let health = fat.map.present(&list);
        let content = Content::Extents {
            list,
            size,
            initialized: size,
        };
        (health, content)
    } else {
        (
            crate::volume::Health::Unsupported,
            Content::Unavailable { size },
        )
    };
    Entry {
        name: slot.name,
        path: folder.path.clone(),
        modified: slot.modified,
        health,
        content,
    }
}

fn explore<R: Read + Seek>(
    disk: &mut Disk<R>,
    fat: &Fat,
    folder: &Folder,
    present: bool,
    queue: &mut VecDeque<Folder>,
    entries: &mut Vec<Entry>,
) -> io::Result<()> {
    let data = if folder.deleted {
        fat.read_deleted_dir(disk, folder.cluster)?
    } else {
        fat.read_live_dir(disk, folder.cluster)?
    };
    for mut slot in parse_directory(&data) {
        // En FAT12/16, les 16 bits de poids fort servent à autre chose.
        if fat.boot.bits != 32 {
            slot.cluster &= 0xFFFF;
        }
        let deleted = folder.deleted || slot.deleted;
        if slot.attributes & ATTR_DIRECTORY != 0 {
            let cluster = if deleted {
                locate_dir(disk, fat, slot.cluster)
            } else {
                Some(slot.cluster)
            };
            if let Some(cluster) = cluster.filter(|_| folder.depth < MAX_DEPTH) {
                queue.push_back(Folder {
                    cluster,
                    path: format!("{}\\{}", folder.path.trim_end_matches('\\'), slot.name),
                    deleted,
                    depth: folder.depth + 1,
                });
            }
        } else if slot.size > 0 {
            if deleted {
                entries.push(entry_of(disk, fat, slot, folder));
            } else if present {
                entries.push(present_entry(fat, slot, folder));
            }
        }
    }
    Ok(())
}

pub fn scan<R: Read + Seek>(
    disk: &mut Disk<R>,
    boot: &Boot,
    present: bool,
    progress: &mut Tick,
) -> io::Result<Listing> {
    let fat = Fat::load(disk, *boot)?;
    if boot.bits == 32 && !fat.is_cluster(boot.root) {
        return Err(invalid("répertoire racine FAT32 hors limites"));
    }
    let mut queue = VecDeque::from([Folder {
        cluster: boot.root,
        path: "\\".into(),
        deleted: false,
        depth: 0,
    }]);
    let mut visited = HashSet::new();
    let mut entries = Vec::new();
    let mut unreadable = 0u64;
    let mut done = 0;
    while let Some(folder) = queue.pop_front() {
        done += 1;
        if !visited.insert(folder.cluster) {
            continue;
        }
        if explore(disk, &fat, &folder, present, &mut queue, &mut entries).is_err() {
            unreadable += 1;
        }
        if !progress(done, done + queue.len() as u64) {
            return Err(cancelled());
        }
    }
    let mut warnings = Vec::new();
    if unreadable > 0 {
        warnings.push(format!("{unreadable} dossier(s) illisible(s)."));
    }
    Ok(Listing {
        entries,
        map: fat.map,
        warnings,
    })
}
