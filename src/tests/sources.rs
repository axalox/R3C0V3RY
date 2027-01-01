use std::io::{Cursor, Read, Seek, SeekFrom};

use crate::detect::{Other, detect};
use crate::partitions::Window;
#[cfg(windows)]
use crate::partitions::{Span, parse_layout};
use crate::scan::Volume;
use crate::volume::Disk;

fn image_with(at: usize, mark: &[u8]) -> Vec<u8> {
    let mut image = vec![0; 1 << 20];
    image[at..at + mark.len()].copy_from_slice(mark);
    image
}

fn verdict(image: Vec<u8>) -> Option<Other> {
    detect(&mut Disk::new(Cursor::new(image))).unwrap()
}

#[test]
fn recognises_other_formats() {
    let xfs = image_with(0, b"XFSB");
    let btrfs = image_with(0x10040, b"_BHRfS_M");
    let luks = image_with(0, b"LUKS\xba\xbe");

    assert_eq!(verdict(xfs), Some(Other::Carvable("XFS")));
    assert_eq!(verdict(btrfs), Some(Other::Carvable("Btrfs")));
    assert_eq!(verdict(luks), Some(Other::Refused("LUKS (chiffré)")));
    assert_eq!(verdict(vec![0; 4096]), None);
}

#[test]
fn refuses_encrypted_volumes_by_name() {
    let error = Volume::open(Cursor::new(image_with(0, b"LUKS\xba\xbe")));
    assert!(error.err().unwrap().to_string().contains("LUKS"));
}

#[test]
fn carves_signature_only_formats_even_without_deep_scan() {
    let mut image = image_with(0, b"XFSB");
    let png = super::carve::png();
    image[8192..8192 + png.len()].copy_from_slice(&png);

    let mut volume = Volume::open(Cursor::new(image)).unwrap();
    let report = volume.scan(false, &mut |_, _, _| true).unwrap();

    assert_eq!(report.entries.len(), 1);
    assert!(report.warnings[0].contains("XFS"));
}

#[test]
fn reads_only_inside_the_partition() {
    let mut window = Window::new(Cursor::new((0..100u8).collect::<Vec<_>>()), 10, 5);
    let mut read = Vec::new();
    window.read_to_end(&mut read).unwrap();
    assert_eq!(read, [10, 11, 12, 13, 14]);
    assert_eq!(window.seek(SeekFrom::End(0)).unwrap(), 5);
}

#[cfg(windows)]
#[test]
fn lists_partitions_from_the_drive_layout() {
    let mut data = vec![0u8; 48 + 2 * 144];
    data[4] = 2;
    for (i, (offset, length)) in [(1u64 << 20, 64u64 << 20), (65 << 20, 1 << 20)]
        .into_iter()
        .enumerate()
    {
        let at = 48 + i * 144;
        data[at + 8..at + 16].copy_from_slice(&offset.to_le_bytes());
        data[at + 16..at + 24].copy_from_slice(&length.to_le_bytes());
        data[at + 24] = i as u8 + 1;
    }
    let span = Span {
        disk: 3,
        offset: 1 << 20,
        length: 64 << 20,
    };
    // La petite partition réservée est ignorée.
    assert_eq!(parse_layout(&data, 3), [(1, span)]);
    assert!(span.overlaps(&span));
    assert!(!span.overlaps(&Span { disk: 2, ..span }));
}
