//! Qui repose sur quoi : partitions, LVM, LUKS, RAID, btrfs et images montées.
//! Tout vient de `/sys` et de `mountinfo`, sans droit particulier.

use std::fs;
use std::path::{Path, PathBuf};

use crate::partitions::Span;

const SECTOR: u64 = 512;
/// Au-delà, l'empilement de périphériques n'est pas crédible.
const DEPTH: u8 = 8;

/// `major:minor` en un nombre, rangé dans `Span::disk`.
pub fn number(major: u32, minor: u32) -> u32 {
    major << 20 | (minor & 0xF_FFFF)
}

fn parse_number(text: &str) -> Option<u32> {
    let (major, minor) = text.trim().split_once(':')?;
    Some(number(major.parse().ok()?, minor.parse().ok()?))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub dev: u32,
    pub point: PathBuf,
    pub system: String,
    pub source: String,
}

/// Les espaces et barres obliques inverses sont écrits `\040`, `\134`.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = (bytes[at] == b'\\')
            .then(|| bytes.get(at + 1..at + 4))
            .flatten()
            .and_then(|d| std::str::from_utf8(d).ok())
            .and_then(|d| u8::from_str_radix(d, 8).ok());
        match code {
            Some(byte) => {
                out.push(byte);
                at += 4;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_mounts(mountinfo: &str) -> Vec<Mount> {
    mountinfo
        .lines()
        .filter_map(|line| {
            let (left, right) = line.split_once(" - ")?;
            let mut left = left.split(' ');
            let dev = parse_number(left.nth(2)?)?;
            let point = PathBuf::from(unescape(left.nth(1)?));
            let mut right = right.split(' ');
            let system = right.next()?.to_string();
            let source = unescape(right.next()?);
            Some(Mount {
                dev,
                point,
                system,
                source,
            })
        })
        .collect()
}

/// L'arborescence `/sys` et les montages ; remplaçables par les tests.
pub struct Topology {
    sys: PathBuf,
    pub mounts: Vec<Mount>,
}

impl Topology {
    pub fn new(sys: PathBuf, mountinfo: &str) -> Self {
        Self {
            sys,
            mounts: parse_mounts(mountinfo),
        }
    }

    pub fn current() -> std::io::Result<Self> {
        let mounts = fs::read_to_string("/proc/self/mountinfo")?;
        Ok(Self::new(PathBuf::from("/sys"), &mounts))
    }

    fn folder(&self, dev: u32) -> PathBuf {
        let id = format!("dev/block/{}:{}", dev >> 20, dev & 0xF_FFFF);
        self.sys.join(id)
    }

    fn exists(&self, dev: u32) -> bool {
        self.folder(dev).exists()
    }

    pub fn attribute(&self, dev: u32, name: &str) -> Option<String> {
        let text = fs::read_to_string(self.folder(dev).join(name)).ok()?;
        Some(text.trim().to_string())
    }

    fn integer(&self, dev: u32, name: &str) -> Option<u64> {
        self.attribute(dev, name)?.parse().ok()
    }

    /// Nom sous `/dev` : `sda2`, `nvme0n1`, `dm-0`.
    pub fn name(&self, dev: u32) -> Option<String> {
        let real = self.folder(dev).canonicalize().ok()?;
        Some(real.file_name()?.to_str()?.to_string())
    }

    pub fn by_name(&self, name: &str) -> Option<u32> {
        let path = self.sys.join("class/block").join(name).join("dev");
        parse_number(&fs::read_to_string(path).ok()?)
    }

    pub fn length(&self, dev: u32) -> Option<u64> {
        self.integer(dev, "size")?.checked_mul(SECTOR)
    }

    /// Tous les périphériques par blocs connus, triés par nom.
    pub fn devices(&self) -> Vec<(String, u32)> {
        let Ok(entries) = fs::read_dir(self.sys.join("class/block")) else {
            return Vec::new();
        };
        let mut devices: Vec<(String, u32)> = entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter_map(|name| Some((self.by_name(&name)?, name)))
            .map(|(dev, name)| (name, dev))
            .collect();
        devices.sort();
        devices
    }

    /// Disque qui porte la partition `dev`, son numéro et sa place.
    pub fn partition(&self, dev: u32) -> Option<(u32, Span)> {
        let number = self.integer(dev, "partition")? as u32;
        let real = self.folder(dev).canonicalize().ok()?;
        let parent = fs::read_to_string(real.parent()?.join("dev")).ok()?;
        let span = Span {
            disk: parse_number(&parent)?,
            offset: self.integer(dev, "start")?.checked_mul(SECTOR)?,
            length: self.length(dev)?,
        };
        Some((number, span))
    }

    pub fn has_partitions(&self, disk: u32) -> bool {
        self.devices()
            .iter()
            .any(|(_, dev)| self.partition(*dev).is_some_and(|(_, s)| s.disk == disk))
    }

    fn lower(&self, dev: u32) -> Vec<u32> {
        let Ok(entries) = fs::read_dir(self.folder(dev).join("slaves")) else {
            return Vec::new();
        };
        entries
            .filter_map(|e| fs::read_to_string(e.ok()?.path().join("dev")).ok())
            .filter_map(|text| parse_number(&text))
            .collect()
    }

    fn whole(&self, dev: u32) -> Option<Span> {
        Some(Span {
            disk: dev,
            offset: 0,
            length: self.length(dev)?,
        })
    }

    /// Montage qui contient `path` : le plus profond, et le dernier posé.
    pub fn mount_of(&self, path: &Path) -> Option<&Mount> {
        self.mounts
            .iter()
            .filter(|m| path.starts_with(&m.point))
            .max_by_key(|m| m.point.components().count())
    }

    /// Périphériques qui portent un montage ; `None` s'ils sont inconnus
    /// (réseau, mémoire, superposition…).
    pub fn backing(&self, mount: &Mount) -> Option<Vec<u32>> {
        let dev = if self.exists(mount.dev) {
            mount.dev
        } else {
            // btrfs annonce un numéro anonyme : passer par le nom.
            let path = Path::new(&mount.source);
            if !path.starts_with("/dev") {
                return None;
            }
            let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            self.by_name(real.file_name()?.to_str()?)?
        };
        if mount.system != "btrfs" {
            return Some(vec![dev]);
        }
        // btrfs peut s'étendre sur plusieurs disques.
        let name = self.name(dev)?;
        let all = fs::read_dir(self.sys.join("fs/btrfs")).ok()?;
        let devices = all
            .filter_map(|e| Some(e.ok()?.path().join("devices")))
            .find(|folder| folder.join(&name).exists())?;
        fs::read_dir(devices)
            .ok()?
            .map(|e| self.by_name(e.ok()?.file_name().to_str()?))
            .collect()
    }

    /// Toutes les plages, à chaque étage, qu'écrire ou lire `span` atteint.
    /// `images` : suivre aussi le fichier qui porte un périphérique `loop`.
    /// `None` : un étage n'est pas identifiable.
    pub fn reach(&self, span: Span, images: bool) -> Option<Vec<Span>> {
        let mut found = Vec::new();
        self.walk(span, images, 0, &mut found)?;
        Some(found)
    }

    fn walk(&self, span: Span, images: bool, depth: u8, found: &mut Vec<Span>) -> Option<()> {
        if depth > DEPTH || !self.exists(span.disk) {
            return None;
        }
        found.push(span);
        if let Some((_, part)) = self.partition(span.disk) {
            let on_disk = Span {
                disk: part.disk,
                offset: part.offset.checked_add(span.offset)?,
                length: span.length,
            };
            return self.walk(on_disk, images, depth + 1, found);
        }
        for lower in self.lower(span.disk) {
            self.walk(self.whole(lower)?, images, depth + 1, found)?;
        }
        if images && let Some(file) = self.attribute(span.disk, "loop/backing_file") {
            let path = Path::new(&file);
            let below = match path.strip_prefix("/dev").ok().and_then(|n| n.to_str()) {
                Some(name) => vec![self.by_name(name)?],
                None => self.backing(self.mount_of(path)?)?,
            };
            for dev in below {
                self.walk(self.whole(dev)?, images, depth + 1, found)?;
            }
        }
        Some(())
    }
}

#[cfg(test)]
#[path = "../tests/topology.rs"]
mod tests;
