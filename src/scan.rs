//! Ouverture d'un volume, analyse et restauration.

use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};

use crate::volume::{Disk, Entry, Listing, Tick, invalid, write_entry};
use crate::{carve, exfat, fat, ntfs, ntfs_scan};

enum FileSystem {
    Ntfs(ntfs::Boot),
    Fat32(fat::Boot),
    ExFat(exfat::Boot),
}

/// Résultat d'une analyse.
pub struct Report {
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
}

pub struct Volume<R> {
    disk: Disk<R>,
    fs: FileSystem,
    /// Fin de la zone de données, en octets.
    end: u64,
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
            (FileSystem::Fat32(boot), boot.sector_size, boot.end())
        } else {
            return Err(invalid("système de fichiers non géré (NTFS, FAT32, exFAT)"));
        };
        disk.align = sector_size;
        Ok(Self { disk, fs, end })
    }

    fn list(&mut self, progress: &mut Tick) -> io::Result<Listing> {
        match &self.fs {
            FileSystem::Ntfs(boot) => ntfs_scan::scan(&mut self.disk, boot, progress),
            FileSystem::Fat32(boot) => fat::scan(&mut self.disk, boot, progress),
            FileSystem::ExFat(boot) => exfat::scan(&mut self.disk, boot, progress),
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
        if deep {
            let known = entries
                .iter()
                .filter_map(|e| Some((e.content.start()?, e.content.size())))
                .collect();
            let carved = carve::carve(&mut self.disk, &map, &known, &mut |done, total| {
                progress(true, done, total)
            });
            warnings.extend(carved.warnings);
            entries.extend(carved.entries);
        }
        Ok(Report { entries, warnings })
    }

    /// Restaure `entry` dans `folder`, après le contrôle `is_safe` de la destination.
    pub fn restore(
        &mut self,
        entry: &Entry,
        folder: &Path,
        is_safe: &dyn Fn(&Path) -> io::Result<()>,
    ) -> io::Result<PathBuf> {
        is_safe(folder)?;
        write_entry(&mut self.disk, entry, folder, self.end)
    }
}
