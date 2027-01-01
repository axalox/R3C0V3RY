//! Filtres par type, date de modification et taille.

use crate::list::extension;
use crate::volume::Entry;

const DAY: u64 = 864_000_000_000;
const MIB: u64 = 1 << 20;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Filters {
    pub category: u8,
    pub age: u8,
    pub size: u8,
}

const CATEGORIES: [(&str, &str); 8] = [
    ("tous", ""),
    (
        "images",
        "jpg jpeg png gif bmp webp tif tiff heic svg psd psb xcf raw cr2 nef arw dng ico kra",
    ),
    (
        "documents",
        "pdf doc docx xls xlsx ppt pptx odt ods odp rtf txt md csv epub mobi sla abw msg",
    ),
    ("sons", "mp3 wav flac ogg m4a aac wma opus aif aiff mka"),
    ("vidéos", "mp4 mkv avi mov webm wmv m4v 3gp mpg mpeg flv"),
    ("archives", "zip 7z rar tar gz bz2 xz zst iso jar apk"),
    (
        "3D",
        "blend blend1 blend2 stl obj ply glb gltf 3mf fbx dae max 3ds c4d",
    ),
    ("autres", ""),
];
/// Libellé et âge maximal en jours ; le dernier choix prend les plus anciens.
const AGES: [(&str, u64); 5] = [
    ("toutes", 0),
    ("7 jours", 7),
    ("30 jours", 30),
    ("1 an", 365),
    ("plus d'un an", 365),
];
const SIZES: [(&str, u64, u64); 5] = [
    ("toutes", 0, u64::MAX),
    ("< 100 Kio", 0, 100 << 10),
    ("100 Kio à 10 Mio", 100 << 10, 10 * MIB),
    ("10 à 100 Mio", 10 * MIB, 100 * MIB),
    ("> 100 Mio", 100 * MIB, u64::MAX),
];

fn next(value: u8, count: usize) -> u8 {
    ((usize::from(value) + 1) % count) as u8
}

impl Filters {
    /// Valeurs reçues de l'extérieur : ramenées dans les listes.
    pub fn new(category: u8, age: u8, size: u8) -> Self {
        let keep = |v: u8, count: usize| if usize::from(v) < count { v } else { 0 };
        Self {
            category: keep(category, CATEGORIES.len()),
            age: keep(age, AGES.len()),
            size: keep(size, SIZES.len()),
        }
    }

    pub fn is_active(self) -> bool {
        self != Self::default()
    }

    pub fn next_category(&mut self) {
        self.category = next(self.category, CATEGORIES.len());
    }

    pub fn next_age(&mut self) {
        self.age = next(self.age, AGES.len());
    }

    pub fn next_size(&mut self) {
        self.size = next(self.size, SIZES.len());
    }

    pub fn labels(self) -> [String; 3] {
        [
            format!("Type : {}", CATEGORIES[usize::from(self.category)].0),
            format!("Date : {}", AGES[usize::from(self.age)].0),
            format!("Taille : {}", SIZES[usize::from(self.size)].0),
        ]
    }

    /// `now` : FILETIME actuel. Un fichier sans date ne passe aucun filtre de date.
    pub fn matches(self, entry: &Entry, now: u64) -> bool {
        self.has_category(&entry.name) && self.has_age(entry.modified, now) && {
            let (_, least, most) = SIZES[usize::from(self.size)];
            (least..most).contains(&entry.content.size()) || most == u64::MAX && self.size == 0
        }
    }

    fn has_category(self, name: &str) -> bool {
        let index = usize::from(self.category);
        if index == 0 {
            return true;
        }
        let extension = extension(name);
        let listed = |list: &str| list.split(' ').any(|e| e == extension);
        if index == CATEGORIES.len() - 1 {
            !CATEGORIES
                .iter()
                .any(|(_, list)| listed(list) && !extension.is_empty())
        } else {
            !extension.is_empty() && listed(CATEGORIES[index].1)
        }
    }

    fn has_age(self, modified: u64, now: u64) -> bool {
        let index = usize::from(self.age);
        if index == 0 {
            return true;
        }
        if modified == 0 {
            return false;
        }
        let limit = now.saturating_sub(AGES[index].1 * DAY);
        if index == AGES.len() - 1 {
            modified < limit
        } else {
            modified >= limit
        }
    }
}
