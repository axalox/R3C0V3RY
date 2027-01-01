use super::{open_and_scan, pattern, restored, summary};
use crate::exfat::set_checksum;
use crate::volume::Health;

const SECTOR: usize = 512;
const FAT_SECTOR: usize = 24;
const HEAP_SECTOR: usize = 32;
const CLUSTERS: usize = 100;
const NO_FAT_CHAIN: u8 = 0x03;
const CHAINED: u8 = 0x01;
const DIR: u8 = 0x10;

/// Un secteur par cluster ; table d'allocation en 2, racine en 4.
pub(super) struct ExFat {
    pub(super) data: Vec<u8>,
}

impl ExFat {
    pub(super) fn new() -> Self {
        let mut data = vec![0; (HEAP_SECTOR + CLUSTERS) * SECTOR];
        data[3..11].copy_from_slice(b"EXFAT   ");
        for (at, value) in [
            (80, FAT_SECTOR),
            (84, 2),
            (88, HEAP_SECTOR),
            (92, CLUSTERS),
            (96, 4),
        ] {
            data[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
        }
        data[108] = 9;
        data[110] = 1;
        let mut fs = Self { data };
        fs.link(2, u32::MAX);
        fs.link(4, u32::MAX);
        fs.allocate(2);
        fs.allocate(4);
        fs
    }

    pub(super) fn link(&mut self, cluster: u32, next: u32) {
        let at = FAT_SECTOR * SECTOR + cluster as usize * 4;
        self.data[at..at + 4].copy_from_slice(&next.to_le_bytes());
    }

    pub(super) fn write(&mut self, cluster: u32, bytes: &[u8]) {
        let at = (HEAP_SECTOR + cluster as usize - 2) * SECTOR;
        self.data[at..at + bytes.len()].copy_from_slice(bytes);
    }

    pub(super) fn allocate(&mut self, cluster: u32) {
        let bit = cluster as usize - 2;
        self.data[HEAP_SECTOR * SECTOR + bit / 8] |= 1 << (bit % 8);
    }

    pub(super) fn root(&mut self, sets: &[Vec<u8>]) {
        let mut bitmap = vec![0; 32];
        bitmap[0] = 0x81;
        bitmap[20] = 2;
        bitmap[24..32].copy_from_slice(&(CLUSTERS.div_ceil(8) as u64).to_le_bytes());
        let mut all = bitmap;
        all.extend(sets.concat());
        self.write(4, &all);
    }
}

pub(super) struct Set<'a> {
    name: &'a str,
    attributes: u8,
    flags: u8,
    first: u32,
    valid: u64,
    size: u64,
    pub(super) deleted: bool,
}

impl Set<'_> {
    pub(super) fn bytes(&self) -> Vec<u8> {
        let units: Vec<u16> = self.name.encode_utf16().collect();
        let names = units.len().div_ceil(15);
        let mut set = vec![0; (2 + names) * 32];
        set[0] = 0x85;
        set[1] = 1 + names as u8;
        set[4] = self.attributes;
        set[32] = 0xC0;
        set[33] = self.flags;
        set[35] = units.len() as u8;
        set[40..48].copy_from_slice(&self.valid.to_le_bytes());
        set[52..56].copy_from_slice(&self.first.to_le_bytes());
        set[56..64].copy_from_slice(&self.size.to_le_bytes());
        for (i, part) in units.chunks(15).enumerate() {
            let at = (2 + i) * 32;
            set[at] = 0xC1;
            for (j, unit) in part.iter().enumerate() {
                set[at + 2 + j * 2..at + 4 + j * 2].copy_from_slice(&unit.to_le_bytes());
            }
        }
        let sum = set_checksum(&set);
        set[2..4].copy_from_slice(&sum.to_le_bytes());
        if self.deleted {
            set.chunks_mut(32).for_each(|e| e[0] &= 0x7F);
        }
        set
    }
}

pub(super) fn file(name: &str, flags: u8, first: u32, size: u64) -> Set<'_> {
    Set {
        name,
        attributes: 0,
        flags,
        first,
        valid: size,
        size,
        deleted: true,
    }
}

#[test]
fn recovers_contiguous_fragmented_and_nested_files() {
    let mut fs = ExFat::new();
    let data = pattern(900);
    let folder = Set {
        attributes: DIR,
        size: 512,
        ..file("Dossier", NO_FAT_CHAIN, 30, 512)
    };
    fs.root(&[
        file(
            "un nom assez long pour deux entrees.bin",
            NO_FAT_CHAIN,
            10,
            900,
        )
        .bytes(),
        file("fragments.bin", CHAINED, 20, 900).bytes(),
        file("suppose.bin", CHAINED, 40, 900).bytes(),
        folder.bytes(),
    ]);
    fs.write(10, &data);
    fs.write(20, &data[..512]);
    fs.write(22, &data[512..]);
    fs.link(20, 22);
    fs.link(22, u32::MAX);
    fs.write(30, &file("dedans.txt", NO_FAT_CHAIN, 31, 3).bytes());
    fs.write(31, b"abc");

    let (mut volume, report) = open_and_scan(fs.data, false);

    assert_eq!(
        summary(&report.entries),
        vec![
            (
                "un nom assez long pour deux entrees.bin",
                "\\",
                Health::Good
            ),
            ("fragments.bin", "\\", Health::Uncertain),
            ("suppose.bin", "\\", Health::Uncertain),
            ("dedans.txt", "\\Dossier", Health::Good),
        ]
    );
    assert_eq!(restored(&mut volume, &report.entries[0], "ex-contig"), data);
    assert_eq!(restored(&mut volume, &report.entries[1], "ex-frag"), data);
    assert_eq!(
        restored(&mut volume, &report.entries[3], "ex-nested"),
        b"abc"
    );
}

#[test]
fn honours_valid_length_reallocation_and_checksums() {
    let mut fs = ExFat::new();
    let short = Set {
        valid: 2,
        ..file("court.bin", NO_FAT_CHAIN, 10, 4)
    };
    let mut broken = file("abime.bin", NO_FAT_CHAIN, 11, 4).bytes();
    broken[70] ^= 1;
    fs.root(&[
        short.bytes(),
        broken,
        file("ecrase.bin", NO_FAT_CHAIN, 12, 4).bytes(),
    ]);
    fs.write(10, b"wxyz");
    fs.allocate(12);

    let (mut volume, report) = open_and_scan(fs.data, false);

    assert_eq!(
        summary(&report.entries),
        vec![
            ("court.bin", "\\", Health::Good),
            ("ecrase.bin", "\\", Health::Overwritten),
        ]
    );
    assert_eq!(
        restored(&mut volume, &report.entries[0], "ex-valid"),
        b"wx\0\0"
    );
}
