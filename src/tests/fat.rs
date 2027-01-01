use std::io::Cursor;

use super::{open_and_scan, pattern, restored, summary};
use crate::scan::Volume;
use crate::volume::Health;

const SECTOR: usize = 512;
const RESERVED: usize = 32;
const EOC: u32 = 0x0FFF_FFFF;
const DIR: u8 = 0x10;

pub(super) struct Fat {
    pub(super) data: Vec<u8>,
    start: usize,
}

impl Fat {
    /// Volume à un secteur par cluster ; la racine occupe le cluster 2.
    pub(super) fn new(clusters: usize) -> Self {
        let fat_sectors = ((clusters + 2) * 4).div_ceil(SECTOR);
        let total = RESERVED + fat_sectors + clusters;
        let mut data = vec![0; total * SECTOR];
        data[11..13].copy_from_slice(&(SECTOR as u16).to_le_bytes());
        data[13] = 1;
        data[14] = RESERVED as u8;
        data[16] = 1;
        data[32..36].copy_from_slice(&(total as u32).to_le_bytes());
        data[36..40].copy_from_slice(&(fat_sectors as u32).to_le_bytes());
        data[44] = 2;
        data[510] = 0x55;
        data[511] = 0xAA;
        let mut fat = Self {
            data,
            start: (RESERVED + fat_sectors) * SECTOR,
        };
        fat.link(2, EOC);
        fat
    }

    pub(super) fn link(&mut self, cluster: u32, next: u32) {
        let at = RESERVED * SECTOR + cluster as usize * 4;
        self.data[at..at + 4].copy_from_slice(&next.to_le_bytes());
    }

    fn offset(&self, cluster: u32) -> usize {
        self.start + (cluster as usize - 2) * SECTOR
    }

    pub(super) fn write(&mut self, cluster: u32, bytes: &[u8]) {
        let at = self.offset(cluster);
        self.data[at..at + bytes.len()].copy_from_slice(bytes);
    }

    pub(super) fn directory(&mut self, cluster: u32, entries: &[Vec<u8>]) {
        self.write(cluster, &entries.concat());
    }
}

pub(super) fn short(name: &[u8; 11], attributes: u8, cluster: u32, size: u32) -> Vec<u8> {
    let mut e = vec![0; 32];
    e[..11].copy_from_slice(name);
    e[11] = attributes;
    e[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
    e[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
    e[28..32].copy_from_slice(&size.to_le_bytes());
    e
}

/// Entrées de nom long suivies de l'entrée courte.
fn long(name: &str, entry: Vec<u8>) -> Vec<u8> {
    let sum = entry[..11]
        .iter()
        .fold(0u8, |s, &b| s.rotate_right(1).wrapping_add(b));
    let mut units: Vec<u16> = name.encode_utf16().collect();
    units.push(0);
    units.resize(units.len().next_multiple_of(13), 0xFFFF);
    let mut out = Vec::new();
    for (i, part) in units.chunks(13).enumerate().rev() {
        let mut e = vec![0; 32];
        e[0] = i as u8 + 1;
        e[11] = 0x0F;
        e[13] = sum;
        let places = (1..11)
            .step_by(2)
            .chain((14..26).step_by(2))
            .chain([28, 30]);
        for (at, unit) in places.zip(part) {
            e[at..at + 2].copy_from_slice(&unit.to_le_bytes());
        }
        out.extend(e);
    }
    out.extend(entry);
    out
}

fn deleted(mut entries: Vec<u8>) -> Vec<u8> {
    entries.chunks_mut(32).for_each(|e| e[0] = 0xE5);
    entries
}

fn dot(cluster: u32) -> Vec<u8> {
    short(b".          ", DIR, cluster, 0)
}

#[test]
fn recovers_long_names_folders_and_contents() {
    let mut fat = Fat::new(100);
    let big = pattern(900);
    fat.directory(
        2,
        &[
            deleted(long(
                "Rapport annuel 2026.txt",
                short(b"RAPPOR~1TXT", 0, 5, 900),
            )),
            deleted(short(b"NOTE    TXT", 0, 10, 7)),
            deleted(long("Mes photos", short(b"MESPHO~1   ", DIR, 20, 0))),
        ],
    );
    fat.write(5, &big);
    fat.write(10, b"bonjour");
    // Fichier non marqué dans un dossier supprimé : supprimé quand même.
    fat.directory(20, &[dot(20), short(b"CHAT    BIN", 0, 21, 3)]);
    fat.write(21, b"abc");

    let (mut volume, report) = open_and_scan(fat.data, false);

    assert_eq!(
        summary(&report.entries),
        vec![
            ("Rapport annuel 2026.txt", "\\", Health::Uncertain),
            ("_OTE.TXT", "\\", Health::Good),
            ("CHAT.BIN", "\\Mes photos", Health::Good),
        ]
    );
    assert_eq!(restored(&mut volume, &report.entries[0], "fat-big"), big);
    assert_eq!(
        restored(&mut volume, &report.entries[1], "fat-note"),
        b"bonjour"
    );
    let mut preview = Vec::new();
    let mut reader = volume.into_reader(&report.entries[0]).unwrap();
    std::io::Read::read_to_end(&mut reader, &mut preview).unwrap();
    assert_eq!(preview, big);
}

#[test]
fn flags_reallocated_clusters() {
    let mut fat = Fat::new(100);
    fat.directory(2, &[deleted(short(b"OLD     BIN", 0, 5, 1000))]);
    fat.link(5, EOC);
    fat.link(6, EOC);

    let (_, report) = open_and_scan(fat.data, false);

    assert_eq!(report.entries[0].health, Health::Overwritten);
}

#[test]
fn finds_the_lost_high_word_of_the_first_cluster() {
    let mut fat = Fat::new(70_000);
    let (file, folder) = (65_536 + 10, 65_536 + 40);
    let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4];
    // Windows ne conserve que les 16 bits de poids faible.
    fat.directory(
        2,
        &[
            deleted(short(b"IMAGE   JPG", 0, 10, 8)),
            deleted(short(b"DOSSIER    ", DIR, folder & 0xFFFF, 0)),
        ],
    );
    fat.write(file, &jpeg);
    // « B.TXT » n'a pas de signature : la zone de son dossier départage.
    fat.directory(
        folder,
        &[dot(folder), deleted(short(b"B       TXT", 0, 60, 2))],
    );
    fat.write(65_536 + 60, b"ok");

    let (mut volume, report) = open_and_scan(fat.data, false);

    assert_eq!(report.entries[0].health, Health::Uncertain);
    assert_eq!(restored(&mut volume, &report.entries[0], "fat-high"), jpeg);
    assert_eq!(report.entries[1].path, "\\_OSSIER");
    assert_eq!(restored(&mut volume, &report.entries[1], "fat-near"), b"ok");
}

#[test]
fn survives_loops_and_rejects_other_variants() {
    let mut fat = Fat::new(100);
    fat.link(2, 3);
    fat.link(3, 2);
    fat.directory(2, &[short(b"BOUCLE     ", DIR, 2, 0)]);
    let (_, report) = open_and_scan(fat.data.clone(), false);
    assert!(report.entries.is_empty());

    // FAT16 : racine de taille fixe et table sur 16 bits.
    fat.data[17] = 0x40;
    assert!(Volume::open(Cursor::new(fat.data)).is_err());
}
