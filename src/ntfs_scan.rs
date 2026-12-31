//! Fichiers supprimés d'un volume NTFS, d'après la MFT.

use std::collections::HashMap;
use std::io::{self, Read, Seek};

use crate::ntfs::{self, Boot, Data, Record, Run};
use crate::volume::{
    CHUNK, Content, Disk, Entry, Extent, FreeMap, Health, Listing, Tick, cancelled, invalid,
    read_extents,
};

const BITMAP_RECORD: u64 = 6;
const ROOT_RECORD: u64 = 5;
/// Les enregistrements 0 à 23 sont réservés aux métafichiers NTFS.
const FIRST_USER_RECORD: u64 = 24;
const MAX_DEPTH: usize = 64;

pub fn scan<R: Read + Seek>(
    disk: &mut Disk<R>,
    boot: &Boot,
    progress: &mut Tick,
) -> io::Result<Listing> {
    let (runs, total) = mft_layout(disk, boot)?;
    let found = read_mft(disk, boot, (&runs, total), progress)?;
    let map = free_map(disk, boot, found.bitmap.clone())?;
    let mut warnings = Vec::new();
    if found.read < total {
        warnings.push(format!(
            "ANALYSE PARTIELLE : {} / {total} enregistrements (MFT fragmentée).",
            found.read
        ));
    }
    Ok(Listing {
        entries: found.into_entries(&map),
        map,
        warnings,
    })
}

/// Traduit des suites de clusters en plages d'octets.
fn extents(runs: &[Run], cluster: u64) -> Vec<Extent> {
    runs.iter()
        .map(|run| Extent {
            offset: run.lcn.map(|lcn| lcn.saturating_mul(cluster)),
            len: run.len.saturating_mul(cluster),
        })
        .collect()
}

/// Emplacement de la MFT et nombre d'enregistrements qu'elle annonce.
fn mft_layout<R: Read + Seek>(disk: &mut Disk<R>, boot: &Boot) -> io::Result<(Vec<Run>, u64)> {
    let offset = boot
        .mft_lcn
        .checked_mul(boot.cluster_size)
        .ok_or_else(|| invalid("MFT hors limites"))?;
    let mut raw = vec![0; boot.record_size];
    disk.read_at(offset, &mut raw)?;
    let Some(Data::NonResident { runs, size, .. }) = ntfs::parse_record(&raw).and_then(|r| r.data)
    else {
        return Err(invalid("MFT illisible"));
    };
    Ok((runs, size / boot.record_size as u64))
}

/// Lit les enregistrements décrits par `runs`. Une MFT très fragmentée peut en
/// décrire moins que `total` : `Found::read` permet alors de le signaler.
fn read_mft<R: Read + Seek>(
    disk: &mut Disk<R>,
    boot: &Boot,
    (runs, total): (&[Run], u64),
    progress: &mut Tick,
) -> io::Result<Found> {
    let mut found = Found::default();
    let mut pending = Vec::new();
    let mut chunk = vec![0; CHUNK];
    for extent in extents(runs, boot.cluster_size) {
        let Some(start) = extent.offset else { continue };
        let mut inside = 0;
        while inside < extent.len && found.read < total {
            let n = (extent.len - inside).min(CHUNK as u64) as usize;
            disk.read_at(start.saturating_add(inside), &mut chunk[..n])?;
            inside += n as u64;
            pending.extend_from_slice(&chunk[..n]);
            let whole = pending.len() / boot.record_size * boot.record_size;
            let left = (total - found.read) as usize;
            for raw in pending[..whole].chunks_exact(boot.record_size).take(left) {
                found.add(raw);
            }
            pending.drain(..whole);
            if !progress(found.read, total) {
                return Err(cancelled());
            }
        }
    }
    Ok(found)
}

/// Carte d'occupation des clusters, tirée de `$Bitmap`.
fn free_map<R: Read + Seek>(
    disk: &mut Disk<R>,
    boot: &Boot,
    data: Option<Data>,
) -> io::Result<FreeMap> {
    let mut map = FreeMap {
        base: 0,
        cluster: boot.cluster_size,
        count: boot.total_clusters,
        used: Vec::new(),
    };
    match data {
        Some(Data::Resident(bytes)) => map.used = bytes,
        Some(Data::NonResident {
            runs,
            size,
            initialized,
        }) => {
            if size > boot.total_clusters / 8 + boot.cluster_size {
                return Err(invalid("$Bitmap de taille incohérente"));
            }
            let list = extents(&runs, boot.cluster_size);
            let end = map.end();
            read_extents(disk, &list, (size, initialized), end, &mut |part| {
                map.used.extend_from_slice(part);
                Ok(())
            })?;
        }
        _ => return Err(invalid("$Bitmap illisible")),
    }
    Ok(map)
}

/// Nom et référence du parent d'un dossier, avec sa séquence et son état.
type Directories = HashMap<u64, (u16, bool, Option<(String, u64)>)>;

/// Ce qu'on retient des enregistrements MFT au fil de la lecture.
#[derive(Default)]
struct Found {
    read: u64,
    bitmap: Option<Data>,
    directories: Directories,
    deleted: Vec<Record>,
}

impl Found {
    fn add(&mut self, raw: &[u8]) {
        let number = self.read;
        self.read += 1;
        let Some(record) = ntfs::parse_record(raw) else {
            return;
        };
        if number == BITMAP_RECORD {
            self.bitmap = record.data.clone();
        }
        if record.base != 0 || record.name.is_none() {
            return;
        }
        if record.is_dir {
            let name = record.name.map(|n| (n.name, n.parent));
            self.directories
                .insert(number, (record.sequence, record.in_use, name));
        } else if !record.in_use && number >= FIRST_USER_RECORD {
            self.deleted.push(record);
        }
    }

    fn into_entries(self, map: &FreeMap) -> Vec<Entry> {
        let directories = self.directories;
        self.deleted
            .into_iter()
            .filter_map(|record| {
                let name = record.name?;
                let content = content_of(record.data, map.cluster);
                Some(Entry {
                    path: folder_of(name.parent, &directories),
                    name: name.name,
                    modified: name.modified,
                    health: assess(&content, map),
                    content,
                })
            })
            .collect()
    }
}

fn content_of(data: Option<Data>, cluster: u64) -> Content {
    match data {
        Some(Data::Resident(bytes)) => Content::Resident(bytes),
        Some(Data::NonResident {
            runs,
            size,
            initialized,
        }) => Content::Extents {
            list: extents(&runs, cluster),
            size,
            initialized,
        },
        Some(Data::Unsupported { size }) => Content::Unavailable { size },
        // Contenu décrit dans un enregistrement d'extension : non géré.
        None => Content::Unavailable { size: 0 },
    }
}

fn assess(content: &Content, map: &FreeMap) -> Health {
    match content {
        Content::Resident(_) => Health::Good,
        Content::Extents { list, size, .. } => {
            let covered = list.iter().fold(0u64, |sum, e| sum.saturating_add(e.len));
            if covered < *size {
                return Health::Unsupported;
            }
            map.assess(list, false)
        }
        Content::Unavailable { .. } => Health::Unsupported,
    }
}

/// Reconstruit le dossier d'origine ; « ? » si le parent a été réutilisé.
fn folder_of(mut parent: u64, directories: &Directories) -> String {
    let mut parts = Vec::new();
    for _ in 0..MAX_DEPTH {
        let (number, sequence) = ntfs::split_reference(parent);
        if number == ROOT_RECORD {
            parts.reverse();
            return format!("\\{}", parts.join("\\"));
        }
        // La suppression incrémente la séquence de l'enregistrement.
        let Some((current, in_use, Some((name, next)))) = directories.get(&number) else {
            break;
        };
        let expected = if *in_use {
            sequence
        } else {
            sequence.wrapping_add(1)
        };
        if *current != expected {
            break;
        }
        parts.push(name.clone());
        parent = *next;
    }
    parts.reverse();
    format!("?\\{}", parts.join("\\"))
}
