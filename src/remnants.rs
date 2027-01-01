//! Anciens enregistrements NTFS restés dans l'espace libre, après un formatage
//! par exemple : ils gardent les noms, les dossiers et les emplacements.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};

use crate::carve::matches_extension;
use crate::le::u32_at;
use crate::ntfs::{self, Data, Record};
use crate::ntfs_scan::{Extensions, content_of};
use crate::volume::{Content, Disk, Entry, Extent, FreeMap, Health};

/// Dossier fictif de ces fichiers.
pub const REMNANT_PATH: &str = "(avant formatage)";
const ROOT_RECORD: u64 = 5;
const FIRST_USER_RECORD: u32 = 24;
const MAX_DEPTH: usize = 64;
/// Une allocation refusée tuerait l'application : le nombre est borné.
const LIMIT: usize = if cfg!(target_pointer_width = "32") {
    200_000
} else {
    1_000_000
};
/// Fichiers examinés pour deviner l'ancienne taille de cluster.
const SAMPLE: usize = 200;

/// Dossiers désignés par (numéro, séquence) : plusieurs anciens volumes peuvent
/// se superposer. Valeur : nom et référence du parent.
type Folders = HashMap<(u64, u16), (String, u64)>;

#[derive(Default)]
pub struct Remnants {
    files: Vec<Record>,
    folders: Folders,
    extensions: Extensions,
    seen: HashSet<(u32, u16, String)>,
    count: usize,
    full: bool,
}

impl Remnants {
    /// Relève les enregistrements d'un morceau lu, alignés sur 512 octets.
    pub fn look(&mut self, chunk: &[u8]) {
        let mut at = 0;
        while let Some(head) = chunk.get(at..at + 512) {
            at += 512;
            if !head.starts_with(b"FILE") {
                continue;
            }
            let start = at - 512;
            let size = u32_at(head, 0x1C).unwrap_or(0) as usize;
            if size != 1024 && size != 4096 {
                continue;
            }
            if let Some(record) = chunk.get(start..start + size).and_then(ntfs::parse_record) {
                self.add(record);
            }
        }
    }

    fn add(&mut self, record: Record) {
        if self.count >= LIMIT {
            self.full = true;
            return;
        }
        if record.base != 0 {
            self.count += 1;
            self.extensions.add(record);
            return;
        }
        if record.number < FIRST_USER_RECORD {
            return;
        }
        if record.is_dir {
            // La référence des enfants porte la séquence d'avant la suppression.
            let sequence = if record.in_use {
                record.sequence
            } else {
                record.sequence.wrapping_sub(1)
            };
            if let Some(name) = record.name {
                self.count += 1;
                let key = (u64::from(record.number), sequence);
                self.folders.insert(key, (name.name, name.parent));
            }
            return;
        }
        let name = record.name.as_ref().map(|n| n.name.clone());
        if name.is_none() && !record.has_attribute_list {
            return;
        }
        let key = (record.number, record.sequence, name.unwrap_or_default());
        if self.seen.insert(key) {
            self.count += 1;
            self.files.push(record);
        }
    }

    /// Fichiers retrouvés. `cluster` : taille actuelle, essayée en premier.
    pub fn into_entries<R: Read + Seek>(
        self,
        disk: &mut Disk<R>,
        map: &FreeMap,
        end: u64,
    ) -> (Vec<Entry>, Vec<String>) {
        let Remnants {
            mut files,
            folders,
            mut extensions,
            full,
            ..
        } = self;
        for record in &mut files {
            extensions.join(u64::from(record.number), record);
        }
        let mut warnings = Vec::new();
        if full {
            warnings.push("Trop d'anciens enregistrements : liste incomplète.".into());
        }
        let cluster = cluster_size(disk, &files, map.cluster, end);
        if !files.is_empty() && cluster.is_none() {
            warnings.push(
                "Ancienne taille de cluster non confirmée : vérifiez les fichiers « avant \
                 formatage »."
                    .into(),
            );
        }
        let cluster = cluster.unwrap_or(map.cluster);
        let entries = files
            .into_iter()
            .filter_map(|record| {
                let name = record.name?;
                let content = content_of(record.data, cluster);
                if content.size() == 0 {
                    return None;
                }
                Some(Entry {
                    path: folder_of(name.parent, &folders),
                    name: name.name,
                    modified: name.modified,
                    health: health(&content, map, end),
                    content,
                })
            })
            .collect();
        (entries, warnings)
    }
}

/// La taille de cluster qui met le plus de débuts de fichiers reconnus à leur
/// place ; `None` si aucune n'en met.
fn cluster_size<R: Read + Seek>(
    disk: &mut Disk<R>,
    files: &[Record],
    current: u64,
    end: u64,
) -> Option<u64> {
    let starts: Vec<(&str, u64)> = files
        .iter()
        .filter_map(|record| {
            let name = record.name.as_ref()?;
            let Some(Data::NonResident { runs, .. }) = &record.data else {
                return None;
            };
            Some((name.name.as_str(), runs.first()?.lcn?))
        })
        .take(SAMPLE * 10)
        .collect();
    let mut best = (0, None);
    for size in std::iter::once(current).chain((9..=21).map(|shift| 1u64 << shift)) {
        let mut hits = 0;
        for &(name, lcn) in starts.iter().take(SAMPLE) {
            let mut head = [0; 16];
            let Some(at) = lcn.checked_mul(size).filter(|&at| at < end) else {
                continue;
            };
            if disk.read_at(at, &mut head).is_ok() && matches_extension(name, &head) {
                hits += 1;
            }
        }
        if hits > best.0 {
            best = (hits, Some(size));
        }
    }
    best.1
}

/// Jamais « Bon » : rien ne prouve que le contenu n'a pas été réécrit.
fn health(content: &Content, map: &FreeMap, end: u64) -> Health {
    let Content::Extents { list, size, .. } = content else {
        return match content {
            Content::Resident(_) => Health::Uncertain,
            _ => Health::Unsupported,
        };
    };
    let covered = list.iter().fold(0u64, |sum, e| sum.saturating_add(e.len));
    let outside = list.iter().any(|e: &Extent| {
        e.offset
            .is_some_and(|o| o.checked_add(e.len).is_none_or(|last| last > end))
    });
    if covered < *size || outside || list.iter().all(|e| e.offset.is_none()) {
        return Health::Unsupported;
    }
    let (mut used, mut total) = (0u64, 0u64);
    for extent in list {
        let Some(offset) = extent.offset else {
            continue;
        };
        let step = map.cluster.max(1);
        let mut at = offset;
        while at < offset + extent.len {
            total += 1;
            // Avant la zone de données : structures du nouveau système.
            used += u64::from(at < map.base || map.is_used((at - map.base) / step));
            at += step;
        }
    }
    match used {
        0 => Health::Uncertain,
        u if u == total => Health::Overwritten,
        _ => Health::Partial,
    }
}

fn folder_of(mut parent: u64, folders: &Folders) -> String {
    let mut parts = Vec::new();
    let mut known = false;
    for _ in 0..MAX_DEPTH {
        let key = ntfs::split_reference(parent);
        if key.0 == ROOT_RECORD {
            known = true;
            break;
        }
        let Some((name, next)) = folders.get(&key) else {
            break;
        };
        parts.push(name.clone());
        parent = *next;
    }
    if !known {
        parts.push("?".into());
    }
    parts.push(REMNANT_PATH.into());
    parts.reverse();
    parts.join("\\")
}
