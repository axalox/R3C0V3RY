//! FAT12 et ext : images minimales fabriquées en mémoire.

use std::io::Cursor;

use super::{restored, summary};
use crate::scan::Volume;
use crate::volume::Health;

fn put16(image: &mut [u8], at: usize, value: u16) {
    image[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(image: &mut [u8], at: usize, value: u32) {
    image[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// Disquette : une table, 16 entrées à la racine, un fichier supprimé.
fn fat12() -> Vec<u8> {
    let mut image = vec![0; 64 * 512];
    put16(&mut image, 11, 512);
    image[13] = 1;
    put16(&mut image, 14, 1);
    image[16] = 1;
    put16(&mut image, 17, 16);
    put16(&mut image, 19, 64);
    image[21] = 0xF8;
    put16(&mut image, 22, 1);
    put16(&mut image, 510, 0xAA55);
    let entry = 2 * 512;
    image[entry..entry + 11].copy_from_slice(b"\xE5OTE    TXT");
    put16(&mut image, entry + 26, 2);
    put32(&mut image, entry + 28, 5);
    image[3 * 512..3 * 512 + 5].copy_from_slice(b"salut");
    image
}

#[test]
fn recovers_a_deleted_fat12_file() {
    let mut volume = Volume::open(Cursor::new(fat12())).unwrap();
    let report = volume.scan(false, &mut |_, _, _| true).unwrap();

    assert_eq!(summary(&report.entries), [("_OTE.TXT", "\\", Health::Good)]);
    assert_eq!(restored(&mut volume, &report.entries[0], "fat12"), b"salut");
}

/// Superbloc ext plausible, le reste vide ou tronqué.
fn ext(length: usize) -> Vec<u8> {
    let mut image = vec![0; length];
    let s = 1024;
    for (at, value) in [(0, 64), (4, 64), (20, 1), (32, 8192), (40, 64), (224, 8)] {
        put32(&mut image, s + at, value);
    }
    put16(&mut image, s + 56, 0xEF53);
    put32(&mut image, s + 92, 4);
    image
}

#[test]
fn damaged_ext_volumes_end_with_an_error_not_a_panic() {
    for length in [2048, 4096, 65536] {
        let result = Volume::open(Cursor::new(ext(length)))
            .and_then(|mut volume| volume.scan(false, &mut |_, _, _| true));
        assert!(result.is_err(), "{length}");
    }
}

#[test]
fn garbage_group_descriptors_do_not_panic() {
    let mut image = ext(65536);
    image[2048..].fill(0xFF);
    let mut volume = Volume::open(Cursor::new(image)).unwrap();
    let _ = volume.scan(false, &mut |_, _, _| true);
}
