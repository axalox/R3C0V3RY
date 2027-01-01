//! Partitions effacées : recherche sur le disque et fichiers encore présents.

use std::io::Cursor;
use std::sync::atomic::{AtomicU32, Ordering};

use super::{exfat, fat, ntfs, pattern, temp_folder};
use crate::lost::{Found, find};
use crate::partitions::{Redirect, Window};
use crate::scan::Volume;
use crate::volume::{Entry, Health};

const SECTOR: usize = 512;

fn disk(sectors: usize, parts: &[(usize, &[u8])]) -> Vec<u8> {
    let mut disk = vec![0; sectors * SECTOR];
    for (sector, image) in parts {
        let at = sector * SECTOR;
        disk[at..at + image.len()].copy_from_slice(image);
    }
    disk
}

fn search(disk: &[u8], current: &[(u64, u64)], everywhere: bool) -> Vec<Found> {
    let size = disk.len() as u64;
    find(Cursor::new(disk), size, current, everywhere, &mut |_, _| {
        true
    })
    .unwrap()
    .found
}

fn places(found: &[Found]) -> Vec<(u64, &str)> {
    found
        .iter()
        .map(|f| (f.start / SECTOR as u64, f.system))
        .collect()
}

/// Ouvre la partition retrouvée comme le fait l'application et restaure tout.
fn recover(disk: &[u8], found: &Found) -> Vec<(String, String, Health, Vec<u8>)> {
    let window = Window::new(Cursor::new(disk), found.start, found.length).redirect(found.copy);
    let mut volume = Volume::open(window).unwrap();
    volume.include_present(found.covered);
    let report = volume.scan(false, &mut |_, _, _| true).unwrap();
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let folder = temp_folder(&format!("lost-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    let files = report
        .entries
        .iter()
        .map(|e: &Entry| {
            let bytes = if e.health.is_restorable() {
                let path = volume.restore(e, &folder, &|_| Ok(())).unwrap();
                assert!(path.starts_with(&folder), "{path:?}");
                std::fs::read(path).unwrap()
            } else {
                Vec::new()
            };
            (e.name.clone(), e.path.clone(), e.health, bytes)
        })
        .collect();
    std::fs::remove_dir_all(folder).unwrap();
    files
}

fn file<'a>(
    files: &'a [(String, String, Health, Vec<u8>)],
    name: &str,
) -> &'a (String, String, Health, Vec<u8>) {
    files.iter().find(|f| f.0 == name).expect(name)
}

/// Volume NTFS des autres tests, plus deux fichiers présents et la copie de
/// secours de son secteur de démarrage.
fn ntfs_volume() -> Vec<u8> {
    let mut image = ntfs::image();
    let root = 5u64 | 5 << 48;
    let records = [
        ntfs::record(
            1,
            1,
            &[
                ntfs::file_name("present.txt", root),
                ntfs::resident(0x80, b"toujours la"),
            ],
        ),
        ntfs::record(
            1,
            1,
            &[
                ntfs::file_name("photo.bin", root),
                ntfs::non_resident(&[0x11, 2, 20, 0], 6000),
            ],
        ),
    ];
    for (index, record) in records.iter().enumerate() {
        let at = 2 * 4096 + (28 + index) * 1024;
        image[at..at + 1024].copy_from_slice(record);
    }
    let boot = image[..SECTOR].to_vec();
    image.extend(boot);
    image
}

fn fat32_volume() -> Vec<u8> {
    let mut volume = fat::Fat::new(200);
    volume.data[0] = 0xEB;
    volume.data[21] = 0xF8;
    volume.data[50] = 6;
    volume.link(0, 0x0FFF_FFF8);
    // Fichier présent et fragmenté.
    volume.link(3, 9);
    volume.link(9, 0x0FFF_FFFF);
    volume.directory(2, &[fat::short(b"SUITE   BIN", 0, 3, 900)]);
    let content = pattern(900);
    volume.write(3, &content[..512]);
    volume.write(9, &content[512..]);
    let boot = volume.data[..SECTOR].to_vec();
    volume.data[6 * SECTOR..7 * SECTOR].copy_from_slice(&boot);
    volume.data
}

fn exfat_volume() -> Vec<u8> {
    let mut volume = exfat::ExFat::new();
    let sectors = (volume.data.len() / SECTOR) as u64;
    volume.data[72..80].copy_from_slice(&sectors.to_le_bytes());
    volume.data[24 * SECTOR..24 * SECTOR + 4].copy_from_slice(&[0xF8, 0xFF, 0xFF, 0xFF]);
    let mut set = exfat::file("present.bin", 0x03, 10, 900);
    set.deleted = false;
    volume.root(&[set.bytes()]);
    volume.allocate(10);
    volume.allocate(11);
    volume.write(10, &pattern(900));
    volume.data
}

/// ext2 minimal : une racine et un fichier présent.
fn ext_volume() -> Vec<u8> {
    let mut image = vec![0; 128 * 1024];
    let mut put = |at: usize, bytes: &[u8]| image[at..at + bytes.len()].copy_from_slice(bytes);
    for (at, value) in [(0, 16u32), (4, 128), (20, 1), (32, 8192), (40, 16)] {
        put(1024 + at, &value.to_le_bytes());
    }
    put(1024 + 56, &0xEF53u16.to_le_bytes());
    // Descripteur du groupe : carte des blocs en 3, table d'inodes en 5.
    put(2048, &3u32.to_le_bytes());
    put(2048 + 8, &5u32.to_le_bytes());
    put(3 * 1024, &[0xFF, 0x07]);
    for (number, mode, size, block) in [(2, 0x41EDu16, 1024u32, 10u32), (12, 0x81A4, 5, 11)] {
        let at = 5 * 1024 + (number - 1) * 128;
        put(at, &mode.to_le_bytes());
        put(at + 4, &size.to_le_bytes());
        put(at + 26, &1u16.to_le_bytes());
        put(at + 40, &block.to_le_bytes());
    }
    let dir = 10 * 1024;
    for (at, inode, length, kind, name) in [
        (0, 2u32, 12u16, 2u8, "."),
        (12, 2, 12, 2, ".."),
        (24, 12, 1000, 1, "a.txt"),
    ] {
        put(dir + at, &inode.to_le_bytes());
        put(dir + at + 4, &length.to_le_bytes());
        put(dir + at + 6, &[name.len() as u8, kind]);
        put(dir + at + 8, name.as_bytes());
    }
    put(11 * 1024, b"salut");
    image
}

#[test]
fn finds_every_format_including_on_old_sector_63() {
    let (ntfs, fat, exfat, ext) = (ntfs_volume(), fat32_volume(), exfat_volume(), ext_volume());
    let disk = disk(
        4096,
        &[(63, &ntfs), (600, &fat), (1200, &exfat), (2048, &ext)],
    );
    let found = search(&disk, &[], false);
    assert_eq!(
        places(&found),
        [(63, "NTFS"), (600, "FAT"), (1200, "exFAT"), (2048, "ext")]
    );
    assert!(found.iter().all(|f| f.copy.is_none() && !f.covered));
    assert_eq!(found[0].length, ntfs.len() as u64);
    assert_eq!(found[1].length, fat.len() as u64);
}

#[test]
fn restores_present_files_of_every_format() {
    let (ntfs, fat, exfat, ext) = (ntfs_volume(), fat32_volume(), exfat_volume(), ext_volume());
    let disk = disk(
        4096,
        &[(63, &ntfs), (600, &fat), (1200, &exfat), (2048, &ext)],
    );
    let found = search(&disk, &[], false);

    let files = recover(&disk, &found[0]);
    let present = file(&files, "present.txt");
    assert_eq!(
        (present.2, &present.3[..]),
        (Health::Good, &b"toujours la"[..])
    );
    let photo = file(&files, "photo.bin");
    assert_eq!((photo.2, &photo.3), (Health::Good, &pattern_prefix(6000)));
    // Les supprimés restent proposés.
    assert_eq!(file(&files, "note.txt").3, b"bonjour");

    let files = recover(&disk, &found[1]);
    assert_eq!(file(&files, "SUITE.BIN").3, pattern(900));

    let files = recover(&disk, &found[2]);
    let present = file(&files, "present.bin");
    assert_eq!((present.2, &present.3), (Health::Good, &pattern(900)));

    let files = recover(&disk, &found[3]);
    let present = file(&files, "a.txt");
    assert_eq!((present.2, &present.3[..]), (Health::Good, &b"salut"[..]));
}

/// Les 6000 premiers octets écrits par l'image NTFS (5000, puis des zéros).
fn pattern_prefix(length: usize) -> Vec<u8> {
    let mut bytes = pattern(5000);
    bytes.resize(length, 0);
    bytes
}

#[test]
fn normal_scan_still_lists_deleted_files_only() {
    let mut volume = Volume::open(Cursor::new(ntfs_volume())).unwrap();
    let report = volume.scan(false, &mut |_, _, _| true).unwrap();
    assert!(report.entries.iter().all(|e| e.name != "present.txt"));
    assert!(report.entries.iter().any(|e| e.name == "note.txt"));
}

#[test]
fn uses_the_backup_when_the_boot_sector_is_lost() {
    let mut ntfs = ntfs_volume();
    ntfs[..SECTOR].fill(0);
    let mut fat = fat32_volume();
    fat[..SECTOR].fill(0);
    let disk = disk(2048, &[(63, &ntfs), (600, &fat)]);
    let found = search(&disk, &[], false);
    assert_eq!(places(&found), [(63, "NTFS"), (600, "FAT")]);
    assert_eq!(
        found[1].copy,
        Some(Redirect {
            from: 6 * SECTOR as u64,
            len: SECTOR as u64
        })
    );
    assert!(found[0].copy.is_some());
    assert_eq!(
        file(&recover(&disk, &found[0]), "present.txt").3,
        b"toujours la"
    );
    assert_eq!(
        file(&recover(&disk, &found[1]), "SUITE.BIN").3,
        pattern(900)
    );
}

#[test]
fn current_partitions_are_searched_only_on_request() {
    let (fat, ntfs) = (fat32_volume(), ntfs_volume());
    // Une ancienne partition FAT à l'intérieur d'une partition actuelle.
    let disk = disk(2048, &[(100, &fat), (1000, &ntfs)]);
    let current = [(0, 700 * SECTOR as u64)];
    assert_eq!(places(&search(&disk, &current, false)), [(1000, "NTFS")]);
    let found = search(&disk, &current, true);
    assert_eq!(places(&found), [(100, "FAT"), (1000, "NTFS")]);
    assert!(found[0].covered && !found[1].covered);
    // La partition actuelle elle-même n'est pas « retrouvée ».
    let itself = [(100 * SECTOR as u64, fat.len() as u64)];
    assert_eq!(places(&search(&disk, &itself, true)), [(1000, "NTFS")]);
}

#[test]
fn ignores_lone_boot_sectors_and_clamps_a_truncated_volume() {
    let ntfs = ntfs_volume();
    let fake = &ntfs[..SECTOR];
    let mut small = disk(1024, &[(10, fake), (700, fake)]);
    assert!(search(&small, &[], false).is_empty());
    // Volume réel, mais coupé par la fin du disque.
    small.truncate(100 * SECTOR);
    let cut = disk(300, &[(100, &ntfs[..200 * SECTOR])]);
    let found = search(&cut, &[], false);
    assert_eq!(found[0].length, 200 * SECTOR as u64);
    assert!(search(&small, &[], false).is_empty());
}

#[test]
fn cancelling_keeps_what_was_found() {
    let ntfs = ntfs_volume();
    let disk = disk(8192, &[(63, &ntfs), (4000, &ntfs)]);
    let size = disk.len() as u64;
    let result = find(Cursor::new(&disk), size, &[], false, &mut |_, _| false).unwrap();
    assert_eq!(places(&result.found), [(63, "NTFS")]);
}

#[test]
fn restores_folders_without_leaving_the_destination() {
    let mut volume = Volume::open(Cursor::new(ntfs_volume())).unwrap();
    volume.include_present(false);
    let report = volume.scan(false, &mut |_, _, _| true).unwrap();
    let mut entry = report
        .entries
        .iter()
        .find(|e| e.name == "present.txt")
        .unwrap()
        .clone();
    let folder = temp_folder("lost-folders");
    let mut restore = |path: &str| {
        entry.path = path.to_string();
        volume.restore(&entry, &folder, &|_| Ok(())).unwrap()
    };
    let deep = folder.join("docs").join("été").join("present.txt");
    assert_eq!(restore("\\docs\\été"), deep);
    // Même nom dans un autre dossier : pas de suffixe.
    assert_eq!(restore("\\autre"), folder.join("autre").join("present.txt"));
    assert!(restore("\\..\\..").starts_with(&folder));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn overlapped_partitions_never_report_good_files() {
    let mut volume = Volume::open(Cursor::new(ntfs_volume())).unwrap();
    volume.include_present(true);
    let report = volume.scan(false, &mut |_, _, _| true).unwrap();
    assert!(report.entries.iter().all(|e| e.health != Health::Good));
    assert!(report.warnings.iter().any(|w| w.contains("recouvre")));
}

#[test]
fn a_fragmented_present_exfat_file_is_good() {
    let mut volume = exfat::ExFat::new();
    let mut set = exfat::file("morceaux.bin", 0x01, 20, 900);
    set.deleted = false;
    volume.root(&[set.bytes()]);
    volume.link(20, 22);
    volume.link(22, u32::MAX);
    volume.allocate(20);
    volume.allocate(22);
    let content = pattern(900);
    volume.write(20, &content[..512]);
    volume.write(22, &content[512..]);
    let mut volume = Volume::open(Cursor::new(volume.data)).unwrap();
    volume.include_present(false);
    let report = volume.scan(false, &mut |_, _, _| true).unwrap();
    assert_eq!(report.entries[0].health, Health::Good);
}

#[test]
fn a_stale_volume_does_not_hide_one_inside_it_in_a_full_search() {
    let mut old = ntfs_volume();
    let fat = fat32_volume();
    // Partition plus récente, posée dans la place de l'ancienne.
    old[200 * SECTOR..200 * SECTOR + fat.len().min(40 * SECTOR)]
        .copy_from_slice(&fat[..40 * SECTOR]);
    let disk = disk(1024, &[(63, &old)]);
    assert_eq!(places(&search(&disk, &[], false)), [(63, "NTFS")]);
    assert_eq!(
        places(&search(&disk, &[], true)),
        [(63, "NTFS"), (263, "FAT")]
    );
}
