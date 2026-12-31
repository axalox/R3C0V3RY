use std::io::{Cursor, Read, Seek, SeekFrom};

use image::{ImageFormat, Rgba, RgbaImage};

use super::pattern;
use crate::entry_reader::EntryReader;
use crate::preview::{Kind, picture, text};
use crate::preview_view::{Panel, Shown};
use crate::volume::{Content, Disk, Entry, Extent, Health};

fn entry(health: Health, content: Content) -> Entry {
    Entry {
        name: "a.txt".into(),
        path: String::new(),
        modified: 0,
        health,
        content,
    }
}

fn scattered(size: u64, initialized: u64) -> Content {
    Content::Extents {
        list: vec![
            Extent {
                offset: Some(1024),
                len: 512,
            },
            Extent {
                offset: Some(0),
                len: 512,
            },
        ],
        size,
        initialized,
    }
}

fn reader(entry: &Entry) -> std::io::Result<EntryReader<Cursor<Vec<u8>>>> {
    EntryReader::new(Disk::new(Cursor::new(pattern(8192))), entry, 8192)
}

fn read(content: Content) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader(&entry(Health::Good, content))?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let image = RgbaImage::from_pixel(width, height, Rgba([200, 100, 50, 255]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).unwrap();
    bytes.into_inner()
}

#[test]
fn reads_across_extents() {
    let disk = pattern(8192);
    let bytes = read(scattered(1000, 1000)).unwrap();
    assert_eq!(bytes, [&disk[1024..1536], &disk[..488]].concat());
}

#[test]
fn seeks_anywhere_in_a_scattered_file() {
    let disk = pattern(8192);
    let mut reader = reader(&entry(Health::Good, scattered(1000, 1000))).unwrap();
    let mut part = [0; 4];
    reader.seek(SeekFrom::Start(510)).unwrap();
    reader.read_exact(&mut part).unwrap();
    assert_eq!(part, [disk[1534], disk[1535], disk[0], disk[1]]);
    reader.seek(SeekFrom::End(-4)).unwrap();
    reader.read_exact(&mut part).unwrap();
    assert_eq!(part, disk[484..488]);
    assert_eq!(reader.read(&mut part).unwrap(), 0);
}

#[test]
fn zeroes_what_was_never_written() {
    let bytes = read(scattered(1000, 10)).unwrap();
    assert_eq!(bytes[10..], [0; 990]);
}

#[test]
fn reads_resident_content() {
    let content = Content::Resident(b"bonjour".to_vec());
    assert_eq!(read(content).unwrap(), b"bonjour");
}

#[test]
fn refuses_unreadable_entries() {
    assert!(read(Content::Unavailable { size: 4 }).is_err());
    let lost = entry(Health::Overwritten, Content::Resident(vec![1]));
    assert!(reader(&lost).is_err());
    let outside = Content::Extents {
        list: vec![Extent {
            offset: Some(1 << 30),
            len: 512,
        }],
        size: 4,
        initialized: 4,
    };
    assert!(read(outside).is_err());
}

#[test]
fn picks_the_preview_from_the_extension() {
    assert_eq!(Kind::of("Photo.JPG"), Some(Kind::Image));
    assert_eq!(Kind::of("notes.md"), Some(Kind::Text));
    assert_eq!(Kind::of("film.mkv"), Some(Kind::Video("video/x-matroska")));
    assert_eq!(Kind::of("a.MP3"), Some(Kind::Sound("audio/mpeg")));
    assert_eq!(Kind::of("a.pdf"), Some(Kind::Pdf));
    assert_eq!(Kind::of("a.docx"), Some(Kind::Office));
    assert_eq!(
        Kind::of("a.xls"),
        Some(Kind::Unsupported(
            "Ancien format Office (doc, xls, ppt) : pas d'aperçu."
        ))
    );
    assert_eq!(Kind::of("a.exe"), None);
    assert_eq!(Kind::of("txt"), None);
}

#[test]
fn decodes_an_image_as_bgra_and_reduces_it() {
    let small = picture(&png(3, 2)).unwrap();
    assert_eq!((small.width, small.height), (3, 2));
    assert_eq!(small.pixels.get_pixel(0, 0).0, [50, 100, 200, 255]);

    let large = picture(&png(2000, 500)).unwrap();
    assert_eq!((large.width, large.height), (2000, 500));
    assert_eq!(large.pixels.dimensions(), (1024, 256));
}

#[test]
fn reports_damaged_images() {
    assert!(picture(&pattern(4096)).is_err());
    assert!(picture(&[]).is_err());
    let whole = png(64, 64);
    assert!(picture(&whole[..whole.len() / 2]).is_err());
}

#[test]
fn decodes_usual_text_encodings() {
    let lines = |bytes: &[u8]| text(bytes, false).unwrap().lines;
    assert_eq!(lines("été\r\n\tb".as_bytes()), ["été", "    b"]);
    assert_eq!(lines(b"\xEF\xBB\xBFa"), ["a"]);
    assert_eq!(lines(b"\xFF\xFEa\0b\0"), ["ab"]);
    assert_eq!(lines(b"\xFE\xFF\0a\0b"), ["ab"]);
    assert_eq!(lines(b"\xE9t\xE9 \x80"), ["été €"]);
}

#[test]
fn keeps_utf8_when_the_limit_splits_a_character() {
    let bytes = &"éé".as_bytes()[..3];
    assert_eq!(text(bytes, true).unwrap().lines, ["é"]);
}

#[test]
fn rejects_binary_content_and_bounds_long_text() {
    assert!(text(&[0; 100], false).is_err());
    assert!(text(&pattern(1000), false).is_err());
    let long = text("x\n".repeat(600).as_bytes(), false).unwrap();
    assert_eq!((long.lines.len(), long.cut), (500, true));
    let wide = text("x".repeat(2500).as_bytes(), false).unwrap();
    assert_eq!((wide.lines[0].len(), wide.cut), (2000, true));
}

#[test]
fn ignores_the_result_of_an_outdated_request() {
    let mut panel = Panel::default();
    let first = panel.start(1);
    let second = panel.start(2);
    panel.finish(first, Shown::Message("ancien".into()));
    assert!(matches!(panel.shown(), Some(Shown::Loading)));
    panel.finish(second, Shown::Message("neuf".into()));
    assert!(matches!(panel.shown(), Some(Shown::Message(m)) if m == "neuf"));
    panel.clear();
    panel.finish(second, Shown::Loading);
    assert!(panel.shown().is_none());
}

#[test]
fn refuses_dimensions_too_large_before_allocating() {
    let image = RgbaImage::from_pixel(1, 1, Rgba([0, 0, 0, 255]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Bmp).unwrap();
    let mut bytes = bytes.into_inner();
    // Largeur et hauteur annoncées par l'en-tête d'un fichier abîmé.
    bytes[18..22].copy_from_slice(&16_000i32.to_le_bytes());
    bytes[22..26].copy_from_slice(&16_000i32.to_le_bytes());
    let message = picture(&bytes).unwrap_err();
    assert_eq!(message, "Image trop grande pour un aperçu.");
}
