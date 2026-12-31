//! Prévisualisation : octets d'un fichier supprimé → image ou texte. Le contenu
//! est souvent abîmé, chaque échec donne un message.

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageReader, Limits, RgbaImage};

use crate::craft::Craft;
use crate::list::extension;
use crate::models::Model;

/// Une image ne se décode qu'entière.
pub const IMAGE_LIMIT: u64 = 32 * 1024 * 1024;
/// Le début d'un texte suffit.
pub const TEXT_LIMIT: u64 = 64 * 1024;
pub const PDF_LIMIT: u64 = 64 * 1024 * 1024;
pub const SOUND_LIMIT: u64 = 128 * 1024 * 1024;

const MAX_SIDE: u32 = 16_384;
const MAX_DECODE_MEMORY: u64 = 256 * 1024 * 1024;
const SHOWN_SIDE: u32 = 1024;
const MAX_LINES: usize = 500;
const MAX_COLUMNS: usize = 2000;

const IMAGES: &[&str] = &["jpg", "jpeg", "png", "gif", "bmp", "webp"];
const TEXTS: &[&str] = &[
    "txt", "md", "csv", "tsv", "log", "json", "xml", "html", "htm", "css", "js", "ts", "ini",
    "cfg", "conf", "toml", "yaml", "yml", "srt", "bat", "cmd", "ps1", "sh", "py", "rs", "c", "h",
    "cpp", "hpp", "cs", "java", "go", "php", "sql", "tex", "bib", "rst", "org", "adoc", "po",
    "diff", "patch", "dae", "usda", "ma", "mtl",
];

const OFFICE: &[&str] = &[
    "docx", "docm", "dotx", "dotm", "xlsx", "xlsm", "pptx", "pptm", "ppsx", "potx", "odt", "ods",
    "odp", "ott", "ots", "otp", "sxw", "sxc", "sxi", "fodt", "fods", "fodp", "fodg", "abw", "zabw",
];
const PACKED: &[&str] = &["cbz", "kra", "ora", "fcstd", "odg"];
const MOBI: &[&str] = &["mobi", "azw", "azw3", "prc"];
const UNSUPPORTED: &[(&str, &str)] = &[
    (
        "doc",
        "Ancien format Office (doc, xls, ppt) : pas d'aperçu.",
    ),
    (
        "xls",
        "Ancien format Office (doc, xls, ppt) : pas d'aperçu.",
    ),
    (
        "ppt",
        "Ancien format Office (doc, xls, ppt) : pas d'aperçu.",
    ),
    ("xlsb", "Classeur Excel binaire (xlsb) : pas d'aperçu."),
    ("dwg", "Dessin DWG : pas d'aperçu."),
    ("max", "Scène 3ds Max : pas d'aperçu."),
    ("3ds", "Format 3DS : pas d'aperçu."),
    ("c4d", "Scène Cinema 4D : pas d'aperçu."),
    ("mb", "Scène Maya : pas d'aperçu."),
    ("skp", "Modèle SketchUp : pas d'aperçu."),
    ("usd", "Scène USD : pas d'aperçu."),
    ("usdc", "Scène USD : pas d'aperçu."),
    ("usdz", "Scène USD : pas d'aperçu."),
    ("cbr", "Bande dessinée en archive RAR : pas d'aperçu."),
    ("djvu", "Format DjVu : pas d'aperçu."),
    ("kfx", "Format Kindle KFX : pas d'aperçu."),
];
const VIDEOS: &[(&str, &str)] = &[
    ("mp4", "video/mp4"),
    ("m4v", "video/mp4"),
    ("mov", "video/quicktime"),
    ("3gp", "video/3gpp"),
    ("avi", "video/avi"),
    ("wmv", "video/x-ms-wmv"),
    ("mkv", "video/x-matroska"),
    ("webm", "video/webm"),
];
const SOUNDS: &[(&str, &str)] = &[
    ("mp3", "audio/mpeg"),
    ("wav", "audio/wav"),
    ("m4a", "audio/mp4"),
    ("aac", "audio/aac"),
    ("flac", "audio/flac"),
    ("wma", "audio/x-ms-wma"),
    ("ogg", "audio/ogg"),
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Image,
    Text,
    Pdf,
    Office,
    Epub,
    FictionBook,
    Mobi,
    Rtf,
    Gimp,
    Scribus,
    /// Documents des logiciels ArtCraft.
    Craft(Craft),
    /// Fichiers des logiciels 3D.
    Model(Model),
    Svg,
    /// Image contenue dans une archive.
    Packed,
    /// Reconnu mais non pris en charge, avec l'explication.
    Unsupported(&'static str),
    /// Avec le type de contenu annoncé à Windows.
    Video(&'static str),
    Sound(&'static str),
}

impl Kind {
    pub fn of(name: &str) -> Option<Kind> {
        // `extension` ne verrait que « zip ».
        let lower = name.to_lowercase();
        if lower.ends_with(".fb2.zip") {
            return Some(Kind::FictionBook);
        }
        // Seul ce nom précis est le catalogue de LightCraft.
        if lower == "catalog.snap" {
            return Some(Kind::Craft(Craft::Light));
        }
        if lower.ends_with(".sla.gz") || lower.ends_with(".scd.gz") {
            return Some(Kind::Scribus);
        }
        let extension = extension(name);
        let extension = extension.as_str();
        let typed = |list: &[(&str, &'static str)]| {
            list.iter()
                .find(|(e, _)| *e == extension)
                .map(|&(_, content_type)| content_type)
        };
        if IMAGES.contains(&extension) {
            Some(Kind::Image)
        } else if TEXTS.contains(&extension) {
            Some(Kind::Text)
        } else if extension == "pdf" {
            Some(Kind::Pdf)
        } else if OFFICE.contains(&extension) {
            Some(Kind::Office)
        } else if PACKED.contains(&extension) {
            Some(Kind::Packed)
        } else if MOBI.contains(&extension) {
            Some(Kind::Mobi)
        } else if matches!(extension, "fb2" | "fbz") {
            Some(Kind::FictionBook)
        } else if extension == "epub" {
            Some(Kind::Epub)
        } else if extension == "xcf" {
            Some(Kind::Gimp)
        } else if let Some(model) = Model::of(extension) {
            Some(Kind::Model(model))
        } else if let Some(craft) = Craft::of(extension) {
            Some(Kind::Craft(craft))
        } else if matches!(extension, "sla" | "scd") {
            Some(Kind::Scribus)
        } else if extension == "rtf" {
            Some(Kind::Rtf)
        } else if extension == "svg" {
            Some(Kind::Svg)
        } else if let Some(message) = typed(UNSUPPORTED) {
            Some(Kind::Unsupported(message))
        } else {
            typed(VIDEOS)
                .map(Kind::Video)
                .or_else(|| typed(SOUNDS).map(Kind::Sound))
        }
    }
}

/// « 1:05 » ou « 1:00:05 ».
pub fn duration(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Image réduite, pixels en BGRA (l'ordre attendu par gpui).
#[derive(Debug)]
pub struct Picture {
    pub pixels: RgbaImage,
    /// Dimensions du fichier.
    pub width: u32,
    pub height: u32,
}

pub fn picture(bytes: &[u8]) -> Result<Picture, String> {
    let unreadable = |_| "Image illisible : contenu abîmé ou écrasé.".to_string();
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "Image illisible.".to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODE_MEMORY);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(unreadable)?;
    // `limits` ne couvre pas le tampon de l'image décodée, et une allocation
    // refusée arrêterait l'application.
    if decoder.total_bytes() > MAX_DECODE_MEMORY {
        return Err("Image trop grande pour un aperçu.".into());
    }
    // Les photos de téléphone sont souvent tournées par leurs métadonnées.
    let orientation = decoder.orientation().map_err(unreadable)?;
    let mut decoded = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    decoded.apply_orientation(orientation);
    Ok(reduce(decoded))
}

/// Réduit à la taille du panneau et passe en BGRA.
pub fn reduce(mut decoded: DynamicImage) -> Picture {
    let (width, height) = (decoded.width(), decoded.height());
    if width > SHOWN_SIDE || height > SHOWN_SIDE {
        decoded = decoded.thumbnail(SHOWN_SIDE, SHOWN_SIDE);
    }
    let mut pixels = decoded.into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Picture {
        pixels,
        width,
        height,
    }
}

#[derive(Debug, PartialEq)]
pub struct Text {
    pub lines: Vec<String>,
    /// Une partie du fichier n'est pas montrée.
    pub cut: bool,
}

/// `partial` : `bytes` n'est que le début du fichier.
pub fn text(bytes: &[u8], partial: bool) -> Result<Text, String> {
    let decoded = decode(bytes, partial);
    let odd = |c: &char| c.is_control() && !matches!(c, '\t' | '\r' | '\n' | '\x0c');
    let length = decoded.chars().count();
    if decoded.contains('\0') || decoded.chars().filter(odd).count() * 10 > length {
        return Err("Contenu binaire : le fichier n'est pas (ou plus) du texte.".into());
    }
    let mut cut = partial;
    let mut lines = Vec::new();
    for line in decoded.lines() {
        if lines.len() == MAX_LINES {
            cut = true;
            break;
        }
        let line = line.replace('\t', "    ");
        let mut characters = line.chars();
        lines.push(characters.by_ref().take(MAX_COLUMNS).collect());
        cut |= characters.next().is_some();
    }
    Ok(Text { lines, cut })
}

/// UTF-8, UTF-16 avec marque d'ordre, sinon Windows-1252.
fn decode(bytes: &[u8], partial: bool) -> String {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.as_chunks().0.iter().map(|&p| unit(p)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => return utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => return utf16(rest, u16::from_be_bytes),
        _ => {}
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.into(),
        // Seul le dernier caractère est coupé par la limite de lecture.
        Err(e) if partial && e.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()
        }
        Err(_) => windows_1252_text(bytes),
    }
}

pub fn windows_1252_text(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| windows_1252(b)).collect()
}

fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}
