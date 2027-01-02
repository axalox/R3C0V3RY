//! Une image dans un terminal : deux pixels par caractère, avec le demi-bloc
//! `▀` (le haut en couleur de texte, le bas en couleur de fond).

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use r3c0v3ry::preview::Picture;

/// Au plus `columns` × `rows` caractères, proportions gardées. `exact` : le
/// terminal affiche les couleurs sur 24 bits ; sinon, la palette de 256.
pub fn lines(picture: &Picture, columns: u16, rows: u16, exact: bool) -> Vec<Line<'static>> {
    let (width, height) = picture.pixels.dimensions();
    let (columns, rows) = (u32::from(columns), u32::from(rows));
    if width == 0 || height == 0 || columns == 0 || rows == 0 {
        return Vec::new();
    }
    // Un caractère porte un pixel en largeur et deux en hauteur.
    let scale = (f64::from(columns) / f64::from(width))
        .min(f64::from(rows * 2) / f64::from(height))
        .min(1.);
    let wide = ((f64::from(width) * scale).round() as u32).clamp(1, columns);
    let high = ((f64::from(height) * scale).round() as u32).clamp(1, rows * 2);
    let colour = |x: u32, y: u32| {
        // Le centre de la zone représentée.
        let source_x = ((2 * x + 1) * width / (2 * wide)).min(width - 1);
        let source_y = ((2 * y + 1) * height / (2 * high)).min(height - 1);
        // Pixels en BGRA ; le transparent se fond dans un fond noir.
        let [b, g, r, a] = picture.pixels.get_pixel(source_x, source_y).0;
        let mix = |v: u8| (u16::from(v) * u16::from(a) / 255) as u8;
        if exact {
            Color::Rgb(mix(r), mix(g), mix(b))
        } else {
            Color::Indexed(indexed(mix(r), mix(g), mix(b)))
        }
    };
    (0..high.div_ceil(2))
        .map(|row| {
            let cells = (0..wide).map(|x| {
                let mut style = Style::new().fg(colour(x, row * 2));
                if row * 2 + 1 < high {
                    style = style.bg(colour(x, row * 2 + 1));
                }
                Span::styled("▀", style)
            });
            Line::from(cells.collect::<Vec<_>>())
        })
        .collect()
}

/// La couleur la plus proche dans le cube 6 × 6 × 6 de la palette de 256.
fn indexed(r: u8, g: u8, b: u8) -> u8 {
    let level = |v: u8| ((u16::from(v) * 5 + 127) / 255) as u8;
    16 + 36 * level(r) + 6 * level(g) + level(b)
}
