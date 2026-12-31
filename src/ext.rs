//! Structures d'ext2/3/4 : superbloc, groupes, inodes et plages de blocs.

use std::io::{self, Read, Seek};

use crate::le::{u16_at, u32_at};
use crate::volume::{Disk, Extent, FreeMap, invalid};

pub const ROOT_INODE: u32 = 2;
const EXTENTS_FLAG: u32 = 0x8_0000;
const INLINE_DATA: u32 = 0x1000_0000;
const EXTENT_MAGIC: u16 = 0xF30A;
/// Au-delà, une carte de blocs indique un fichier incohérent.
const MAX_RUNS: usize = 100_000;

#[derive(Debug, Clone, Copy)]
pub struct Boot {
    pub block: u64,
    pub blocks: u64,
    pub first_block: u64,
    blocks_per_group: u64,
    pub inodes_per_group: u32,
    pub inodes: u32,
    pub inode_size: u64,
    desc_size: u64,
    wide: bool,
    pub journal: u32,
}

/// Lit le superbloc (1024 octets à la position 1024).
pub fn parse_boot(s: &[u8]) -> Option<Boot> {
    let log = u32_at(s, 24)?;
    if u16_at(s, 56)? != 0xEF53 || log > 6 {
        return None;
    }
    let incompatible = u32_at(s, 96)?;
    // Disposition « meta_bg » des descripteurs : non gérée.
    if incompatible & 0x10 != 0 {
        return None;
    }
    let wide = incompatible & 0x80 != 0;
    let block = 1024u64 << log;
    let high = if wide { u32_at(s, 336)? } else { 0 };
    let boot = Boot {
        block,
        blocks: u64::from(high) << 32 | u64::from(u32_at(s, 4)?),
        first_block: u64::from(u32_at(s, 20)?),
        blocks_per_group: u64::from(u32_at(s, 32)?),
        inodes_per_group: u32_at(s, 40)?,
        inodes: u32_at(s, 0)?,
        inode_size: if u32_at(s, 76)? == 0 {
            128
        } else {
            u64::from(u16_at(s, 88)?)
        },
        desc_size: if wide {
            u64::from(u16_at(s, 254)?).max(32)
        } else {
            32
        },
        wide,
        journal: if u32_at(s, 92)? & 4 != 0 {
            u32_at(s, 224)?
        } else {
            0
        },
    };
    let valid = boot.blocks_per_group.is_multiple_of(8)
        && boot.blocks_per_group > 0
        && boot.blocks_per_group <= block * 8
        && boot.inodes_per_group > 0
        && u64::from(boot.inodes_per_group) <= block * 8
        && boot.inode_size.is_power_of_two()
        && (128..=block).contains(&boot.inode_size)
        && boot.desc_size <= block
        && boot.first_block < boot.blocks
        && boot.blocks <= 1 << 40;
    valid.then_some(boot)
}

impl Boot {
    pub fn end(&self) -> u64 {
        self.blocks.saturating_mul(self.block)
    }

    fn groups(&self) -> u64 {
        (self.blocks - self.first_block).div_ceil(self.blocks_per_group)
    }

    pub fn read_block<R: Read + Seek>(
        &self,
        disk: &mut Disk<R>,
        number: u64,
    ) -> io::Result<Vec<u8>> {
        if number >= self.blocks {
            return Err(invalid("bloc hors du volume"));
        }
        let mut data = vec![0; self.block as usize];
        disk.read_at(number * self.block, &mut data)?;
        Ok(data)
    }
}

/// Carte d'occupation et début de la table d'inodes de chaque groupe.
pub struct Groups {
    pub map: FreeMap,
    pub tables: Vec<u64>,
    /// Groupes dont la table d'inodes n'a jamais été écrite.
    pub unused: Vec<bool>,
}

pub fn load_groups<R: Read + Seek>(disk: &mut Disk<R>, boot: &Boot) -> io::Result<Groups> {
    let groups = boot.groups();
    if groups > 1 << 22 {
        return Err(invalid("nombre de groupes incohérent"));
    }
    let count = boot.blocks - boot.first_block;
    let mut used = Vec::new();
    let mut tables = Vec::new();
    let mut unused = Vec::new();
    let descriptors = (boot.first_block + 1) * boot.block;
    let mut raw = vec![0; boot.desc_size as usize];
    for group in 0..groups {
        disk.read_at(descriptors + group * boot.desc_size, &mut raw)?;
        let field = |low: usize, high: usize| {
            let high = if boot.wide && boot.desc_size >= 64 {
                u32_at(&raw, high).unwrap_or(0)
            } else {
                0
            };
            u64::from(high) << 32 | u64::from(u32_at(&raw, low).unwrap_or(0))
        };
        tables.push(field(8, 40));
        unused.push(u16_at(&raw, 18).unwrap_or(0) & 1 != 0);
        let bytes = (boot.blocks_per_group / 8) as usize;
        // Carte jamais écrite : le groupe ne contient pas de données.
        if u16_at(&raw, 18).unwrap_or(0) & 2 != 0 {
            used.resize(used.len() + bytes, 0);
        } else {
            let bitmap = boot.read_block(disk, field(0, 32))?;
            used.extend_from_slice(&bitmap[..bytes]);
        }
    }
    let map = FreeMap {
        base: boot.first_block * boot.block,
        cluster: boot.block,
        count,
        used,
    };
    Ok(Groups {
        map,
        tables,
        unused,
    })
}

#[derive(Debug, Clone)]
pub struct Inode {
    pub mode: u16,
    pub links: u16,
    pub size: u64,
    pub deleted_at: u32,
    pub modified: u32,
    flags: u32,
    block: [u8; 60],
}

impl Inode {
    pub fn parse(raw: &[u8]) -> Option<Inode> {
        let mode = u16_at(raw, 0)?;
        // La moitié haute de la taille ne vaut que pour les fichiers ordinaires.
        let high = if mode & 0xF000 == 0x8000 {
            u32_at(raw, 108)?
        } else {
            0
        };
        Some(Inode {
            mode,
            links: u16_at(raw, 26)?,
            size: u64::from(high) << 32 | u64::from(u32_at(raw, 4)?),
            deleted_at: u32_at(raw, 20)?,
            modified: u32_at(raw, 16)?,
            flags: u32_at(raw, 32)?,
            block: raw.get(40..100)?.try_into().ok()?,
        })
    }

    pub fn is_file(&self) -> bool {
        self.mode & 0xF000 == 0x8000
    }

    pub fn is_directory(&self) -> bool {
        self.mode & 0xF000 == 0x4000
    }

    pub fn is_live(&self) -> bool {
        self.links > 0 && self.deleted_at == 0 && self.mode != 0
    }

    /// Blocs du contenu, dans l'ordre ; `None` s'ils sont introuvables (effacés
    /// à la suppression, données « inline » ou carte incohérente).
    pub fn extents<R: Read + Seek>(&self, disk: &mut Disk<R>, boot: &Boot) -> Option<Vec<Extent>> {
        if self.flags & INLINE_DATA != 0 || self.size > boot.end() {
            return None;
        }
        let needed = self.size.div_ceil(boot.block);
        let mut runs = Vec::new();
        if self.flags & EXTENTS_FLAG != 0 {
            let depth = u16_at(&self.block, 6)?;
            tree(disk, boot, &self.block, depth, &mut runs)?;
        } else {
            mapped(disk, boot, &self.block, needed, &mut runs)?;
        }
        assemble(boot, runs, needed)
    }
}

/// Suite de blocs : position logique, bloc physique (0 = trou), longueur.
struct Run {
    logical: u64,
    physical: u64,
    length: u64,
}

fn tree<R: Read + Seek>(
    disk: &mut Disk<R>,
    boot: &Boot,
    node: &[u8],
    expected: u16,
    runs: &mut Vec<Run>,
) -> Option<()> {
    let (magic, entries, depth) = (u16_at(node, 0)?, u16_at(node, 2)?, u16_at(node, 6)?);
    // Profondeur strictement décroissante : un bloc qui boucle est rejeté.
    if magic != EXTENT_MAGIC || depth != expected || depth > 5 {
        return None;
    }
    for i in 0..usize::from(entries) {
        let entry = node.get(12 + i * 12..24 + i * 12)?;
        let logical = u64::from(u32_at(entry, 0)?);
        if depth > 0 {
            let child = u64::from(u16_at(entry, 8)?) << 32 | u64::from(u32_at(entry, 4)?);
            let block = boot.read_block(disk, child).ok()?;
            tree(disk, boot, &block, depth - 1, runs)?;
        } else {
            let mut length = u64::from(u16_at(entry, 4)?);
            let mut physical = u64::from(u16_at(entry, 6)?) << 32 | u64::from(u32_at(entry, 8)?);
            // Plage réservée mais jamais écrite : se lit comme des zéros.
            if length > 32768 {
                length -= 32768;
                physical = 0;
            }
            runs.push(Run {
                logical,
                physical,
                length,
            });
        }
        if runs.len() > MAX_RUNS {
            return None;
        }
    }
    Some(())
}

/// Ancienne carte à blocs indirects (ext2/3).
fn mapped<R: Read + Seek>(
    disk: &mut Disk<R>,
    boot: &Boot,
    pointers: &[u8],
    needed: u64,
    runs: &mut Vec<Run>,
) -> Option<()> {
    let mut logical = 0;
    for i in 0..15 {
        let pointer = u64::from(u32_at(pointers, i * 4)?);
        let level = i.saturating_sub(11) as u32;
        walk(disk, boot, pointer, level, needed, &mut logical, runs)?;
    }
    Some(())
}

fn walk<R: Read + Seek>(
    disk: &mut Disk<R>,
    boot: &Boot,
    pointer: u64,
    level: u32,
    needed: u64,
    logical: &mut u64,
    runs: &mut Vec<Run>,
) -> Option<()> {
    if *logical >= needed {
        return Some(());
    }
    let span = (boot.block / 4).pow(level);
    if pointer == 0 {
        *logical = logical.saturating_add(span);
        return Some(());
    }
    if level == 0 {
        match runs.last_mut() {
            Some(r) if r.logical + r.length == *logical && r.physical + r.length == pointer => {
                r.length += 1;
            }
            _ => runs.push(Run {
                logical: *logical,
                physical: pointer,
                length: 1,
            }),
        }
        *logical += 1;
        return (runs.len() <= MAX_RUNS).then_some(());
    }
    let block = boot.read_block(disk, pointer).ok()?;
    for child in block.as_chunks::<4>().0 {
        let child = u64::from(u32::from_le_bytes(*child));
        walk(disk, boot, child, level - 1, needed, logical, runs)?;
    }
    Some(())
}

/// Plages contiguës couvrant le fichier, trous compris. Un fichier sans aucun
/// bloc alors qu'il a une taille a perdu sa carte.
fn assemble(boot: &Boot, mut runs: Vec<Run>, needed: u64) -> Option<Vec<Extent>> {
    runs.sort_by_key(|r| r.logical);
    if needed > 0 && runs.iter().all(|r| r.physical == 0) {
        return None;
    }
    let mut list = Vec::new();
    let mut at = 0;
    let hole = |length: u64| Extent {
        offset: None,
        len: length.saturating_mul(boot.block),
    };
    for run in runs {
        if run.logical < at || run.logical >= needed {
            continue;
        }
        if run.logical > at {
            list.push(hole(run.logical - at));
        }
        let length = run.length.min(needed - run.logical);
        if run.physical.checked_add(length)? > boot.blocks {
            return None;
        }
        list.push(Extent {
            offset: (run.physical != 0).then(|| run.physical * boot.block),
            len: length * boot.block,
        });
        at = run.logical + length;
    }
    if at < needed {
        list.push(hole(needed - at));
    }
    Some(list)
}
