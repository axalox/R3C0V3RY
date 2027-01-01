//! Fragments NTFS, anciens enregistrements, filtres, analyses enregistrées,
//! identité des volumes et rapport.

use std::io::Cursor;

use super::{fat, ntfs, open_and_scan, pattern, restored, temp_folder};
use crate::filters::Filters;
use crate::identity;
use crate::report::{self, Outcome};
use crate::saved;
use crate::system::{Kind, Source};
use crate::volume::{Content, Entry, Health};

const CLUSTER: usize = 4096;
const RECORD: usize = 1024;

/// Enregistrement avec son numéro, sa séquence et son éventuelle base.
fn record(number: u32, flags: u16, base: u64, attrs: &[Vec<u8>]) -> Vec<u8> {
    let mut record = ntfs::record(flags, 1, attrs);
    record[0x1C..0x20].copy_from_slice(&(RECORD as u32).to_le_bytes());
    record[0x20..0x28].copy_from_slice(&base.to_le_bytes());
    record[0x2C..0x30].copy_from_slice(&number.to_le_bytes());
    record
}

/// Attribut `$DATA` à partir du cluster virtuel `first`.
fn data(first: u64, runs: &[u8], size: u64) -> Vec<u8> {
    let mut attribute = ntfs::non_resident(runs, size);
    attribute[0x10..0x18].copy_from_slice(&first.to_le_bytes());
    attribute
}

fn put(image: &mut [u8], number: usize, record: &[u8]) {
    let at = 2 * CLUSTER + number * RECORD;
    image[at..at + RECORD].copy_from_slice(record);
}

/// Fichier de deux clusters non contigus, le second décrit à part.
fn split_file(present: bool, sequence_of_base: u64) -> Vec<u8> {
    let mut image = ntfs::image();
    let root = 5u64 | 5 << 48;
    let flags = u16::from(present);
    let base = 28u64 | sequence_of_base << 48;
    let first = record(
        28,
        flags,
        0,
        &[
            ntfs::file_name("morceaux.bin", root),
            data(0, &[0x11, 1, 22, 0], 8000),
        ],
    );
    let second = record(29, flags, base, &[data(1, &[0x11, 1, 25, 0], 0)]);
    put(&mut image, 28, &first);
    put(&mut image, 29, &second);
    let content = pattern(8000);
    image[22 * CLUSTER..23 * CLUSTER].copy_from_slice(&content[..CLUSTER]);
    image[25 * CLUSTER..25 * CLUSTER + 8000 - CLUSTER].copy_from_slice(&content[CLUSTER..]);
    image
}

fn find<'a>(entries: &'a [Entry], name: &str) -> &'a Entry {
    entries.iter().find(|e| e.name == name).expect(name)
}

#[test]
fn joins_a_deleted_file_split_over_two_records() {
    // Supprimé : la séquence de la base vaut 1, celle d'avant était 0.
    let (mut volume, report) = open_and_scan(split_file(false, 0), false);
    let entry = find(&report.entries, "morceaux.bin");
    assert_eq!(entry.health, Health::Good);
    assert_eq!(restored(&mut volume, entry, "split"), pattern(8000));
}

#[test]
fn keeps_a_split_file_whose_name_was_wiped() {
    let mut image = split_file(false, 0);
    let list = {
        let mut attribute = vec![0; 24];
        attribute[..4].copy_from_slice(&0x20u32.to_le_bytes());
        attribute[4..8].copy_from_slice(&24u32.to_le_bytes());
        attribute
    };
    let base = record(28, 0, 0, &[list, data(0, &[0x11, 1, 22, 0], 8000)]);
    put(&mut image, 28, &base);
    let (mut volume, report) = open_and_scan(image, false);
    let entry = find(&report.entries, "sans_nom_28");
    assert_eq!(entry.health, Health::Good);
    assert_eq!(restored(&mut volume, entry, "nameless"), pattern(8000));
}

#[test]
fn never_mixes_an_extension_of_another_generation() {
    let (_, report) = open_and_scan(split_file(false, 7), false);
    assert_eq!(
        find(&report.entries, "morceaux.bin").health,
        Health::Unsupported
    );
}

/// Un volume fraîchement formaté, où subsiste un enregistrement d'avant.
fn formatted(cluster_of_file: u8) -> Vec<u8> {
    let mut image = ntfs::image();
    let root = 5u64 | 5 << 48;
    let folder = record(60, 3, 0, &[ntfs::file_name("vacances", root)]);
    let parent = 60u64 | 1 << 48;
    let file = record(
        61,
        1,
        0,
        &[
            ntfs::file_name("plage.png", parent),
            data(0, &[0x11, 1, cluster_of_file, 0], 900),
        ],
    );
    for (index, old) in [folder, file].iter().enumerate() {
        let at = 27 * CLUSTER + index * RECORD;
        image[at..at + RECORD].copy_from_slice(old);
    }
    let at = usize::from(cluster_of_file) * CLUSTER;
    image[at..at + 8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    image
}

#[test]
fn recovers_names_and_folders_from_before_a_format() {
    let (mut volume, report) = open_and_scan(formatted(29), true);
    let entry = find(&report.entries, "plage.png");
    assert_eq!(entry.path, "(avant formatage)\\vacances");
    assert_eq!(entry.health, Health::Uncertain);
    let folder = temp_folder("avant");
    let path = volume.restore(entry, &folder, &|_| Ok(())).unwrap();
    assert_eq!(
        path,
        folder
            .join("(avant formatage)")
            .join("vacances")
            .join("plage.png")
    );
    assert!(std::fs::read(path).unwrap().starts_with(b"\x89PNG"));
    std::fs::remove_dir_all(folder).unwrap();
    // Sans l'analyse approfondie, rien de tout cela.
    let (_, quick) = open_and_scan(formatted(29), false);
    assert!(quick.entries.iter().all(|e| e.name != "plage.png"));
}

fn entry(name: &str, size: u64, modified: u64) -> Entry {
    Entry {
        name: name.into(),
        path: "\\".into(),
        modified,
        health: Health::Good,
        content: Content::Unavailable { size },
    }
}

#[test]
fn filters_by_type_date_and_size() {
    const DAY: u64 = 864_000_000_000;
    let now = 1000 * DAY;
    let recent = entry("a.JPG", 50, now - DAY);
    let old = entry("b.zip", 20 << 20, now - 400 * DAY);
    let unknown = entry("sans", 200 << 20, 0);
    let kept = |category, age, size| {
        let filters = Filters::new(category, age, size);
        [&recent, &old, &unknown].map(|e| filters.matches(e, now))
    };
    assert_eq!(kept(0, 0, 0), [true, true, true]);
    assert_eq!(kept(1, 0, 0), [true, false, false]);
    assert_eq!(kept(5, 0, 0), [false, true, false]);
    assert_eq!(kept(7, 0, 0), [false, false, true]);
    // Sans date : écarté dès qu'un filtre de date est actif.
    assert_eq!(kept(0, 1, 0), [true, false, false]);
    assert_eq!(kept(0, 4, 0), [false, true, false]);
    assert_eq!(kept(0, 0, 1), [true, false, false]);
    assert_eq!(kept(0, 0, 3), [false, true, false]);
    assert_eq!(kept(0, 0, 4), [false, false, true]);
    assert_eq!(Filters::new(99, 99, 99), Filters::default());
}

fn source() -> Source {
    Source {
        letter: Some('P'),
        span: None,
        label: "P: NTFS".into(),
        kind: Kind::Volume,
        expect: Some(identity::read(&mut Cursor::new(ntfs::image())).unwrap()),
    }
}

#[test]
fn a_saved_scan_reads_back_the_same() {
    let (_, report) = open_and_scan(ntfs::image(), false);
    let folder = temp_folder("saved");
    let path = folder.join("analyse.r3c");
    let lost = Source {
        letter: None,
        span: Some(crate::partitions::Span {
            disk: 2,
            offset: 512,
            length: 4096,
        }),
        kind: Kind::Lost {
            copy: Some(crate::partitions::Redirect { from: 8, len: 512 }),
            covered: true,
        },
        ..source()
    };
    saved::write(
        &path,
        42,
        Some(&source()),
        std::slice::from_ref(&lost),
        &report.entries,
    )
    .unwrap();
    let back = saved::read(&path).unwrap();
    assert_eq!(back.date, 42);
    assert_eq!(back.scanned, Some(source()));
    assert_eq!(back.lost, [lost]);
    assert_eq!(back.entries.len(), report.entries.len());
    for (a, b) in back.entries.iter().zip(&report.entries) {
        assert_eq!(
            (&a.name, &a.path, a.modified, a.health, &a.content),
            (&b.name, &b.path, b.modified, b.health, &b.content)
        );
    }

    // Tronqué, ou autre chose : une erreur, jamais une liste partielle.
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() - 20]).unwrap();
    assert!(saved::read(&path).is_err());
    std::fs::write(&path, b"n'importe quoi").unwrap();
    assert!(saved::read(&path).is_err());
    // Des fichiers sans disque identifié sont refusés.
    let anonymous = Source {
        expect: None,
        ..source()
    };
    assert!(saved::write(&path, 42, Some(&anonymous), &[], &report.entries).is_err());
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_real_file_keeps_its_identity_after_reading_it() {
    use std::io::Seek;

    let folder = temp_folder("window");
    let path = folder.join("volume.img");
    std::fs::write(&path, ntfs::image()).unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let length = ntfs::image().len() as u64;
    let mut window = crate::partitions::Window::new(file, 0, length);
    let found = identity::read(&mut window).unwrap();
    assert_eq!(Some(found), source().expect);
    window.rewind().unwrap();
    assert!(crate::scan::Volume::open(window).is_ok());
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn volumes_are_told_apart_by_serial_and_size() {
    let read = |image: Vec<u8>| identity::read(&mut Cursor::new(image)).unwrap();
    let mut other = ntfs::image();
    other[0x48] = 1;
    assert_ne!(read(ntfs::image()), read(other));
    let mut fat = fat::Fat::new(100);
    let before = read(fat.data.clone());
    // Écrire un fichier ne change pas l'identité.
    fat.write(5, b"contenu");
    assert_eq!(read(fat.data.clone()), before);
    fat.data[67] = 9;
    assert_ne!(read(fat.data), before);
}

#[test]
fn the_report_lists_successes_and_failures_safely() {
    let ok = entry("=1+1.txt", 3, 0);
    let bad = entry("b;\"c\".txt", 3, 0);
    let folder = temp_folder("report");
    let outcomes = [
        Outcome {
            entry: &ok,
            result: Ok(folder.join("x")),
        },
        Outcome {
            entry: &bad,
            result: Err("disque illisible".into()),
        },
    ];
    let first = report::write(&folder, &outcomes).unwrap();
    let text = std::fs::read_to_string(&first).unwrap();
    assert!(text.contains("\"Réussi\";\"'=1+1.txt\""), "{text}");
    assert!(text.contains("\"Échec\";\"b;\"\"c\"\".txt\""), "{text}");
    // Un rapport existant n'est pas remplacé.
    assert_ne!(report::write(&folder, &outcomes).unwrap(), first);
    std::fs::remove_dir_all(folder).unwrap();
}
