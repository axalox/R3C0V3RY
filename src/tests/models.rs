//! Fichiers 3D réduits au minimum.

use std::io::{Cursor, Write};
use std::sync::atomic::AtomicBool;

use base64::Engine;

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::craft::Content;
use crate::models::{Model, show};
use crate::preview::Kind;

fn read(name: &str, bytes: &[u8]) -> Result<Content, String> {
    let Some(Kind::Model(model)) = Kind::of(name) else {
        panic!("format non reconnu : {name}");
    };
    let size = bytes.len() as u64;
    show(
        Cursor::new(bytes.to_vec()),
        size,
        model,
        &AtomicBool::new(false),
    )
}

/// La note d'une image où quelque chose est dessiné.
fn drawn(name: &str, bytes: &[u8]) -> String {
    match read(name, bytes) {
        Ok(Content::Image(picture, note)) => {
            assert!(picture.pixels.pixels().any(|p| p.0[3] > 0), "{name} : vide");
            note
        }
        Ok(Content::Text(text)) => panic!("{name} : texte {:?}", text.lines),
        Err(error) => panic!("{name} : {error}"),
    }
}

fn lines(name: &str, bytes: &[u8]) -> Vec<String> {
    match read(name, bytes) {
        Ok(Content::Text(text)) => text.lines,
        Ok(Content::Image(..)) => panic!("{name} : image"),
        Err(error) => panic!("{name} : {error}"),
    }
}

#[test]
fn recognises_models_and_blender_backups() {
    for name in ["a.blend", "a.blend1", "A.BLEND32"] {
        assert_eq!(Kind::of(name), Some(Kind::Model(Model::Blend)));
    }
    assert_eq!(Kind::of("a.blender"), None);
    assert!(matches!(Kind::of("a.max"), Some(Kind::Unsupported(_))));
}

const OBJ: &[u8] = b"v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1/1 2/2 3/3 4/4\nf -4 -3 -2\n";

#[test]
fn draws_text_meshes() {
    assert_eq!(drawn("a.obj", OBJ), "Modèle 3D · 3 triangles");
    let stl = b"solid t\nfacet\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 0 1\nendloop\nendfacet\n";
    assert_eq!(drawn("a.stl", stl), "Modèle 3D · 1 triangles");
    let ply = b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\n\
property float z\nproperty uchar red\nelement face 1\nproperty list uchar int vertex_indices\n\
end_header\n0 0 0 9\n1 0 0 9\n0 0 1 9\n3 0 1 2\n";
    assert_eq!(drawn("a.ply", ply), "Modèle 3D · 1 triangles");
}

fn binary_stl(declared: u32, records: usize) -> Vec<u8> {
    let mut bytes = b"solid binaire".to_vec();
    bytes.resize(80, 0);
    bytes.extend(declared.to_le_bytes());
    for _ in 0..records {
        for value in [0f32, 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend([0, 0]);
    }
    bytes
}

#[test]
fn reads_a_binary_stl_that_starts_like_a_text_one_or_is_truncated() {
    assert_eq!(drawn("a.stl", &binary_stl(1, 1)), "Modèle 3D · 1 triangles");
    let mut cut = binary_stl(9, 2);
    cut[..5].copy_from_slice(b"autre");
    assert!(drawn("a.stl", &cut).ends_with("incomplet"));
}

#[test]
fn draws_binary_ply_in_both_byte_orders() {
    for big in [false, true] {
        let order = if big { "big" } else { "little" };
        let mut bytes = format!(
            "ply\nformat binary_{order}_endian 1.0\nelement vertex 3\nproperty float x\n\
property float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_index\nend_header\n"
        )
        .into_bytes();
        for value in [0f32, 0., 0., 1., 0., 0., 0., 0., 1.] {
            bytes.extend(if big {
                value.to_be_bytes()
            } else {
                value.to_le_bytes()
            });
        }
        bytes.push(3);
        for index in [0i32, 1, 2] {
            bytes.extend(if big {
                index.to_be_bytes()
            } else {
                index.to_le_bytes()
            });
        }
        assert_eq!(drawn("a.ply", &bytes), "Modèle 3D · 1 triangles");
    }
}

fn glb(json: &str) -> Vec<u8> {
    let mut binary = Vec::new();
    for value in [0f32, 0., 0., 1., 0., 0., 0., 1., 0.] {
        binary.extend(value.to_le_bytes());
    }
    let mut bytes = b"glTF".to_vec();
    bytes.extend([2u32, 0].iter().flat_map(|v| v.to_le_bytes()));
    for (kind, data) in [(b"JSON", json.as_bytes()), (b"BIN\0", &binary[..])] {
        bytes.extend((data.len() as u32).to_le_bytes());
        bytes.extend(kind);
        bytes.extend(data);
    }
    bytes
}

fn scene(nodes: &str) -> String {
    format!(
        r#"{{"scenes":[{{"nodes":[0]}}],"nodes":{nodes},
        "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
        "accessors":[{{"bufferView":0,"componentType":5126,"count":3}}],
        "bufferViews":[{{"buffer":0}}]}}"#
    )
}

#[test]
fn draws_long_thin_parts_completely() {
    // Des centaines de lamelles en diagonale : leurs rectangles englobants
    // couvrent l'image, pas elles.
    let mut obj = Vec::new();
    for i in 0..1000 {
        let x = f64::from(i) * 0.00002;
        writeln!(
            obj,
            "v {x} 0 0\nv {} 0 0\nv {} 10 10\nf -3 -2 -1",
            x + 0.00002,
            x + 10.
        )
        .unwrap();
    }
    assert_eq!(drawn("a.obj", &obj), "Modèle 3D · 1000 triangles");
    assert!(read("a.obj", b"MZ\x90\0 code").is_err());
}

#[test]
fn draws_a_self_contained_gltf() {
    let mut vertices = Vec::new();
    for value in [0f32, 0., 0., 1., 0., 0., 0., 1., 0.] {
        vertices.extend(value.to_le_bytes());
    }
    let data = base64::engine::general_purpose::STANDARD.encode(vertices);
    let json = scene(r#"[{"mesh":0}]"#).replace(
        r#""scenes""#,
        &format!(r#""buffers":[{{"uri":"data:application/octet-stream;base64,{data}"}}],"scenes""#),
    );
    assert_eq!(drawn("a.gltf", json.as_bytes()), "Modèle 3D · 1 triangles");
}

#[test]
fn places_glb_nodes_and_stops_cycles() {
    let two = scene(r#"[{"mesh":0,"children":[1]},{"mesh":0,"translation":[3,0,0]}]"#);
    assert_eq!(drawn("a.glb", &glb(&two)), "Modèle 3D · 2 triangles");
    let cycle = scene(r#"[{"mesh":0,"children":[0,0]}]"#);
    assert!(read("a.glb", &glb(&cycle)).is_err());
    let draco = r#"{"extensionsRequired":["KHR_draco_mesh_compression"]}"#;
    assert!(read("a.glb", &glb(draco)).is_err());
    // Les sommets d'un `.gltf` seul sont ailleurs : le texte reste lisible.
    let apart = br#"{"buffers":[{"uri":"a.bin"}]}"#;
    assert_eq!(lines("a.gltf", apart).len(), 1);
}

#[test]
fn draws_a_3mf_and_keeps_components() {
    let model = br#"<model><resources><object id="1"><mesh><vertices>
        <vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="0" z="1"/></vertices>
        <triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object>
        <object id="2"><components><component objectid="1"/>
        <component objectid="1" transform="1 0 0 0 1 0 0 0 1 4 0 0"/></components></object>
        </resources><build><item objectid="2"/></build></model>"#;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("3D/3dmodel.model", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(model).unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    assert_eq!(drawn("a.3mf", &bytes), "Modèle 3D · 2 triangles");
}

/// Bloc à l'ancienne (pointeurs de 4 octets) ou à la nouvelle (Blender 5).
fn block(large: bool, code: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut bytes = code.to_vec();
    if large {
        bytes.extend([0; 12]);
        bytes.extend((data.len() as u64).to_le_bytes());
        bytes.extend([0; 8]);
    } else {
        bytes.extend((data.len() as u32).to_le_bytes());
        bytes.extend([0; 12]);
    }
    bytes.extend(data);
    bytes
}

/// Fichier d'avant Blender 5 sur 64 bits : `-`, puis `v` (petit-boutiste) ou
/// `V`, qui inverse tous les nombres.
fn legacy(big: bool, blocks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut bytes = if big {
        b"BLENDER-V280".to_vec()
    } else {
        b"BLENDER-v405".to_vec()
    };
    for (code, data) in blocks.iter().chain([&(b"ENDB", Vec::new())]) {
        bytes.extend(*code);
        let length = data.len() as u32;
        bytes.extend(if big {
            length.to_be_bytes()
        } else {
            length.to_le_bytes()
        });
        bytes.extend([0; 16]);
        bytes.extend(data);
    }
    bytes
}

#[test]
fn reads_older_64_bit_blender_files() {
    for big in [false, true] {
        let mut picture = thumbnail();
        if big {
            picture[..8].copy_from_slice(&[0, 0, 0, 2, 0, 0, 0, 2]);
        }
        let note = drawn("a.blend", &legacy(big, &[(b"TEST", picture)]));
        assert!(note.ends_with("2 × 2 pixels"));
        let mut id = vec![0; 40];
        id.extend(b"OBRoue\0\0\0");
        let file = legacy(big, &[(b"OB\0\0", id)]);
        assert_eq!(lines("a.blend", &file), ["Objet : Roue"]);
    }
}

fn blend(large: bool, blocks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let header: &[u8] = if large {
        b"BLENDER17-01v0503"
    } else {
        b"BLENDER_v304"
    };
    let mut bytes = header.to_vec();
    for (code, data) in blocks {
        bytes.extend(block(large, code, data));
    }
    bytes.extend(block(large, b"ENDB", &[]));
    bytes
}

fn thumbnail() -> Vec<u8> {
    let mut data = [2u32, 2].map(u32::to_le_bytes).concat();
    // La ligne du bas d'abord : rouge, puis bleu au-dessus.
    data.extend([255, 0, 0, 255].repeat(2));
    data.extend([0, 0, 255, 255].repeat(2));
    data
}

#[test]
fn shows_the_blender_thumbnail_whatever_the_packing() {
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(&blend(false, &[(b"TEST", thumbnail())]))
        .unwrap();
    let plain = blend(true, &[(b"REND", vec![0; 8]), (b"TEST", thumbnail())]);
    // Deux trames zstd séparées par une trame à sauter, comme Blender en écrit.
    let (first, second) = plain.split_at(30);
    let zstd = |part: &[u8]| {
        ruzstd::encoding::compress_to_vec(part, ruzstd::encoding::CompressionLevel::Fastest)
    };
    let mut frames = zstd(first);
    frames.extend([0x50, 0x2A, 0x4D, 0x18, 3, 0, 0, 0, 9, 9, 9]);
    frames.extend(zstd(second));
    for bytes in [plain.clone(), gzip.finish().unwrap(), frames] {
        let Ok(Content::Image(picture, note)) = read("a.blend", &bytes) else {
            panic!("image attendue");
        };
        assert!(note.ends_with("2 × 2 pixels"));
        // En haut : la dernière ligne du fichier, bleue, en BGRA.
        assert_eq!(picture.pixels.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }
}

#[test]
fn lists_names_when_a_blender_file_has_no_thumbnail() {
    let id = |pointers: usize, name: &str| {
        let mut data = vec![0; pointers];
        data.extend(name.as_bytes());
        data.extend([0; 40]);
        data
    };
    let file = blend(
        false,
        &[
            (b"SC\0\0", id(16, "SCScène")),
            (b"DATA", vec![1; 64]),
            (b"OB\0\0", id(20, "OBCube")),
            (b"MA\0\0", id(16, "MABois")),
        ],
    );
    assert_eq!(
        lines("a.blend", &file),
        ["Scène : Scène", "Objet : Cube", "Matériau : Bois"]
    );
    // Coupé au milieu : ce qui précède reste visible.
    let cut = &file[..file.len() - 60];
    assert!(lines("a.blend", cut).contains(&"Objet : Cube".to_string()));
}

#[test]
fn explains_damaged_models() {
    let mut huge = 100_000u32.to_le_bytes().to_vec();
    huge.extend(100_000u32.to_le_bytes());
    assert!(read("a.blend", &blend(true, &[(b"TEST", huge)])).is_err());
    assert!(read("a.blend", b"autre chose").is_err());
    assert!(read("a.blend", &[0x28, 0xB5, 0x2F, 0xFD, 1, 2]).is_err());
    assert!(read("a.stl", b"court").is_err());
    assert!(read("a.obj", b"v 0 0 0\nf 1 2 9\n").is_err());
    assert!(
        read(
            "a.ply",
            b"ply\nformat ascii 1.0\nelement vertex 1\nend_header\n"
        )
        .is_err()
    );
    assert!(read("a.glb", b"glTF").is_err());
    assert!(read("a.3mf", b"PK").is_err());
    let abandoned = show(
        Cursor::new(OBJ.to_vec()),
        1,
        Model::Obj,
        &AtomicBool::new(true),
    );
    assert!(abandoned.is_err());
}

#[test]
fn names_the_objects_of_a_binary_fbx() {
    let mut bytes = b"Kaydara FBX Binary  \0".to_vec();
    let name = b"Cube\0\x01Model";
    bytes.push(b'S');
    bytes.extend((name.len() as u32).to_le_bytes());
    bytes.extend(name);
    assert_eq!(lines("a.fbx", &bytes), ["Objet : Cube"]);
}
