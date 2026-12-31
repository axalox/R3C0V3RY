//! Lecture à accès direct d'un fichier supprimé, en mémoire : les formats à
//! index final (ZIP, PDF, MP4) se lisent sans charger ni restaurer le tout.

use std::io::{self, Read, Seek, SeekFrom};

use crate::volume::{Content, Disk, Entry, invalid};

pub struct EntryReader<R> {
    disk: Disk<R>,
    content: Content,
    /// Fin de la zone de données du volume.
    end: u64,
    position: u64,
}

impl<R: Read + Seek> EntryReader<R> {
    pub fn new(disk: Disk<R>, entry: &Entry, end: u64) -> io::Result<Self> {
        if !entry.health.is_restorable() {
            return Err(invalid(entry.health.label()));
        }
        if matches!(entry.content, Content::Unavailable { .. }) {
            return Err(invalid("contenu indisponible"));
        }
        Ok(Self {
            disk,
            content: entry.content.clone(),
            end,
            position: 0,
        })
    }

    pub fn size(&self) -> u64 {
        self.content.size()
    }
}

impl<R: Read + Seek> Read for EntryReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let left = self.content.size().saturating_sub(self.position);
        let wanted = out.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        if wanted == 0 {
            return Ok(0);
        }
        let read = match &self.content {
            Content::Resident(bytes) => {
                let from = self.position as usize;
                out[..wanted].copy_from_slice(&bytes[from..from + wanted]);
                wanted
            }
            Content::Extents {
                list, initialized, ..
            } => {
                // Plage contenant la position, et écart depuis son début.
                let mut inside = self.position;
                let extent = list.iter().find(|e| {
                    let here = inside < e.len;
                    if !here {
                        inside -= e.len;
                    }
                    here
                });
                let extent = extent.ok_or_else(|| invalid("liste de clusters incomplète"))?;
                let length = wanted.min(usize::try_from(extent.len - inside).unwrap_or(wanted));
                let part = &mut out[..length];
                part.fill(0);
                let valid = initialized.saturating_sub(self.position).min(length as u64) as usize;
                if let Some(offset) = extent.offset {
                    let fits = offset
                        .checked_add(extent.len)
                        .is_some_and(|e| e <= self.end);
                    if !fits {
                        return Err(invalid("cluster hors du volume"));
                    }
                    if valid > 0 {
                        self.disk.read_at(offset + inside, &mut part[..valid])?;
                    }
                }
                length
            }
            Content::Unavailable { .. } => return Err(invalid("contenu indisponible")),
        };
        self.position += read as u64;
        Ok(read)
    }
}

impl<R: Read + Seek> Seek for EntryReader<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.content.size().checked_add_signed(d),
            SeekFrom::Current(d) => self.position.checked_add_signed(d),
        };
        self.position = position.ok_or_else(|| invalid("position hors du fichier"))?;
        Ok(self.position)
    }
}
