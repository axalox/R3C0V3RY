//! Documents ArtCraft, réduits à ce que les lecteurs utilisent.

use std::io::{Cursor, Write};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::craft::{Content, Craft, show};
use crate::preview::Kind;

fn png() -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::RgbaImage::new(3, 2)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn read(name: &str, bytes: &[u8]) -> Result<Content, String> {
    let Some(Kind::Craft(craft)) = Kind::of(name) else {
        panic!("format non reconnu : {name}");
    };
    show(Cursor::new(bytes.to_vec()), craft)
}

fn lines(name: &str, bytes: &[u8]) -> Vec<String> {
    match read(name, bytes) {
        Ok(Content::Text(text)) => text.lines,
        Ok(Content::Image(..)) => panic!("{name} : image au lieu d'un texte"),
        Err(error) => panic!("{name} : {error}"),
    }
}

fn is_picture(name: &str, bytes: &[u8]) -> bool {
    matches!(read(name, bytes), Ok(Content::Image(p, _)) if p.pixels.dimensions() == (3, 2))
}

#[test]
fn recognises_every_artcraft_extension() {
    for (name, craft) in [
        ("a.drawcraft", Craft::Vector),
        ("A.PCRAFT", Craft::Photo),
        ("a.scraftz", Craft::Sound),
        ("a.mcmat", Craft::Material),
    ] {
        assert_eq!(Kind::of(name), Some(Kind::Craft(craft)));
    }
}

#[test]
fn shows_the_picture_stored_in_the_document() {
    let png = png();
    for (name, member) in [
        ("a.pcraft", "composite/preview.png"),
        ("a.pcraft", "thumb.png"),
        ("a.designcraft", "preview.png"),
        ("a.figcraft", "thumbnail.png"),
        ("a.sc", "cache/thumbnail.png"),
    ] {
        assert!(is_picture(name, &zip(&[(member, &png)])), "{member}");
    }
    let data = STANDARD.encode(&png);
    let film = format!(r#"{{"thumbnail":{{"data":"{data}"}},"project":{{}}}}"#);
    assert!(is_picture("a.fcproj", film.as_bytes()));
}

#[test]
fn finds_the_vector_preview_inline_after_the_json_and_compressed() {
    let png = png();
    let inline = format!(r#"{{"preview":{{"data":"{}"}}}}"#, STANDARD.encode(&png));
    assert!(is_picture("a.vectorcraft", inline.as_bytes()));
    // La vignette transparente est posée sur fond blanc.
    let Ok(Content::Image(shown, _)) = read("a.vectorcraft", inline.as_bytes()) else {
        panic!("image attendue");
    };
    assert_eq!(shown.pixels.get_pixel(0, 0).0, [255; 4]);
    let mut blob = format!(r#"{{"preview":{{"blob":[2,{}]}}}}"#, png.len()).into_bytes();
    blob.extend(b"\n\0VCBLOBS\0xx");
    blob.extend(&png);
    assert!(is_picture("a.vectorcraft", &blob));
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(&blob).unwrap();
    assert!(is_picture("a.vectorcraft", &gzip.finish().unwrap()));
    // Position hors du fichier.
    let lost = br#"{"preview":{"blob":[18446744073709551615,9]}}"#;
    assert!(read("a.vectorcraft", lost).is_err());
}

#[test]
fn reads_slides_and_pages_in_order() {
    let deck = br#"{"presentation":{"slides":[
        {"shapes":[{"text":{"paragraphs":[{"runs":[{"text":"Bon"},{"text":"jour"}]}]}}]},
        {"shapes":[{"children":[{"text":{"paragraphs":[{"runs":[{"text":"fin"}]}]}}]}]}],
        "masters":[{"shapes":[{"text":"gabarit"}]}]}}"#;
    assert_eq!(
        lines("a.deckcraft", &zip(&[("presentation.json", deck)])),
        ["— Diapositive 1 —", "Bonjour", "— Diapositive 2 —", "fin"]
    );
    // Le second nœud se contient lui-même.
    let figma = br#"{"pages":[1,3],"nodes":{"1":{"children":[2]},
        "2":{"characters":"un","children":[2]},"3":{"children":[4]},"4":{"characters":"deux"}}}"#;
    assert_eq!(
        lines("a.figcraft", &zip(&[("document.json", figma)])),
        ["— Page 1 —", "un", "— Page 2 —", "deux"]
    );
    let design = br#"{"stories":{"13":{"text":"suite"},"9":{"text":"article"}}}"#;
    assert_eq!(
        lines("a.designcraft", &zip(&[("document.json", design)])),
        ["article", "suite"]
    );
}

#[test]
fn outlines_the_other_documents() {
    let session = br#"{"tracks":[{"name":"Voix","active_playlist":0,
        "playlists":[{"clips":[{"name":"prise 1"}]}]}]}"#;
    let expected = ["Piste : Voix", "  prise 1"];
    assert_eq!(lines("a.scraft", session), expected);
    assert_eq!(lines("a.scraftz", &zip(&[("s.scraft", session)])), expected);
    let film = br#"{"project":{"root":{"children":[{"Bin":{"name":"Rushes"}}]},
        "items":{"8":{"name":"Montage","kind":{"Sequence":{}}}}}}"#;
    assert_eq!(
        lines("a.fcproj", film),
        ["Chutier : Rushes", "Séquence : Montage"]
    );
    let effect = br#"{"items":{"2":{"name":"Titre","kind":{"type":"Comp",
        "layers":[{"name":"Calque","props":{"v":{"text":"Bonjour"}}}]}}}}"#;
    assert_eq!(
        lines("a.ecproj", effect),
        ["Composition : Titre", "  Calque", "Bonjour"]
    );
    let animation =
        br#"{"document":{"scenes":[{"name":"S","timeline":{"layers":[{"name":"C"}]}}]}}"#;
    assert_eq!(
        lines("a.anicraft", animation),
        ["Scène : S", "  Calque : C"]
    );
    let texture = br#"{"texture_sets":[{"name":"Cube"}],"layers":{"1":{"name":"Acier"}}}"#;
    assert_eq!(
        lines("a.tcraft", &zip(&[("project.json", texture)])),
        ["Jeu de textures : Cube", "Calque : Acier"]
    );
    let solid = br#"{"features":[{"name":"Esquisse"}]}"#;
    assert_eq!(
        lines("a.sc", &zip(&[("document.json", solid)])),
        ["Esquisse"]
    );
    // Un `.sc` d'un autre logiciel reste un texte.
    assert_eq!(lines("a.sc", b"SinOsc.ar(440)"), ["SinOsc.ar(440)"]);
    let grid = br#"{"sheets":[{"name":"F1","cells":{"bands":{"0":{"rows":{"0":
        {"1":{"value":{"v":2.5}},"0":{"value":{"v":"Total"}}}}}}}}]}"#;
    assert_eq!(lines("a.scjson", grid), ["— F1 —", "Total    2.5"]);
}

#[test]
fn lists_material_graphs_and_drawing_texts() {
    let sbs = br#"<package><identifier v="paquet"/><content><graph><identifier v="Brique"/>
        <paraminputs><paraminput><identifier v="usure"/></paraminput></paraminputs></graph></content></package>"#;
    let expected = ["Graphe : Brique", "  Paramètre : usure"];
    assert_eq!(lines("a.sbs", sbs), expected);
    assert_eq!(lines("a.mcraft", &zip(&[("package.sbs", sbs)])), expected);
    let dxf = b"0\nMTEXT\n8\ncalque\n3\nSalle \n1\nde bain\\Pau fond\n0\nLINE\n1\nnon\n0\nTEXT\n1\n\xC9tage\n";
    assert_eq!(lines("a.dxf", dxf), ["Salle de bain", "au fond", "Étage"]);
}

#[test]
fn lists_a_catalogue_a_stencil_and_nested_bins() {
    let catalog = br#"{"catalog":{"albums":{"1":{"name":"Vacances"}},
        "photos":{"1":{"source":{"path":"C:/photos/a.jpg"},"file_name":"a.jpg"}}}}"#;
    assert_eq!(
        lines("catalog.snap", catalog),
        ["Album : Vacances", "C:/photos/a.jpg"]
    );
    assert_eq!(Kind::of("autre.snap"), None);
    let stencil = br#"{"layers":[{"name":"Coupe"}],"shapes":[{"text":{"text":"Sortie"}}]}"#;
    assert_eq!(
        lines("a.stencilcraft", stencil),
        ["Calque : Coupe", "Sortie"]
    );
    let film = br#"{"project":{"root":{"children":[{"Bin":{"name":"A","children":[{"Bin":{"name":"B"}}]}}]}}}"#;
    assert_eq!(lines("a.fcproj", film), ["Chutier : A", "Chutier : B"]);
}

#[test]
fn reads_the_office_variants_artcraft_registers() {
    let word =
        br#"<w:document><w:body><w:p><w:r><w:t>Modele</w:t></w:r></w:p></w:body></w:document>"#;
    for name in ["a.docm", "a.dotx", "a.dotm"] {
        assert_eq!(Kind::of(name), Some(Kind::Office));
        let file = Cursor::new(zip(&[("word/document.xml", word)]));
        assert_eq!(crate::office::text(file, name).unwrap().lines, ["Modele"]);
    }
}

#[test]
fn explains_damaged_or_empty_documents() {
    // Trop d'objets pour tenir sans risque en mémoire.
    let crowd = format!("{{\"tracks\":[{}{{}}]}}", "{},".repeat(200_001));
    assert!(read("a.scraft", crowd.as_bytes()).is_err());
    let whole = zip(&[("preview.png", &png())]);
    assert!(read("a.designcraft", &whole[..whole.len() / 2]).is_err());
    assert!(read("a.pcraft", &zip(&[("manifest.json", b"{}")])).is_err());
    assert!(read("a.deckcraft", &zip(&[("autre", b"x")])).is_err());
    assert!(read("a.ecproj", b"{\"items\":{").is_err());
    assert!(read("a.anicraft", b"{}").is_err());
    assert!(read("a.tcraft", b"").is_err());
    // Un arbre trop profond est refusé, sans déborder la pile.
    assert!(read("a.scraft", "[".repeat(100_000).as_bytes()).is_err());
    // Une entrée qui se décompresse au-delà de la limite.
    let bomb = vec![b' '; 33 * 1024 * 1024];
    assert!(read("a.deckcraft", &zip(&[("presentation.json", &bomb)])).is_err());
    // Une vignette abîmée laisse la place au texte.
    let design = br#"{"stories":{"1":{"text":"reste"}}}"#;
    let broken = zip(&[("preview.png", b"abc"), ("document.json", design)]);
    assert_eq!(lines("a.designcraft", &broken), ["reste"]);
}
