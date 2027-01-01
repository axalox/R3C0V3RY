//! Fichiers supprimés d'un volume NTFS, d'après la MFT.

use std::collections::HashMap;
use std::io::{self, Read, Seek};

use crate::ntfs::{self, Boot, Data, FileName, Record, Run};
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
    present: bool,
    progress: &mut Tick,
) -> io::Result<Listing> {
    let (runs, total) = mft_layout(disk, boot)?;
    let found = read_mft(disk, boot, (&runs, total), present, progress)?;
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
    present: bool,
    progress: &mut Tick,
) -> io::Result<Found> {
    let mut found = Found {
        present,
        ..Found::default()
    };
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
pub(crate) type Directories = HashMap<u64, (u16, bool, Option<(String, u64)>)>;

/// Contenu apporté par les enregistrements d'extension d'un fichier.
#[derive(Default)]
pub(crate) struct Extra {
    name: Option<FileName>,
    data: Option<Data>,
    fragments: Vec<(u64, Vec<Run>)>,
}

/// Extensions rangées par (numéro, séquence attendue) de l'enregistrement de base.
#[derive(Default)]
pub(crate) struct Extensions(HashMap<(u64, u16), Extra>);

impl Extensions {
    pub(crate) fn add(&mut self, record: Record) {
        let extra = self
            .0
            .entry(ntfs::split_reference(record.base))
            .or_default();
        extra.name = extra.name.take().or(record.name);
        extra.data = extra.data.take().or(record.data);
        extra.fragments.extend(record.fragments);
    }

    /// Complète l'enregistrement de base `number` et rend ses morceaux dans l'ordre.
    pub(crate) fn join(&mut self, number: u64, record: &mut Record) {
        // La suppression incrémente la séquence de l'enregistrement.
        let sequence = if record.in_use {
            record.sequence
        } else {
            record.sequence.wrapping_sub(1)
        };
        if let Some(extra) = self.0.remove(&(number, sequence)) {
            record.name = record.name.take().or(extra.name);
            record.data = record.data.take().or(extra.data);
            record.fragments.extend(extra.fragments);
        }
        let Some(Data::NonResident { runs, .. }) = &mut record.data else {
            return;
        };
        record.fragments.sort_by_key(|f| f.0);
        let mut next = runs.iter().fold(0u64, |n, r| n.saturating_add(r.len));
        for (first, more) in record.fragments.drain(..) {
            // Un morceau manque : le fichier restera incomplet, donc « Non géré ».
            if first != next {
                break;
            }
            next = more.iter().fold(next, |n, r| n.saturating_add(r.len));
            runs.extend(more);
        }
    }
}

/// Ce qu'on retient des enregistrements MFT au fil de la lecture.
#[derive(Default)]
struct Found {
    read: u64,
    bitmap: Option<Data>,
    directories: Directories,
    /// Fichiers à proposer, avec leur numéro d'enregistrement.
    files: Vec<(u64, Record)>,
    present: bool,
    extensions: Extensions,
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
        if record.base != 0 {
            if self.present || !record.in_use {
                self.extensions.add(record);
            }
            return;
        }
        if record.is_dir {
            if let Some(n) = record.name {
                self.directories.insert(
                    number,
                    (record.sequence, record.in_use, Some((n.name, n.parent))),
                );
            }
        } else if (self.present || !record.in_use)
            && number >= FIRST_USER_RECORD
            && (record.name.is_some() || record.has_attribute_list)
        {
            self.files.push((number, record));
        }
    }

    fn into_entries(self, map: &FreeMap) -> Vec<Entry> {
        let Found {
            directories,
            files,
            mut extensions,
            ..
        } = self;
        files
            .into_iter()
            .filter_map(|(number, mut record)| {
                extensions.join(number, &mut record);
                let in_use = record.in_use;
                // Un fichier réparti dont le nom a été effacé reste restaurable.
                let nameless = !in_use && record.has_attribute_list && record.data.is_some();
                let name = record.name.or_else(|| {
                    nameless.then(|| FileName {
                        parent: 0,
                        name: format!("sans_nom_{number}"),
                        modified: 0,
                    })
                })?;
                let path = folder_of(name.parent, &directories);
                // Métafichiers rangés dans `$Extend`.
                if in_use && path.starts_with("\\$Extend") {
                    return None;
                }
                let content = content_of(record.data, map.cluster);
                Some(Entry {
                    path,
                    name: name.name,
                    modified: name.modified,
                    health: assess(&content, map, in_use),
                    content,
                })
            })
            .collect()
    }
}

pub(crate) fn content_of(data: Option<Data>, cluster: u64) -> Content {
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
        None => Content::Unavailable { size: 0 },
    }
}

pub(crate) fn assess(content: &Content, map: &FreeMap, present: bool) -> Health {
    match content {
        Content::Resident(_) => Health::Good,
        Content::Extents { list, size, .. } => {
            let covered = list.iter().fold(0u64, |sum, e| sum.saturating_add(e.len));
            // Que des trous (fichier resté en ligne) : rien à restaurer que des zéros.
            let empty = *size > 0 && list.iter().all(|e| e.offset.is_none());
            if covered < *size || empty {
                return Health::Unsupported;
            }
            if present {
                map.present(list)
            } else {
                map.assess(list, false)
            }
        }
        Content::Unavailable { .. } => Health::Unsupported,
    }
}

/// Reconstruit le dossier d'origine ; « ? » si le parent a été réutilisé.
pub(crate) fn folder_of(mut parent: u64, directories: &Directories) -> String {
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
