//! Rendu par `hayro`, écrit en Rust : rien à installer.

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};

use super::Page;
use crate::preview;

const SHOWN_SIDE: f32 = 1024.;
const UNREADABLE: &str = "PDF illisible : contenu abîmé ou écrasé.";

fn draw(bytes: &[u8]) -> Result<Page, String> {
    let document = Pdf::new(bytes.to_vec()).map_err(|e| match e {
        LoadPdfError::Decryption(_) => "PDF protégé par mot de passe.".to_string(),
        LoadPdfError::Invalid => UNREADABLE.to_string(),
    })?;
    let pages = document.pages();
    let page = pages.first().ok_or(UNREADABLE)?;
    let (width, height) = page.render_dimensions();
    let scale = SHOWN_SIDE / width.max(height).max(1.);
    let pixmap = render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let (width, height) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
    // Fond opaque : les couleurs prémultipliées sont les couleurs affichées.
    let pixels = pixmap.data_as_u8_slice().to_vec();
    let image = image::RgbaImage::from_raw(width, height, pixels).ok_or(UNREADABLE)?;
    Ok(Page {
        picture: preview::reduce(image.into()),
        pages: pages.len() as u32,
    })
}

/// Un fichier récupéré peut être abîmé de toutes les façons : une panique du
/// moteur de rendu donne un message, pas l'arrêt de l'application.
pub fn first_page(bytes: &[u8]) -> Result<Page, String> {
    std::panic::catch_unwind(|| draw(bytes)).unwrap_or_else(|_| Err(UNREADABLE.into()))
}
