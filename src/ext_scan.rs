//! Fichiers supprimés d'un volume ext2/3/4 : noms dans les répertoires (actuels
//! et journalisés), contenu d'après les anciennes copies des inodes.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{self, Read, Seek};

use crate::ext::{Boot, Groups, Inode, ROOT_INODE, load_groups};
use crate::journal::Journal;
use crate::le::{u16_at, u32_at};
use crate::volume::{
    CHUNK, Content, Disk, Entry, Extent, Health, Listing, Tick, cancelled, invalid,
};

const MAX_DEPTH: usize = 32;
const MAX_DIR_BYTES: u64 = 8 << 20;
/// Secondes entre 1601 (FILETIME) et 1970 (Unix).
const EPOCH: u64 = 11_644_473_600;
const UNNAMED: &str = "(sans nom)";

struct Ext {
    boot: Boot,
    groups: Groups,
    journal: Journal,
}

/// Entrée de répertoire : inode, nom et type annoncé (2 = dossier).
#[derive(Clone, PartialEq, Eq, Hash)]
struct Name {
    inode: u32,
    name: String,
    directory: bool,
}

fn record(data: &[u8], at: usize, inodes: u32) -> Option<(Name, usize)> {
    let inode = u32_at(data, at)?;
    let length = usize::from(*data.get(at + 6)?);
    let kind = *data.get(at + 7)?;
    let name = data.get(at + 8..at + 8 + length)?;
    if inode == 0 || inode > inodes || length == 0 || kind > 7 || name.contains(&0) {
        return None;
    }
    let name = std::str::from_utf8(name).ok()?;
    if name == "." || name == ".." || name.contains('/') {
        return None;
    }
    let found = Name {
        inode,
        name: name.to_string(),
        directory: kind == 2,
    };
    Some((found, 8 + length.next_multiple_of(4)))
}

/// Entrées d'un bloc de répertoire : `(vivante, entrée)`. Les entrées effacées
/// restent souvent dans le vide laissé après l'entrée précédente.
fn parse_block(data: &[u8], inodes: u32) -> Vec<(bool, Name)> {
    let mut found = Vec::new();
    let mut at = 0;
    while at + 8 <= data.len() {
        let length = usize::from(u16_at(data, at + 4).unwrap_or(0));
        if length < 8 || !length.is_multiple_of(4) || at + length > data.len() {
            break;
        }
        let mut hidden = at + 8;
        if let Some((name, used)) = record(data, at, inodes) {
            found.push((true, name));
            hidden = at + used;
        }
        while hidden + 12 <= at + length {
            match record(data, hidden, inodes) {
                Some((name, used)) => {
                    found.push((false, name));
                    hidden += used;
                }
                None => hidden += 4,
            }
        }
        at += length;
    }
    found
}

impl Ext {
    /// Bloc de la table et décalage où se trouve l'inode `number`.
    fn locate(&self, number: u32) -> Option<(u64, usize)> {
        let index = number.checked_sub(1)?;
        let group = (index / self.boot.inodes_per_group) as usize;
        let inside = u64::from(index % self.boot.inodes_per_group) * self.boot.inode_size;
        let block = self.groups.tables.get(group)? + inside / self.boot.block;
        Some((block, (inside % self.boot.block) as usize))
    }

    fn current<R: Read + Seek>(&self, disk: &mut Disk<R>, number: u32) -> Option<Inode> {
        let (block, at) = self.locate(number)?;
        let data = self.boot.read_block(disk, block).ok()?;
        Inode::parse(data.get(at..)?)
    }

    fn older<R: Read + Seek>(&self, disk: &mut Disk<R>, number: u32) -> Vec<Inode> {
        let Some((block, at)) = self.locate(number) else {
            return Vec::new();
        };
        self.journal
            .versions(disk, block)
            .iter()
            .filter_map(|data| Inode::parse(data.get(at..)?))
            .collect()
    }

    /// Dernier état connu avec sa carte de blocs : actuel, puis journal.
    fn recover<R: Read + Seek>(
        &self,
        disk: &mut Disk<R>,
        number: u32,
        wanted: impl Fn(&Inode) -> bool,
    ) -> Option<(Inode, Vec<Extent>)> {
        let mut states = Vec::from_iter(self.current(disk, number));
        states.extend(self.older(disk, number));
        states
            .into_iter()
            .filter(|i| wanted(i) && i.size > 0)
            .find_map(|i| Some((i.extents(disk, &self.boot)?, i)).map(|(e, i)| (i, e)))
    }

    /// Entrées vivantes d'un répertoire et entrées qui ont disparu.
    fn read_directory<R: Read + Seek>(
        &self,
        disk: &mut Disk<R>,
        number: u32,
    ) -> Option<(Vec<Name>, Vec<Name>)> {
        let (inode, extents) = self.recover(disk, number, Inode::is_directory)?;
        let block = self.boot.block;
        let blocks = extents
            .iter()
            .filter_map(|e| Some((e.offset?, e.len)))
            .flat_map(|(offset, length)| (0..length / block).map(move |i| offset / block + i))
            .take((MAX_DIR_BYTES.min(inode.size.next_multiple_of(block)) / block) as usize)
            .collect::<Vec<_>>();
        let alive = self.current(disk, number).is_some_and(|i| i.is_live());
        let (mut live, mut gone) = (Vec::new(), Vec::new());
        for number in blocks {
            if let Ok(data) = self.boot.read_block(disk, number) {
                for (is_live, name) in parse_block(&data, self.boot.inodes) {
                    if is_live && alive {
                        live.push(name);
                    } else {
                        gone.push(name);
                    }
                }
            }
            for data in self.journal.versions(disk, number) {
                let old = parse_block(&data, self.boot.inodes);
                gone.extend(old.into_iter().map(|(_, name)| name));
            }
        }
        let present: HashSet<&Name> = live.iter().collect();
        let mut seen = HashSet::new();
        gone.retain(|n| !present.contains(n) && seen.insert(n.clone()));
        Some((live, gone))
    }

    fn entry<R: Read + Seek>(
        &self,
        disk: &mut Disk<R>,
        number: u32,
        name: String,
        path: &str,
    ) -> Option<Entry> {
        let current = self.current(disk, number)?;
        // Inode repris par un autre fichier : l'ancien contenu reste supposé.
        let reused = current.is_live();
        let found = self.recover(disk, number, |i| {
            i.is_file() && (!reused || i.modified != current.modified)
        });
        let (health, content, modified) = match found {
            Some((inode, list)) => {
                let content = Content::Extents {
                    list: list.clone(),
                    size: inode.size,
                    initialized: inode.size,
                };
                let health = self.groups.map.assess(&list, reused);
                (health, content, inode.modified)
            }
            None => {
                if reused || !current.is_file() || current.size == 0 && current.mode == 0 {
                    return None;
                }
                let content = Content::Unavailable { size: current.size };
                (Health::Unsupported, content, current.modified)
            }
        };
        Some(Entry {
            name,
            path: path.to_string(),
            modified: (u64::from(modified) + EPOCH) * 10_000_000,
            health,
            content,
        })
    }
}

/// Numéros des inodes de fichiers supprimés, tables lues par gros morceaux.
fn orphans<R: Read + Seek>(
    ext: &Ext,
    disk: &mut Disk<R>,
    progress: &mut Tick,
) -> io::Result<Vec<u32>> {
    let per_group = ext.boot.inodes_per_group as usize;
    let size = ext.boot.inode_size as usize;
    let mut buffer = vec![0; CHUNK];
    let mut found = Vec::new();
    for (group, &table) in ext.groups.tables.iter().enumerate() {
        if !progress(group as u64, ext.groups.tables.len() as u64) {
            return Err(cancelled());
        }
        // Table jamais initialisée : elle peut contenir n'importe quoi.
        if ext.groups.unused.get(group) == Some(&true) || table >= ext.boot.blocks {
            continue;
        }
        let mut index = 0;
        while index < per_group {
            let count = (per_group - index).min(CHUNK / size);
            let part = &mut buffer[..count * size];
            let offset = table * ext.boot.block + (index * size) as u64;
            if disk.read_at(offset, part).is_ok() {
                for (i, raw) in part.chunks_exact(size).enumerate() {
                    let deleted = Inode::parse(raw)
                        .is_some_and(|n| n.deleted_at != 0 && n.links == 0 && n.is_file());
                    let number = (group * per_group + index + i + 1) as u64;
                    if deleted && number <= u64::from(ext.boot.inodes) {
                        found.push(number as u32);
                    }
                }
            }
            index += count;
        }
    }
    Ok(found)
}

/// Fichier présent : son inode actuel décrit ses blocs.
fn present_entry<R: Read + Seek>(
    ext: &Ext,
    disk: &mut Disk<R>,
    number: u32,
    (name, path): (String, String),
) -> Option<Entry> {
    let inode = ext
        .current(disk, number)
        .filter(|i| i.is_live() && i.is_file())?;
    let (health, content) = match inode.extents(disk, &ext.boot) {
        Some(list) => {
            let health = ext.groups.map.present(&list);
            let content = Content::Extents {
                list,
                size: inode.size,
                initialized: inode.size,
            };
            (health, content)
        }
        None => (
            Health::Unsupported,
            Content::Unavailable { size: inode.size },
        ),
    };
    Some(Entry {
        name,
        path,
        modified: (u64::from(inode.modified) + EPOCH) * 10_000_000,
        health,
        content,
    })
}

/// Parcourt l'arborescence, dossiers supprimés compris.
fn explore<R: Read + Seek>(
    ext: &Ext,
    disk: &mut Disk<R>,
    present: bool,
    progress: &mut Tick,
) -> io::Result<BTreeMap<u32, Entry>> {
    let mut queue = VecDeque::from([(ROOT_INODE, "\\".to_string(), 0)]);
    let mut visited = HashSet::new();
    let mut live_files = HashSet::new();
    let mut deleted: HashMap<u32, (String, String)> = HashMap::new();
    let mut kept: HashMap<u32, (String, String)> = HashMap::new();
    let mut done = 0;
    while let Some((number, path, depth)) = queue.pop_front() {
        if !visited.insert(number) {
            continue;
        }
        done += 1;
        if !progress(done, done + queue.len() as u64) {
            return Err(cancelled());
        }
        let Some((live, gone)) = ext.read_directory(disk, number) else {
            continue;
        };
        let child = |name: &str| format!("{}\\{name}", path.trim_end_matches('\\'));
        for (alive, entry) in live
            .into_iter()
            .map(|n| (true, n))
            .chain(gone.into_iter().map(|n| (false, n)))
        {
            if entry.directory {
                if depth < MAX_DEPTH {
                    queue.push_back((entry.inode, child(&entry.name), depth + 1));
                }
            } else if alive {
                live_files.insert(entry.inode);
                if present {
                    kept.entry(entry.inode)
                        .or_insert((entry.name, path.clone()));
                }
            } else {
                deleted
                    .entry(entry.inode)
                    .or_insert((entry.name, path.clone()));
            }
        }
    }
    let mut entries = BTreeMap::new();
    for (number, (name, path)) in deleted {
        // Un fichier renommé ou déplacé existe toujours : ne pas le proposer.
        if live_files.contains(&number) {
            continue;
        }
        if let Some(entry) = ext.entry(disk, number, name, &path) {
            entries.insert(number, entry);
        }
    }
    for (number, named) in kept {
        if let Some(entry) = present_entry(ext, disk, number, named) {
            entries.insert(number, entry);
        }
    }
    // Inodes supprimés dont le nom a disparu.
    for number in orphans(ext, disk, progress)? {
        if entries.contains_key(&number) || live_files.contains(&number) {
            continue;
        }
        let entry = ext.entry(disk, number, format!("inode_{number}"), UNNAMED);
        entries.extend(entry.filter(|e| e.content.size() > 0).map(|e| (number, e)));
    }
    Ok(entries)
}

pub fn scan<R: Read + Seek>(
    disk: &mut Disk<R>,
    boot: &Boot,
    present: bool,
    progress: &mut Tick,
) -> io::Result<Listing> {
    let mut ext = Ext {
        boot: *boot,
        groups: load_groups(disk, boot)?,
        journal: Journal::default(),
    };
    let mut warnings = Vec::new();
    let journal = ext
        .current(disk, boot.journal)
        .and_then(|i| i.extents(disk, boot));
    match journal {
        Some(extents) => ext.journal = Journal::load(disk, boot, &extents, progress)?,
        None => warnings.push(
            "Pas de journal (ext2) : les fichiers supprimés sont perdus ; essayez l'analyse approfondie."
                .to_string(),
        ),
    }
    if !ext
        .current(disk, ROOT_INODE)
        .is_some_and(|i| i.is_directory())
    {
        return Err(invalid("répertoire racine illisible"));
    }
    let entries = explore(&ext, disk, present, progress)?
        .into_values()
        .collect();
    Ok(Listing {
        entries,
        map: ext.groups.map,
        warnings,
    })
}
