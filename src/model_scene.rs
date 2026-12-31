//! Lecture des maillages : STL, OBJ, PLY, glTF et 3MF.

use std::borrow::Cow;
use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use quick_xml::events::Event;
use serde_json::Value;

use crate::craft;
use crate::mesh::{Mesh, TOO_BIG, Up};

/// Objets placés au plus : des références en cascade se multiplient.
const MAX_INSTANCES: usize = 20_000;
const MAX_DEPTH: usize = 32;

fn damaged<E>(_: E) -> String {
    "Modèle illisible : contenu abîmé ou écrasé.".into()
}

fn lines(bytes: &[u8]) -> impl Iterator<Item = &str> {
    bytes
        .split(|&b| b == b'\n')
        .filter_map(|l| std::str::from_utf8(l).ok())
}

fn numbers<'a>(words: &mut impl Iterator<Item = &'a str>) -> Option<[f32; 3]> {
    let mut next = || words.next()?.parse::<f32>().ok();
    Some([next()?, next()?, next()?])
}

pub fn stl(bytes: &[u8]) -> Result<Mesh, String> {
    let mut mesh = Mesh::default();
    let declared = bytes
        .get(80..84)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64);
    // Un fichier binaire peut aussi commencer par « solid ».
    let text =
        bytes.starts_with(b"solid") && declared.is_none_or(|n| 84 + 50 * n != bytes.len() as u64);
    if text {
        let mut corners = 0u64;
        for line in lines(bytes) {
            let mut words = line.split_ascii_whitespace();
            if words.next() == Some("vertex")
                && let Some(vertex) = numbers(&mut words)
            {
                mesh.vertex(vertex, Up::Z)?;
                corners += 1;
                if corners.is_multiple_of(3) {
                    mesh.triangle([corners - 3, corners - 2, corners - 1])?;
                }
            }
        }
        if !mesh.triangles.is_empty() {
            return Ok(mesh);
        }
        // Un binaire dont la taille est fausse : ses octets ne sont pas du texte.
        mesh = Mesh::default();
    }
    let declared = declared.ok_or_else(|| damaged(()))?;
    let (records, _) = bytes[84..].as_chunks::<50>();
    mesh.partial = (records.len() as u64) < declared;
    for (number, record) in records.iter().take(declared as usize).enumerate() {
        for corner in record[12..48].as_chunks::<12>().0 {
            let value = |i: usize| {
                f32::from_le_bytes([corner[i], corner[i + 1], corner[i + 2], corner[i + 3]])
            };
            mesh.vertex([value(0), value(4), value(8)], Up::Z)?;
        }
        let first = number as u64 * 3;
        mesh.triangle([first, first + 1, first + 2])?;
    }
    Ok(mesh)
}

pub fn obj(bytes: &[u8]) -> Result<Mesh, String> {
    let mut mesh = Mesh::default();
    let mut corners = Vec::new();
    for line in lines(bytes) {
        let mut words = line.split_ascii_whitespace();
        match words.next() {
            Some("v") => {
                // Un sommet illisible décalerait tous les suivants.
                let vertex = numbers(&mut words).unwrap_or([f32::NAN; 3]);
                mesh.vertex(vertex, Up::Y)?;
            }
            Some("f") => {
                corners.clear();
                let count = mesh.vertices.len() as i64;
                for word in words.take(1024) {
                    // « sommet/texture/normale », négatif compté depuis la fin.
                    let index = word.split('/').next().and_then(|w| w.parse::<i64>().ok());
                    let index = index.map(|i| if i < 0 { count + i } else { i - 1 });
                    corners.push(
                        index
                            .and_then(|i| u64::try_from(i).ok())
                            .unwrap_or(u64::MAX),
                    );
                }
                mesh.polygon(&corners)?;
            }
            _ => {}
        }
    }
    // Les fichiers objet des compilateurs ont la même extension.
    if mesh.vertices.is_empty() {
        return Err("Ce fichier .obj n'est pas un modèle 3D.".into());
    }
    Ok(mesh)
}

#[derive(Clone, Copy)]
enum Scalar {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Scalar {
    fn of(name: &str) -> Option<Scalar> {
        Some(match name {
            "char" | "int8" => Scalar::I8,
            "uchar" | "uint8" => Scalar::U8,
            "short" | "int16" => Scalar::I16,
            "ushort" | "uint16" => Scalar::U16,
            "int" | "int32" => Scalar::I32,
            "uint" | "uint32" => Scalar::U32,
            "float" | "float32" => Scalar::F32,
            "double" | "float64" => Scalar::F64,
            _ => return None,
        })
    }

    fn size(self) -> usize {
        match self {
            Scalar::I8 | Scalar::U8 => 1,
            Scalar::I16 | Scalar::U16 => 2,
            Scalar::I32 | Scalar::U32 | Scalar::F32 => 4,
            Scalar::F64 => 8,
        }
    }

    fn value(self, bytes: &[u8], big: bool) -> f64 {
        let mut raw = [0; 8];
        raw[..bytes.len()].copy_from_slice(bytes);
        if big {
            raw[..bytes.len()].reverse();
        }
        let four = [raw[0], raw[1], raw[2], raw[3]];
        match self {
            Scalar::I8 => f64::from(raw[0] as i8),
            Scalar::U8 => f64::from(raw[0]),
            Scalar::I16 => f64::from(i16::from_le_bytes([raw[0], raw[1]])),
            Scalar::U16 => f64::from(u16::from_le_bytes([raw[0], raw[1]])),
            Scalar::I32 => f64::from(i32::from_le_bytes(four)),
            Scalar::U32 => f64::from(u32::from_le_bytes(four)),
            Scalar::F32 => f64::from(f32::from_le_bytes(four)),
            Scalar::F64 => f64::from_le_bytes(raw),
        }
    }
}

struct Property {
    name: String,
    /// Type du nombre d'éléments, pour une liste.
    count: Option<Scalar>,
    kind: Scalar,
}

struct Element {
    name: String,
    number: usize,
    properties: Vec<Property>,
}

/// Les valeurs qui suivent l'en-tête, en texte ou en binaire.
enum Body<'a> {
    Text(std::str::SplitAsciiWhitespace<'a>),
    Binary(&'a [u8], bool),
}

impl Body<'_> {
    fn next(&mut self, kind: Scalar) -> Option<f64> {
        match self {
            Body::Text(words) => words.next()?.parse().ok(),
            Body::Binary(rest, big) => {
                let (value, tail) = rest.split_at_checked(kind.size())?;
                *rest = tail;
                Some(kind.value(value, *big))
            }
        }
    }
}

pub fn ply(bytes: &[u8]) -> Result<Mesh, String> {
    const END: &[u8] = b"end_header";
    let at = bytes
        .windows(END.len())
        .take(64 * 1024)
        .position(|w| w == END)
        .ok_or_else(|| damaged(()))?;
    let after = at + END.len();
    let after = after
        + bytes[after..]
            .iter()
            .position(|&b| b == b'\n')
            .ok_or_else(|| damaged(()))?
        + 1;
    let header = std::str::from_utf8(&bytes[..at]).map_err(damaged)?;
    let mut elements: Vec<Element> = Vec::new();
    let mut format = "";
    for line in header.lines() {
        let words: Vec<&str> = line.split_ascii_whitespace().collect();
        match words[..] {
            ["format", name, _] => format = name,
            ["element", name, number] => elements.push(Element {
                name: name.into(),
                number: number.parse().map_err(damaged)?,
                properties: Vec::new(),
            }),
            ["property", "list", count, kind, name] => {
                let element = elements.last_mut().ok_or_else(|| damaged(()))?;
                element.properties.push(Property {
                    name: name.into(),
                    count: Some(Scalar::of(count).ok_or_else(|| damaged(()))?),
                    kind: Scalar::of(kind).ok_or_else(|| damaged(()))?,
                });
            }
            ["property", kind, name] => {
                let element = elements.last_mut().ok_or_else(|| damaged(()))?;
                element.properties.push(Property {
                    name: name.into(),
                    count: None,
                    kind: Scalar::of(kind).ok_or_else(|| damaged(()))?,
                });
            }
            _ => {}
        }
    }
    if !elements.iter().any(|e| e.name == "face" && e.number > 0) {
        return Err("Nuage de points sans faces : pas d'aperçu.".into());
    }
    let data = &bytes[after..];
    let mut body = match format {
        "ascii" => Body::Text(
            std::str::from_utf8(data)
                .map_err(damaged)?
                .split_ascii_whitespace(),
        ),
        "binary_little_endian" => Body::Binary(data, false),
        "binary_big_endian" => Body::Binary(data, true),
        _ => return Err(damaged(())),
    };
    let mut mesh = Mesh::default();
    let mut corners = Vec::new();
    'elements: for element in &elements {
        let vertex = element.name == "vertex";
        let face = element.name == "face";
        // Un élément sans propriété ne consomme rien.
        if element.properties.is_empty() {
            continue;
        }
        for _ in 0..element.number {
            let mut position = [0f32; 3];
            corners.clear();
            for property in &element.properties {
                let Some(count) = property.count else {
                    let Some(value) = body.next(property.kind) else {
                        mesh.partial = true;
                        break 'elements;
                    };
                    match property.name.as_str() {
                        "x" => position[0] = value as f32,
                        "y" => position[1] = value as f32,
                        "z" => position[2] = value as f32,
                        _ => {}
                    }
                    continue;
                };
                let Some(length) = body.next(count).filter(|n| (0.0..=1024.0).contains(n)) else {
                    mesh.partial = true;
                    break 'elements;
                };
                for _ in 0..length as usize {
                    let Some(value) = body.next(property.kind) else {
                        mesh.partial = true;
                        break 'elements;
                    };
                    if face && property.name.starts_with("vertex_ind") {
                        corners.push(value as u64);
                    }
                }
            }
            if vertex {
                mesh.vertex(position, Up::Z)?;
            } else if face {
                mesh.polygon(&corners)?;
            }
        }
    }
    Ok(mesh)
}

/// Matrice 3 × 4 : trois colonnes puis la translation.
type Transform = [[f32; 3]; 4];

const IDENTITY: Transform = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0., 0., 0.]];

fn turn(t: &Transform, v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|row| t[0][row] * v[0] + t[1][row] * v[1] + t[2][row] * v[2])
}

fn apply(t: &Transform, v: [f32; 3]) -> [f32; 3] {
    let turned = turn(t, v);
    std::array::from_fn(|row| turned[row] + t[3][row])
}

/// `inner` puis `outer`.
fn compose(outer: &Transform, inner: &Transform) -> Transform {
    [
        turn(outer, inner[0]),
        turn(outer, inner[1]),
        turn(outer, inner[2]),
        apply(outer, inner[3]),
    ]
}

fn floats<const N: usize>(value: &Value, default: [f32; N]) -> [f32; N] {
    std::array::from_fn(|i| value[i].as_f64().map_or(default[i], |v| v as f32))
}

fn node_transform(node: &Value) -> Transform {
    if let Some(m) = node["matrix"].as_array()
        && m.len() == 16
    {
        // Colonnes de quatre valeurs.
        return std::array::from_fn(|column| {
            std::array::from_fn(|row| m[column * 4 + row].as_f64().unwrap_or(0.) as f32)
        });
    }
    let [x, y, z, w] = floats(&node["rotation"], [0., 0., 0., 1.]);
    let scale = floats(&node["scale"], [1.; 3]);
    let columns = [
        [
            1. - 2. * (y * y + z * z),
            2. * (x * y + z * w),
            2. * (x * z - y * w),
        ],
        [
            2. * (x * y - z * w),
            1. - 2. * (x * x + z * z),
            2. * (y * z + x * w),
        ],
        [
            2. * (x * z + y * w),
            2. * (y * z - x * w),
            1. - 2. * (x * x + y * y),
        ],
    ];
    let scaled = |i: usize| columns[i].map(|c| c * scale[i]);
    [
        scaled(0),
        scaled(1),
        scaled(2),
        floats(&node["translation"], [0.; 3]),
    ]
}

fn number(value: &Value) -> Option<usize> {
    value.as_u64().and_then(|v| usize::try_from(v).ok())
}

struct Gltf<'a> {
    document: Value,
    buffers: Vec<Cow<'a, [u8]>>,
}

/// Des éléments régulièrement espacés dans un tampon.
struct Accessor<'a> {
    data: &'a [u8],
    stride: usize,
    size: usize,
    count: usize,
    kind: u64,
}

impl Accessor<'_> {
    /// `index` est inférieur à `count`, que la construction a vérifié.
    fn get(&self, index: usize) -> &[u8] {
        &self.data[index * self.stride..][..self.size]
    }
}

impl Gltf<'_> {
    fn accessor(&self, index: &Value, components: usize) -> Option<Accessor<'_>> {
        let accessor = &self.document["accessors"][number(index)?];
        let view = &self.document["bufferViews"][number(&accessor["bufferView"])?];
        let kind = accessor["componentType"].as_u64()?;
        let size = components
            * match kind {
                5121 => 1,
                5123 => 2,
                5125 | 5126 => 4,
                _ => return None,
            };
        let count = number(&accessor["count"])?;
        if count > crate::mesh::MAX_VERTICES {
            return None;
        }
        let buffer = self.buffers.get(number(&view["buffer"]).unwrap_or(0))?;
        let start = number(&view["byteOffset"])
            .unwrap_or(0)
            .checked_add(number(&accessor["byteOffset"]).unwrap_or(0))?;
        let stride = number(&view["byteStride"]).unwrap_or(size).max(size);
        // Le dernier élément doit être entier.
        let length = match count {
            0 => 0,
            _ => (count - 1).checked_mul(stride)?.checked_add(size)?,
        };
        let data = buffer.get(start..start.checked_add(length)?)?;
        Some(Accessor {
            data,
            stride,
            size,
            count,
            kind,
        })
    }

    fn primitive(&self, mesh: &mut Mesh, primitive: &Value, t: &Transform) -> Result<(), String> {
        let mode = primitive["mode"].as_u64().unwrap_or(4);
        // Points et lignes n'ont pas de surface.
        if mode < 4 {
            return Ok(());
        }
        let positions = self.accessor(&primitive["attributes"]["POSITION"], 3);
        let Some(positions) = positions.filter(|p| p.kind == 5126) else {
            mesh.partial = true;
            return Ok(());
        };
        let first = mesh.vertices.len() as u64;
        for index in 0..positions.count {
            let element = positions.get(index);
            let value = |i: usize| {
                f32::from_le_bytes([element[i], element[i + 1], element[i + 2], element[i + 3]])
            };
            mesh.vertex(apply(t, [value(0), value(4), value(8)]), Up::Y)?;
        }
        let indices = if primitive["indices"].is_null() {
            None
        } else {
            let Some(indices) = self.accessor(&primitive["indices"], 1) else {
                mesh.partial = true;
                return Ok(());
            };
            Some(indices)
        };
        let total = indices.as_ref().map_or(positions.count, |i| i.count);
        let index = |n: usize| match &indices {
            Some(list) => list
                .get(n)
                .iter()
                .rev()
                .fold(0, |v, &b| v << 8 | u64::from(b)),
            None => n as u64,
        };
        // Un indice hors de la primitive désigne un sommet absent.
        let at = |n: usize| {
            let i = index(n);
            if i < positions.count as u64 {
                first + i
            } else {
                u64::MAX
            }
        };
        match mode {
            4 => {
                for n in (0..total / 3).map(|t| t * 3) {
                    mesh.triangle([at(n), at(n + 1), at(n + 2)])?;
                }
            }
            5 => {
                for n in 0..total.saturating_sub(2) {
                    mesh.triangle([at(n), at(n + 1), at(n + 2)])?;
                }
            }
            _ => {
                for n in 1..total.saturating_sub(1) {
                    mesh.triangle([at(0), at(n), at(n + 1)])?;
                }
            }
        }
        Ok(())
    }

    fn mesh(&self) -> Result<Mesh, String> {
        let document = &self.document;
        let nodes = document["nodes"].as_array().map_or(&[][..], Vec::as_slice);
        let scene = number(&document["scene"]).unwrap_or(0);
        let mut pending: Vec<(usize, Transform, usize)> = document["scenes"][scene]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(number)
            .map(|n| (n, IDENTITY, 0))
            .collect();
        let mut mesh = Mesh::default();
        let mut placed = 0;
        while let Some((index, parent, depth)) = pending.pop() {
            placed += 1;
            // Un fichier abîmé peut faire boucler les nœuds.
            if placed > MAX_INSTANCES || pending.len() > MAX_INSTANCES {
                return Err(TOO_BIG.into());
            }
            let Some(node) = nodes.get(index).filter(|_| depth <= MAX_DEPTH) else {
                mesh.partial = true;
                continue;
            };
            let transform = compose(&parent, &node_transform(node));
            if let Some(found) = number(&node["mesh"]) {
                for primitive in document["meshes"][found]["primitives"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    self.primitive(&mut mesh, primitive, &transform)?;
                }
            }
            for child in node["children"].as_array().into_iter().flatten() {
                if let Some(child) = number(child) {
                    pending.push((child, transform, depth + 1));
                }
            }
        }
        Ok(mesh)
    }
}

fn compressed(document: &Value) -> bool {
    document["extensionsRequired"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|e| e.contains("draco") || e.contains("meshopt"))
}

const COMPRESSED: &str = "Maillage compressé (Draco ou meshopt) : pas d'aperçu.";

pub fn glb(bytes: &[u8]) -> Result<Mesh, String> {
    if !bytes.starts_with(b"glTF") {
        return Err(damaged(()));
    }
    let chunk = |at: usize| -> Option<(&[u8], &[u8], usize)> {
        let head = bytes.get(at..at.checked_add(8)?)?;
        let length = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let start = at + 8;
        let end = start.checked_add(length)?.min(bytes.len());
        Some((&head[4..8], &bytes[start..end], end))
    };
    let (kind, json, next) = chunk(12).ok_or_else(|| damaged(()))?;
    if kind != b"JSON" {
        return Err(damaged(()));
    }
    let document = craft::tree(json)?;
    if compressed(&document) {
        return Err(COMPRESSED.into());
    }
    let binary = chunk(next).filter(|c| c.0 == b"BIN\0");
    let buffers = vec![Cow::Borrowed(binary.map_or(&[][..], |c| c.1))];
    Gltf { document, buffers }.mesh()
}

/// `None` quand les sommets sont dans un fichier à part.
pub fn gltf(bytes: &[u8]) -> Result<Option<Mesh>, String> {
    let document = craft::tree(bytes)?;
    if compressed(&document) {
        return Err(COMPRESSED.into());
    }
    let buffers = document["buffers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| {
            let uri = b["uri"].as_str()?.strip_prefix("data:")?;
            STANDARD
                .decode(uri.split_once(";base64,")?.1)
                .ok()
                .map(Cow::Owned)
        })
        .collect::<Option<Vec<_>>>();
    match buffers {
        Some(buffers) if !buffers.is_empty() => Gltf { document, buffers }.mesh().map(Some),
        _ => Ok(None),
    }
}

#[derive(Default)]
struct Object {
    vertices: Vec<[f32; 3]>,
    triangles: Vec<[u64; 3]>,
    components: Vec<(u32, Transform)>,
}

fn place(
    mesh: &mut Mesh,
    objects: &HashMap<u32, Object>,
    (id, transform): (u32, Transform),
    depth: usize,
    placed: &mut usize,
) -> Result<(), String> {
    *placed += 1;
    if *placed > MAX_INSTANCES {
        return Err(TOO_BIG.into());
    }
    let Some(object) = objects.get(&id).filter(|_| depth <= MAX_DEPTH) else {
        mesh.partial = true;
        return Ok(());
    };
    let first = mesh.vertices.len() as u64;
    for &vertex in &object.vertices {
        mesh.vertex(apply(&transform, vertex), Up::Z)?;
    }
    for corners in &object.triangles {
        let inside = corners.iter().all(|&c| c < object.vertices.len() as u64);
        mesh.triangle(if inside {
            corners.map(|c| first + c)
        } else {
            [u64::MAX; 3]
        })?;
    }
    for &(child, inner) in &object.components {
        let child = (child, compose(&transform, &inner));
        place(mesh, objects, child, depth + 1, placed)?;
    }
    Ok(())
}

/// Le fichier `3D/3dmodel.model` d'un 3MF.
pub fn three_mf(bytes: &[u8]) -> Result<Mesh, String> {
    let source = std::str::from_utf8(bytes).map_err(damaged)?;
    let mut xml = quick_xml::Reader::from_str(source);
    let mut objects: HashMap<u32, Object> = HashMap::new();
    let mut items: Vec<(u32, Transform)> = Vec::new();
    let mut current = 0;
    let mut total = 0;
    loop {
        let element = match xml.read_event() {
            Ok(Event::Start(e) | Event::Empty(e)) => e,
            Ok(Event::Eof) => break,
            Err(e) => return Err(damaged(e)),
            _ => continue,
        };
        let text = |name: &str| {
            element
                .attributes()
                .flatten()
                .find(|a| a.key.as_ref() == name.as_bytes())
                .map(|a| String::from_utf8_lossy(&a.value).into_owned())
        };
        let index = |name: &str| text(name).and_then(|v| v.parse::<u32>().ok());
        let float = |name: &str| {
            text(name)
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(f32::NAN)
        };
        let transform = || {
            let values: Vec<f32> = text("transform")
                .unwrap_or_default()
                .split_ascii_whitespace()
                .filter_map(|v| v.parse().ok())
                .collect();
            match values[..] {
                [a, b, c, d, e, f, g, h, i, x, y, z] => {
                    [[a, b, c], [d, e, f], [g, h, i], [x, y, z]]
                }
                _ => IDENTITY,
            }
        };
        total += 1;
        if total > crate::mesh::MAX_VERTICES + crate::mesh::MAX_TRIANGLES {
            return Err(TOO_BIG.into());
        }
        match element.local_name().as_ref() {
            b"object" => current = index("id").unwrap_or(0),
            b"vertex" => {
                let vertex = [float("x"), float("y"), float("z")];
                objects.entry(current).or_default().vertices.push(vertex);
            }
            b"triangle" => {
                let corner = |name| index(name).map_or(u64::MAX, u64::from);
                let corners = [corner("v1"), corner("v2"), corner("v3")];
                objects.entry(current).or_default().triangles.push(corners);
            }
            b"component" => {
                if let Some(id) = index("objectid") {
                    let component = (id, transform());
                    objects
                        .entry(current)
                        .or_default()
                        .components
                        .push(component);
                }
            }
            b"item" => items.extend(index("objectid").map(|id| (id, transform()))),
            _ => {}
        }
    }
    let mut mesh = Mesh::default();
    let mut placed = 0;
    for item in items {
        place(&mut mesh, &objects, item, 0, &mut placed)?;
    }
    Ok(mesh)
}
