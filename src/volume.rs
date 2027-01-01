//! Socle commun aux systèmes de fichiers : lectures, états et restauration.
//! La source n'est jamais écrite.

use crate::identity::{self, Identity};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const CHUNK: usize = 1 << 20;

/// `progress(faits, total)` renvoie `false` pour annuler.
pub type Tick<'a> = dyn FnMut(u64, u64) -> bool + 'a;

pub fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "analyse annulée")
}

/// Lectures alignées sur le secteur, exigées par les volumes bruts.
pub struct Disk<R> {
    inner: R,
    pub align: u64,
}

impl<R: Read + Seek> Disk<R> {
    pub fn new(inner: R) -> Self {
        Self { inner, align: 4096 }
    }

    /// Taille de la source.
    pub fn identity(&mut self) -> io::Result<Identity>
    where
        R: Read + Seek,
    {
        identity::read(&mut self.inner)
    }

    pub fn length(&mut self) -> io::Result<u64> {
        self.inner.seek(SeekFrom::End(0))
    }

    pub fn read_at(&mut self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        let start = offset - offset % self.align;
        let end = offset
            .checked_add(out.len() as u64)
            .and_then(|e| e.checked_next_multiple_of(self.align))
            .ok_or_else(|| invalid("position hors limites"))?;
        self.inner.seek(SeekFrom::Start(start))?;
        if start == offset && end - start == out.len() as u64 {
            return self.inner.read_exact(out);
        }
        let mut buffer = vec![0; (end - start) as usize];
        self.inner.read_exact(&mut buffer)?;
        let skip = (offset - start) as usize;
        out.copy_from_slice(&buffer[skip..skip + out.len()]);
        Ok(())
    }
}

/// Zone de données d'un volume et occupation de ses clusters.
#[derive(Debug, Clone, Default)]
pub struct FreeMap {
    /// Position en octets du premier cluster.
    pub base: u64,
    pub cluster: u64,
    pub count: u64,
    /// Un bit par cluster, à partir du premier ; 1 = occupé.
    pub used: Vec<u8>,
}

impl FreeMap {
    /// Un cluster absent de la carte est considéré comme occupé.
    pub fn is_used(&self, index: u64) -> bool {
        index >= self.count
            || self
                .used
                .get((index / 8) as usize)
                .is_none_or(|byte| byte >> (index % 8) & 1 != 0)
    }

    pub fn offset(&self, index: u64) -> u64 {
        self.base.saturating_add(index.saturating_mul(self.cluster))
    }

    pub fn end(&self) -> u64 {
        self.offset(self.count)
    }

    /// Fichier encore présent : ses clusters sont occupés par lui-même.
    pub fn present(&self, extents: &[Extent]) -> Health {
        let inside = extents.iter().all(|e| {
            e.offset.is_none_or(|o| {
                o >= self.base && o.checked_add(e.len).is_some_and(|end| end <= self.end())
            })
        });
        if inside {
            Health::Good
        } else {
            Health::Unsupported
        }
    }

    /// Compare les clusters d'un fichier supprimé à ceux aujourd'hui alloués.
    /// `guessed` : leur emplacement est une supposition.
    pub fn assess(&self, extents: &[Extent], guessed: bool) -> Health {
        let (mut used, mut total) = (0u64, 0u64);
        for extent in extents {
            let Some(offset) = extent.offset else {
                continue;
            };
            let inside = offset >= self.base
                && offset
                    .checked_add(extent.len)
                    .is_some_and(|end| end <= self.end());
            if !inside || self.cluster == 0 {
                return Health::Unsupported;
            }
            let first = (offset - self.base) / self.cluster;
            for index in first..first + extent.len.div_ceil(self.cluster) {
                total += 1;
                used += u64::from(self.is_used(index));
            }
        }
        match used {
            0 if guessed => Health::Uncertain,
            0 => Health::Good,
            u if u == total => Health::Overwritten,
            _ => Health::Partial,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Health {
    Good,
    Partial,
    /// Emplacement supposé : à vérifier impérativement.
    Uncertain,
    Overwritten,
    Unsupported,
}

impl Health {
    pub fn label(self) -> &'static str {
        match self {
            Health::Good => "Bon",
            Health::Partial => "Partiel",
            Health::Uncertain => "Incertain",
            Health::Overwritten => "Écrasé",
            Health::Unsupported => "Non géré",
        }
    }

    pub fn is_restorable(self) -> bool {
        matches!(self, Health::Good | Health::Partial | Health::Uncertain)
    }
}

/// Plage d'octets du volume ; `offset` vaut `None` pour un trou.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Extent {
    pub offset: Option<u64>,
    pub len: u64,
}

/// Ajoute une plage, en la joignant à la précédente si elles se suivent.
pub fn push_extent(list: &mut Vec<Extent>, offset: u64, len: u64) {
    match list.last_mut() {
        Some(last) if last.offset.is_some_and(|o| o + last.len == offset) => last.len += len,
        _ => list.push(Extent {
            offset: Some(offset),
            len,
        }),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    /// Contenu déjà en mémoire (petit fichier stocké dans la MFT).
    Resident(Vec<u8>),
    Extents {
        list: Vec<Extent>,
        size: u64,
        /// Au-delà, le contenu vaut zéro.
        initialized: u64,
    },
    Unavailable {
        size: u64,
    },
}

impl Content {
    pub fn size(&self) -> u64 {
        match self {
            Content::Resident(bytes) => bytes.len() as u64,
            Content::Extents { size, .. } | Content::Unavailable { size } => *size,
        }
    }

    pub fn start(&self) -> Option<u64> {
        match self {
            Content::Extents { list, .. } => list.first().and_then(|e| e.offset),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub path: String,
    /// FILETIME Windows ; 0 si inconnu.
    pub modified: u64,
    pub health: Health,
    pub content: Content,
}

/// Résultat de la lecture des métadonnées d'un système de fichiers.
pub struct Listing {
    pub entries: Vec<Entry>,
    pub map: FreeMap,
    pub warnings: Vec<String>,
}

/// Envoie les plages au destinataire, morceau par morceau. `end` borne le volume.
pub fn read_extents<R: Read + Seek>(
    disk: &mut Disk<R>,
    list: &[Extent],
    (size, initialized): (u64, u64),
    end: u64,
    sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut done = 0;
    let mut buffer = vec![0; CHUNK];
    for extent in list {
        let outside = extent
            .offset
            .is_some_and(|o| o.checked_add(extent.len).is_none_or(|e| e > end));
        if outside {
            return Err(invalid("cluster hors du volume"));
        }
        let length = extent.len.min(size.saturating_sub(done));
        let mut inside = 0;
        while inside < length {
            let n = (length - inside).min(CHUNK as u64) as usize;
            let part = &mut buffer[..n];
            part.fill(0);
            let valid = initialized.saturating_sub(done).min(n as u64) as usize;
            if let Some(offset) = extent.offset
                && valid > 0
            {
                disk.read_at(offset + inside, &mut part[..valid])?;
            }
            sink(part)?;
            inside += n as u64;
            done += n as u64;
        }
    }
    if done < size {
        return Err(invalid("liste de clusters incomplète"));
    }
    Ok(())
}

/// Écrit le contenu d'une entrée dans un fichier neuf de `folder`.
/// L'appelant doit avoir vérifié que `folder` est hors du volume source.
pub fn write_entry<R: Read + Seek>(
    disk: &mut Disk<R>,
    entry: &Entry,
    folder: &Path,
    end: u64,
) -> io::Result<PathBuf> {
    if !entry.health.is_restorable() {
        return Err(invalid(entry.health.label()));
    }
    let (path, mut file) = create_unique(folder, &sanitize(&entry.name))?;
    let result = match &entry.content {
        Content::Resident(bytes) => file.write_all(bytes),
        Content::Extents {
            list,
            size,
            initialized,
        } => read_extents(disk, list, (*size, *initialized), end, &mut |part| {
            file.write_all(part)
        }),
        Content::Unavailable { .. } => Err(invalid("contenu indisponible")),
    };
    match result.and_then(|()| file.sync_all()) {
        Ok(()) => Ok(path),
        Err(error) => {
            drop(file);
            // Ne pas laisser un fichier tronqué passer pour une restauration.
            let _ = std::fs::remove_file(&path);
            Err(error)
        }
    }
}

/// Rend un nom lu sur le disque sûr pour Windows (et sans traversée de dossiers).
pub fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return "sans_nom".into();
    }
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    };
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        || numbered("COM")
        || numbered("LPT")
    {
        return format!("_{trimmed}");
    }
    trimmed.into()
}

/// Ne remplace jamais un fichier existant : ajoute « (1) », « (2) »…
pub fn create_unique(folder: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    for i in 0..10_000 {
        let candidate = if i == 0 {
            folder.join(name)
        } else {
            folder.join(format!("{stem} ({i}){ext}"))
        };
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(invalid("trop de fichiers portant le même nom"))
}
