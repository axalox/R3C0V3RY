//! Fichiers supprimés d'un volume exFAT, d'après les répertoires.

use std::collections::{HashSet, VecDeque};
use std::io::{self, Read, Seek};

use crate::fat::read_table;
use crate::format::dos_to_filetime;
use crate::le::{u8_at, u16_at, u32_at, u64_at};
use crate::volume::{
    Content, Disk, Entry, Extent, FreeMap, Health, Listing, Tick, cancelled, invalid, read_extents,
};

const SLOT: usize = 32;
const IN_USE: u8 = 0x80;
const TYPE_BITMAP: u8 = 0x81;
/// Types sans le bit « utilisé ».
const TYPE_FILE: u8 = 0x05;
const TYPE_STREAM: u8 = 0x40;
const TYPE_NAME: u8 = 0x41;
const NO_FAT_CHAIN: u8 = 0x02;
const ATTR_DIRECTORY: u16 = 0x10;
const END_OF_CHAIN: u32 = 0xFFFF_FFFF;
const MAX_DIR_BYTES: u64 = 256 << 20;
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, Copy)]
pub struct Boot {
    pub sector_size: u64,
    cluster_size: u64,
    fat_offset: u64,
    data_offset: u64,
    clusters: u64,
    root: u32,
}

impl Boot {
    pub fn end(&self) -> u64 {
        self.data_offset + self.clusters * self.cluster_size
    }
}

pub fn parse_boot(b: &[u8]) -> Option<Boot> {
    if b.get(3..11)? != b"EXFAT   " {
        return None;
    }
    let sector_shift = u32::from(u8_at(b, 108)?);
    let cluster_shift = u32::from(u8_at(b, 109)?);
    if !(9..=12).contains(&sector_shift) || sector_shift + cluster_shift > 25 {
        return None;
    }
    let sector_size = 1u64 << sector_shift;
    let fat_offset = u64::from(u32_at(b, 80)?) * sector_size;
    let fat_length = u64::from(u32_at(b, 84)?) * sector_size;
    let data_offset = u64::from(u32_at(b, 88)?) * sector_size;
    let clusters = u64::from(u32_at(b, 92)?);
    if clusters == 0 || clusters > 0xFFFF_FFF5 || (clusters + 2) * 4 > fat_length {
        return None;
    }
    Some(Boot {
        sector_size,
        cluster_size: sector_size << cluster_shift,
        fat_offset,
        data_offset,
        clusters,
        root: u32_at(b, 96)?,
    })
}

/// Emplacement d'un fichier ou d'un répertoire.
#[derive(Clone, Copy)]
struct Stream {
    first: u32,
    size: u64,
    initialized: u64,
    contiguous: bool,
}

struct ExFat {
    boot: Boot,
    table: Vec<u32>,
    map: FreeMap,
}

impl ExFat {
    fn offset(&self, cluster: u32) -> u64 {
        self.map.offset(u64::from(cluster) - 2)
    }

    fn is_cluster(&self, cluster: u32) -> bool {
        cluster >= 2 && u64::from(cluster) < self.boot.clusters + 2
    }

    /// Chaîne FAT complète depuis `first`, au plus `limit` clusters.
    /// Le booléen dit si elle se termine proprement.
    fn chain(&self, first: u32, limit: u64) -> (Vec<u32>, bool) {
        let mut clusters = Vec::new();
        let mut next = first;
        while self.is_cluster(next) && (clusters.len() as u64) < limit {
            clusters.push(next);
            next = self.table[next as usize];
        }
        (clusters, next == END_OF_CHAIN)
    }

    /// La chaîne complète d'un fichier présent n'est pas une supposition.
    fn has_chain(&self, stream: Stream) -> bool {
        let count = stream.size.div_ceil(self.boot.cluster_size);
        let (chain, ended) = self.chain(stream.first, count);
        !stream.contiguous && ended && chain.len() as u64 == count
    }

    /// Plages d'un flux, et si leur emplacement est une supposition.
    fn extents(&self, stream: Stream) -> Option<(Vec<Extent>, bool)> {
        let size = self.boot.cluster_size;
        let count = stream.size.div_ceil(size);
        let end = u64::from(stream.first).checked_add(count)?;
        if !self.is_cluster(stream.first) || count > self.boot.clusters {
            return None;
        }
        if !stream.contiguous {
            let (chain, ended) = self.chain(stream.first, count);
            if ended && chain.len() as u64 == count {
                let list = chain
                    .iter()
                    .map(|&c| Extent {
                        offset: Some(self.offset(c)),
                        len: size,
                    })
                    .collect();
                return Some((list, count > 1));
            }
        }
        // Contigu : certain si le drapeau le dit, supposé sinon.
        (end <= self.boot.clusters + 2).then(|| {
            let list = vec![Extent {
                offset: Some(self.offset(stream.first)),
                len: count * size,
            }];
            (list, !stream.contiguous && count > 1)
        })
    }

    fn read_dir<R: Read + Seek>(&self, disk: &mut Disk<R>, stream: Stream) -> io::Result<Vec<u8>> {
        // La racine n'annonce pas de taille : on suit sa chaîne.
        let list = if stream.size == 0 {
            let limit = MAX_DIR_BYTES / self.boot.cluster_size;
            let (chain, _) = self.chain(stream.first, limit);
            chain
                .iter()
                .map(|&c| Extent {
                    offset: Some(self.offset(c)),
                    len: self.boot.cluster_size,
                })
                .collect()
        } else if stream.size <= MAX_DIR_BYTES {
            self.extents(stream)
                .ok_or_else(|| invalid("répertoire hors limites"))?
                .0
        } else {
            return Err(invalid("répertoire trop grand"));
        };
        let size = list.iter().map(|e: &Extent| e.len).sum();
        let mut data = Vec::new();
        read_extents(disk, &list, (size, size), self.boot.end(), &mut |part| {
            data.extend_from_slice(part);
            Ok(())
        })?;
        Ok(data)
    }
}

/// Fichier ou dossier décrit par un jeu d'entrées.
struct Item {
    name: String,
    stream: Stream,
    modified: u64,
    is_dir: bool,
    deleted: bool,
}

/// Somme de contrôle d'un jeu d'entrées, calculée avec le bit « utilisé ».
pub fn set_checksum(set: &[u8]) -> u16 {
    set.iter()
        .enumerate()
        .filter(|&(i, _)| i != 2 && i != 3)
        .fold(0u16, |sum, (i, &byte)| {
            let byte = if i % SLOT == 0 { byte | IN_USE } else { byte };
            sum.rotate_right(1).wrapping_add(u16::from(byte))
        })
}

fn parse_set(set: &[u8]) -> Option<Item> {
    let stream = set.get(SLOT..2 * SLOT)?;
    if stream[0] & !IN_USE != TYPE_STREAM || set_checksum(set) != u16_at(set, 2)? {
        return None;
    }
    let length = usize::from(u8_at(stream, 3)?);
    let units: Vec<u16> = set[2 * SLOT..]
        .as_chunks::<SLOT>()
        .0
        .iter()
        .filter(|slot| slot[0] & !IN_USE == TYPE_NAME)
        .flat_map(|slot| slot[2..].as_chunks::<2>().0.iter())
        .take(length)
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let stamp = u32_at(set, 12)?;
    let size = u64_at(stream, 24)?;
    Some(Item {
        name: String::from_utf16_lossy(&units),
        stream: Stream {
            first: u32_at(stream, 20)?,
            size,
            initialized: u64_at(stream, 8)?.min(size),
            contiguous: stream[1] & NO_FAT_CHAIN != 0,
        },
        modified: dos_to_filetime((stamp >> 16) as u16, stamp as u16),
        is_dir: u16_at(set, 4)? & ATTR_DIRECTORY != 0,
        deleted: set[0] & IN_USE == 0,
    })
}

fn parse_directory(data: &[u8]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut at = 0;
    while let Some(slot) = data.get(at..at + SLOT) {
        if slot[0] == 0 {
            break;
        }
        let mut step = SLOT;
        if slot[0] & !IN_USE == TYPE_FILE {
            let length = (usize::from(slot[1]) + 1) * SLOT;
            if let Some(item) = data.get(at..at + length).and_then(parse_set) {
                items.push(item);
                step = length;
            }
        }
        at += step;
    }
    items
}

fn load<R: Read + Seek>(disk: &mut Disk<R>, boot: Boot) -> io::Result<ExFat> {
    let table = read_table(disk, boot.fat_offset, boot.clusters + 2)?;
    let map = FreeMap {
        base: boot.data_offset,
        cluster: boot.cluster_size,
        count: boot.clusters,
        used: Vec::new(),
    };
    let mut fs = ExFat { boot, table, map };
    let root = Stream {
        first: boot.root,
        size: 0,
        initialized: 0,
        contiguous: false,
    };
    let directory = fs.read_dir(disk, root)?;
    let entry = directory
        .as_chunks::<SLOT>()
        .0
        .iter()
        .find(|slot| slot[0] == TYPE_BITMAP && slot[1] & 1 == 0)
        .ok_or_else(|| invalid("table d'allocation exFAT introuvable"))?;
    let size = u64_at(entry, 24).unwrap_or(0);
    if size < boot.clusters.div_ceil(8) || size > boot.clusters / 8 + boot.cluster_size {
        return Err(invalid("table d'allocation exFAT incohérente"));
    }
    let first = u32_at(entry, 20).unwrap_or(0);
    let (chain, _) = fs.chain(first, size.div_ceil(boot.cluster_size));
    let contiguous = (chain.len() as u64) < size.div_ceil(boot.cluster_size);
    let bitmap = Stream {
        first,
        size,
        initialized: size,
        contiguous,
    };
    fs.map.used = fs.read_dir(disk, bitmap)?;
    Ok(fs)
}

fn entry_of(fs: &ExFat, item: Item, path: &str, live: bool) -> Entry {
    let size = item.stream.size;
    let (health, content) = match fs.extents(item.stream) {
        Some((list, guessed)) => (
            if live && (!guessed || fs.has_chain(item.stream)) {
                fs.map.present(&list)
            } else if live {
                Health::Uncertain
            } else {
                fs.map.assess(&list, guessed)
            },
            Content::Extents {
                list,
                size,
                initialized: item.stream.initialized,
            },
        ),
        None => (Health::Unsupported, Content::Unavailable { size }),
    };
    Entry {
        name: item.name,
        path: path.to_string(),
        modified: item.modified,
        health,
        content,
    }
}

/// Répertoire à explorer.
struct Folder {
    stream: Stream,
    path: String,
    deleted: bool,
    depth: usize,
}

fn explore<R: Read + Seek>(
    disk: &mut Disk<R>,
    fs: &ExFat,
    folder: &Folder,
    present: bool,
    queue: &mut VecDeque<Folder>,
    entries: &mut Vec<Entry>,
) -> io::Result<()> {
    for item in parse_directory(&fs.read_dir(disk, folder.stream)?) {
        let deleted = folder.deleted || item.deleted;
        if item.is_dir {
            // Un dossier supprimé dont le cluster est réoccupé n'est plus lisible.
            let reused = deleted
                && fs.is_cluster(item.stream.first)
                && fs.map.is_used(u64::from(item.stream.first) - 2);
            if folder.depth < MAX_DEPTH && item.stream.size > 0 && !reused {
                queue.push_back(Folder {
                    stream: item.stream,
                    path: format!("{}\\{}", folder.path.trim_end_matches('\\'), item.name),
                    deleted,
                    depth: folder.depth + 1,
                });
            }
        } else if (deleted || present) && item.stream.size > 0 {
            entries.push(entry_of(fs, item, &folder.path, !deleted));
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
    let fs = load(disk, *boot)?;
    let mut queue = VecDeque::from([Folder {
        stream: Stream {
            first: boot.root,
            size: 0,
            initialized: 0,
            contiguous: false,
        },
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
        if !visited.insert(folder.stream.first) {
            continue;
        }
        if explore(disk, &fs, &folder, present, &mut queue, &mut entries).is_err() {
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
        map: fs.map,
        warnings,
    })
}
