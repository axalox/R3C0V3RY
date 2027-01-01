//! Ce qui reconnaît un volume d'une fois à l'autre : numéro de série et taille.
//! Les lettres et les numéros de disque changent.

use std::io::{self, Read, Seek, SeekFrom};

use crate::le::{u16_at, u32_at};

const HEAD: u64 = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub length: u64,
    pub serial: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn serial(head: &[u8]) -> Option<&[u8]> {
    match head.get(3..11)? {
        b"NTFS    " => head.get(0x48..0x50),
        b"EXFAT   " => head.get(100..104),
        _ if u16_at(head, 510)? == 0xAA55 && u16_at(head, 11)?.is_power_of_two() => {
            // FAT32 : pas de taille de table sur 16 bits.
            let at = if u16_at(head, 22)? == 0 && u32_at(head, 36)? != 0 {
                67
            } else {
                39
            };
            head.get(at..at + 4)
        }
        _ if u16_at(head, 1080)? == 0xEF53 => head.get(1128..1144),
        _ => None,
    }
}

pub fn read<R: Read + Seek>(volume: &mut R) -> io::Result<Identity> {
    let length = volume.seek(SeekFrom::End(0))?;
    volume.seek(SeekFrom::Start(0))?;
    let mut head = vec![0; length.min(HEAD) as usize];
    volume.read_exact(&mut head)?;
    let serial = serial(&head).map_or_else(
        || {
            let mut crc = flate2::Crc::new();
            crc.update(&head);
            format!("crc-{:08x}", crc.sum())
        },
        hex,
    );
    Ok(Identity { length, serial })
}
