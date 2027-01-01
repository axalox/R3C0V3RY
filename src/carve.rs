//! Récupération par signatures dans l'espace libre.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};

use crate::formats::{self, Kind, Probe};
use crate::remnants::Remnants;
use crate::volume::{CHUNK, Content, Disk, Entry, Extent, FreeMap, Health, Tick};

/// Dossier fictif des fichiers retrouvés sans métadonnées.
pub const CARVED_PATH: &str = "(signatures)";
const HEADER: usize = 16;

pub struct Carved {
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
}

/// Dit si le début d'un cluster correspond à l'extension du nom.
pub fn matches_extension(name: &str, head: &[u8]) -> bool {
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
    formats::detect(head).is_some_and(|kind| kind.accepts(&extension.to_ascii_lowercase()))
}

/// Nombre de clusters libres consécutifs à partir de `index`, au plus `limit`.
fn free_run(map: &FreeMap, index: u64, limit: u64) -> u64 {
    (index..map.count.min(index.saturating_add(limit)))
        .take_while(|&i| !map.is_used(i))
        .count() as u64
}

fn carved_entry(offset: u64, length: u64, extension: &str) -> Entry {
    Entry {
        name: format!("recupere_{offset:012x}.{extension}"),
        path: CARVED_PATH.into(),
        modified: 0,
        health: Health::Uncertain,
        content: Content::Extents {
            list: vec![Extent {
                offset: Some(offset),
                len: length,
            }],
            size: length,
            initialized: length,
        },
    }
}

struct Carver<'a, R> {
    disk: &'a mut Disk<R>,
    map: &'a FreeMap,
    known: &'a HashSet<(u64, u64)>,
    /// Taille du fichier connu à chaque début.
    starts: HashMap<u64, u64>,
    progress: &'a mut Tick<'a>,
    cancelled: bool,
    entries: Vec<Entry>,
    unreadable: u64,
    /// Premier cluster après le dernier fichier retrouvé.
    resume: u64,
    /// Anciens enregistrements NTFS vus pendant la lecture.
    remnants: &'a mut Remnants,
}

impl<R: Read + Seek> Carver<'_, R> {
    /// Mesure le fichier qui commence au cluster `index` et l'ajoute.
    fn measure(&mut self, index: u64, kind: Kind) {
        let offset = self.map.offset(index);
        let clusters = kind.max_size().div_ceil(self.map.cluster);
        let limit = free_run(self.map, index, clusters) * self.map.cluster;
        let (progress, count) = (&mut *self.progress, self.map.count);
        let mut alive = || progress(index, count);
        let region = (offset, limit, self.map.cluster);
        let mut probe = Probe::new(self.disk, region, &mut alive);
        let found = kind.length(&mut probe);
        self.unreadable += u64::from(probe.failed);
        // Une mesure interrompue donnerait une longueur fausse.
        if probe.cancelled {
            self.cancelled = true;
            return;
        }
        if let Some((length, extension)) = found {
            // Déjà listé avec le même contenu : ne pas le répéter.
            if !self.listed(offset, length, extension) {
                self.entries.push(carved_entry(offset, length, extension));
            }
            self.resume = index + length.div_ceil(self.map.cluster);
        }
    }

    /// Cherche des en-têtes au début de chaque cluster de la suite libre.
    fn scan_run(&mut self, first: u64, count: u64, buffer: &mut [u8]) {
        let cluster = self.map.cluster;
        let bytes = (count * cluster) as usize;
        let part = &mut buffer[..bytes];
        if self.disk.read_at(self.map.offset(first), part).is_err() {
            // Relit cluster par cluster pour ne perdre que les zones abîmées.
            for (i, piece) in part.chunks_mut(cluster as usize).enumerate() {
                let offset = self.map.offset(first + i as u64);
                if self.disk.read_at(offset, piece).is_err() {
                    piece.fill(0);
                    self.unreadable += 1;
                }
            }
        }
        self.remnants.look(&buffer[..bytes]);
        for i in 0..count {
            let at = (i * cluster) as usize;
            let index = first + i;
            if !self.cancelled
                && index >= self.resume
                && let Some(kind) = formats::detect(&buffer[at..at + HEADER])
            {
                self.measure(index, kind);
            }
        }
    }
}

impl<R: Read + Seek> Carver<'_, R> {
    /// Fichier déjà listé d'après les métadonnées.
    fn listed(&self, offset: u64, length: u64, extension: &str) -> bool {
        // Ces formats n'écrivent pas leur longueur : la mesure peut différer un peu.
        let loose = matches!(extension, "mp3" | "flac" | "xcf");
        self.known.contains(&(offset, length))
            || loose
                && self
                    .starts
                    .get(&offset)
                    .is_some_and(|size| size.abs_diff(length) <= 64 << 10)
    }
}

/// `known` : débuts et tailles des fichiers déjà retrouvés grâce aux métadonnées.
pub fn carve<R: Read + Seek>(
    disk: &mut Disk<R>,
    map: &FreeMap,
    known: &HashSet<(u64, u64)>,
    remnants: &mut Remnants,
    progress: &mut Tick,
) -> Carved {
    let per_chunk = (CHUNK as u64 / map.cluster).max(1);
    let mut buffer = vec![0; (per_chunk * map.cluster) as usize];
    let mut carver = Carver {
        disk,
        map,
        known,
        starts: known.iter().copied().collect(),
        progress,
        cancelled: false,
        entries: Vec::new(),
        unreadable: 0,
        resume: 0,
        remnants,
    };
    let mut warnings = Vec::new();
    let mut index = 0;
    while index < map.count {
        let run = free_run(map, index, per_chunk);
        if run > 0 {
            carver.scan_run(index, run, &mut buffer);
        }
        index += run.max(1);
        // Une mise à jour par Mio environ, occupé ou non.
        let due = run > 0 || index % per_chunk == 0 || index >= map.count;
        if carver.cancelled || (due && !(carver.progress)(index.min(map.count), map.count)) {
            warnings.push("Analyse approfondie interrompue : résultats partiels.".into());
            break;
        }
    }
    if carver.unreadable > 0 {
        warnings.push(format!("{} zone(s) illisible(s).", carver.unreadable));
    }
    Carved {
        entries: carver.entries,
        warnings,
    }
}
