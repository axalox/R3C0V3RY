//! Aperçus Office, PDF, vidéo et son sur des fichiers fabriqués en mémoire.

use std::io::{Cursor, Write};

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::media;
#[cfg(windows)]
use crate::media::rgba;
use crate::office;
use crate::pdf;
use crate::preview::duration;

fn archive(parts: &[(&str, &str)]) -> Cursor<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    Cursor::new(zip.finish().unwrap().into_inner())
}

fn lines(parts: &[(&str, &str)], name: &str) -> Vec<String> {
    office::text(archive(parts), name).unwrap().lines
}

#[test]
fn reads_the_text_of_a_word_document() {
    let xml = "<w:document><w:p><w:r><w:t>Été &amp; </w:t></w:r><w:r><w:t>&#x41;</w:t></w:r></w:p>\
               <w:p><w:r><w:t>fin</w:t></w:r></w:p></w:document>";
    assert_eq!(
        lines(&[("word/document.xml", xml)], "a.docx"),
        ["Été & A", "fin"]
    );
}

#[test]
fn ignores_tab_stop_definitions() {
    let xml =
        "<d><p><pPr><tabs><tab val=\"left\"/></tabs></pPr><r><t>a</t><tab/><t>b</t></r></p></d>";
    assert_eq!(lines(&[("word/document.xml", xml)], "a.docx"), ["a    b"]);
}

#[test]
fn separates_the_cells_of_inline_strings_and_open_sheets() {
    let sheet = "<worksheet><row><c t=\"inlineStr\"><is><t>a</t></is></c>\
                 <c t=\"inlineStr\"><is><t>b</t></is></c></row></worksheet>";
    let parts = [("xl/worksheets/sheet1.xml", sheet)];
    assert_eq!(lines(&parts, "a.xlsx"), ["a    b    "]);
    let ods = "<body><table-row><table-cell><p>a</p></table-cell>\
               <table-cell><p>b</p></table-cell></table-row></body>";
    assert_eq!(lines(&[("content.xml", ods)], "a.ods"), ["a    b    "]);
}

#[test]
fn falls_back_to_another_sheet() {
    let sheet = "<worksheet><row><c><v>7</v></c></row></worksheet>";
    let parts = [("xl/worksheets/sheet3.xml", sheet)];
    assert_eq!(lines(&parts, "a.xlsx"), ["7    "]);
}

#[test]
fn resolves_shared_strings_in_a_workbook() {
    let shared = "<sst><si><t>Nom</t></si><si><t>Total</t></si></sst>";
    let sheet = "<worksheet><row><c t=\"s\"><v>0</v></c><c t=\"s\"><v>1</v></c></row>\
                 <row><c><v>42</v></c></row></worksheet>";
    let parts = [
        ("xl/sharedStrings.xml", shared),
        ("xl/worksheets/sheet1.xml", sheet),
    ];
    assert_eq!(lines(&parts, "a.xlsx"), ["Nom    Total    ", "42    "]);
}

#[test]
fn orders_slides_by_number() {
    let slide = |text: &str| format!("<p:sld><a:p><a:t>{text}</a:t></a:p></p:sld>");
    let (second, tenth) = (slide("deux"), slide("dix"));
    let parts = [
        ("ppt/slides/slide10.xml", tenth.as_str()),
        ("ppt/slides/slide2.xml", second.as_str()),
    ];
    let shown = lines(&parts, "a.pptx");
    assert_eq!(shown[1], "deux");
    assert_eq!(shown[3], "dix");
}

#[test]
fn reads_the_text_of_an_open_document() {
    let xml = "<office:body><text:h>Titre</text:h><text:p>un<text:s/><text:span>deux</text:span></text:p></office:body>";
    assert_eq!(
        lines(&[("content.xml", xml)], "a.odt"),
        ["Titre", "un deux"]
    );
}

#[test]
fn bounds_what_it_decompresses() {
    let huge = format!("<d><t>{}</t></d>", "a".repeat(12 * 1024 * 1024));
    let shown = office::text(archive(&[("word/document.xml", &huge)]), "a.docx");
    assert!(shown.is_ok_and(|t| t.cut));
}

#[test]
fn reports_damaged_documents() {
    let whole = archive(&[("word/document.xml", "<t>a</t>")]).into_inner();
    let half = whole[..whole.len() / 2].to_vec();
    assert!(office::text(Cursor::new(half), "a.docx").is_err());
    assert!(office::text(archive(&[("autre", "x")]), "a.docx").is_err());
}

/// PDF minimal d'une page rouge, avec sa table des positions.
fn tiny_pdf() -> Vec<u8> {
    let content = "1 0 0 rg 0 0 200 100 re f";
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>".to_string(),
        format!(
            "<</Length {}>>\nstream\n{content}\nendstream",
            content.len()
        ),
    ];
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        write!(pdf, "{} 0 obj\n{object}\nendobj\n", i + 1).unwrap();
    }
    let table = pdf.len();
    write!(pdf, "xref\n0 5\n0000000000 65535 f \n").unwrap();
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap();
    }
    write!(
        pdf,
        "trailer\n<</Size 5/Root 1 0 R>>\nstartxref\n{table}\n%%EOF"
    )
    .unwrap();
    pdf
}

#[test]
fn renders_the_first_page_of_a_pdf() {
    let page = pdf::first_page(&tiny_pdf()).unwrap();
    assert_eq!(page.pages, 1);
    assert_eq!(page.picture.pixels.dimensions(), (1024, 512));
    // BGRA : rouge.
    assert_eq!(page.picture.pixels.get_pixel(500, 250).0, [0, 0, 255, 255]);
    assert!(pdf::first_page(b"%PDF-1.4 tronqu").is_err());
}

#[cfg(any(windows, feature = "media"))]
/// Une seconde de silence, 8 kHz, 8 bits, mono.
fn wav() -> Vec<u8> {
    let mut wav = b"RIFF".to_vec();
    wav.extend(8036u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    for half in [1u16, 1] {
        wav.extend(half.to_le_bytes());
    }
    for word in [8000u32, 8000] {
        wav.extend(word.to_le_bytes());
    }
    for half in [1u16, 8] {
        wav.extend(half.to_le_bytes());
    }
    wav.extend(b"data");
    wav.extend(8000u32.to_le_bytes());
    wav.extend([128; 8000]);
    wav
}

#[cfg(any(windows, feature = "media"))]
#[test]
fn measures_a_sound() {
    let bytes = wav();
    let size = bytes.len() as u64;
    let media = media::probe(Box::new(Cursor::new(bytes)), size, "audio/wav", false).unwrap();
    assert_eq!(media.seconds, 1);
    assert!(media.frame.is_none());
}

#[test]
fn reports_damaged_media() {
    let garbage = Cursor::new(vec![7; 4096]);
    assert!(media::probe(Box::new(garbage), 4096, "video/mp4", true).is_err());
}

#[cfg(windows)]
#[test]
fn converts_video_lines_to_opaque_rgba() {
    // Deux lignes d'un pixel, stockées de bas en haut.
    let image = rgba(&[1, 2, 3, 0, 4, 5, 6, 0], 1, 2, -4).unwrap();
    assert_eq!(image.into_raw(), [6, 5, 4, 255, 3, 2, 1, 255]);
    assert!(rgba(&[0; 4], 1, 2, 4).is_none());
}

#[test]
fn writes_durations() {
    assert_eq!(duration(65), "1:05");
    assert_eq!(duration(3605), "1:00:05");
}
