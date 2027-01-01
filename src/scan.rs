//! Ouverture d'un volume, analyse et restauration.

use std::collections::HashSet;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

use crate::detect::{self, Other};
use crate::entry_reader::EntryReader;
use crate::identity::Identity;
use crate::remnants::{REMNANT_PATH, Remnants};
use crate::volume::{Disk, Entry, FreeMap, Health, Listing, Tick, invalid, sanitize, write_entry};
use crate::{carve, exfat, ext, ext_scan, fat, ntfs, ntfs_scan};

enum FileSystem {
    Ntfs(ntfs::Boot),
    Fat(fat::Boot),
    ExFat(exfat::Boot),
    Ext(ext::Boot),
    /// Reconnu, mais analysé par signatures seulement.
    Signatures(&'static str),
}

/// Résultat d'une analyse.
pub struct Report {
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
    /// Reconnaît ce volume lors d'une restauration ultérieure.
    pub identity: Option<Identity>,
}

/// Le superbloc d'ext est à la position 1024.
fn read_ext<R: Read + Seek>(disk: &mut Disk<R>) -> io::Result<Option<ext::Boot>> {
    let mut superblock = [0; 1024];
    match disk.read_at(1024, &mut superblock) {
        Ok(()) => Ok(ext::parse_boot(&superblock)),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(e),
    }
}

/// Tout le volume est à fouiller : on ignore ce qui est occupé.
fn unmapped(name: &str, length: u64) -> Listing {
    const CLUSTER: u64 = 4096;
    let count = length / CLUSTER;
    Listing {
        entries: Vec::new(),
        map: FreeMap {
            base: 0,
            cluster: CLUSTER,
            count,
            used: vec![0; count.div_ceil(8) as usize],
        },
        warnings: vec![format!(
            "{name} : recherche par signatures seulement (ni noms ni dossiers, et les \
             fichiers encore présents apparaissent aussi)."
        )],
    }
}

pub struct Volume<R> {
    disk: Disk<R>,
    fs: FileSystem,
    /// Fin de la zone de données, en octets.
    end: u64,
    /// Lister aussi les fichiers non supprimés (partition retrouvée).
    present: bool,
    /// Une partition actuelle occupe une partie de la place.
    covered: bool,
}

impl<R: Read + Seek> Volume<R> {
    pub fn open(inner: R) -> io::Result<Self> {
        let mut disk = Disk::new(inner);
        let mut sector = [0; 512];
        disk.read_at(0, &mut sector)?;
        let (fs, sector_size, end) = if let Some(boot) = ntfs::parse_boot(&sector) {
            let end = boot.total_clusters.saturating_mul(boot.cluster_size);
            (FileSystem::Ntfs(boot), boot.sector_size, end)
        } else if let Some(boot) = exfat::parse_boot(&sector) {
            (FileSystem::ExFat(boot), boot.sector_size, boot.end())
        } else if let Some(boot) = fat::parse_boot(&sector) {
            (FileSystem::Fat(boot), boot.sector_size, boot.end())
        } else if let Some(boot) = read_ext(&mut disk)? {
            // 4096 convient aussi aux disques à secteurs de 4 Kio.
            (FileSystem::Ext(boot), 4096, boot.end())
        } else {
            match detect::detect(&mut disk)? {
                Some(Other::Carvable(name)) => {
                    let end = disk.length()?;
                    (FileSystem::Signatures(name), 4096, end)
                }
                Some(Other::Refused(name)) => {
                    return Err(invalid(&format!("{name} : analyse impossible")));
                }
                None => return Err(invalid("système de fichiers non reconnu")),
            }
        };
        disk.align = sector_size;
        Ok(Self {
            disk,
            fs,
            end,
            present: false,
            covered: false,
        })
    }

    /// Pour une partition retrouvée : tous les fichiers sont listés et restaurés
    /// dans leurs dossiers. `covered` : une partie a pu être réécrite.
    pub fn include_present(&mut self, covered: bool) {
        self.present = true;
        self.covered = covered;
    }

    fn list(&mut self, progress: &mut Tick) -> io::Result<Listing> {
        match &self.fs {
            FileSystem::Ntfs(boot) => ntfs_scan::scan(&mut self.disk, boot, self.present, progress),
            FileSystem::Fat(boot) => fat::scan(&mut self.disk, boot, self.present, progress),
            FileSystem::ExFat(boot) => exfat::scan(&mut self.disk, boot, self.present, progress),
            FileSystem::Ext(boot) => ext_scan::scan(&mut self.disk, boot, self.present, progress),
            FileSystem::Signatures(name) => Ok(unmapped(name, self.end)),
        }
    }

    /// Fichiers supprimés ; avec `deep`, cherche aussi par signatures dans
    /// l'espace libre. `progress(approfondie, faits, total)` renvoie `false`
    /// pour annuler ; l'annulation de la phase approfondie garde les résultats.
    pub fn scan(
        &mut self,
        deep: bool,
        progress: &mut dyn FnMut(bool, u64, u64) -> bool,
    ) -> io::Result<Report> {
        let listing = self.list(&mut |done, total| progress(false, done, total))?;
        let Listing {
            mut entries,
            map,
            mut warnings,
        } = listing;
        // Sans lecture des métadonnées, les signatures sont la seule méthode.
        if deep || matches!(self.fs, FileSystem::Signatures(_)) {
            let known = entries
                .iter()
                .filter_map(|e| Some((e.content.start()?, e.content.size())))
                .collect();
            let mut remnants = Remnants::default();
            let mut carved = carve::carve(
                &mut self.disk,
                &map,
                &known,
                &mut remnants,
                &mut |done, total| progress(true, done, total),
            );
            let (old, old_warnings) = remnants.into_entries(&mut self.disk, &map, self.end);
            // Un fichier retrouvé avec son nom n'est pas répété sans lui.
            let named: HashSet<u64> = old
                .iter()
                .filter(|e| e.health.is_restorable())
                .filter_map(|e| e.content.start())
                .collect();
            carved
                .entries
                .retain(|e| e.content.start().is_none_or(|at| !named.contains(&at)));
            warnings.extend(carved.warnings);
            warnings.extend(old_warnings);
            entries.extend(old);
            entries.extend(carved.entries);
        }
        if self.covered {
            for entry in entries.iter_mut().filter(|e| e.health == Health::Good) {
                entry.health = Health::Uncertain;
            }
            warnings.push(
                "Une partition actuelle recouvre une partie de celle-ci : vérifiez chaque fichier."
                    .to_string(),
            );
        }
        let identity = self.disk.identity().ok();
        Ok(Report {
            entries,
            warnings,
            identity,
        })
    }

    /// Lecture à accès direct d'`entry`, pour les aperçus.
    pub fn into_reader(self, entry: &Entry) -> io::Result<EntryReader<R>> {
        EntryReader::new(self.disk, entry, self.end)
    }

    /// Restaure `entry` dans `folder`, après le contrôle `is_safe` de la destination.
    pub fn restore(
        &mut self,
        entry: &Entry,
        folder: &Path,
        is_safe: &dyn Fn(&Path) -> io::Result<()>,
    ) -> io::Result<PathBuf> {
        is_safe(folder)?;
        let mut target = folder.to_path_buf();
        // Une partition entière à plat serait inutilisable.
        if self.present || entry.path.starts_with(REMNANT_PATH) {
            for part in entry.path.split('\\').filter(|p| !p.is_empty()) {
                target.push(sanitize(part));
                match std::fs::create_dir(&target) {
                    Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                    _ => {}
                }
                // Un dossier existant peut être un lien vers le disque analysé.
                is_safe(&target)?;
            }
        }
        write_entry(&mut self.disk, entry, &target, self.end)
    }
}
