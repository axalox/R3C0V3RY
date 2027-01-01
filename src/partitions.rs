//! Plages d'un disque et fenêtre de lecture ; l'énumération dépend du système.

use std::io::{self, Read, Seek, SeekFrom};

#[cfg_attr(windows, path = "windows/disks.rs")]
#[cfg_attr(target_os = "linux", path = "linux/disks.rs")]
mod os;
pub use os::*;

/// En dessous : partitions réservées, sans fichiers à chercher.
const SMALLEST: u64 = 32 << 20;

/// Plage d'un disque physique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub disk: u32,
    pub offset: u64,
    pub length: u64,
}

impl Span {
    pub fn overlaps(&self, other: &Span) -> bool {
        self.disk == other.disk
            && self.offset < other.offset.saturating_add(other.length)
            && other.offset < self.offset.saturating_add(self.length)
    }
}

/// Les `len` premiers octets sont lus à la position `from`, où se trouve la
/// copie de secours d'un secteur de démarrage perdu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Redirect {
    pub from: u64,
    pub len: u64,
}

/// Fenêtre d'un disque : la position 0 est le début de la partition.
pub struct Window<R> {
    inner: R,
    start: u64,
    length: u64,
    at: u64,
    copy: Option<Redirect>,
}

impl<R: Read + Seek> Window<R> {
    pub fn new(inner: R, start: u64, length: u64) -> Self {
        Self {
            inner,
            start,
            length,
            at: 0,
            copy: None,
        }
    }

    pub fn redirect(mut self, copy: Option<Redirect>) -> Self {
        self.copy = copy;
        self
    }
}

impl<R: Read + Seek> Read for Window<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = self.length.saturating_sub(self.at);
        let mut size = left.min(buffer.len() as u64) as usize;
        if size == 0 {
            return Ok(0);
        }
        let mut from = self.at;
        if let Some(copy) = self.copy
            && self.at < copy.len
        {
            from += copy.from;
            size = size.min((copy.len - self.at) as usize);
        }
        self.inner.seek(SeekFrom::Start(self.start + from))?;
        let read = self.inner.read(&mut buffer[..size])?;
        self.at += read as u64;
        Ok(read)
    }
}

impl<R: Read + Seek> Seek for Window<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.length.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = target.ok_or_else(|| io::Error::other("position hors limites"))?;
        Ok(self.at)
    }
}
