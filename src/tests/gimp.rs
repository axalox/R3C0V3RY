//! Aperçus GIMP et Scribus.

use std::io::{Cursor, Write};
use std::sync::atomic::AtomicBool;

use crate::preview::{Kind, Picture};
use crate::{scribus, xcf};

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// XCF version 3 : une image 2 × 1 et ses calques RVBA, `(x, encodage)`.
/// `compression` : 0 brute, 1 RLE, 2 zlib.
fn image(compression: u8, layers: &[(i32, &[u8])]) -> Vec<u8> {
    let layers: Vec<Layer> = layers
        .iter()
        .map(|&(x, data)| Layer {
            properties: words(&[15, 8, x as u32, 0]),
            data,
        })
        .collect();
    file(compression, &layers)
}

struct Layer<'a> {
    properties: Vec<u8>,
    data: &'a [u8],
}

/// Propriétés `(numéro, valeur)` ; `PROP_GROUP_ITEM` (29) n'a pas de valeur et
/// `PROP_ITEM_PATH` (30) en a un mot par niveau.
fn with_properties<'a>(properties: &[(u32, u32)], data: &'a [u8]) -> Layer<'a> {
    let mut bytes = Vec::new();
    for &(kind, value) in properties {
        bytes.extend(match kind {
            29 => words(&[29, 0]),
            30 => [words(&[30, value * 4]), vec![0; value as usize * 4]].concat(),
            _ => words(&[kind, 4, value]),
        });
    }
    Layer {
        properties: bytes,
        data,
    }
}

fn stack(layers: &[Layer]) -> Vec<u8> {
    file(0, layers)
}

fn file(compression: u8, layers: &[Layer]) -> Vec<u8> {
    let mut file = b"gimp xcf v003\0".to_vec();
    file.extend(words(&[2, 1, 0]));
    file.extend(words(&[17, 1]));
    file.push(compression);
    file.extend(words(&[0, 0]));
    let table = file.len();
    file.extend(vec![0; (layers.len() + 2) * 4]);
    for (index, layer) in layers.iter().enumerate() {
        let start = file.len() as u32;
        file[table + index * 4..][..4].copy_from_slice(&start.to_be_bytes());
        file.extend(words(&[2, 1, 1, 0]));
        file.extend(&layer.properties);
        file.extend(words(&[0, 0]));
        // Hiérarchie, masque, niveau puis tuile, à la suite.
        let hierarchy = file.len() as u32 + 8;
        file.extend(words(&[hierarchy, 0]));
        file.extend(words(&[2, 1, 4, hierarchy + 20, 0]));
        file.extend(words(&[2, 1, hierarchy + 36, 0]));
        file.extend_from_slice(layer.data);
    }
    file
}

const RAW: &[u8] = &[255, 0, 0, 255, 0, 0, 255, 255];

fn decode(file: Vec<u8>) -> Result<(Picture, String), String> {
    xcf::picture(Cursor::new(file), &AtomicBool::new(false))
}

fn pixels(file: Vec<u8>) -> (Vec<u8>, String) {
    let (picture, note) = decode(file).unwrap();
    assert_eq!((picture.width, picture.height), (2, 1));
    // BGRA.
    (picture.pixels.into_raw(), note)
}

#[test]
fn decodes_the_three_tile_encodings() {
    let expected = [0, 0, 255, 255, 255, 0, 0, 255];
    assert_eq!(pixels(image(0, &[(0, RAW)])).0, expected);
    // Un flux par octet : rouge, vert, bleu puis alpha.
    let rle = [254, 255, 0, 1, 0, 254, 0, 255, 1, 255];
    assert_eq!(pixels(image(1, &[(0, &rle)])).0, expected);
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    zlib.write_all(RAW).unwrap();
    assert_eq!(
        pixels(image(2, &[(0, &zlib.finish().unwrap())])).0,
        expected
    );
}

#[test]
fn stacks_layers_top_first_and_clips_them() {
    let green: &[u8] = &[0, 255, 0, 255, 0, 255, 0, 255];
    let (shown, note) = pixels(image(0, &[(1, green), (0, RAW)]));
    assert_eq!(shown, [0, 0, 255, 255, 0, 255, 0, 255]);
    assert_eq!(note, "Image GIMP · 2 × 1");
}

#[test]
fn clips_a_layer_at_a_negative_offset() {
    let (shown, _) = pixels(image(0, &[(-1, RAW)]));
    assert_eq!(shown, [255, 0, 0, 255, 0, 0, 0, 0]);
}

#[test]
fn marks_an_image_with_an_unreadable_tile() {
    // Répétition plus longue que la tuile.
    let overlong = [126, 9];
    let (_, note) = pixels(image(1, &[(0, &overlong)]));
    assert!(note.ends_with("incomplète"));
}

#[test]
fn drops_a_layer_of_the_wrong_colour_mode() {
    let mut file = image(0, &[(0, RAW), (0, RAW)]);
    // Type « indexé » pour le second calque d'une image RVB.
    let second = u32::from_be_bytes(file[47..51].try_into().unwrap()) as usize;
    file[second + 8..second + 12].copy_from_slice(&5u32.to_be_bytes());
    let (shown, note) = pixels(file);
    assert_eq!(shown[..4], [0, 0, 255, 255]);
    assert!(note.ends_with("incomplète"));
}

#[test]
fn multiplies_and_does_not_paint_group_members_twice() {
    // Calque multiplié gris moyen sur du blanc : le gris.
    let gray: &[u8] = &[128, 128, 128, 255, 128, 128, 128, 255];
    let white: &[u8] = &[255; 8];
    let multiply = with_properties(&[(7, 3)], gray);
    let (shown, _) = pixels(stack(&[multiply, with_properties(&[], white)]));
    assert_eq!(shown[..4], [128, 128, 128, 255]);
    // Groupe à demi opaque (ses pixels) puis son membre (chemin à deux niveaux).
    let group = with_properties(&[(29, 0), (6, 128)], RAW);
    let member = with_properties(&[(30, 2)], RAW);
    let (shown, _) = pixels(stack(&[group, member]));
    assert_eq!(shown[3], 128);
}

#[test]
fn stops_composing_when_the_preview_is_abandoned() {
    let file = Cursor::new(image(0, &[(0, RAW)]));
    assert!(xcf::picture(file, &AtomicBool::new(true)).is_err());
}

#[test]
fn refuses_damaged_images() {
    let whole = image(0, &[(0, RAW)]);
    let open = |bytes: Vec<u8>| decode(bytes).map(|_| ());
    assert!(open(whole[..40].to_vec()).is_err());
    assert!(open(b"autre chose".to_vec()).is_err());
    // Dimensions démesurées.
    let mut huge = whole.clone();
    huge[14..18].copy_from_slice(&100_000u32.to_be_bytes());
    assert!(open(huge).is_err());
    // Pointeur de calque hors du fichier.
    let mut lost = whole.clone();
    lost[43..47].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(open(lost).is_err());
    // Une liste de calques qui ne finit pas.
    let mut endless = whole[..43].to_vec();
    endless.extend(words(&vec![14; 2000]));
    assert!(open(endless).is_err());
}

const PAGES: &str = r#"<?xml version="1.0"?><SCRIBUSUTF8NEW><DOCUMENT>
<MASTEROBJECT><StoryText><ITEXT CH="gabarit"/></StoryText></MASTEROBJECT>
<PAGEOBJECT OwnPage="1" YPOS="900"><StoryText><ITEXT CH="deux"/><trail/></StoryText></PAGEOBJECT>
<PAGEOBJECT OwnPage="0" YPOS="400"><StoryText><ITEXT CH="bas &amp; fin"/><para/><ITEXT CH="a"/><tab/><ITEXT CH="b"/></StoryText></PAGEOBJECT>
<PAGEOBJECT OwnPage="0" YPOS="100"><StoryText><ITEXT CH="haut"/><breakline/><ITEXT CH="suite"/></StoryText></PAGEOBJECT>
</DOCUMENT></SCRIBUSUTF8NEW>"#;

#[test]
fn reads_scribus_frames_in_reading_order() {
    assert_eq!(Kind::of("a.sla"), Some(Kind::Scribus));
    assert_eq!(Kind::of("A.SLA.GZ"), Some(Kind::Scribus));
    let expected = [
        "— Page 1 —",
        "haut",
        "suite",
        "bas & fin",
        "a    b",
        "— Page 2 —",
        "deux",
    ];
    let shown = scribus::text(Cursor::new(PAGES.as_bytes())).unwrap();
    assert_eq!(shown.lines, expected);
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(PAGES.as_bytes()).unwrap();
    let shown = scribus::text(Cursor::new(gzip.finish().unwrap())).unwrap();
    assert_eq!(shown.lines, expected);
}

#[test]
fn separates_frames_of_older_scribus_files() {
    let old = r#"<SCRIBUSUTF8NEW><PAGEOBJECT OwnPage="0" YPOS="1"><ITEXT CH="un"/></PAGEOBJECT>
<PAGEOBJECT OwnPage="1" YPOS="1"><ITEXT CH="deux"/></PAGEOBJECT></SCRIBUSUTF8NEW>"#;
    let shown = scribus::text(Cursor::new(old.as_bytes())).unwrap();
    assert_eq!(shown.lines, ["— Page 1 —", "un", "— Page 2 —", "deux"]);
}

#[test]
fn keeps_what_a_damaged_scribus_file_still_holds() {
    let half = &PAGES[..PAGES.find("haut").unwrap() - 10];
    let shown = scribus::text(Cursor::new(half.as_bytes())).unwrap();
    assert!(shown.lines.iter().any(|l| l == "deux"));
    assert!(scribus::text(Cursor::new(b"<html/>".as_slice())).is_err());
}
