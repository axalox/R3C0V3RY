//! Fichiers 3D : STL, OBJ, PLY, glTF et 3MF sont dessinés ; les autres donnent
//! une liste ou une explication.

use std::io::{Read, Seek};
use std::sync::atomic::AtomicBool;

use zip::ZipArchive;

use crate::blender;
use crate::craft::{self, Content};
use crate::markup::{Out, TEXT_LIMIT};
use crate::mesh::{self, Mesh, TOO_BIG};
use crate::office::finish;
use crate::preview::{self, IMAGE_LIMIT};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Model {
    Blend,
    Stl,
    Obj,
    Ply,
    Glb,
    Gltf,
    ThreeMf,
    Fbx,
}

impl Model {
    pub fn of(extension: &str) -> Option<Model> {
        // `.blend1`, `.blend2`… : les sauvegardes automatiques de Blender.
        if let Some(number) = extension.strip_prefix("blend") {
            return number
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then_some(Model::Blend);
        }
        Some(match extension {
            "stl" => Model::Stl,
            "obj" => Model::Obj,
            "ply" => Model::Ply,
            "glb" => Model::Glb,
            "gltf" => Model::Gltf,
            "3mf" => Model::ThreeMf,
            "fbx" => Model::Fbx,
            _ => return None,
        })
    }
}

/// Le fichier et son maillage tiennent ensemble en mémoire.
const FILE_LIMIT: u64 = if cfg!(target_pointer_width = "32") {
    64 * 1024 * 1024
} else {
    128 * 1024 * 1024
};

fn damaged<E>(_: E) -> String {
    "Modèle illisible : contenu abîmé ou écrasé.".into()
}

fn drawn(mesh: Mesh, cancel: &AtomicBool) -> Result<Content, String> {
    let (picture, stopped) = mesh::draw(&mesh, cancel)?;
    let partial = if mesh.partial || stopped {
        " · incomplet"
    } else {
        ""
    };
    let note = format!("Modèle 3D · {} triangles{partial}", mesh.triangles.len());
    Ok(Content::Image(picture, note))
}

fn three_mf<R: Read + Seek>(reader: R, cancel: &AtomicBool) -> Result<Content, String> {
    let mut zip = ZipArchive::new(reader).map_err(damaged)?;
    for name in ["Metadata/thumbnail.png", "Metadata/plate_1.png"] {
        if let Ok(Some(bytes)) = craft::entry(&mut zip, name, IMAGE_LIMIT)
            && let Ok(picture) = preview::picture(&bytes)
        {
            let note = "Vignette enregistrée dans le fichier 3MF".into();
            return Ok(Content::Image(picture, note));
        }
    }
    let model = craft::entry(&mut zip, "3D/3dmodel.model", FILE_LIMIT)?
        .ok_or("Aucun modèle dans ce fichier 3MF.")?;
    let mesh = crate::model_scene::three_mf(&model)?;
    drawn(mesh, cancel)
}

/// Les noms des objets d'un FBX binaire. Sans leurs transformations, dessiner
/// les pièces les entasserait à l'origine.
fn fbx(bytes: &[u8]) -> Result<Content, String> {
    if !bytes.starts_with(b"Kaydara FBX Binary") {
        return Err("Pas d'aperçu pour ce fichier FBX.".into());
    }
    // Un nom d'objet est écrit « Nom\0\x01Model ».
    const MARK: &[u8] = b"\x00\x01Model";
    let mut out = Out::default();
    for at in bytes
        .windows(MARK.len())
        .enumerate()
        .filter(|(_, w)| *w == MARK)
    {
        let at = at.0;
        // La chaîne commence par `S` puis sa longueur sur quatre octets.
        let name = (1..=256.min(at.saturating_sub(5))).find_map(|length| {
            let start = at - length;
            let stored = u32::from_le_bytes(bytes[start - 4..start].try_into().ok()?);
            (bytes[start - 5] == b'S' && stored as usize == length + MARK.len())
                .then(|| String::from_utf8_lossy(&bytes[start..at]))
        });
        if let Some(name) = name {
            out.text.push_str(&format!("Objet : {name}\n"));
        }
        if out.text.len() >= TEXT_LIMIT {
            out.cut = true;
            break;
        }
    }
    if out.text.is_empty() {
        return Err("Aucun objet lisible dans ce fichier FBX.".into());
    }
    finish(out).map(Content::Text)
}

pub fn show<R: Read + Seek>(
    reader: R,
    size: u64,
    model: Model,
    cancel: &AtomicBool,
) -> Result<Content, String> {
    match model {
        Model::Blend => return blender::show(reader, cancel),
        Model::ThreeMf => return three_mf(reader, cancel),
        _ => {}
    }
    if size > FILE_LIMIT {
        return Err(TOO_BIG.into());
    }
    let mut bytes = Vec::new();
    reader
        .take(FILE_LIMIT)
        .read_to_end(&mut bytes)
        .map_err(damaged)?;
    use crate::model_scene;
    let mesh = match model {
        Model::Stl => model_scene::stl(&bytes)?,
        Model::Obj => model_scene::obj(&bytes)?,
        Model::Ply => model_scene::ply(&bytes)?,
        Model::Glb => model_scene::glb(&bytes)?,
        Model::Gltf => match model_scene::gltf(&bytes)? {
            Some(mesh) => mesh,
            // Ses sommets sont dans un fichier à part.
            None => return preview::text(&bytes, false).map(Content::Text),
        },
        Model::Fbx => return fbx(&bytes),
        Model::Blend | Model::ThreeMf => unreachable!(),
    };
    drawn(mesh, cancel)
}
