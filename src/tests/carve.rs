use std::collections::HashSet;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

use crate::carve::{Carved, carve};
use crate::volume::{Disk, FreeMap};

const CLUSTER: usize = 512;
const CLUSTERS: usize = 64;

/// JPEG avec miniature EXIF (un autre JPEG) et données compressées longues.
fn jpeg() -> Vec<u8> {
    let mut v = vec![
        0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x08, 0xFF, 0xD8, 0xFF, 0xD9, 0, 0,
    ];
    v.extend([0xFF, 0xDA, 0x00, 0x02]);
    v.extend([1, 2, 0xFF, 0x00, 0xFF, 0xD0]);
    v.extend(vec![7; 700]);
    v.extend([0xFF, 0xD9]);
    v
}

pub fn png() -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, length) in [(b"IHDR", 13u32), (b"IDAT", 600), (b"IEND", 0)] {
        v.extend(length.to_be_bytes());
        v.extend(kind);
        v.extend(vec![0; length as usize + 4]);
    }
    v
}

fn gif() -> Vec<u8> {
    let mut v = b"GIF89a\x01\x00\x01\x00\x80\x00\x00".to_vec();
    v.extend([0; 6]);
    v.extend([0x21, 0xF9, 4, 0, 0, 0, 0, 0]);
    v.extend([0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0, 0x3B]);
    v
}

fn wav() -> Vec<u8> {
    let mut v = b"RIFF".to_vec();
    v.extend(804u32.to_le_bytes());
    v.extend(b"WAVE");
    v.extend(vec![1; 800]);
    v
}

fn mp4() -> Vec<u8> {
    let mut v = Vec::new();
    for (kind, size) in [(b"ftyp", 16u32), (b"moov", 40), (b"mdat", 600)] {
        v.extend(size.to_be_bytes());
        v.extend(kind);
        let fill = if kind == b"ftyp" {
            &b"isom"[..]
        } else {
            b"\0\0\0\0"
        };
        v.extend(fill);
        v.extend(vec![0; size as usize - 12]);
    }
    v
}

fn docx() -> Vec<u8> {
    let mut v = b"PK\x03\x04".to_vec();
    v.extend(vec![0; 600]);
    let directory = v.len() as u32;
    v.extend(b"PK\x01\x02 word/document.xml");
    let size = v.len() as u32 - directory;
    v.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
    v.extend(size.to_le_bytes());
    v.extend(directory.to_le_bytes());
    v.extend([0, 0]);
    v
}

/// PDF à mise à jour incrémentale : deux fins de fichier.
fn pdf() -> Vec<u8> {
    let mut v = b"%PDF-1.7\n".to_vec();
    v.extend(vec![b'a'; 500]);
    v.extend(b"\n%%EOF\n");
    v.extend(vec![b'b'; 100]);
    v.extend(b"\n%%EOF\n");
    v
}

fn free_map() -> FreeMap {
    FreeMap {
        base: 0,
        cluster: CLUSTER as u64,
        count: CLUSTERS as u64,
        used: vec![0; CLUSTERS / 8],
    }
}

fn image(files: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut img = vec![0; CLUSTERS * CLUSTER];
    for (cluster, bytes) in files {
        let at = cluster * CLUSTER;
        img[at..at + bytes.len()].copy_from_slice(bytes);
    }
    img
}

fn run<R: Read + Seek>(source: R, map: &FreeMap, known: &[(u64, u64)]) -> Carved {
    let mut disk = Disk::new(source);
    disk.align = CLUSTER as u64;
    let known: HashSet<(u64, u64)> = known.iter().copied().collect();
    carve(
        &mut disk,
        map,
        &known,
        &mut Default::default(),
        &mut |_, _| true,
    )
}

fn found(carved: &Carved) -> Vec<(u64, u64, String)> {
    carved
        .entries
        .iter()
        .map(|e| {
            let start = e.content.start().unwrap() / CLUSTER as u64;
            let extension = e.name.rsplit('.').next().unwrap().to_string();
            (start, e.content.size(), extension)
        })
        .collect()
}

#[test]
fn measures_every_format_exactly() {
    let files = [
        (1, jpeg(), "jpg"),
        (5, png(), "png"),
        (10, gif(), "gif"),
        (12, wav(), "wav"),
        (16, mp4(), "mp4"),
        (20, docx(), "docx"),
        (24, pdf(), "pdf"),
    ];
    let img = image(&files.iter().map(|f| (f.0, f.1.clone())).collect::<Vec<_>>());

    let carved = run(Cursor::new(img), &free_map(), &[]);

    let expected: Vec<_> = files
        .iter()
        .map(|f| (f.0 as u64, f.1.len() as u64, f.2.to_string()))
        .collect();
    assert_eq!(found(&carved), expected);
}

#[test]
fn skips_truncated_used_and_already_known_files() {
    let img = image(&[(1, jpeg()), (8, png()), (16, gif())]);
    let mut map = free_map();
    map.used[0] |= 1 << 2; // le JPEG est coupé par un cluster occupé

    let carved = run(
        Cursor::new(img),
        &map,
        &[(8 * CLUSTER as u64, png().len() as u64)],
    );

    assert_eq!(found(&carved), vec![(16, gif().len() as u64, "gif".into())]);
}

#[test]
fn cancelling_keeps_what_was_found() {
    let mut disk = Disk::new(Cursor::new(image(&[(1, png())])));
    disk.align = CLUSTER as u64;

    // Annule au point d'étape qui suit la lecture du bloc.
    let carved = carve(
        &mut disk,
        &free_map(),
        &HashSet::new(),
        &mut Default::default(),
        &mut |done, _| done != CLUSTERS as u64,
    );

    assert_eq!(carved.entries.len(), 1);
    assert!(carved.warnings[0].contains("interrompue"));
}

#[test]
fn lists_a_file_hidden_behind_a_wrong_known_entry() {
    let img = image(&[(8, png())]);

    let carved = run(Cursor::new(img), &free_map(), &[(8 * CLUSTER as u64, 999)]);

    assert_eq!(found(&carved), vec![(8, png().len() as u64, "png".into())]);
}

#[test]
fn cancelling_during_a_long_measurement_keeps_earlier_finds() {
    // Archive sans fin : sa mesure parcourt tout l'espace libre.
    let img = image(&[(1, png()), (8, b"PK\x03\x04".to_vec())]);
    let mut disk = Disk::new(Cursor::new(img));
    disk.align = CLUSTER as u64;
    let mut calls = Vec::new();

    let carved = carve(
        &mut disk,
        &free_map(),
        &HashSet::new(),
        &mut Default::default(),
        &mut |done, _| {
            calls.push(done);
            done != 8
        },
    );

    assert_eq!(carved.entries.len(), 1);
    assert!(carved.warnings[0].contains("interrompue"));
    assert_eq!(calls.last(), Some(&8));
}

/// Disque dont un cluster est illisible.
struct Damaged(Cursor<Vec<u8>>, u64);

impl Read for Damaged {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let at = self.0.position();
        if at < self.1 + CLUSTER as u64 && at + buffer.len() as u64 > self.1 {
            return Err(io::Error::other("secteur défectueux"));
        }
        self.0.read(buffer)
    }
}

impl Seek for Damaged {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

#[test]
fn a_bad_sector_does_not_stop_the_scan() {
    let img = image(&[(20, png())]);
    let source = Damaged(Cursor::new(img), 3 * CLUSTER as u64);

    let carved = run(source, &free_map(), &[]);

    assert_eq!(carved.entries.len(), 1);
    assert!(carved.warnings[0].contains("1 zone"));
}

#[test]
fn hostile_headers_do_not_panic() {
    let heads: [&[u8]; 7] = [
        &[0xFF, 0xD8, 0xFF, 0xDA, 0xFF, 0xFF],
        b"\x89PNG\r\n\x1a\n\xFF\xFF\xFF\xFFIDAT",
        b"GIF89a\xFF\xFF\xFF\xFF\xFF\xFF\xFF",
        b"RIFF\xFF\xFF\xFF\xFFAVI ",
        b"\0\0\0\x01ftyp\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF",
        b"PK\x03\x04PK\x05\x06\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF",
        b"%PDF-",
    ];
    let files: Vec<_> = heads
        .iter()
        .enumerate()
        .map(|(i, h)| (i * 4, h.to_vec()))
        .collect();

    let carved = run(Cursor::new(image(&files)), &free_map(), &[]);

    assert!(carved.entries.is_empty(), "{:?}", found(&carved));
}
