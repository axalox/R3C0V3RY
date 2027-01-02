//! Destruction définitive de fichiers présents : écrasement, puis suppression.
//! C'est la seule partie de l'application qui écrit sur une source.

use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg_attr(windows, path = "windows/wipe.rs")]
#[cfg_attr(target_os = "linux", path = "linux/wipe.rs")]
mod os;
pub use os::{destroy, mark};

const CHUNK: usize = 1 << 20;

/// Ce qui prouve qu'un fichier est resté celui qu'on a marqué.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub serial: u32,
    pub index: u64,
    pub size: u64,
    pub modified: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub identity: Identity,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Destroyed,
    /// Supprimé, mais d'anciens blocs ont pu échapper à l'écrasement.
    BestEffort,
}

fn refuse(reason: &str) -> io::Error {
    io::Error::other(reason.to_string())
}

/// Données pseudo-aléatoires (xorshift) : il s'agit d'écraser, pas de chiffrer.
impl Default for Noise {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Noise {
    state: u64,
    buffer: Vec<u8>,
}

impl Noise {
    pub fn new() -> Self {
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        Noise {
            state: time.map_or(0, |t| t.as_nanos() as u64) | 1,
            buffer: vec![0; CHUNK],
        }
    }

    pub fn number(&mut self) -> u64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        self.state
    }

    pub fn bytes(&mut self, length: usize) -> &[u8] {
        let length = length.min(CHUNK);
        for start in (0..length).step_by(8) {
            let value = self.number().to_le_bytes();
            let end = (start + 8).min(CHUNK);
            self.buffer[start..end].copy_from_slice(&value[..end - start]);
        }
        &self.buffer[..length]
    }
}

/// Écrase sur place, sans changer la taille : un petit fichier logé dans la MFT
/// ne doit pas en sortir en y laissant l'ancien contenu.
fn overwrite(file: &mut File, size: u64, noise: &mut Noise) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    let mut left = size;
    while left > 0 {
        let block = noise.bytes(left.min(CHUNK as u64) as usize);
        file.write_all(block)?;
        left -= block.len() as u64;
    }
    file.sync_all()
}
