//! Documents des logiciels ArtCraft : l'image enregistrée dans le fichier quand
//! il en contient une, sinon son texte ou son plan.

use std::io::{Read, Seek};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::Value;
use zip::ZipArchive;

use crate::craft_text;
use crate::preview::{self, IMAGE_LIMIT, Picture, Text};

/// Document dont le JSON est lu en arbre.
pub const JSON_LIMIT: u64 = 32 * 1024 * 1024;
/// Un arbre JSON occupe bien plus que son texte, surtout fait de petits objets,
/// et une allocation refusée arrêterait le programme, analyse comprise.
const MAX_OBJECTS: usize = 200_000;
const MAX_VALUES: usize = 2_000_000;
/// Document VectorCraft entier, dont seule la vignette est retenue.
const DRAWING_LIMIT: u64 = 128 * 1024 * 1024;
/// Marque les données placées après le JSON d'un dessin VectorCraft.
const BLOBS: &[u8] = b"\n\0VCBLOBS\0";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Craft {
    /// `.deckcraft`
    Deck,
    /// `.designcraft`
    Design,
    /// `.vectorcraft`, ou `.drawcraft` sous son ancien nom.
    Vector,
    /// `.pcraft` (PhotoCraft)
    Photo,
    /// `.figcraft`
    Fig,
    /// `.fcproj` (FilmCraft)
    Film,
    /// `.ecproj` (EffectCraft)
    Effect,
    /// `.scraft` et `.scraftz` (SoundCraft)
    Sound,
    /// `.anicraft`
    Anim,
    /// `.tcraft` (TextureCraft)
    Texture,
    /// `.sc` (SolidCraft, extension partagée avec d'autres logiciels).
    Solid,
    /// `.mcraft`, `.mcmat` et `.sbs` (MaterialCraft)
    Material,
    /// `.scjson` (anciens classeurs GridCraft)
    Grid,
    /// Dessin CADCraft au format DXF.
    Dxf,
    /// `catalog.snap`, le catalogue de LightCraft.
    Light,
    /// `.stencilcraft`
    Stencil,
}

impl Craft {
    pub fn of(extension: &str) -> Option<Craft> {
        Some(match extension {
            "deckcraft" => Craft::Deck,
            "designcraft" => Craft::Design,
            "vectorcraft" | "drawcraft" => Craft::Vector,
            "pcraft" => Craft::Photo,
            "figcraft" => Craft::Fig,
            "fcproj" => Craft::Film,
            "ecproj" => Craft::Effect,
            "scraft" | "scraftz" => Craft::Sound,
            "anicraft" => Craft::Anim,
            "tcraft" => Craft::Texture,
            "sc" => Craft::Solid,
            "mcraft" | "mcmat" | "sbs" => Craft::Material,
            "scjson" => Craft::Grid,
            "dxf" => Craft::Dxf,
            "stencilcraft" => Craft::Stencil,
            _ => return None,
        })
    }

    fn program(self) -> &'static str {
        match self {
            Craft::Deck => "DeckCraft",
            Craft::Design => "DesignCraft",
            Craft::Vector => "VectorCraft",
            Craft::Photo => "PhotoCraft",
            Craft::Fig => "FigCraft",
            Craft::Film => "FilmCraft",
            Craft::Effect => "EffectCraft",
            Craft::Sound => "SoundCraft",
            Craft::Anim => "AniCraft",
            Craft::Texture => "TextureCraft",
            Craft::Solid => "SolidCraft",
            Craft::Material => "MaterialCraft",
            Craft::Grid => "GridCraft",
            Craft::Dxf => "CADCraft",
            Craft::Light => "LightCraft",
            Craft::Stencil => "StencilCraft",
        }
    }
}

pub enum Content {
    Image(Picture, String),
    Text(Text),
}

pub fn damaged<E>(_: E) -> String {
    "Document illisible : contenu abîmé ou écrasé.".into()
}

/// Lit au plus `limit` octets ; davantage est une erreur.
fn bounded(reader: impl Read, limit: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(damaged)?;
    if bytes.len() as u64 > limit {
        return Err("Document trop volumineux pour un aperçu.".into());
    }
    Ok(bytes)
}

/// Tout le fichier, décompressé s'il est en gzip.
fn whole(mut reader: impl Read + Seek, limit: u64) -> Result<Vec<u8>, String> {
    let mut magic = [0; 2];
    reader.read_exact(&mut magic).map_err(damaged)?;
    reader.rewind().map_err(damaged)?;
    if magic == [0x1F, 0x8B] {
        bounded(flate2::read::GzDecoder::new(reader), limit)
    } else {
        bounded(reader, limit)
    }
}

/// Une entrée d'archive, `None` quand elle n'existe pas.
pub fn entry<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Option<Vec<u8>>, String> {
    if zip.index_for_name(name).is_none() {
        return Ok(None);
    }
    let file = zip.by_name(name).map_err(damaged)?;
    bounded(file, limit).map(Some)
}

/// La première valeur JSON ; des données peuvent la suivre.
pub fn json<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    T::deserialize(&mut serde_json::Deserializer::from_slice(bytes)).map_err(damaged)
}

fn on_white(picture: &mut Picture) {
    for pixel in picture.pixels.pixels_mut() {
        let alpha = u32::from(pixel.0[3]);
        for channel in &mut pixel.0[..3] {
            *channel = ((u32::from(*channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
        }
        pixel.0[3] = 255;
    }
}

/// Arbre JSON, refusé quand il coûterait trop de mémoire. Les signes comptés
/// dans les chaînes ne font que rendre la borne plus prudente.
pub fn tree(bytes: &[u8]) -> Result<Value, String> {
    let (mut objects, mut values) = (0usize, 0usize);
    for byte in bytes {
        objects += usize::from(*byte == b'{');
        values += usize::from(matches!(byte, b',' | b'[' | b'{'));
    }
    if objects > MAX_OBJECTS || values > MAX_VALUES {
        return Err("Document trop complexe pour un aperçu.".into());
    }
    json(bytes)
}

fn stored(craft: Craft, bytes: &[u8]) -> Result<Content, String> {
    let mut picture = preview::picture(bytes)?;
    // Vignettes transparentes, que le panneau sombre rendrait illisibles.
    if matches!(craft, Craft::Vector | Craft::Solid) {
        on_white(&mut picture);
    }
    let note = format!(
        "Aperçu enregistré par {} · {} × {} pixels",
        craft.program(),
        picture.width,
        picture.height
    );
    Ok(Content::Image(picture, note))
}

#[derive(Deserialize)]
struct Drawing {
    preview: Option<Stored>,
}

#[derive(Deserialize)]
struct Stored {
    #[serde(default)]
    data: String,
    blob: Option<[u64; 2]>,
}

fn vector(bytes: &[u8]) -> Result<Content, String> {
    let stored_image = json::<Drawing>(bytes)?
        .preview
        .ok_or("Ce dessin ne contient pas d'aperçu.")?;
    let image = match stored_image.blob {
        // Position relative à la fin de la marque.
        Some([offset, length]) => {
            let marker = bytes.windows(BLOBS.len()).position(|w| w == BLOBS);
            let start = marker.ok_or_else(|| damaged(()))? + BLOBS.len();
            let tail = &bytes[start..];
            let from = usize::try_from(offset).map_err(damaged)?;
            let length = usize::try_from(length).map_err(damaged)?;
            let to = from.checked_add(length).ok_or_else(|| damaged(()))?;
            tail.get(from..to).ok_or_else(|| damaged(()))?.to_vec()
        }
        None => STANDARD.decode(stored_image.data).map_err(damaged)?,
    };
    stored(Craft::Vector, &image)
}

/// Vignette en base64 dans le JSON (FilmCraft).
fn embedded(bytes: &[u8]) -> Option<Vec<u8>> {
    #[derive(Deserialize)]
    struct Project {
        thumbnail: Option<Stored>,
    }
    let data = json::<Project>(bytes).ok()?.thumbnail?.data;
    STANDARD.decode(data).ok()
}

/// Les images qu'une archive peut contenir, de la plus grande à la plus petite.
fn pictures(craft: Craft) -> &'static [&'static str] {
    match craft {
        Craft::Photo => &["composite/preview.png", "thumb.png"],
        Craft::Design => &["preview.png"],
        Craft::Fig => &["thumbnail.png"],
        Craft::Solid => &["cache/thumbnail.png"],
        _ => &[],
    }
}

/// Le document d'une archive.
fn member(craft: Craft) -> &'static [&'static str] {
    match craft {
        Craft::Deck => &["presentation.json"],
        Craft::Design | Craft::Fig | Craft::Solid => &["document.json"],
        Craft::Texture => &["project.json"],
        Craft::Material => &["package.sbs", "source.sbs"],
        _ => &[],
    }
}

fn archive<R: Read + Seek>(reader: R, craft: Craft) -> Result<Content, String> {
    let mut zip = ZipArchive::new(reader).map_err(damaged)?;
    for name in pictures(craft) {
        // Une image absente ou abîmée laisse la place au texte.
        if let Ok(Some(bytes)) = entry(&mut zip, name, IMAGE_LIMIT)
            && let Ok(content) = stored(craft, &bytes)
        {
            return Ok(content);
        }
    }
    if craft == Craft::Photo {
        return Err("Ce document PhotoCraft ne contient pas d'aperçu.".into());
    }
    if craft == Craft::Sound {
        // La session est à la racine, à côté des sons.
        let name = zip
            .file_names()
            .filter_map(Result::ok)
            .find(|n| !n.contains('/') && n.ends_with(".scraft"))
            .map(|n| n.into_owned())
            .ok_or_else(|| damaged(()))?;
        let bytes = entry(&mut zip, &name, JSON_LIMIT)?.ok_or_else(|| damaged(()))?;
        return craft_text::show(craft, &bytes).map(Content::Text);
    }
    for name in member(craft) {
        if let Some(bytes) = entry(&mut zip, name, JSON_LIMIT)? {
            return craft_text::show(craft, &bytes).map(Content::Text);
        }
    }
    Err(format!(
        "Ce n'est pas un document {} lisible.",
        craft.program()
    ))
}

pub fn show(mut reader: impl Read + Seek, craft: Craft) -> Result<Content, String> {
    let mut magic = [0; 2];
    reader.read_exact(&mut magic).map_err(damaged)?;
    reader.rewind().map_err(damaged)?;
    if &magic == b"PK" {
        return archive(reader, craft);
    }
    match craft {
        Craft::Vector => vector(&whole(reader, DRAWING_LIMIT)?),
        // Un `.sc` qui n'est pas une archive vient d'un autre logiciel.
        Craft::Solid => {
            let mut start = Vec::new();
            reader
                .take(preview::TEXT_LIMIT + 1)
                .read_to_end(&mut start)
                .map_err(damaged)?;
            let cut = start.len() as u64 > preview::TEXT_LIMIT;
            start.truncate(preview::TEXT_LIMIT as usize);
            preview::text(&start, cut).map(Content::Text)
        }
        Craft::Film => {
            let bytes = whole(reader, DRAWING_LIMIT)?;
            match embedded(&bytes).map(|image| stored(craft, &image)) {
                Some(Ok(content)) => Ok(content),
                _ if bytes.len() as u64 > JSON_LIMIT => {
                    Err("Document trop volumineux pour un aperçu.".into())
                }
                _ => craft_text::show(craft, &bytes).map(Content::Text),
            }
        }
        Craft::Photo => Err(damaged(())),
        _ => craft_text::show(craft, &whole(reader, JSON_LIMIT)?).map(Content::Text),
    }
}
