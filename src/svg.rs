//! Rendu d'un SVG. Un fichier retrouvé ne doit rien pouvoir lire sur la machine :
//! seules les images incorporées sont chargées.

use std::sync::{Arc, LazyLock};

use image::{DynamicImage, RgbaImage};
use resvg::{tiny_skia, usvg};

use crate::preview::{self, Picture};

pub const LIMIT: u64 = 8 * 1024 * 1024;
const SIDE: f32 = 1024.;
/// Un imbriquement sans fin épuiserait la pile du moteur de rendu, et chaque
/// groupe transparent alloue un calque de la taille de l'image (4 Mio).
pub const MAX_DEPTH: usize = 32;

static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = usvg::fontdb::Database::new();
    fonts.load_system_fonts();
    Arc::new(fonts)
});

fn too_deep(bytes: &[u8]) -> bool {
    use quick_xml::events::Event;
    let mut xml = quick_xml::Reader::from_reader(bytes);
    let mut buffer = Vec::new();
    let mut depth = 0usize;
    loop {
        buffer.clear();
        match xml.read_event_into(&mut buffer) {
            Ok(Event::Start(_)) => depth += 1,
            Ok(Event::End(_)) => depth = depth.saturating_sub(1),
            Ok(Event::Eof) | Err(_) => return false,
            _ => {}
        }
        if depth > MAX_DEPTH {
            return true;
        }
    }
}

pub fn picture(bytes: &[u8]) -> Option<Picture> {
    // Un SVG compressé se déplierait sans borne.
    if bytes.starts_with(&[0x1F, 0x8B]) || too_deep(bytes) {
        return None;
    }
    let mut options = usvg::Options {
        fontdb: FONTS.clone(),
        ..Default::default()
    };
    // Un SVG incorporé échapperait au contrôle d'imbrication.
    let embedded = usvg::ImageHrefResolver::default_data_resolver();
    options.image_href_resolver.resolve_data = Box::new(move |mime, data, options| {
        let raster = mime != "image/svg+xml" && image::guess_format(&data).is_ok();
        raster.then(|| embedded(mime, data, options)).flatten()
    });
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let tree = usvg::Tree::from_data(bytes, &options).ok()?;
    let size = tree.size();
    let scale = SIDE / size.width().max(size.height());
    let width = (size.width() * scale).max(1.) as u32;
    let height = (size.height() * scale).max(1.) as u32;
    let mut pixels = tiny_skia::Pixmap::new(width, height)?;
    // Fond blanc : un dessin noir resterait invisible sur le panneau.
    pixels.fill(tiny_skia::Color::WHITE);
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixels.as_mut());
    let image = RgbaImage::from_raw(width, height, pixels.take())?;
    Some(preview::reduce(DynamicImage::ImageRgba8(image)))
}
