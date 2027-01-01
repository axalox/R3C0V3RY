use std::io::{self, Cursor};
use std::path::Path;

use super::{open_and_scan, pattern, summary, temp_folder};
use crate::scan::Volume;
use crate::volume::{Entry, Health, sanitize};

const CLUSTER: usize = 4096;
const RECORD: usize = 1024;
const MFT_LCN: usize = 2;
const MFT_CLUSTERS: usize = 8;
const BITMAP_LCN: usize = 12;
const DATA_LCN: u8 = 20;

pub(super) fn resident(kind: u32, value: &[u8]) -> Vec<u8> {
    let len = (24 + value.len()).next_multiple_of(8);
    let mut a = vec![0; len];
    a[0..4].copy_from_slice(&kind.to_le_bytes());
    a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    a[0x10..0x14].copy_from_slice(&(value.len() as u32).to_le_bytes());
    a[0x14] = 24;
    a[24..24 + value.len()].copy_from_slice(value);
    a
}

pub(super) fn non_resident(runs: &[u8], size: u64) -> Vec<u8> {
    let len = (64 + runs.len()).next_multiple_of(8);
    let mut a = vec![0; len];
    a[0..4].copy_from_slice(&0x80u32.to_le_bytes());
    a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    a[8] = 1;
    a[0x20] = 64;
    a[0x30..0x38].copy_from_slice(&size.to_le_bytes());
    a[0x38..0x40].copy_from_slice(&size.to_le_bytes());
    a[64..64 + runs.len()].copy_from_slice(runs);
    a
}

pub(super) fn file_name(name: &str, parent: u64) -> Vec<u8> {
    let mut v = vec![0; 0x42];
    v[0..8].copy_from_slice(&parent.to_le_bytes());
    v[0x40] = name.encode_utf16().count() as u8;
    v[0x41] = 1;
    v.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
    resident(0x30, &v)
}

pub(super) fn record(flags: u16, sequence: u16, attrs: &[Vec<u8>]) -> Vec<u8> {
    let mut r = vec![0; RECORD];
    r[..4].copy_from_slice(b"FILE");
    r[4] = 0x30;
    r[6] = 3;
    r[0x10..0x12].copy_from_slice(&sequence.to_le_bytes());
    r[0x14] = 0x38;
    r[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
    let mut off = 0x38;
    for a in attrs {
        r[off..off + a.len()].copy_from_slice(a);
        off += a.len();
    }
    r[off..off + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    // Pose les fixups comme le ferait NTFS à l'écriture.
    r[0x30] = 1;
    for i in 1..3 {
        let end = i * 512 - 2;
        let original = [r[end], r[end + 1]];
        r[0x30 + i * 2..0x32 + i * 2].copy_from_slice(&original);
        r[end..end + 2].copy_from_slice(&[1, 0]);
    }
    r
}

/// Volume miniature : un dossier « docs » et trois fichiers supprimés.
pub(super) fn image() -> Vec<u8> {
    let mut img = vec![0; 32 * CLUSTER];
    img[3..11].copy_from_slice(b"NTFS    ");
    img[0x0B..0x0D].copy_from_slice(&512u16.to_le_bytes());
    img[0x0D] = 8;
    img[0x28..0x30].copy_from_slice(&256u64.to_le_bytes());
    img[0x30] = MFT_LCN as u8;
    img[0x40] = 0xF6;

    let root = 5u64 | 5 << 48;
    let docs = 24u64 | 1 << 48;
    let mft_size = (MFT_CLUSTERS * CLUSTER) as u64;
    let records = [
        (
            0,
            record(
                1,
                1,
                &[non_resident(
                    &[0x11, MFT_CLUSTERS as u8, MFT_LCN as u8, 0],
                    mft_size,
                )],
            ),
        ),
        (
            6,
            record(1, 6, &[non_resident(&[0x11, 1, BITMAP_LCN as u8, 0], 4)]),
        ),
        (24, record(3, 1, &[file_name("docs", root)])),
        (
            25,
            record(
                0,
                2,
                &[file_name("note.txt", docs), resident(0x80, b"bonjour")],
            ),
        ),
        (
            26,
            record(
                0,
                2,
                &[
                    file_name("gros.bin", root),
                    non_resident(&[0x11, 2, DATA_LCN, 0], 5000),
                ],
            ),
        ),
        (
            27,
            record(
                0,
                2,
                &[
                    file_name("perdu.bin", root),
                    non_resident(&[0x11, 1, 30, 0], 10),
                ],
            ),
        ),
    ];
    for (n, r) in records {
        let at = MFT_LCN * CLUSTER + n * RECORD;
        img[at..at + RECORD].copy_from_slice(&r);
    }
    img[BITMAP_LCN * CLUSTER + 3] = 1 << 6; // cluster 30 réalloué
    let data = DATA_LCN as usize * CLUSTER;
    for (i, byte) in img[data..data + 5000].iter_mut().enumerate() {
        *byte = (i % 251) as u8;
    }
    img
}

fn scanned() -> (super::Image, Vec<Entry>) {
    let (volume, report) = open_and_scan(image(), false);
    (volume, report.entries)
}

#[test]
fn finds_deleted_files_with_folder_and_health() {
    let (_, entries) = scanned();
    assert_eq!(
        summary(&entries),
        vec![
            ("note.txt", "\\docs", Health::Good),
            ("gros.bin", "\\", Health::Good),
            ("perdu.bin", "\\", Health::Overwritten),
        ]
    );
}

#[test]
fn restores_exact_content_without_overwriting() {
    let (mut volume, entries) = scanned();
    let folder = temp_folder("restore");
    let ok = |_: &Path| Ok(());

    let first = volume.restore(&entries[1], &folder, &ok).unwrap();
    let second = volume.restore(&entries[1], &folder, &ok).unwrap();

    let expected = pattern(5000);
    assert_eq!(std::fs::read(&first).unwrap(), expected);
    assert_eq!(second.file_name().unwrap(), "gros (1).bin");
    let note = volume.restore(&entries[0], &folder, &ok).unwrap();
    assert_eq!(std::fs::read(note).unwrap(), b"bonjour");
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn refuses_overwritten_files_and_unsafe_destinations() {
    let (mut volume, entries) = scanned();
    let folder = temp_folder("refuse");

    assert!(volume.restore(&entries[2], &folder, &|_| Ok(())).is_err());
    let unsafe_dest = |_: &Path| Err(io::Error::other("même volume"));
    assert!(volume.restore(&entries[0], &folder, &unsafe_dest).is_err());

    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn scan_can_be_cancelled() {
    let mut volume = Volume::open(Cursor::new(image())).unwrap();
    let Err(error) = volume.scan(false, &mut |_, _, _| false) else {
        panic!("annulation ignorée");
    };
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
}

#[test]
fn reports_a_partial_scan_when_the_mft_runs_are_incomplete() {
    let mut img = image();
    // La MFT annonce le double de ce que ses runs couvrent.
    let size = (2 * MFT_CLUSTERS * CLUSTER) as u64;
    let runs = [0x11, MFT_CLUSTERS as u8, MFT_LCN as u8, 0];
    let at = MFT_LCN * CLUSTER;
    img[at..at + RECORD].copy_from_slice(&record(1, 1, &[non_resident(&runs, size)]));

    let (_, report) = open_and_scan(img, false);

    assert!(
        report.warnings[0].contains("32 / 64"),
        "{:?}",
        report.warnings
    );
    assert_eq!(report.entries.len(), 3);
}

#[test]
fn deep_scan_adds_files_found_by_signature() {
    let mut img = image();
    let png = super::carve::png();
    img[25 * CLUSTER..25 * CLUSTER + png.len()].copy_from_slice(&png);

    let (_, report) = open_and_scan(img, true);

    let last = report.entries.last().unwrap();
    assert_eq!(last.name, format!("recupere_{:012x}.png", 25 * CLUSTER));
    assert_eq!(report.entries.len(), 4);
}

/// Sert aux essais manuels de l'interface : écrit l'image de test sur disque.
#[test]
#[ignore]
fn dump_image() {
    let path = std::env::var("R3_IMAGE").expect("R3_IMAGE");
    let mut img = image();
    let png = super::carve::png();
    img[25 * CLUSTER..25 * CLUSTER + png.len()].copy_from_slice(&png);
    std::fs::write(path, img).unwrap();
}

#[test]
fn rejects_non_ntfs_volume() {
    assert!(Volume::open(Cursor::new(vec![0; 8192])).is_err());
}

#[test]
fn sanitizes_hostile_names() {
    assert_eq!(sanitize("..\\..\\x:y"), ".._.._x_y");
    assert_eq!(sanitize(".."), "sans_nom");
    assert_eq!(sanitize("con.txt"), "_con.txt");
    assert_eq!(sanitize("LPT1"), "_LPT1");
    assert_eq!(sanitize("compte.txt"), "compte.txt");
}
