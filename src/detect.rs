//! Formats reconnus mais non analysés en détail.

use std::io::{self, Read, Seek};

use crate::volume::Disk;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Other {
    /// Analysable par signatures seulement.
    Carvable(&'static str),
    /// Chiffré ou gestionnaire de volumes : rien à y lire directement.
    Refused(&'static str),
}

use Other::{Carvable, Refused};

/// Position, octets attendus, verdict.
const MARKS: [(u64, &[u8], Other); 13] = [
    (0, b"LUKS\xba\xbe", Refused("LUKS (chiffré)")),
    (3, b"-FVE-FS-", Refused("BitLocker (chiffré)")),
    (512, b"LABELONE", Refused("LVM")),
    (0, b"XFSB", Carvable("XFS")),
    (32, b"NXSB", Carvable("APFS")),
    (1024, b"\x10\x20\xf5\xf2", Carvable("F2FS")),
    (1024, b"H+", Carvable("HFS+")),
    (1024, b"HX", Carvable("HFSX")),
    (1030, b"\x34\x34", Carvable("NILFS2")),
    (0x8000, b"JFS1", Carvable("JFS")),
    (0x10034, b"ReIsEr", Carvable("ReiserFS")),
    (0x10040, b"_BHRfS_M", Carvable("Btrfs")),
    (0x2000 + 52, b"ReIsEr", Carvable("ReiserFS")),
];

/// Faux si la position dépasse la fin du volume.
fn matches<R: Read + Seek>(disk: &mut Disk<R>, at: u64, expected: &[u8]) -> io::Result<bool> {
    let mut found = vec![0; expected.len()];
    match disk.read_at(at, &mut found) {
        Ok(()) => Ok(found == expected),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn detect<R: Read + Seek>(disk: &mut Disk<R>) -> io::Result<Option<Other>> {
    for (at, expected, verdict) in MARKS {
        if matches(disk, at, expected)? {
            return Ok(Some(verdict));
        }
    }
    // ZFS : un « uberblock » dans la zone 128–256 Kio de la première étiquette.
    for at in (0x2_0000..0x4_0000).step_by(1024) {
        if matches(disk, at, &0x00ba_b10c_u64.to_le_bytes())? {
            return Ok(Some(Refused("ZFS")));
        }
    }
    Ok(None)
}
