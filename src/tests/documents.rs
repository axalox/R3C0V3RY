//! Aperçus des livres numériques et des formats de logiciels libres.

use std::io::{Cursor, Write};

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::preview::Kind;
use crate::{ebook, mobi, office, packed, rtf, svg};

fn archive(parts: &[(&str, &[u8])]) -> Cursor<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    Cursor::new(zip.finish().unwrap().into_inner())
}

fn png(red: u8) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([red, 0, 0, 255]));
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

#[test]
fn recognises_the_new_extensions() {
    assert_eq!(Kind::of("a.epub"), Some(Kind::Epub));
    assert_eq!(Kind::of("A.FB2.ZIP"), Some(Kind::FictionBook));
    assert_eq!(Kind::of("a.azw3"), Some(Kind::Mobi));
    assert_eq!(Kind::of("a.FCStd"), Some(Kind::Packed));
    assert_eq!(Kind::of("a.fodt"), Some(Kind::Office));
    assert!(matches!(Kind::of("a.cbr"), Some(Kind::Unsupported(_))));
    assert_eq!(Kind::of("a.XCF"), Some(Kind::Gimp));
}

fn epub(encryption: Option<&str>) -> Cursor<Vec<u8>> {
    let container = br#"<container><rootfile full-path="OPS/book.opf"/></container>"#;
    let opf = br#"<package><metadata><dc:title>Le Livre</dc:title></metadata>
        <manifest><item id="b" href="text/b%20b.xhtml"/><item id="a" href="text/a.xhtml"/></manifest>
        <spine><itemref idref="a"/><itemref idref="b"/></spine></package>"#;
    let first =
        b"<html><head><title>x</title></head><body><p>Un&nbsp;d&eacute;but</p></body></html>";
    let mut parts: Vec<(&str, &[u8])> = vec![
        ("META-INF/container.xml", container),
        ("OPS/book.opf", opf),
        ("OPS/text/a.xhtml", first),
        (
            "OPS/text/b b.xhtml",
            b"<body><p>Puis\n   la   suite</p></body>",
        ),
    ];
    if let Some(e) = encryption {
        parts.push(("META-INF/encryption.xml", e.as_bytes()));
    }
    archive(&parts)
}

#[test]
fn reads_an_epub_in_reading_order() {
    let lines = ebook::epub(epub(None)).unwrap().lines;
    assert_eq!(lines, ["Le Livre", "Un\u{a0}début", "Puis la suite"]);
}

#[test]
fn distinguishes_protected_books_from_obfuscated_fonts() {
    let font = r#"<e><CipherReference URI="OPS/font.otf"/></e>"#;
    assert!(ebook::epub(epub(Some(font))).is_ok());
    let chapter = r#"<e><CipherReference URI="OPS/text/a.xhtml"/></e>"#;
    assert!(
        ebook::epub(epub(Some(chapter)))
            .unwrap_err()
            .contains("DRM")
    );
}

#[test]
fn reads_a_cyrillic_fiction_book_and_ignores_binaries() {
    let mut xml =
        br#"<?xml version="1.0" encoding="windows-1251"?><FictionBook><body><p>"#.to_vec();
    xml.extend([0xCF, 0xF0, 0xE8]);
    xml.extend(b"</p></body><binary>AAAA</binary></FictionBook>");
    let lines = ebook::fiction(Cursor::new(xml.clone())).unwrap().lines;
    assert_eq!(lines, ["При"]);
    let zipped = ebook::fiction(archive(&[("livre.fb2", &xml)])).unwrap();
    assert_eq!(zipped.lines, ["При"]);
}

/// Livre PalmDB d'un seul enregistrement de texte.
fn book(compression: u16, encryption: u16, text: &[u8]) -> Cursor<Vec<u8>> {
    let mut bytes = vec![0; 78];
    bytes[60..68].copy_from_slice(b"BOOKMOBI");
    bytes[76..78].copy_from_slice(&2u16.to_be_bytes());
    for offset in [94u32, 118] {
        bytes.extend(offset.to_be_bytes());
        bytes.extend([0; 4]);
    }
    let mut header = [0; 16];
    header[0..2].copy_from_slice(&compression.to_be_bytes());
    header[8..10].copy_from_slice(&1u16.to_be_bytes());
    header[12..14].copy_from_slice(&encryption.to_be_bytes());
    bytes.extend(header);
    // En-tête « MOBI », ici réduit à sa signature et sa longueur.
    bytes.extend(b"MOBI");
    bytes.extend(8u32.to_be_bytes());
    bytes.extend(text);
    Cursor::new(bytes)
}

#[test]
fn decompresses_palmdoc_text() {
    let mut out = Vec::new();
    // « abc », reprise de 3 octets à la distance 3, puis espace + « d ».
    mobi::palmdoc(&[b'a', b'b', b'c', 0x80, 0x18, 0xE4], &mut out).unwrap();
    assert_eq!(out, b"abcabc d");
    let lines = mobi::text(book(2, 0, b"<p>Bonjour</p>")).unwrap().lines;
    assert_eq!(lines, ["Bonjour"]);
}

#[test]
fn keeps_the_lines_of_a_plain_palmdoc_book() {
    let mut bytes = book(1, 0, b"un\ndeux").into_inner();
    bytes[60..68].copy_from_slice(b"TEXtREAd");
    // Un PalmDOC n'a pas d'en-tête « MOBI ».
    bytes[110..114].fill(0);
    let lines = mobi::text(Cursor::new(bytes)).unwrap().lines;
    assert_eq!(lines, ["un", "deux"]);
}

#[test]
fn honours_the_code_page_of_an_rtf_document() {
    let rtf = br"{\rtf1\ansi\ansicpg1251 \'cf\'f0\'e8}";
    assert_eq!(rtf::text(rtf).unwrap().lines, ["При"]);
}

#[test]
fn keeps_the_text_read_before_a_broken_tag() {
    let flat = "<body><p>lu</p><p></x></body>";
    let shown = office::text(Cursor::new(flat.as_bytes()), "a.fodt").unwrap();
    assert_eq!((shown.lines, shown.cut), (vec!["lu".to_string()], true));
}

/// Autant de groupes transparents imbriqués qu'accepté : chacun a son calque.
#[test]
fn renders_the_deepest_accepted_svg_on_a_small_stack() {
    let levels = svg::MAX_DEPTH - 2;
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{}<rect width="10" height="10"/>{}</svg>"#,
        r#"<g opacity="0.9">"#.repeat(levels),
        "</g>".repeat(levels)
    );
    let worker = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(move || svg::picture(svg.as_bytes()).is_some());
    assert!(worker.unwrap().join().unwrap());
}

#[test]
fn refuses_protected_and_damaged_books() {
    assert!(mobi::text(book(2, 2, b"x")).unwrap_err().contains("DRM"));
    assert!(
        mobi::text(book(17480, 0, b"x"))
            .unwrap_err()
            .contains("HUFF")
    );
    // Reprise avant le début du texte.
    assert!(mobi::text(book(2, 0, &[0x80, 0x18])).is_err());
    assert!(mobi::text(Cursor::new(vec![0; 40])).is_err());
}

#[test]
fn reads_the_text_of_an_rtf_document() {
    let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\*\generator x;}\f0 \'c9t\u233?\par\uc0 \u8364 fin\{\}}";
    let lines = rtf::text(rtf).unwrap().lines;
    assert_eq!(lines, ["Été", "€fin{}"]);
}

#[test]
fn survives_hostile_rtf() {
    let deep = [b"{\\rtf1".to_vec(), vec![b'{'; 100_000]].concat();
    assert!(rtf::text(&deep).is_err());
    assert!(rtf::text(br"{\rtf1 a\bin999999 b}").is_ok_and(|t| t.cut));
    assert!(rtf::text(br"{\rtf1 a\'").is_ok_and(|t| t.cut));
    assert!(rtf::text(b"autre").is_err());
}

#[test]
fn reads_flat_and_abiword_documents() {
    let flat = "<d><meta><p>secret</p></meta><body><text><p>visible</p></text></body></d>";
    let shown = office::text(Cursor::new(flat.as_bytes()), "a.fodt").unwrap();
    assert_eq!(shown.lines, ["visible"]);
    let abw = b"<abiword><metadata><m>x</m></metadata><section><p><c>un </c><c>deux</c></p></section></abiword>";
    let shown = office::text(Cursor::new(&abw[..]), "a.abw").unwrap();
    assert_eq!(shown.lines, ["un deux"]);
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(abw).unwrap();
    let shown = office::text(Cursor::new(gzip.finish().unwrap()), "a.zabw").unwrap();
    assert_eq!(shown.lines, ["un deux"]);
}

#[test]
fn shows_the_first_comic_page_in_natural_order() {
    let (two, ten) = (png(200), png(10));
    let comic = archive(&[
        ("p10.png", &ten),
        ("p2.png", &two),
        ("__MACOSX/a.png", &ten),
    ]);
    let (picture, note) = packed::picture(comic, "a.cbz").unwrap();
    assert_eq!(picture.pixels.get_pixel(0, 0).0, [0, 0, 200, 255]);
    assert_eq!(note, "Première page sur 2");
}

#[test]
fn explains_a_missing_thumbnail() {
    let error = packed::picture(archive(&[("Document.xml", b"x")]), "a.FCStd").unwrap_err();
    assert!(error.contains("image d'aperçu"));
    let kra = archive(&[("preview.png", &png(1))]);
    assert!(packed::picture(kra, "a.kra").is_ok());
}

#[test]
fn renders_svg_without_reading_local_files() {
    let file = std::env::temp_dir().join(format!("r3c0v3ry-svg-{}.png", std::process::id()));
    std::fs::write(&file, png(200)).unwrap();
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image width="10" height="10" href="{}"/></svg>"#,
        file.display().to_string().replace('\\', "/")
    );
    let picture = svg::picture(svg.as_bytes()).unwrap();
    std::fs::remove_file(file).unwrap();
    // Fond blanc : l'image locale n'a pas été chargée.
    assert_eq!(picture.pixels.get_pixel(500, 500).0, [255; 4]);
}

#[test]
fn refuses_hostile_svg() {
    let deep = format!("<svg>{}", "<g>".repeat(100_000));
    assert!(svg::picture(deep.as_bytes()).is_none());
    assert!(svg::picture(b"pas un dessin").is_none());
}
